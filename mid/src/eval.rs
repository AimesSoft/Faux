//! 求值器：在执行形的世界模型上直接执行优化形，并与参考执行器做段级差分。
//!
//! 值。字是执行形的 JSON 表示，分支编号写分支名；裸字是 64 位无符号数；位置和不透明值是执行形的
//! 操作数原样。承载一个槽的一列值与执行形操作数之间按槽类型换算：平铺记录按字段名拼接各叶；
//! 和型是分支编号加载荷宽度个裸字，载荷的各叶按原生后端的字平铺编码（整数按位宽截断，`fix`、
//! 浮点、实体、快照取原来的 64 位，布尔取 0 或 1，注册表条目、内层分支取序号，文本取求值器内的
//! 句柄号），多出的裸字补 0。报告溢出的算术溢出时给的值没有意义，记作毒值。
//!
//! 指令。纯指令用 `faux_exec::number` 的函数求值。检查不成立时按位点报执行形故障。计费先看预算
//! 再看燃料，沿袭入口的计费看本激活的归属。原样指令把输入换成执行形操作数，交给
//! `faux_exec::reference::Stepper` 执行包着的那一步，再把这条边上写的槽换回值；故障种类、位点、
//! 计费都出自执行形本身。
//!
//! 陷阱。`assume` 不成立；纯的除和余遇到除数为零或有符号 MIN/-1；报告溢出的算术遇到除数为零；
//! 用到毒值；调用标成不会挂起而被调者挂起了。陷阱说明优化形本身错了，与执行形的故障分开报。
//!
//! 任务。每个激活记着函数、激活号、归属、是否层、返回值落在调用者的哪个槽，以及接着执行的块和
//! 实参。挂起时每个激活的继续点取自帧状态，此前的值全部丢掉，恢复后只能用帧状态里的值。帧与段
//! 照 `State::advance_metered` 推进：帧首系统是第 0 段，故障时整帧回滚。
//!
//! 比较。两边从同一初态出发逐帧推进，每帧比较结果、故障、余额、世界和任务。世界按值比较，见证号
//! 和激活号用两张单射表（参考 → 被测）比较：首次配对时登记，再次出现必须一致，冲突即不等；帧回滚
//! 时表一起回滚。任务只在挂起时有内容，比较帧状态里的槽：被测一侧的每个槽参考一侧都要有且相等。

use crate::ir::*;
use faux_exec::{
    abi::{Id, Layout, Names, Ty},
    ir::Program,
    ir::Site,
    model::{Body, Cell, Fault, Place, Root, World},
    number::{Number, NumericOp, Overflow},
    reference::{
        self, ExecutionFault, FrameMeter, Operand, Segment, Status, Stepped, Stepper, Task,
    },
};
use serde_json::{Value, json};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    fmt,
};

/// 求值时的一个值。
#[derive(Clone, Debug, PartialEq)]
pub enum Datum {
    /// 字：执行形的 JSON 表示；分支编号写分支名。
    Word(Value),
    /// 裸字。
    Bits(u64),
    /// 位置和不透明值：执行形的操作数。
    Operand(Operand),
    /// 报告溢出的算术溢出时给的值，没有意义。
    Poison,
}

/// 优化形自己错了：执行形里不会出现的情形。
#[derive(Clone, Debug, PartialEq)]
pub struct Trap {
    pub function: Id,
    pub site: Option<Site>,
    pub reason: String,
}

impl fmt::Display for Trap {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{}", self.function)?;
        if let Some(site) = &self.site {
            write!(out, " @{site}")?;
        }
        write!(out, "：{}", self.reason)
    }
}

/// 一段没有正常结束。
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// 执行形意义上的故障，与参考执行器的故障比较。
    Fault(ExecutionFault),
    /// 陷阱。
    Trap(Trap),
}

/// 一个函数的索引：块号到位置，值号到类型。
struct Index {
    blocks: BTreeMap<BlockId, usize>,
    types: Vec<Option<Type>>,
}

/// 求值所需的不变部分：优化形模块、它由之构形的执行形程序、各函数的索引。
pub struct Machine<'a> {
    pub module: &'a Module,
    pub program: &'a Program,
    index: BTreeMap<Id, Index>,
}

/// 挂起点的帧状态，已取值。
#[derive(Clone, Debug)]
struct Saved {
    point: Site,
    slots: Names<Vec<Datum>>,
    window: Names<Vec<Datum>>,
}

/// 接着执行的块和实参；在调用或挂起处等待时带着那里的帧状态。
#[derive(Clone, Debug)]
struct Resume {
    block: BlockId,
    args: Vec<Datum>,
    saved: Option<Saved>,
}

/// 任务里的一个激活。
#[derive(Clone, Debug)]
pub struct Activation {
    pub function: Id,
    /// 执行形的激活号：局部的根属于它；进入下层不建新激活。
    pub activation: u64,
    /// 计量归属：函数头的归属，没有时沿袭调用者。
    pub owner: Option<Id>,
    pub layer: bool,
    /// 返回值落在调用者的哪个槽。
    pub result: Option<Id>,
    values: Vec<Option<Datum>>,
    resume: Option<Resume>,
}

/// 求值器的状态，对应 `faux_exec::reference::State`。
#[derive(Clone, Debug)]
pub struct State {
    pub world: World,
    pub task: Vec<Activation>,
    pub frame: u64,
    pub serial: u64,
    /// 和型载荷里文本的句柄表。
    texts: Vec<String>,
}

fn trap<T>(function: &str, site: Option<&Site>, reason: impl Into<String>) -> Result<T, Failure> {
    Err(Failure::Trap(Trap {
        function: function.into(),
        site: site.cloned(),
        reason: reason.into(),
    }))
}

fn integer(value: &Value) -> i128 {
    value
        .as_i64()
        .map(i128::from)
        .or_else(|| value.as_u64().map(i128::from))
        .unwrap()
}

fn number(ty: &Type) -> Number {
    match ty {
        Type::Word(Scalar::Number(number)) => *number,
        _ => panic!("{ty} 不是数"),
    }
}

fn numeric(op: ArithOp) -> NumericOp {
    match op {
        ArithOp::Add => NumericOp::Add,
        ArithOp::Sub => NumericOp::Sub,
        ArithOp::Mul => NumericOp::Mul,
        ArithOp::Div => NumericOp::Div,
        ArithOp::Rem => NumericOp::Rem,
        ArithOp::Shl => NumericOp::Shl,
        ArithOp::Shr => NumericOp::Shr,
    }
}

fn comparison(cmp: Cmp) -> NumericOp {
    match cmp {
        Cmp::Eq => NumericOp::Eq,
        Cmp::Ne => NumericOp::Ne,
        Cmp::Lt => NumericOp::Lt,
        Cmp::Le => NumericOp::Le,
        Cmp::Gt => NumericOp::Gt,
        Cmp::Ge => NumericOp::Ge,
    }
}

fn holds(cmp: Cmp, order: Ordering) -> bool {
    match cmp {
        Cmp::Eq => order.is_eq(),
        Cmp::Ne => order.is_ne(),
        Cmp::Lt => order.is_lt(),
        Cmp::Le => order.is_le(),
        Cmp::Gt => order.is_gt(),
        Cmp::Ge => order.is_ge(),
    }
}

/// 区域的槽和参数的类型。
fn slot_types(program: &Program, region: &str) -> Names<Ty> {
    let header = &program.regions[region].header;
    header
        .slots
        .iter()
        .map(|(slot, ty)| (slot.clone(), ty.clone()))
        .chain(header.signature.params.iter().cloned())
        .collect()
}

impl<'a> Machine<'a> {
    pub fn new(module: &'a Module, program: &'a Program) -> Self {
        let index = module
            .functions
            .iter()
            .map(|(name, function)| {
                let blocks = function
                    .blocks
                    .iter()
                    .enumerate()
                    .map(|(position, block)| (block.id, position))
                    .collect();
                let mut types = vec![];
                let defined = function.blocks.iter().flat_map(|block| {
                    block
                        .params
                        .iter()
                        .chain(block.body.iter().flat_map(|inst| &inst.results))
                });
                for (value, ty) in defined {
                    let slot = value.0 as usize;
                    if types.len() <= slot {
                        types.resize(slot + 1, None);
                    }
                    types[slot] = Some(ty.clone());
                }
                (name.clone(), Index { blocks, types })
            })
            .collect();
        Self {
            module,
            program,
            index,
        }
    }

    fn function(&self, name: &str) -> &'a Function {
        &self.module.functions[name]
    }

    fn ty(&self, function: &str, value: ValueId) -> &Type {
        self.index[function].types[value.0 as usize]
            .as_ref()
            .unwrap()
    }

    fn layouts(&self) -> &'a Names<Layout> {
        &self.program.config.layouts
    }

    /// 新激活：从入口块开始，入口块的参数依次承载各参数。
    fn activation(
        &self,
        function: &str,
        activation: u64,
        inherited: Option<Id>,
        layer: bool,
        result: Option<Id>,
        args: Vec<Datum>,
    ) -> Activation {
        let body = self.function(function);
        Activation {
            function: function.into(),
            activation,
            owner: body.header.owner.clone().or(inherited),
            layer,
            result,
            values: vec![None; self.index[function].types.len()],
            resume: Some(Resume {
                block: body.blocks[0].id,
                args,
                saved: None,
            }),
        }
    }

    /// 初态，对应 `Program::start`。
    pub fn start(&self) -> State {
        let config = &self.program.config;
        State {
            world: World::new(config),
            task: vec![self.activation(&config.entry, 1, None, false, None, vec![])],
            frame: 0,
            serial: 1,
            texts: vec![],
        }
    }

    /// 布局能否平铺成字：含数组、表或存档票的不能。
    fn flat(&self, layout: &str) -> bool {
        match &self.layouts()[layout] {
            Layout::Record(fields) | Layout::Sum(fields) => fields.values().all(|ty| self.flat(ty)),
            Layout::Array(_)
            | Layout::Map(_)
            | Layout::FixedArray(..)
            | Layout::RegistryMap(..)
            | Layout::SaveTicket => false,
            _ => true,
        }
    }

    /// 平铺布局的各叶的类型。
    fn leaves(&self, layout: &str) -> Vec<Type> {
        match &self.layouts()[layout] {
            Layout::Record(fields) => fields.values().flat_map(|ty| self.leaves(ty)).collect(),
            Layout::Sum(arms) => {
                let width = arms.values().map(|ty| self.leaves(ty).len()).max();
                std::iter::once(Type::Word(Scalar::Tag(layout.into())))
                    .chain(std::iter::repeat_n(Type::Bits, width.unwrap_or(0)))
                    .collect()
            }
            other => vec![Type::Word(match other {
                Layout::Bool => Scalar::Bool,
                Layout::Entity => Scalar::Entity,
                Layout::Text => Scalar::Text,
                Layout::Snapshot => Scalar::Snapshot,
                Layout::RegistryId(_) => Scalar::Registry(layout.into()),
                other => Scalar::Number(Number::of(other).unwrap()),
            })],
        }
    }
}

impl State {
    fn top(&self) -> &Activation {
        self.task.last().unwrap()
    }

    fn get(&self, value: ValueId) -> Datum {
        let top = self.top();
        top.values[value.0 as usize]
            .clone()
            .unwrap_or_else(|| panic!("{} 用到没有值的 {value}", top.function))
    }

    fn set(&mut self, value: ValueId, datum: Datum) {
        self.task.last_mut().unwrap().values[value.0 as usize] = Some(datum);
    }

    fn all(&self, values: &[ValueId]) -> Vec<Datum> {
        values.iter().map(|value| self.get(*value)).collect()
    }

    /// 字；毒值陷入。
    fn word(&self, value: ValueId, site: Option<&Site>) -> Result<Value, Failure> {
        match self.get(value) {
            Datum::Word(word) => Ok(word),
            Datum::Poison => trap(
                &self.top().function,
                site,
                format!("用到溢出后没有意义的 {value}"),
            ),
            other => panic!("{value} 不是字：{other:?}"),
        }
    }

    fn flag(&self, value: ValueId, site: Option<&Site>) -> Result<bool, Failure> {
        Ok(self.word(value, site)?.as_bool().unwrap())
    }

    fn place(&self, value: ValueId) -> Place {
        match self.get(value) {
            Datum::Operand(Operand::Place(place)) => place,
            other => panic!("{value} 不是位置：{other:?}"),
        }
    }

    /// 本激活某个内联帧的计量归属：帧有静态归属就用它，否则沿调用者上溯到激活的归属。
    fn owner(&self, function: &Function, mut frame: FrameId) -> Option<Id> {
        loop {
            let inline = &function.frames[frame.0 as usize];
            if let Some(owner) = &inline.owner {
                return Some(owner.clone());
            }
            match &inline.caller {
                Some(caller) => frame = caller.frame,
                None => return self.top().owner.clone(),
            }
        }
    }

    // —— 槽与值的换算 ——

    /// 执行形操作数换成承载它的一列值。
    fn encode(&mut self, machine: &Machine, ty: &Ty, operand: Operand) -> Vec<Datum> {
        match (ty, operand) {
            (Ty::Value(layout), Operand::Data(value)) if machine.flat(layout) => {
                let mut out = vec![];
                self.words(machine, layout, &value, &mut out);
                out
            }
            (_, operand) => vec![Datum::Operand(operand)],
        }
    }

    fn words(&mut self, machine: &Machine, layout: &str, value: &Value, out: &mut Vec<Datum>) {
        match &machine.layouts()[layout] {
            Layout::Record(fields) => {
                for (field, ty) in fields {
                    self.words(machine, ty, &value[field], out);
                }
            }
            Layout::Sum(arms) => {
                let (tag, payload) = value.as_object().unwrap().iter().next().unwrap();
                out.push(Datum::Word(json!(tag)));
                let mut leaves = vec![];
                self.words(machine, &arms[tag], payload, &mut leaves);
                let types = machine.leaves(&arms[tag]);
                for (leaf, ty) in leaves.iter().zip(&types) {
                    out.push(Datum::Bits(self.pack(machine, leaf, ty)));
                }
                let width = machine.leaves(layout).len() - 1;
                for _ in types.len()..width {
                    out.push(Datum::Bits(0));
                }
            }
            _ => out.push(Datum::Word(value.clone())),
        }
    }

    /// 一个叶编成裸字。
    fn pack(&mut self, machine: &Machine, leaf: &Datum, ty: &Type) -> u64 {
        let value = match leaf {
            Datum::Bits(bits) => return *bits,
            Datum::Word(value) => value,
            other => unreachable!("{other:?} 不是叶"),
        };
        match ty {
            Type::Word(Scalar::Number(Number::Integer { bits, .. })) => {
                (integer(value) as u64) & (u64::MAX >> (64 - bits))
            }
            Type::Word(Scalar::Number(Number::Fix)) => value.as_i64().unwrap() as u64,
            Type::Word(Scalar::Bool) => value.as_bool().unwrap() as u64,
            Type::Word(Scalar::Registry(layout)) => {
                let Layout::RegistryId(entries) = &machine.layouts()[layout] else {
                    unreachable!()
                };
                entries
                    .iter()
                    .position(|entry| Some(entry.as_str()) == value.as_str())
                    .unwrap() as u64
            }
            Type::Word(Scalar::Text) => {
                let text = value.as_str().unwrap();
                match self.texts.iter().position(|known| known == text) {
                    Some(handle) => handle as u64,
                    None => {
                        self.texts.push(text.into());
                        self.texts.len() as u64 - 1
                    }
                }
            }
            Type::Word(Scalar::Tag(layout)) => {
                let Layout::Sum(arms) = &machine.layouts()[layout] else {
                    unreachable!()
                };
                arms.keys()
                    .position(|arm| Some(arm.as_str()) == value.as_str())
                    .unwrap() as u64
            }
            // 浮点、实体、快照本来就是 64 位。
            _ => value.as_u64().unwrap(),
        }
    }

    /// 裸字按叶的类型解释。
    fn unpack(&self, machine: &Machine, bits: u64, ty: &Type) -> Datum {
        Datum::Word(match ty {
            Type::Bits => return Datum::Bits(bits),
            Type::Word(Scalar::Number(Number::Integer {
                bits: width,
                signed,
                ..
            })) => {
                let shift = 64 - u32::from(*width);
                if *signed {
                    json!(((bits << shift) as i64) >> shift)
                } else {
                    json!(bits)
                }
            }
            Type::Word(Scalar::Number(Number::Fix)) => json!(bits as i64),
            Type::Word(Scalar::Bool) => json!(bits != 0),
            Type::Word(Scalar::Registry(layout)) => {
                let Layout::RegistryId(entries) = &machine.layouts()[layout] else {
                    unreachable!()
                };
                json!(entries[bits as usize])
            }
            Type::Word(Scalar::Text) => json!(self.texts[bits as usize]),
            Type::Word(Scalar::Tag(layout)) => {
                let Layout::Sum(arms) = &machine.layouts()[layout] else {
                    unreachable!()
                };
                json!(arms.keys().nth(bits as usize).unwrap())
            }
            _ => json!(bits),
        })
    }

    /// 一列值换回执行形操作数。
    fn decode(
        &self,
        machine: &Machine,
        ty: &Ty,
        values: &[Datum],
        site: Option<&Site>,
    ) -> Result<Operand, Failure> {
        if let Ty::Value(layout) = ty
            && machine.flat(layout)
        {
            let mut rest = values.iter().cloned();
            let value = self.unwords(machine, layout, &mut rest, site)?;
            assert!(rest.next().is_none(), "{layout} 的值多了");
            return Ok(Operand::Data(value));
        }
        match values {
            [Datum::Operand(operand)] => Ok(operand.clone()),
            other => panic!("{ty:?} 应由一个操作数承载：{other:?}"),
        }
    }

    fn unwords(
        &self,
        machine: &Machine,
        layout: &str,
        rest: &mut dyn Iterator<Item = Datum>,
        site: Option<&Site>,
    ) -> Result<Value, Failure> {
        Ok(match &machine.layouts()[layout] {
            Layout::Record(fields) => {
                let mut object = serde_json::Map::new();
                for (field, ty) in fields {
                    object.insert(field.clone(), self.unwords(machine, ty, rest, site)?);
                }
                Value::Object(object)
            }
            Layout::Sum(arms) => {
                let Some(Datum::Word(Value::String(tag))) = rest.next() else {
                    panic!("{layout} 缺分支编号")
                };
                let width = machine.leaves(layout).len() - 1;
                let payload: Vec<Datum> = rest.take(width).collect();
                let types = machine.leaves(&arms[&tag]);
                let leaves: Vec<Datum> = types
                    .iter()
                    .zip(&payload)
                    .map(|(ty, datum)| match datum {
                        Datum::Bits(bits) => self.unpack(machine, *bits, ty),
                        other => panic!("{layout} 的载荷不是裸字：{other:?}"),
                    })
                    .collect();
                let value = self.unwords(machine, &arms[&tag], &mut leaves.into_iter(), site)?;
                json!({ tag: value })
            }
            _ => match rest.next() {
                Some(Datum::Word(value)) => value,
                Some(Datum::Poison) => {
                    return trap(&self.top().function, site, "用到溢出后没有意义的值");
                }
                other => panic!("{layout} 缺字：{other:?}"),
            },
        })
    }

    // —— 帧与段 ——

    /// 推进一帧，对应 `faux_exec::reference::State::advance_metered`。
    pub fn advance_metered(
        &mut self,
        machine: &Machine,
        meter: &mut FrameMeter,
        segment: u64,
    ) -> Result<Status, Failure> {
        assert!(!self.task.is_empty(), "任务已结束");
        let checkpoint = self.clone();
        self.frame += 1;
        let mut stepper = Stepper::new(machine.program, meter.budget, meter.fuel, segment);
        let status = (|| {
            if self.frame > 1
                && let Some(id) = &machine.program.config.before_resume
            {
                let pending = std::mem::take(&mut self.task);
                self.serial += 1;
                let system = machine.activation(id, self.serial, None, false, None, vec![]);
                self.task.push(system);
                let status = self.execute(machine, &mut stepper)?;
                assert!(matches!(status, Status::Done(_)), "帧首系统不得让出");
                self.task = pending;
                stepper.segment += 1;
            }
            self.execute(machine, &mut stepper)
        })();
        match status {
            Ok(status) => {
                meter.budget = stepper.budget;
                meter.fuel = stepper.fuel;
                Ok(status)
            }
            Err(failure) => {
                *self = checkpoint;
                Err(failure)
            }
        }
    }

    fn execute(&mut self, machine: &Machine, stepper: &mut Stepper) -> Result<Status, Failure> {
        loop {
            let top = self.task.last_mut().unwrap();
            let Resume { block, args, .. } = top.resume.take().expect("激活没有继续点");
            let name = top.function.clone();
            let function = machine.function(&name);
            let block = &function.blocks[machine.index[&name].blocks[&block]];
            assert_eq!(
                block.params.len(),
                args.len(),
                "{name} {} 的实参个数",
                block.id
            );
            for ((value, _), datum) in block.params.iter().zip(args) {
                self.set(*value, datum);
            }
            for inst in &block.body {
                self.inst(machine, stepper, function, &name, inst)?;
            }
            if let Some(status) = self.end(machine, stepper, function, &name, &block.end)? {
                return Ok(status);
            }
        }
    }

    fn fault(&self, stepper: &Stepper, kind: Fault, at: &At) -> Failure {
        Failure::Fault(ExecutionFault {
            kind,
            frame: self.frame - 1,
            segment: stepper.segment,
            site: at.site.clone(),
        })
    }

    /// 执行原样指令包着的那一步：输入换成执行形操作数，交给执行形执行，返回执行后的槽。
    fn raw(
        &mut self,
        machine: &Machine,
        stepper: &mut Stepper,
        function: &Function,
        raw: &Raw,
        at: &At,
    ) -> Result<(Stepped, Names<Operand>), Failure> {
        let region = &function.frames[at.frame.0 as usize].region;
        let types = slot_types(machine.program, region);
        let mut slots = Names::new();
        for (slot, values) in &raw.inputs {
            let operand = self.decode(machine, &types[slot], &self.all(values), Some(&at.site))?;
            slots.insert(slot.clone(), operand);
        }
        let segment = Segment {
            activation: self.top().activation,
            region: region.clone(),
            point: at.site.clone(),
            result: None,
            layer: self.top().layer,
            window: Names::new(),
            slots,
            owner: self.owner(function, at.frame),
        };
        let mut state = reference::State {
            world: std::mem::take(&mut self.world),
            task: Task {
                session: machine.program.config.session.clone(),
                schema: "exec.1".into(),
                segments: vec![segment],
            },
            frame: self.frame,
            serial: self.serial,
        };
        let stepped = stepper.step(&mut state);
        self.world = state.world;
        let stepped = stepped.map_err(Failure::Fault)?;
        Ok((stepped, state.task.segments.pop().unwrap().slots))
    }

    /// 原样指令在一个出口上写的槽换成值。
    fn outputs(
        &mut self,
        machine: &Machine,
        function: &Function,
        at: &At,
        outputs: &[Id],
        mut slots: Names<Operand>,
    ) -> Vec<Datum> {
        let region = &function.frames[at.frame.0 as usize].region;
        let types = slot_types(machine.program, region);
        outputs
            .iter()
            .flat_map(|slot| {
                let operand = slots.remove(slot).unwrap();
                self.encode(machine, &types[slot], operand)
            })
            .collect()
    }

    fn inst(
        &mut self,
        machine: &Machine,
        stepper: &mut Stepper,
        function: &Function,
        name: &str,
        inst: &Inst,
    ) -> Result<(), Failure> {
        use Op::*;
        let at = inst.at.as_ref();
        let site = at.map(|at| &at.site);
        let result_ty = |index: usize| &inst.results[index].1;
        let ty = |value: ValueId| machine.ty(name, value);
        let word = |state: &Self, value: ValueId| state.word(value, site);
        let results = match &inst.op {
            Const(value) => vec![match result_ty(0) {
                Type::Bits => Datum::Bits(value.as_u64().unwrap()),
                _ => Datum::Word(value.clone()),
            }],
            Icmp(cmp, a, b) => {
                let (left, right) = (word(self, *a)?, word(self, *b)?);
                let test = number(ty(*a)).binary(comparison(*cmp), &left, &right);
                vec![Datum::Word(test.unwrap())]
            }
            Arith(op, policy, a, b) => {
                let Number::Integer { bits, signed, .. } = number(result_ty(0)) else {
                    panic!("回绕、饱和算术只用于整数")
                };
                let (left, right) = (word(self, *a)?, word(self, *b)?);
                if matches!(op, ArithOp::Div | ArithOp::Rem) {
                    if integer(&right) == 0 {
                        return trap(name, site, "纯的除或余遇到除数为零");
                    }
                    if signed && integer(&left) == -(1i128 << (bits - 1)) && integer(&right) == -1 {
                        return trap(name, site, "纯的除或余遇到 MIN/-1");
                    }
                }
                let overflow = match policy {
                    OnOverflow::Wrap => Overflow::Wrap,
                    OnOverflow::Saturate => Overflow::Saturate,
                };
                let number = Number::integer(bits, signed, overflow);
                let value = number.binary(numeric(*op), &left, &right);
                vec![Datum::Word(value.expect("回绕、饱和算术不报溢出"))]
            }
            OvArith(op, a, b) => {
                let (left, right) = (word(self, *a)?, word(self, *b)?);
                if matches!(op, ArithOp::Div | ArithOp::Rem) && integer(&right) == 0 {
                    return trap(name, site, "报告溢出的除或余遇到除数为零");
                }
                match number(result_ty(0)).binary(numeric(*op), &left, &right) {
                    Ok(value) => vec![Datum::Word(value), Datum::Word(json!(true))],
                    Err(Fault::Overflow) => vec![Datum::Poison, Datum::Word(json!(false))],
                    Err(other) => unreachable!("报告溢出的算术不报 {other:?}"),
                }
            }
            FitI32(a) => {
                let value = integer(&word(self, *a)?);
                vec![Datum::Word(json!(i32::try_from(value).is_ok()))]
            }
            Select(test, yes, no) => {
                vec![self.get(if self.flag(*test, site)? { *yes } else { *no })]
            }
            IsCase(tag, arm) => vec![Datum::Word(json!(word(self, *tag)? == json!(arm)))],
            Payload(bits, layout, arm, leaf) => {
                let Datum::Bits(bits) = self.get(*bits) else {
                    panic!("{bits} 不是裸字")
                };
                let Layout::Sum(arms) = &machine.layouts()[layout] else {
                    unreachable!()
                };
                let leaves = machine.leaves(&arms[arm]);
                vec![self.unpack(machine, bits, &leaves[*leaf as usize])]
            }
            Min(a, b) | Max(a, b) => {
                let (left, right) = (word(self, *a)?, word(self, *b)?);
                let greater = number(ty(*a)).order(&left, &right).is_gt();
                let pick = matches!(inst.op, Max(..)) == greater;
                vec![Datum::Word(if pick { left } else { right })]
            }
            Clamp(x, low, high) => {
                let number = number(ty(*x));
                let (x, low, high) = (word(self, *x)?, word(self, *low)?, word(self, *high)?);
                let lower = if number.order(&x, &low).is_gt() {
                    x
                } else {
                    low
                };
                let value = if number.order(&lower, &high).is_gt() {
                    high
                } else {
                    lower
                };
                vec![Datum::Word(value)]
            }
            Floor(a) => {
                let value = word(self, *a)?.as_i64().unwrap();
                vec![Datum::Word(json!(value & !0xffff_ffff))]
            }
            SinTurns(a) => {
                let value = word(self, *a)?.as_i64().unwrap();
                vec![Datum::Word(json!(Number::sin_turns(value)))]
            }
            Disjoint(places) => {
                let places: Vec<Place> = places.iter().map(|value| self.place(*value)).collect();
                let overlap = places.iter().enumerate().any(|(index, place)| {
                    places[..index].iter().any(|other| place.overlaps(other))
                });
                vec![Datum::Word(json!(!overlap))]
            }
            EqBits(a, b) => vec![Datum::Word(json!(word(self, *a)? == word(self, *b)?))],
            Fcmp(cmp, a, b) => {
                let (left, right) = (word(self, *a)?, word(self, *b)?);
                let test = number(ty(*a)).binary(comparison(*cmp), &left, &right);
                vec![Datum::Word(test.unwrap())]
            }
            TotalCmp(cmp, a, b) => {
                let (left, right) = (word(self, *a)?, word(self, *b)?);
                let order = number(ty(*a)).order(&left, &right);
                vec![Datum::Word(json!(holds(*cmp, order)))]
            }
            Farith(op, a, b) => {
                let (left, right) = (word(self, *a)?, word(self, *b)?);
                let op = match op {
                    FloatOp::Add => NumericOp::Add,
                    FloatOp::Sub => NumericOp::Sub,
                    FloatOp::Mul => NumericOp::Mul,
                    FloatOp::Div => NumericOp::Div,
                    FloatOp::Rem => NumericOp::Rem,
                };
                vec![Datum::Word(
                    number(result_ty(0)).binary(op, &left, &right).unwrap(),
                )]
            }
            Fconvert(a) => {
                let value = word(self, *a)?;
                match number(ty(*a)).convert(&value, number(result_ty(0))) {
                    Ok(value) => vec![Datum::Word(value)],
                    Err(fault) => return trap(name, site, format!("不会失败的转换报了 {fault:?}")),
                }
            }
            Check(kind, test) => {
                if !self.flag(*test, site)? {
                    return Err(self.fault(stepper, *kind, at.unwrap()));
                }
                vec![]
            }
            Assume(kind, test, evidence) => {
                if !self.flag(*test, site)? {
                    return trap(
                        name,
                        site,
                        format!("断言 {kind:?} 不成立（凭据 {evidence:?}）"),
                    );
                }
                vec![]
            }
            Charge(class) => {
                let at = at.unwrap();
                let metered = match class {
                    ChargeClass::Forced | ChargeClass::Owned => true,
                    ChargeClass::Inherited => self.owner(function, at.frame).is_some(),
                };
                if let Err(kind) = stepper.charge(metered) {
                    return Err(self.fault(stepper, kind, at));
                }
                vec![]
            }
            MeterGuard(budget, owned, inherited) => {
                let count = |state: &Self, value| word(state, value).map(|v| v.as_u64().unwrap());
                let (budget, owned, inherited) = (
                    count(self, *budget)?,
                    count(self, *owned)?,
                    count(self, *inherited)?,
                );
                let metered = self.owner(function, FrameId(0)).is_some();
                let fuel = owned.saturating_add(if metered { inherited } else { 0 });
                vec![Datum::Word(json!(
                    stepper.budget >= budget && stepper.fuel >= fuel
                ))]
            }
            RawOp { raw, outputs } => {
                let at = at.unwrap();
                let (_, slots) = self.raw(machine, stepper, function, raw, at)?;
                self.outputs(machine, function, at, outputs, slots)
            }
            other => panic!("求值器还不认识 {other:?}：由把它建模出来的构形一并实现"),
        };
        assert_eq!(results.len(), inst.results.len(), "{name} 的结果个数");
        for ((value, _), datum) in inst.results.iter().zip(results) {
            self.set(*value, datum);
        }
        Ok(())
    }

    /// 接着执行跳转目标：边上写出的值在前，跳转实参在后。
    fn jump(&mut self, target: &Target, mut args: Vec<Datum>) {
        args.extend(self.all(&target.args));
        self.task.last_mut().unwrap().resume = Some(Resume {
            block: target.block,
            args,
            saved: None,
        });
    }

    fn saved(&self, state: &FrameState) -> Saved {
        let take = |values: &Names<Vec<ValueId>>| {
            values
                .iter()
                .map(|(name, values)| (name.clone(), self.all(values)))
                .collect()
        };
        Saved {
            point: state.resume.clone(),
            slots: take(&state.slots),
            window: take(&state.window),
        }
    }

    /// 进入被调者或下层：本激活停在调用处，等它返回后从后继接着执行。
    #[allow(clippy::too_many_arguments)]
    fn enter(
        &mut self,
        machine: &Machine,
        function: &Function,
        at: &At,
        target: &str,
        passed: &Names<Vec<ValueId>>,
        state: &Option<FrameState>,
        next: &Target,
        layer: bool,
    ) {
        let params = &machine.function(target).header.signature.params;
        let args = params
            .iter()
            .flat_map(|(param, _)| self.all(&passed[param]))
            .collect();
        let inherited = self.owner(function, at.frame);
        let waiting = Resume {
            block: next.block,
            args: self.all(&next.args),
            saved: state.as_ref().map(|state| self.saved(state)),
        };
        let activation = if layer {
            self.top().activation
        } else {
            self.serial += 1;
            self.serial
        };
        self.task.last_mut().unwrap().resume = Some(waiting);
        let result = state.as_ref().and_then(|state| state.result.clone());
        let entered = machine.activation(target, activation, inherited, layer, result, args);
        self.task.push(entered);
    }

    fn end(
        &mut self,
        machine: &Machine,
        stepper: &mut Stepper,
        function: &Function,
        name: &str,
        end: &Terminator,
    ) -> Result<Option<Status>, Failure> {
        match &end.term {
            Term::Br(test, yes, no) => {
                let target = if self.flag(*test, None)? { yes } else { no };
                self.jump(target, vec![]);
            }
            Term::Jump(target) => self.jump(target, vec![]),
            Term::Ret(values) => {
                let values = self.all(values);
                let done = match self.task.len() {
                    1 => {
                        let result = Ty::Value(function.header.signature.result.clone());
                        match self.decode(machine, &result, &values, None)? {
                            Operand::Data(value) => Some(value),
                            _ => unreachable!(),
                        }
                    }
                    _ => None,
                };
                let finished = self.task.pop().unwrap();
                if !finished.layer {
                    self.world.leave(finished.activation);
                }
                match self.task.last_mut() {
                    Some(parent) => {
                        let resume = parent.resume.as_mut().unwrap();
                        resume.args.splice(0..0, values);
                    }
                    None => return Ok(done.map(Status::Done)),
                }
            }
            Term::Yield { state, next } => {
                let saved = self.saved(state);
                let args = self.all(&next.args);
                self.task.last_mut().unwrap().resume = Some(Resume {
                    block: next.block,
                    args,
                    saved: Some(saved),
                });
                // 整条任务挂起：每个激活只留继续点，此前的值都丢掉。
                for activation in &mut self.task {
                    if activation.resume.as_ref().unwrap().saved.is_none() {
                        return trap(
                            &activation.function,
                            None,
                            "调用标成不会挂起，被调者却挂起了",
                        );
                    }
                    activation.values.fill(None);
                }
                return Ok(Some(Status::Suspended));
            }
            Term::Call {
                callee,
                args,
                state,
                next,
            } => {
                let at = end.at.as_ref().unwrap();
                self.enter(machine, function, at, callee, args, state, next, false);
            }
            Term::Next {
                lower,
                window,
                state,
                next,
            } => {
                let at = end.at.as_ref().unwrap();
                self.enter(machine, function, at, lower, window, state, next, true);
            }
            Term::RawTerm {
                raw,
                normal,
                exhausted,
            } => {
                let at = end.at.as_ref().unwrap();
                let (stepped, slots) = self.raw(machine, stepper, function, raw, at)?;
                let Stepped::Next { redirected } = stepped else {
                    unreachable!("{name}：原样终结的操作不结束段")
                };
                let exit = if redirected { exhausted } else { normal };
                let outputs = self.outputs(machine, function, at, &exit.outputs, slots);
                self.jump(&exit.target, outputs);
            }
        }
        Ok(None)
    }

    /// 挂起时的任务换成执行形的段：每个激活取它等待处的帧状态。
    pub fn segments(&self, machine: &Machine) -> Result<Vec<Segment>, Failure> {
        self.task
            .iter()
            .map(|activation| {
                let saved = activation
                    .resume
                    .as_ref()
                    .and_then(|resume| resume.saved.as_ref())
                    .expect("没有挂起的激活");
                let types = slot_types(machine.program, &activation.function);
                let decode = |values: &Names<Vec<Datum>>| {
                    values
                        .iter()
                        .map(|(name, values)| {
                            let operand = self.decode(machine, &types[name], values, None)?;
                            Ok((name.clone(), operand))
                        })
                        .collect::<Result<Names<Operand>, Failure>>()
                };
                Ok(Segment {
                    activation: activation.activation,
                    region: activation.function.clone(),
                    point: saved.point.clone(),
                    result: activation.result.clone(),
                    layer: activation.layer,
                    window: decode(&saved.window)?,
                    slots: decode(&saved.slots)?,
                    owner: activation.owner.clone(),
                })
            })
            .collect()
    }
}

/// 资源与组件按（实体、名字、组件）排，局部按激活分组、组内按创建先后。
type Named<'w> = BTreeMap<(u64, Id, Id), (&'w Root, &'w Cell)>;
type Locals<'w> = BTreeMap<u64, Vec<(&'w Root, &'w Cell)>>;

fn split_roots(world: &World) -> (Named<'_>, Locals<'_>) {
    let mut named = BTreeMap::new();
    let mut locals: Locals = BTreeMap::new();
    for (root, cell) in world.roots() {
        match root {
            Root::Resource(name) => {
                named.insert((0, name.clone(), Id::new()), (root, cell));
            }
            Root::Component(entity, key, _) => {
                named.insert((*entity, Id::new(), key.clone()), (root, cell));
            }
            Root::Local(activation, _) => locals.entry(*activation).or_default().push((root, cell)),
        }
    }
    (named, locals)
}

/// 单射表：参考的见证号、激活号 → 被测的。首次配对时登记，再次出现必须一致。
///
/// 根号（局部根、组件根里的时钟值）也是见证，但另记一张：根号取自建根之前的时钟，与此前最后
/// 建的那个格子的见证号相同，两者放进一张表会误报冲突。
#[derive(Clone, Debug, Default)]
pub struct Pairing {
    witnesses: BTreeMap<u64, u64>,
    witnessed: BTreeSet<u64>,
    roots: BTreeMap<u64, u64>,
    rooted: BTreeSet<u64>,
    activations: BTreeMap<u64, u64>,
    activated: BTreeSet<u64>,
}

fn pair(
    forward: &mut BTreeMap<u64, u64>,
    taken: &mut BTreeSet<u64>,
    reference: u64,
    tested: u64,
    what: &str,
) -> Result<(), String> {
    match forward.get(&reference) {
        Some(known) if *known == tested => Ok(()),
        Some(known) => Err(format!(
            "{what} {reference} 已配 {known}，这里却是 {tested}"
        )),
        None if taken.contains(&tested) => Err(format!(
            "{what} {tested} 已配给别的号，这里又配 {reference}"
        )),
        None => {
            forward.insert(reference, tested);
            taken.insert(tested);
            Ok(())
        }
    }
}

fn same<T: PartialEq + fmt::Debug>(reference: &T, tested: &T, what: &str) -> Result<(), String> {
    if reference == tested {
        Ok(())
    } else {
        Err(format!("{what}：参考 {reference:?}，被测 {tested:?}"))
    }
}

impl Pairing {
    pub fn witness(&mut self, reference: u64, tested: u64) -> Result<(), String> {
        pair(
            &mut self.witnesses,
            &mut self.witnessed,
            reference,
            tested,
            "见证号",
        )
    }

    fn root_number(&mut self, reference: u64, tested: u64) -> Result<(), String> {
        pair(&mut self.roots, &mut self.rooted, reference, tested, "根号")
    }

    pub fn activation(&mut self, reference: u64, tested: u64) -> Result<(), String> {
        pair(
            &mut self.activations,
            &mut self.activated,
            reference,
            tested,
            "激活号",
        )
    }

    pub fn root(&mut self, reference: &Root, tested: &Root) -> Result<(), String> {
        match (reference, tested) {
            (Root::Resource(a), Root::Resource(b)) => same(a, b, "资源根"),
            (Root::Local(a, c), Root::Local(b, d)) => {
                self.activation(*a, *b)?;
                self.root_number(*c, *d)
            }
            (Root::Component(a, k, c), Root::Component(b, l, d)) => {
                same(&(a, k), &(b, l), "组件根")?;
                self.root_number(*c, *d)
            }
            _ => Err(format!("根不同：参考 {reference:?}，被测 {tested:?}")),
        }
    }

    pub fn place(&mut self, reference: &Place, tested: &Place) -> Result<(), String> {
        self.root(&reference.root, &tested.root)?;
        same(&reference.path.len(), &tested.path.len(), "路径长度")?;
        for ((a, c), (b, d)) in reference.path.iter().zip(&tested.path) {
            same(a, b, "投影")?;
            self.witness(*c, *d)?;
        }
        Ok(())
    }

    fn roots(&mut self, reference: &[Root], tested: &[Root]) -> Result<(), String> {
        same(&reference.len(), &tested.len(), "候选个数")?;
        reference
            .iter()
            .zip(tested)
            .try_for_each(|(a, b)| self.root(a, b))
    }

    fn candidates(
        &mut self,
        reference: &[(u64, Vec<Root>)],
        tested: &[(u64, Vec<Root>)],
    ) -> Result<(), String> {
        same(&reference.len(), &tested.len(), "候选个数")?;
        for ((a, c), (b, d)) in reference.iter().zip(tested) {
            same(a, b, "候选实体")?;
            self.roots(c, d)?;
        }
        Ok(())
    }

    pub fn operand(&mut self, reference: &Operand, tested: &Operand) -> Result<(), String> {
        use Operand::*;
        match (reference, tested) {
            (Data(a), Data(b)) => same(a, b, "值"),
            (Place(a), Place(b)) => self.place(a, b),
            (
                Cursor {
                    candidates: a,
                    index: i,
                },
                Cursor {
                    candidates: b,
                    index: j,
                },
            ) => {
                same(i, j, "游标位置")?;
                self.roots(a, b)
            }
            (
                EntityCursor {
                    candidates: a,
                    index: i,
                },
                EntityCursor {
                    candidates: b,
                    index: j,
                },
            ) => {
                same(i, j, "游标位置")?;
                self.candidates(a, b)
            }
            (
                QueryCursor {
                    candidates: a,
                    first: f,
                    second: s,
                },
                QueryCursor {
                    candidates: b,
                    first: g,
                    second: t,
                },
            ) => {
                same(&(f, s), &(g, t), "游标位置")?;
                self.candidates(a, b)
            }
            (InputCursor { .. }, InputCursor { .. }) => same(reference, tested, "输入游标"),
            (ArrayCursor { place: a, index: i }, ArrayCursor { place: b, index: j }) => {
                same(i, j, "游标位置")?;
                self.place(a, b)
            }
            _ => Err(format!(
                "操作数种类不同：参考 {reference:?}，被测 {tested:?}"
            )),
        }
    }

    pub fn cell(&mut self, reference: &Cell, tested: &Cell) -> Result<(), String> {
        self.witness(reference.stamp(), tested.stamp())?;
        match (reference.body(), tested.body()) {
            (Body::Scalar(a), Body::Scalar(b)) => same(a, b, "格子的值"),
            (Body::Record(a), Body::Record(b)) | (Body::RegistryMap(a), Body::RegistryMap(b)) => {
                same(
                    &a.keys().collect::<Vec<_>>(),
                    &b.keys().collect(),
                    "字段或键",
                )?;
                a.values()
                    .zip(b.values())
                    .try_for_each(|(a, b)| self.cell(a, b))
            }
            (Body::Sum(s, a), Body::Sum(t, b)) => {
                same(s, t, "分支")?;
                self.cell(a, b)
            }
            (Body::Array(a), Body::Array(b)) => {
                same(&a.len(), &b.len(), "数组长度")?;
                a.iter().zip(b).try_for_each(|(a, b)| self.cell(a, b))
            }
            (Body::Map(a), Body::Map(b)) => {
                same(&a.keys().collect::<Vec<_>>(), &b.keys().collect(), "表的键")?;
                a.values()
                    .zip(b.values())
                    .try_for_each(|(a, b)| self.cell(a, b))
            }
            (a, b) => Err(format!("格子种类不同：参考 {a:?}，被测 {b:?}")),
        }
    }

    /// 世界按值比较：实体与出生号相同；资源按名字、组件按实体和组件对上；局部按激活分组，
    /// 组内按创建先后对上。
    pub fn world(&mut self, reference: &World, tested: &World) -> Result<(), String> {
        same(reference.entities(), tested.entities(), "实体")?;
        same(&reference.born(), &tested.born(), "出生号")?;
        let (named, locals) = split_roots(reference);
        let (other_named, mut other_locals) = split_roots(tested);
        same(
            &named.keys().collect::<Vec<_>>(),
            &other_named.keys().collect(),
            "资源与组件",
        )?;
        for ((a, c), (b, d)) in named.values().zip(other_named.values()) {
            self.root(a, b)?;
            self.cell(c, d)?;
        }
        for (activation, roots) in locals {
            let partner = match self.activations.get(&activation) {
                Some(partner) => *partner,
                None => {
                    let partner = *other_locals
                        .keys()
                        .find(|candidate| !self.activated.contains(candidate))
                        .ok_or_else(|| format!("参考的激活 {activation} 有局部，被测没有"))?;
                    self.activation(activation, partner)?;
                    partner
                }
            };
            let others = other_locals.remove(&partner).unwrap_or_default();
            same(&roots.len(), &others.len(), "激活的局部个数")?;
            for ((a, c), (b, d)) in roots.iter().zip(&others) {
                self.root(a, b)?;
                self.cell(c, d)?;
            }
        }
        match other_locals.keys().next() {
            Some(extra) => Err(format!("被测的激活 {extra} 多出局部")),
            None => Ok(()),
        }
    }

    /// 挂起时的任务：逐段比较；被测帧状态里的每个槽，参考一侧都要有且相等。
    pub fn task(&mut self, reference: &[Segment], tested: &[Segment]) -> Result<(), String> {
        same(&reference.len(), &tested.len(), "段数")?;
        for (a, b) in reference.iter().zip(tested) {
            self.activation(a.activation, b.activation)?;
            same(
                &(&a.region, &a.point, &a.result, a.layer, &a.owner),
                &(&b.region, &b.point, &b.result, b.layer, &b.owner),
                "段",
            )?;
            same(
                &a.window.keys().collect::<Vec<_>>(),
                &b.window.keys().collect(),
                "参数窗口",
            )?;
            for (name, operand) in &a.window {
                self.operand(operand, &b.window[name])?;
            }
            for (name, operand) in &b.slots {
                let original = a
                    .slots
                    .get(name)
                    .ok_or_else(|| format!("{} 的帧状态多出槽 {name}", b.region))?;
                self.operand(original, operand)?;
            }
        }
        Ok(())
    }
}

/// 一帧的结果：参考执行器给的状态或故障，以及帧末余额。
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub outcome: Result<Status, ExecutionFault>,
    pub budget: u64,
    pub fuel: u64,
}

/// 段级差分：参考执行器和求值器从同一初态出发，逐帧推进并比较。
pub struct Differ<'a> {
    program: &'a Program,
    machine: Machine<'a>,
    pub reference: reference::State,
    pub tested: State,
    pairing: Pairing,
}

impl<'a> Differ<'a> {
    pub fn new(program: &'a Program, module: &'a Module) -> Result<Self, String> {
        let machine = Machine::new(module, program);
        let tested = machine.start();
        Ok(Self {
            program,
            reference: program.start()?,
            tested,
            machine,
            pairing: Pairing::default(),
        })
    }

    /// 两边各推进一帧，给定这一帧的预算和燃料。一致时返回这一帧的结果，不一致时说明哪里不同。
    pub fn advance(&mut self, budget: u64, fuel: u64) -> Result<Frame, String> {
        let checkpoint = self.pairing.clone();
        let mut meter = FrameMeter { budget, fuel };
        let reference = self
            .reference
            .advance_metered(self.program, &mut vec![], &mut meter, 0)?;
        let mut other = FrameMeter { budget, fuel };
        let tested = self.tested.advance_metered(&self.machine, &mut other, 0);
        let frame = self.reference.frame;
        match (reference, tested) {
            (_, Err(Failure::Trap(trap))) => Err(format!("第 {frame} 帧陷入：{trap}")),
            (Err(a), Err(Failure::Fault(b))) => {
                same(&a, &b, "故障")?;
                self.pairing = checkpoint;
                Ok(Frame {
                    outcome: Err(a),
                    budget: meter.budget,
                    fuel: meter.fuel,
                })
            }
            (Ok(a), Ok(b)) => {
                same(&a, &b, "段的结果")?;
                same(
                    &(meter.budget, meter.fuel, self.reference.frame),
                    &(other.budget, other.fuel, self.tested.frame),
                    "余额与帧号",
                )?;
                let segments = match a {
                    Status::Suspended => {
                        self.tested.segments(&self.machine).map_err(|failure| {
                            format!("第 {frame} 帧：挂起的任务换不回执行形：{failure:?}")
                        })?
                    }
                    _ => vec![],
                };
                self.pairing
                    .task(&self.reference.task.segments, &segments)
                    .map_err(|err| format!("第 {frame} 帧任务：{err}"))?;
                self.pairing
                    .world(&self.reference.world, &self.tested.world)
                    .map_err(|err| format!("第 {frame} 帧世界：{err}"))?;
                Ok(Frame {
                    outcome: Ok(a),
                    budget: meter.budget,
                    fuel: meter.fuel,
                })
            }
            (a, b) => Err(format!("第 {frame} 帧结果不同：参考 {a:?}，被测 {b:?}")),
        }
    }

    /// 照 `Program::run` 逐帧推进，每帧预算燃料取会话头的值，直到不再挂起或出故障。
    pub fn run(&mut self) -> Result<Vec<Frame>, String> {
        self.run_metered(self.program.config.budget, self.program.config.fuel)
    }

    /// 同 `run`，每帧给定预算和燃料。
    pub fn run_metered(&mut self, budget: u64, fuel: u64) -> Result<Vec<Frame>, String> {
        let mut frames = vec![];
        loop {
            let frame = self.advance(budget, fuel)?;
            let more = frame.outcome == Ok(Status::Suspended);
            frames.push(frame);
            if !more {
                return Ok(frames);
            }
        }
    }
}
