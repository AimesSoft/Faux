use crate::code::*;
use crate::runtime::World;
use faux_exec::{
    abi::Ty,
    ir::Site,
    model::{Fault, Outcome},
    reference::Status,
};
use faux_runtime::{Place, Root, Step as Projection};
use serde_json::{Value, json};
mod hot;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub kind: Fault,
    pub frame: u64,
    pub segment: u64,
    pub site: Site,
}
pub struct Run {
    pub trace: Vec<String>,
    pub status: Status,
    pub failure: Option<Failure>,
    pub world: World,
    pub dispatches: u64,
}
#[derive(Clone)]
enum Slot {
    Empty,
    Cell(u64),
    Object(Value),
    Location(Place),
    Cursor(crate::runtime::Rows),
    Block(usize),
    Offset(usize, usize),
}
impl Slot {
    fn bytes(&self) -> u64 {
        match self {
            Self::Cell(_) => 8,
            Self::Object(value) => crate::runtime::payload(value),
            _ => 0,
        }
    }
    fn data(value: Value, ty: &Ty) -> Self {
        match ty {
            Ty::Value(key) if key == "i32" => Self::Cell(value.as_i64().unwrap() as u64),
            Ty::Value(key) if key == "bool" => Self::Cell(value.as_bool().unwrap() as u64),
            _ => Self::Object(value),
        }
    }
    fn integer(&self) -> i32 {
        let Self::Cell(bits) = self else {
            unreachable!()
        };
        *bits as i32
    }
    fn value(&self, ty: &Ty) -> Value {
        match self {
            Self::Cell(bits) if matches!(ty,Ty::Value(key) if key=="bool") => json!(*bits != 0),
            Self::Cell(bits) => json!(*bits as i32),
            Self::Object(value) => value.clone(),
            _ => unreachable!(),
        }
    }
    fn place(&self) -> &Place {
        let Self::Location(place) = self else {
            unreachable!()
        };
        place
    }
}
#[derive(Clone)]
struct Frame {
    func: usize,
    pc: usize,
    activation: u64,
    owner: Option<String>,
    result: Option<Reg>,
    layer: bool,
    window: Rc<Vec<Slot>>,
    regs: Registers,
    blocks: Vec<Vec<u64>>,
}
impl Frame {
    fn new(
        code: &Code,
        func: usize,
        activation: u64,
        owner: Option<String>,
        result: Option<Reg>,
        layer: bool,
        window: Vec<Slot>,
    ) -> Self {
        let mut regs = window.clone();
        regs.resize(code.funcs[func].types.len(), Slot::Empty);
        Self {
            func,
            pc: 0,
            activation,
            owner: code.funcs[func].owner.clone().or(owner),
            result,
            layer,
            window: Rc::new(window),
            regs: Registers {
                slots: Rc::new(regs),
                copied: 0,
            },
            blocks: vec![],
        }
    }
}
#[derive(Clone)]
struct Saved {
    schema: Rc<[u8]>,
    head: Option<Frozen>,
}
#[derive(Clone)]
struct Frozen {
    chunk: Rc<Chunk>,
    len: usize,
}
struct Chunk {
    parent: Option<Frozen>,
    frames: Vec<Frame>,
}
#[derive(Default)]
struct Stack {
    head: Option<Frozen>,
    frames: Vec<Frame>,
}
impl Stack {
    fn one(frame: Frame) -> Self {
        Self {
            head: None,
            frames: vec![frame],
        }
    }
    fn last_mut(&mut self) -> Option<&mut Frame> {
        if self.frames.is_empty() {
            let top = self.head.as_mut()?;
            top.len -= 1;
            self.frames.push(top.chunk.frames[top.len].clone());
            if top.len == 0 {
                self.head = top.chunk.parent.clone()
            }
        }
        self.frames.last_mut()
    }
    fn chain(&self, code: &Code) -> String {
        let mut segments = vec![self.frames.as_slice()];
        let mut head = self.head.as_ref();
        while let Some(frozen) = head {
            segments.push(&frozen.chunk.frames[..frozen.len]);
            head = frozen.chunk.parent.as_ref()
        }
        segments
            .into_iter()
            .rev()
            .flatten()
            .map(|frame| code.funcs[frame.func].name.as_str())
            .collect::<Vec<_>>()
            .join("/")
    }
}
#[derive(Clone)]
struct Registers {
    slots: Rc<Vec<Slot>>,
    copied: u64,
}
impl std::ops::Deref for Registers {
    type Target = Vec<Slot>;
    fn deref(&self) -> &Self::Target {
        &self.slots
    }
}
impl std::ops::DerefMut for Registers {
    fn deref_mut(&mut self) -> &mut Self::Target {
        if Rc::strong_count(&self.slots) > 1 {
            self.copied += self.slots.iter().map(Slot::bytes).sum::<u64>()
        }
        Rc::make_mut(&mut self.slots)
    }
}
impl Code {
    fn suspend(&self, stack: Stack, schema: &Rc<[u8]>) -> Saved {
        let len = stack.frames.len();
        Saved {
            schema: schema.clone(),
            head: Some(Frozen {
                chunk: Rc::new(Chunk {
                    parent: stack.head,
                    frames: stack.frames,
                }),
                len,
            }),
        }
    }
    fn resume(&self, saved: Saved, schema: &Rc<[u8]>) -> Result<Stack, String> {
        if !Rc::ptr_eq(schema, &saved.schema) && **schema != *saved.schema {
            return Err("续体与会话内容或降级版本不符".into());
        }
        Ok(Stack {
            head: saved.head,
            frames: vec![],
        })
    }
}
struct Driver<'a> {
    hot: hot::Engine,
    code: &'a Code,
    world: World,
    trace: Vec<String>,
    frame: u64,
    segment: u64,
    serial: u64,
    budget: u64,
    fuel: u64,
    count: u64,
    places: u64,
    copied: u64,
    schema: std::rc::Rc<[u8]>,
    started: Vec<Stack>,
}
impl Driver<'_> {
    fn unit<const TRACE: bool, const FAST: bool>(&mut self) -> Result<Status, Failure> {
        let mut waiting = Vec::<Saved>::new();
        loop {
            let status = self.advance::<TRACE, FAST>(&mut waiting)?;
            if status != Status::Suspended {
                return Ok(status);
            }
        }
    }
    fn advance<const TRACE: bool, const FAST: bool>(
        &mut self,
        waiting: &mut Vec<Saved>,
    ) -> Result<Status, Failure> {
        let serial = self.serial;
        let mut next = vec![];
        self.frame += 1;
        self.segment = 0;
        self.budget = self.code.cfg.budget;
        self.fuel = self.code.cfg.fuel;
        self.world.begin();
        let mut last = None;
        let result = (|| {
            let mut ready = std::collections::VecDeque::new();
            if let Some(func) = if waiting.is_empty() {
                Some(self.code.root)
            } else {
                self.code.before
            } {
                self.serial += 1;
                ready.push_back(Stack::one(Frame::new(
                    self.code,
                    func,
                    self.serial,
                    None,
                    None,
                    false,
                    vec![],
                )));
            }
            for saved in waiting.iter() {
                ready.push_back(self.code.resume(saved.clone(), &self.schema).unwrap());
            }
            while let Some(mut task) = ready.pop_front() {
                let status = self.execute::<TRACE, FAST>(&mut task)?;
                ready.extend(self.started.drain(..));
                if status == Status::Suspended {
                    next.push(self.code.suspend(task, &self.schema));
                } else {
                    last = Some(status);
                }
                self.segment += 1;
            }
            Ok(())
        })();
        if let Err(failure) = result {
            self.world.rollback();
            self.started.clear();
            if TRACE {
                self.trace.push(format!("rollback {}", self.frame));
            }
            self.serial = serial;
            self.frame -= 1;
            return Err(failure);
        }
        self.world.commit();
        if TRACE {
            self.trace.push(format!("commit {}", self.frame));
        }
        *waiting = next;
        if waiting.is_empty() {
            Ok(last.unwrap())
        } else {
            Ok(Status::Suspended)
        }
    }
    fn execute<const TRACE: bool, const FAST: bool>(
        &mut self,
        stack: &mut Stack,
    ) -> Result<Status, Failure> {
        loop {
            let frame = stack.last_mut().unwrap();
            let func = &self.code.funcs[frame.func];
            let pc = frame.pc;
            if FAST
                && !TRACE
                && self.world.column_order()
                && let Some(plan) = &self.hot.columns[frame.func][pc]
            {
                let mut total = frame.regs[plan.total].integer();
                let mut last = None;
                let mut fault = None;
                let metered = frame.owner.is_some();
                self.world
                    .visit_pair(&plan.key, &plan.left, &plan.right, |left, right| {
                        if fault.is_some() {
                            return left;
                        }
                        let Some(value) = (left as i32).checked_add(right as i32) else {
                            fault = Some((Fault::Overflow, 6));
                            return left;
                        };
                        let Some(sum) = total.checked_add(value) else {
                            fault = Some((Fault::Overflow, 10));
                            return value as u64;
                        };
                        total = sum;
                        last = Some((value, right));
                        if self.budget == 0 {
                            fault = Some((Fault::Abandoned, 11))
                        } else {
                            self.budget -= 1;
                            if metered {
                                if self.fuel == 0 {
                                    fault = Some((Fault::FuelExhausted, 11))
                                } else {
                                    self.fuel -= 1
                                }
                            }
                        }
                        value as u64
                    });
                self.count += 1;
                if let Some((kind, offset)) = fault {
                    return Err(Failure {
                        kind,
                        frame: self.frame,
                        segment: self.segment,
                        site: func.sites[pc + offset].clone(),
                    });
                }
                if let Some((left, right)) = last {
                    frame.regs[plan.lhs] = Slot::Cell(left as u64);
                    frame.regs[plan.rhs] = Slot::Cell(right);
                    frame.regs[plan.total] = Slot::Cell(total as u64)
                }
                frame.pc = plan.end;
                continue;
            }
            if FAST && !TRACE && self.hot.active(frame.func, pc) {
                self.hot
                    .run(
                        self.code,
                        frame,
                        &mut self.world,
                        &mut self.budget,
                        &mut self.fuel,
                        &mut self.serial,
                        &mut self.count,
                        &mut self.copied,
                    )
                    .map_err(|(kind, site)| Failure {
                        kind,
                        site,
                        frame: self.frame,
                        segment: self.segment,
                    })?;
                continue;
            }
            frame.pc += 1;
            let op = &func.ops[pc];
            let site = &func.sites[pc];
            let mut phase = 0;
            let mut label = if TRACE {
                func.labels[pc].clone()
            } else {
                String::new()
            };
            self.count += 1;
            let mut enter = None;
            let mut returned = None;
            let mut yielded = false;
            macro_rules! emit {
                () => {
                    if TRACE {
                        self.trace.push(format!(
                            "{}.{} {}:{} {}",
                            self.frame,
                            self.segment,
                            site.node,
                            site.ordinal + phase,
                            label
                        ));
                    }
                };
            }
            macro_rules! mark {($($arg:tt)*)=>{if TRACE{label=format!($($arg)*);}}}
            macro_rules! suffix {($($arg:tt)*)=>{if TRACE{use std::fmt::Write;write!(label,$($arg)*).unwrap();}}}
            let regs = &mut frame.regs;
            let layout = |reg: Reg| {
                let Ty::Value(id) = &func.types[reg] else {
                    unreachable!()
                };
                id.as_str()
            };
            macro_rules! val {
                ($reg:expr) => {
                    regs[*$reg].value(&func.types[*$reg])
                };
            }
            macro_rules! int {
                ($reg:expr) => {
                    regs[*$reg].integer()
                };
            }
            macro_rules! place {
                ($reg:expr) => {
                    regs[*$reg].place()
                };
            }
            macro_rules! store {
                ($dst:expr,$value:expr) => {{
                    regs[*$dst] = $value;
                    if matches!(regs[*$dst], Slot::Location(_)) {
                        self.places += 1;
                    }
                    if TRACE && matches!(regs[*$dst], Slot::Object(_) | Slot::Cell(_)) {
                        suffix!(" {}", val!($dst));
                    }
                }};
            }
            let result = (|| -> Outcome<()> {
                use Ins::*;
                let cfg = &self.code.cfg;
                match op {
                    Literal(dst, value) => {
                        self.copied += crate::runtime::payload(value);
                        store!(dst, Slot::data(value.clone(), &func.types[*dst]));
                    }
                    Record(dst, args) => {
                        let mut fields = serde_json::Map::new();
                        for (key, src) in args {
                            self.copied += regs[*src].bytes();
                            fields.insert(key.clone(), val!(src));
                        }
                        store!(dst, Slot::Object(Value::Object(fields)));
                    }
                    Fixed(kind, dst, left, right) => {
                        use crate::code::Fixed as F;
                        let Slot::Cell(lhs) = regs[*left] else {
                            unreachable!()
                        };
                        let Slot::Cell(rhs) = regs[*right] else {
                            unreachable!()
                        };
                        let word = match kind {
                            F::FromInt => (lhs as i32 as i64) << 32,
                            F::ToInt => (lhs as i64) / (1i64 << 32),
                            F::Quarter => {
                                ((lhs as i64 as i128 * (1i128 << 30)) / (1i128 << 32)) as i64
                            }
                            F::Add => (lhs as i64)
                                .checked_add(rhs as i64)
                                .ok_or(Fault::Overflow)?,
                        };
                        regs[*dst] = Slot::Cell(word as u64);
                        suffix!(" {word}");
                    }
                    Start { dst, target, args } => {
                        let owner = frame.owner.as_deref().unwrap_or("base");
                        mark!("Charge {owner}");
                        self.budget = self.budget.checked_sub(1).ok_or(Fault::Abandoned)?;
                        if frame.owner.is_some() {
                            self.fuel = self.fuel.checked_sub(1).ok_or(Fault::FuelExhausted)?;
                        }
                        suffix!(" {}/{}", self.budget, self.fuel);
                        emit!();
                        phase += 1;
                        let target_func = &self.code.funcs[*target];
                        mark!("Start {}", target_func.name);
                        let mut window = vec![Slot::Empty; target_func.params];
                        for (arg, src) in args {
                            self.copied += 2 * regs[*src].bytes();
                            window[*arg] = regs[*src].clone();
                        }
                        self.serial += 1;
                        self.started.push(Stack::one(Frame::new(
                            self.code,
                            *target,
                            self.serial,
                            frame.owner.clone(),
                            None,
                            false,
                            window,
                        )));
                        regs[*dst] = Slot::Cell(0);
                    }
                    Local(dst, src) if FAST && func.direct[pc].is_some() => {
                        let Slot::Object(value) = &regs[*src] else {
                            unreachable!()
                        };
                        let words: Vec<_> = match value {
                            Value::Array(items) => {
                                items.iter().map(|v| v.as_i64().unwrap() as u64).collect()
                            }
                            Value::Object(fields) => fields
                                .values()
                                .map(|v| v.as_i64().unwrap() as u64)
                                .collect(),
                            _ => unreachable!(),
                        };
                        self.copied += words.len() as u64 * 8;
                        regs[*dst] = Slot::Block(frame.blocks.len());
                        frame.blocks.push(words);
                    }
                    Field(dst, src, _) if FAST && matches!(regs[*src], Slot::Block(_)) => {
                        let Slot::Block(block) = regs[*src] else {
                            unreachable!()
                        };
                        regs[*dst] = Slot::Offset(block, func.direct[pc].unwrap());
                    }
                    Index(dst, src, key) if FAST && matches!(regs[*src], Slot::Block(_)) => {
                        let Slot::Block(block) = regs[*src] else {
                            unreachable!()
                        };
                        let index = int!(key) as usize;
                        if index >= frame.blocks[block].len() {
                            return Err(Fault::InvalidLocation);
                        }
                        regs[*dst] = Slot::Offset(block, index);
                    }
                    Read(dst, src) if FAST && matches!(regs[*src], Slot::Offset(..)) => {
                        let Slot::Offset(block, index) = regs[*src] else {
                            unreachable!()
                        };
                        store!(dst, Slot::Cell(frame.blocks[block][index]));
                    }
                    Write(dst, src) if FAST && matches!(regs[*dst], Slot::Offset(..)) => {
                        let Slot::Offset(block, index) = regs[*dst] else {
                            unreachable!()
                        };
                        frame.blocks[block][index] = int!(src) as u64;
                        suffix!(" {}", int!(src));
                    }
                    Spawn(key, src) => {
                        let owner = frame.owner.as_deref().unwrap_or("base");
                        mark!("Charge {owner}");
                        self.budget = self.budget.checked_sub(1).ok_or(Fault::Abandoned)?;
                        if frame.owner.is_some() {
                            self.fuel = self.fuel.checked_sub(1).ok_or(Fault::FuelExhausted)?;
                        }
                        suffix!(" {}/{}", self.budget, self.fuel);
                        emit!();
                        phase += 1;
                        mark!("Spawn");
                        self.serial += 1;
                        self.world.install(self.serial, key, &val!(src), cfg)?;
                    }
                    DestroyRow(src) => {
                        let place = place!(src);
                        self.world.destroy_row(place)?;
                    }
                    MulImm(dst, src, imm) => store!(
                        dst,
                        Slot::Cell(int!(src).checked_mul(*imm).ok_or(Fault::Overflow)? as u64)
                    ),
                    RemImm(dst, src, imm) => store!(dst, Slot::Cell((int!(src) % imm) as u64)),
                    Int(dst, num) => store!(dst, Slot::Cell(*num as u64)),
                    Add(dst, left, right) => store!(
                        dst,
                        Slot::Cell(
                            int!(left).checked_add(int!(right)).ok_or(Fault::Overflow)? as u64
                        )
                    ),
                    Less(dst, left, right) => {
                        store!(dst, Slot::Cell((int!(left) < int!(right)) as u64))
                    }
                    Copy(dst, src) => {
                        self.copied += regs[*src].bytes();
                        store!(dst, regs[*src].clone());
                    }
                    Move(dst, src) => {
                        let moved = std::mem::replace(&mut regs[*src], Slot::Empty);
                        store!(dst, moved);
                    }
                    Local(dst, src) => store!(
                        dst,
                        Slot::Location(self.world.local(
                            frame.activation,
                            layout(*src),
                            &val!(src),
                            cfg
                        ))
                    ),
                    Resource(dst, key) => store!(
                        dst,
                        Slot::Location(Place {
                            root: Root::Resource(self.world.id(key)),
                            path: vec![]
                        })
                    ),
                    Component(dst, born, key) => store!(
                        dst,
                        Slot::Location(Place {
                            root: self.world.component(*born, key)?,
                            path: vec![]
                        })
                    ),
                    Field(dst, src, key) | Case(dst, src, key) => {
                        let step = if matches!(op, Field(..)) {
                            Projection::Field(self.world.id(key))
                        } else {
                            Projection::Case(self.world.id(key))
                        };
                        store!(dst, Slot::Location(self.world.project(place!(src), step)?));
                    }
                    Index(dst, src, key) | Key(dst, src, key) => {
                        let step = if matches!(op, Index(..)) {
                            Projection::Index(int!(key))
                        } else {
                            Projection::Key(int!(key).into())
                        };
                        store!(dst, Slot::Location(self.world.project(place!(src), step)?));
                    }
                    Read(dst, src) => store!(
                        dst,
                        Slot::data(
                            self.world.read(place!(src), cfg, layout(*dst))?,
                            &func.types[*dst]
                        )
                    ),
                    TryRead(dst, src) => {
                        let Ty::Maybe(ty) = &func.types[*dst] else {
                            unreachable!()
                        };
                        let value = match self.world.read(place!(src), cfg, ty) {
                            Ok(value) => json!({"some":value}),
                            Err(Fault::InvalidLocation) => Value::Null,
                            Err(fault) => return Err(fault),
                        };
                        store!(dst, Slot::Object(value))
                    }
                    Write(dst, src) => {
                        let value = val!(src);
                        self.world.write(place!(dst), layout(*src), &value, cfg)?;
                        suffix!(" {value}");
                    }
                    Put(dst, key, src) => {
                        self.world
                            .put(place!(dst), int!(key), layout(*src), &val!(src), cfg)?
                    }
                    Remove(dst, key) => self.world.remove(place!(dst), int!(key))?,
                    Insert(dst, key, src) => self.world.resize(
                        place!(dst),
                        int!(key),
                        Some((layout(*src), &val!(src))),
                        cfg,
                    )?,
                    Erase(dst, key) => self.world.resize(place!(dst), int!(key), None, cfg)?,
                    Sort(dst) | Clear(dst) => {
                        self.world.reorder(place!(dst), matches!(op, Clear(_)))?
                    }
                    Install(born, key, src) => self.world.install(*born, key, &val!(src), cfg)?,
                    Detach(born, key) => self.world.detach(*born, key)?,
                    Open(dst, key) => store!(dst, Slot::Cursor(self.world.open(key))),
                    Row(dst, cur, end) => {
                        let Slot::Cursor(rows) = &mut regs[*cur] else {
                            unreachable!()
                        };
                        if let Some(place) = self.world.row(rows) {
                            store!(dst, Slot::Location(place))
                        } else {
                            frame.pc = *end;
                            suffix!(" end");
                        }
                    }
                    Enter { .. } | Back(_) => {
                        let mut prepared = None;
                        if let Enter {
                            dst,
                            target,
                            layer,
                            args,
                        } = op
                        {
                            let callee = &self.code.funcs[*target];
                            let mut window = if *layer {
                                self.copied += frame.window.iter().map(Slot::bytes).sum::<u64>();
                                (*frame.window).clone()
                            } else {
                                vec![Slot::Empty; callee.params]
                            };
                            for (arg, src) in args {
                                self.copied += regs[*src].bytes();
                                window[*arg] = regs[*src].clone();
                            }
                            mark!("Disjoint");
                            for (index, ty) in callee.types[..callee.params].iter().enumerate() {
                                if matches!(ty, Ty::Inout(_))
                                    && (0..index).any(|other| {
                                        matches!(callee.types[other], Ty::Inout(_))
                                            && window[index].place().overlaps(window[other].place())
                                    })
                                {
                                    return Err(Fault::OverlappingInout);
                                }
                            }
                            emit!();
                            phase += 1;
                            prepared = Some((*target, *dst, *layer, window));
                        }
                        let owner = frame.owner.as_deref().unwrap_or("base");
                        mark!("Charge {owner}");
                        self.budget = self.budget.checked_sub(1).ok_or(Fault::Abandoned)?;
                        if frame.owner.is_some() {
                            self.fuel = self.fuel.checked_sub(1).ok_or(Fault::FuelExhausted)?;
                        }
                        suffix!(" {}/{}", self.budget, self.fuel);
                        emit!();
                        phase += 1;
                        if let Some((target, dst, layer, window)) = prepared {
                            self.copied += window.iter().map(Slot::bytes).sum::<u64>();
                            let activation = if layer {
                                frame.activation
                            } else {
                                self.serial += 1;
                                self.serial
                            };
                            mark!(
                                "{} {}",
                                if layer { "Next" } else { "Call" },
                                self.code.funcs[target].name
                            );
                            enter = Some(Frame::new(
                                self.code,
                                target,
                                activation,
                                frame.owner.clone(),
                                Some(dst),
                                layer,
                                window,
                            ));
                        } else if let Back(target) = op {
                            frame.pc = *target;
                            mark!("Back");
                        }
                    }
                    Yield(next) => {
                        frame.pc = *next;
                        yielded = true;
                    }
                    Return(src) => {
                        self.copied += regs[*src].bytes();
                        suffix!(" {}", val!(src));
                        returned = Some((*src, regs[*src].clone()));
                    }
                    Jump(next) => frame.pc = *next,
                    Branch(test, yes, no) => {
                        frame.pc = if int!(test) != 0 { *yes } else { *no };
                        suffix!(" {}", func.sites[frame.pc]);
                    }
                }
                Ok(())
            })();
            if let Err(kind) = result {
                if TRACE {
                    let owner = frame.owner.as_deref().unwrap_or("base").to_owned();
                    let chain = stack.chain(self.code);
                    suffix!(" ! {kind:?} owner={owner} chain={chain}");
                    emit!();
                }
                return Err(Failure {
                    kind,
                    frame: self.frame,
                    segment: self.segment,
                    site: Site {
                        node: site.node.clone(),
                        ordinal: site.ordinal + phase,
                    },
                });
            }
            emit!();
            if let Some((src, value)) = returned {
                let exited = stack.frames.pop().unwrap();
                self.copied += exited.regs.copied;
                if !exited.layer {
                    self.world.leave(exited.activation);
                }
                if let Some(parent) = stack.last_mut() {
                    parent.regs[exited.result.unwrap()] = value;
                } else {
                    return Ok(Status::Done(value.value(&func.types[src])));
                }
            } else if let Some(child) = enter {
                stack.frames.push(child)
            } else if yielded {
                return Ok(Status::Suspended);
            } else if FAST
                && let Ins::Less(dst, ..) = op
                && let Some(Ins::Branch(test, yes, no)) = func.ops.get(pc + 1)
                && dst == test
            {
                let frame = stack.last_mut().unwrap();
                frame.pc = if frame.regs[*test].integer() != 0 {
                    *yes
                } else {
                    *no
                };
                if TRACE {
                    self.trace.push(format!(
                        "{}.{} {} Branch {}",
                        self.frame,
                        self.segment,
                        func.sites[pc + 1],
                        func.sites[frame.pc]
                    ));
                }
            }
        }
    }
}
impl Code {
    pub fn session(&self) -> Session<'_> {
        Session {
            driver: self.driver(),
            waiting: vec![],
            stopped: None,
        }
    }
    pub fn run_safe(&self) -> Run {
        self.run::<true, false>()
    }
    pub fn run_fast(&self) -> Run {
        self.run::<true, true>()
    }
    fn run<const TRACE: bool, const FAST: bool>(&self) -> Run {
        let mut driver = self.driver();
        let result = driver.unit::<TRACE, FAST>();
        let (status, failure) = match result {
            Ok(status) => (status, None),
            Err(failure) => (Status::Failed(failure.kind), Some(failure)),
        };
        Run {
            trace: driver.trace,
            status,
            failure,
            world: driver.world,
            dispatches: driver.count,
        }
    }
    fn driver(&self) -> Driver<'_> {
        Driver {
            hot: hot::Engine::new(self),
            code: self,
            world: World::new(self),
            trace: vec![],
            frame: 0,
            segment: 0,
            serial: self
                .cfg
                .installed
                .iter()
                .map(|(born, _, _)| *born)
                .max()
                .unwrap_or(1)
                .max(1),
            budget: 0,
            fuel: 0,
            count: 0,
            places: 0,
            copied: 0,
            schema: self.bytes().into(),
            started: vec![],
        }
    }
    pub fn batch<const FAST: bool>(&self, count: usize) -> Result<(u128, i32, [u64; 4]), Failure> {
        self.batch_meter::<FAST>(count, || 0)
            .map(|(ns, total, metrics, _)| (ns, total, metrics))
    }
    pub fn batch_meter<const FAST: bool>(
        &self,
        count: usize,
        alloc: impl Fn() -> u64,
    ) -> Result<(u128, i32, [u64; 4], u64), Failure> {
        let mut driver = self.driver();
        let before = alloc();
        let start = std::time::Instant::now();
        let mut total = 0;
        for _ in 0..count {
            let Status::Done(value) = driver.unit::<false, FAST>()? else {
                unreachable!()
            };
            total = value.as_i64().expect("吞吐批次要求整数结果") as i32;
        }
        Ok((
            start.elapsed().as_nanos(),
            total,
            [
                driver.count,
                driver.places,
                driver.world.witnesses,
                driver.copied + driver.world.copied,
            ],
            alloc() - before,
        ))
    }
}
pub struct Session<'a> {
    driver: Driver<'a>,
    waiting: Vec<Saved>,
    stopped: Option<Failure>,
}
impl Session<'_> {
    pub fn advance(&mut self) -> Result<Status, Failure> {
        if let Some(failure) = &self.stopped {
            return Err(failure.clone());
        }
        let result = self.driver.advance::<true, true>(&mut self.waiting);
        self.stopped = result.as_ref().err().cloned();
        result
    }
    pub fn retry(&mut self) -> Result<Status, Failure> {
        assert!(self.stopped.take().is_some(), "只有回滚帧可重试");
        self.advance()
    }
    pub fn trace(&self) -> &[String] {
        &self.driver.trace
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changed_resume_schema() {
        let text = include_str!("../../exec/samples/default.exec");
        let source = crate::compile_text(text).unwrap();
        let mut driver = source.driver();
        let mut waiting = vec![];
        assert_eq!(
            driver.advance::<true, true>(&mut waiting).unwrap(),
            Status::Suspended
        );
        for mut changed in [
            crate::compile_text(&text.replace("[\"x\",4]", "[\"x\",5]")).unwrap(),
            crate::compile_text(text).unwrap(),
        ] {
            if changed == source {
                changed.version += 1;
            }
            assert!(
                changed
                    .resume(waiting[0].clone(), &changed.bytes().into())
                    .is_err()
            );
        }
    }
}
