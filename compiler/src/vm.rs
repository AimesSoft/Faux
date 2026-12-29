//! 解释器：一条一条执行指令。
//!
//! 一个任务是一叠调用帧；让出就是把这一叠原样留着，下次接着走。位置在运行时是
//! "从哪里出发、沿什么路径走"，读写时才去找，所以指向已经不在的东西是一次可以报告的故障。

use crate::ast::{Adjust, BinOp};
use crate::number::bounds;
use num_bigint::BigInt;
use crate::code::{Candidate, Float, Instr, Iter, Num, Over, Place, Program, Root, Slot, Source, Step, Tag, Term, Value};
use crate::resolve::SymId;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
pub enum Trouble {
    DivideByZero,
    Overflow,
    /// 原位置不再有效。
    Missing,
    OutOfBounds,
    MissingKey,
    /// 对 `none` 用了 `!`。
    Nothing,
    /// 用完了这一帧的燃料。
    Fuel,
    /// 同一次调用的两个可写实参指向了同一个位置。
    Overlap,
    /// 这一帧迟迟不结束，外壳放弃了它。
    Abandoned,
    ConstantCycle,
    Todo,
    Internal(String),
}

#[derive(Clone, Debug)]
pub struct Fault {
    pub types: Vec<(String, crate::core::Ty)>,
    pub trouble: Trouble,
    pub func: usize,
    pub pc: usize,
}

#[derive(Clone, Debug)]
pub struct Frame {
    types: Vec<(String, crate::core::Ty)>,
    func: usize,
    pc: usize,
    slots: Vec<Value>,
    /// 还没回去的内部跳转。
    subs: Vec<(usize, bool)>,
    /// 结果放进调用者的哪个槽。
    dst: Slot,
    /// 这一层调用是不是从模组的代码里发起的。
    metered: bool,
    constant: Option<SymId>,
}

#[derive(Clone, Debug)]
pub struct Task {
    frames: Vec<Frame>,
}

#[derive(Clone, Debug)]
pub struct Timer {
    pub due: u64,
    pub func: usize,
    pub args: Vec<Value>,
    pub metered: bool,
    pub types: Vec<(String, crate::core::Ty)>,
}

#[derive(Clone, Default)]
pub struct World {
    /// 实体按出生的先后排列，查询就按这个顺序走。
    /// 每个组件带着它的安装序号。
    pub entities: BTreeMap<u64, BTreeMap<SymId, (u64, Value)>>,
    pub born: u64,
    pub installs: u64,
    pub tags: u64,
    pub resources: BTreeMap<SymId, Value>,
}

/// 会随帧回滚的全部状态。
#[derive(Clone, Default)]
pub struct State {
    pub world: World,
    pub tasks: Vec<Task>,
    pub timers: Vec<Timer>,
    pub frame: u64,
}

/// 一段执行对外界的请求。帧提交之后才由外壳处理。
#[derive(Clone, Debug)]
pub struct Request {
    pub(crate) standard: bool,
    pub name: String,
    pub args: Vec<Value>,
}

/// 外壳实现的外部函数：拿实参当场算出返回值；实参不是它能接受的就给 `None`，这一段出故障。
/// 外壳在创建会话时按名字（`模块.函数`）登记它们。没有登记、声明里也没有返回值的外部函数，
/// 调用记成请求，帧提交之后交给外壳。
pub type Native = fn(&[Value]) -> Option<Value>;

pub enum Outcome {
    Done(Value),
    Suspended(Task),
}

type EntryVersions = Vec<(Option<usize>, Value)>;

pub struct Machine {
    pub code: Rc<Program>,
    pub state: State,
    pub registries: HashMap<SymId, Vec<(String, Value)>>,
    registry_versions: HashMap<(SymId, usize), EntryVersions>,
    pub generator: Option<(usize, Vec<usize>)>,
    consts: HashMap<SymId, Value>,
    pub inputs: Vec<Value>,
    pub visible_events: Vec<Value>,
    pub fuel: u64,
    /// 不管是谁的代码，一帧里总共能做这么多次调用和循环；用完了外壳就放弃这一帧。
    pub budget: u64,
    /// 这一段发出的事件和启动的任务；段正常结束后才公开。
    pub events: Vec<Value>,
    pub started: Vec<Task>,
    pub requests: Vec<Request>,
    natives: HashMap<String, Native>,
    stack: Vec<Frame>,
    mod_files: Vec<bool>,
    /// 用过的槽数组，留着给下一次调用。
    spare: Vec<Vec<Value>>,
}

type Step_<T> = Result<T, Trouble>;

impl Machine {
    fn registry_value(&self, registry: SymId, index: usize) -> Option<&Value> {
        if let Some((_, after)) = &self.generator {
            self.registry_versions.get(&(registry, index))?.iter().rev().find_map(|(owner, value)| {
                owner.is_none_or(|owner| after.contains(&owner)).then_some(value)
            })
        } else {
            self.registries.get(&registry)?.get(index).map(|(_, value)| value)
        }
    }

    pub fn new(code: Rc<Program>, natives: &[(&str, Native)]) -> Machine {
        let mod_files = code.files.iter().map(|(_, module)| code.mods.contains(module)).collect();
        Machine {
            registries: HashMap::new(),
            code,
            state: State::default(),
            registry_versions: HashMap::new(),
            generator: None,
            consts: HashMap::new(),
            inputs: vec![],
            visible_events: vec![],
            fuel: u64::MAX,
            budget: u64::MAX,
            events: vec![],
            started: vec![],
            requests: vec![],
            natives: natives.iter().map(|(name, native)| (name.to_string(), *native)).collect(),
            stack: vec![],
            mod_files,
            spare: vec![],
        }
    }

    fn frame(&mut self, func: usize, args: impl Iterator<Item = Value>, dst: Slot, metered: bool) -> Frame {
        let mut slots = self.spare.pop().unwrap_or_default();
        slots.extend(args);
        slots.resize(self.code.funcs[func].slots as usize, Value::Unit);
        Frame { func, pc: 0, slots, subs: vec![], dst, metered, constant: None, types: vec![] }
    }

    pub fn task(&mut self, func: usize, args: Vec<Value>) -> Task {
        self.task_for(func, args, false)
    }

    pub fn constant_task(&mut self, id: SymId, func: usize) -> Option<Task> {
        if self.consts.contains_key(&id) {
            return None;
        }
        let mut task = self.task(func, vec![]);
        task.frames[0].constant = Some(id);
        Some(task)
    }

    /// `metered`：这个任务是模组的代码启动或安排的。
    pub fn task_for(&mut self, func: usize, args: Vec<Value>, metered: bool) -> Task {
        let metered = metered || self.code.mods.contains(&self.code.funcs[func].module);
        Task { frames: vec![self.frame(func, args.into_iter(), 0, metered)] }
    }

    pub(crate) fn timer_task(&mut self, timer: Timer) -> Task {
        let mut task = self.task_for(timer.func, timer.args, timer.metered);
        task.frames[0].types = timer.types;
        task
    }

    fn call_types(&self, types: &[(String, crate::core::Ty)]) -> Vec<(String, crate::core::Ty)> {
        let caller = &self.stack.last().unwrap().types;
        types.iter().map(|(name, ty)| (name.clone(), self.code.project(ty.instance(caller)))).collect()
    }

    /// 执行一个任务，直到它结束或让出。
    pub fn run(&mut self, task: Task) -> Result<Outcome, Fault> {
        self.stack = task.frames;
        let result = self.execute();
        let top = self.stack.last().map(|frame| (frame.func, frame.pc.saturating_sub(1)));
        let frames = std::mem::take(&mut self.stack);
        match result {
            Ok(Some(value)) => Ok(Outcome::Done(value)),
            Ok(None) => Ok(Outcome::Suspended(Task { frames })),
            Err(trouble) => {
                let (func, pc) = top.unwrap_or((0, 0));
                let types = frames.into_iter().last().unwrap().types;
                Err(Fault { trouble, func, pc, types })
            }
        }
    }

    // ---- 槽与位置 ----

    fn top(&mut self) -> &mut Frame {
        self.stack.last_mut().unwrap()
    }

    fn raw(&self, slot: Slot) -> &Value {
        &self.stack.last().unwrap().slots[slot as usize]
    }

    fn set(&mut self, slot: Slot, value: Value) {
        self.top().slots[slot as usize] = value;
    }

    /// 槽里的值；槽里是位置就读那个位置。
    fn value(&self, slot: Slot) -> Step_<Value> {
        match self.raw(slot) {
            Value::Place(place) => self.find(place).cloned(),
            value => Ok(value.clone()),
        }
    }

    fn place(&self, slot: Slot) -> Step_<&Place> {
        match self.raw(slot) {
            Value::Place(place) => Ok(place),
            _ => Err(Trouble::Internal("这里应当是位置".into())),
        }
    }

    fn int(&self, slot: Slot) -> Step_<i128> {
        match self.value(slot)? {
            Value::Int(value) => Ok(value),
            _ => Err(Trouble::Internal("这里应当是整数".into())),
        }
    }

    fn entity(&self, slot: Slot) -> Step_<u64> {
        match self.value(slot)? {
            Value::Entity(id) => Ok(id),
            _ => Err(Trouble::Internal("这里应当是实体".into())),
        }
    }

    fn find(&self, place: &Place) -> Step_<&Value> {
        let mut at = match &place.root {
            Root::Slot(depth, slot) => self.stack.get(*depth).map(|frame| &frame.slots[*slot as usize]),
            Root::Resource(id) => self.state.world.resources.get(id),
            Root::Component(entity, component, install) => {
                let found = self.state.world.entities.get(entity).and_then(|e| e.get(component));
                found.filter(|(current, _)| current == install).map(|(_, value)| value)
            }
        }
        .ok_or(Trouble::Missing)?;
        for step in &place.path {
            let missing = match (step, at) {
                (Step::Index(_, era, None), Value::Array(current, _)) if era.0 == current.0 => Trouble::OutOfBounds,
                (Step::Key(_, table, None), Value::Map(current, _)) if table.0 == current.0 => Trouble::MissingKey,
                _ => Trouble::Missing,
            };
            at = match (step, at) {
                (Step::Field(index), Value::Record(_, items) | Value::Variant(_, _, items) | Value::Tuple(items)) => {
                    items.get(*index as usize)
                }
                (Step::Index(Value::Int(index), tag, Some(entry)), Value::Array(now, items)) if tag.0 == now.0 => {
                    usize::try_from(*index).ok().and_then(|index| items.get(index)).filter(|(current, _)| current.0 == entry.0).map(|(_, value)| value)
                }
                (Step::Key(key, table, Some(entry)), Value::Map(now, map)) if table.0 == now.0 => {
                    map.get(key).filter(|(current, _)| current.0 == entry.0).map(|(_, value)| value)
                }
                (Step::Inner(tag), Value::Optional(now, Some(inner))) if tag.0 == now.0 => Some(&**inner),
                _ => None,
            }
            .ok_or(missing)?;
        }
        Ok(at)
    }

    fn find_mut(&mut self, root: &Root, path: &[Step]) -> Step_<&mut Value> {
        let mut at = match root {
            Root::Slot(depth, slot) => self.stack.get_mut(*depth).map(|frame| &mut frame.slots[*slot as usize]),
            Root::Resource(id) => self.state.world.resources.get_mut(id),
            Root::Component(entity, component, install) => {
                let found = self.state.world.entities.get_mut(entity).and_then(|e| e.get_mut(component));
                found.filter(|(current, _)| current == install).map(|(_, value)| value)
            }
        }
        .ok_or(Trouble::Missing)?;
        for step in path {
            // 先看标记对不对得上，再往里走。
            let current = match (step, &*at) {
                (Step::Index(_, tag, _) | Step::Inner(tag), Value::Array(now, _) | Value::Optional(now, _)) => {
                    tag.0 == now.0
                }
                (Step::Key(_, tag, _), Value::Map(now, _)) => tag.0 == now.0,
                _ => true,
            };
            if !current {
                return Err(Trouble::Missing);
            }
            at = match (step, at) {
                (Step::Field(index), Value::Record(_, items) | Value::Variant(_, _, items) | Value::Tuple(items)) => {
                    items.get_mut(*index as usize)
                }
                (Step::Index(Value::Int(index), _, Some(entry)), Value::Array(_, items)) => {
                    usize::try_from(*index).ok().and_then(|index| items.get_mut(index)).filter(|(current, _)| current.0 == entry.0).map(|(_, value)| value)
                }
                (Step::Key(key, _, Some(entry)), Value::Map(_, map)) => {
                    map.get_mut(key).filter(|(current, _)| current.0 == entry.0).map(|(_, value)| value)
                }
                (Step::Inner(_), Value::Optional(_, Some(inner))) => Some(&mut **inner),
                _ => None,
            }
            .ok_or(Trouble::Missing)?;
        }
        Ok(at)
    }

    /// 字段仍是原来的位置，穿过字段后遇到的第一个容器则是新容器。
    fn renew(old: &Value, value: &mut Value, fresh: Tag) {
        match (old, value) {
            (Value::Optional(previous, Some(left)), Value::Optional(tag, Some(right))) => {
                *tag = *previous;
                Self::renew(left, right, fresh);
            }
            (_, Value::Array(tag, _) | Value::Optional(tag, _) | Value::Map(tag, _)) => *tag = fresh,
            (Value::Record(_, previous) | Value::Variant(_, _, previous) | Value::Tuple(previous),
             Value::Record(_, fields) | Value::Variant(_, _, fields) | Value::Tuple(fields)) => {
                for (left, right) in previous.iter().zip(fields) { Self::renew(left, right, fresh); }
            }
            _ => {}
        }
    }

    fn store(&mut self, place: &Place, mut value: Value) -> Step_<()> {
        self.state.world.tags += 1;
        let fresh = Tag(self.state.world.tags);
        let previous = self.find_mut(&place.root, &place.path)?;
        Self::renew(previous, &mut value, fresh);
        *previous = value;
        Ok(())
    }

    /// 容器现在的标记。
    fn tag(&self, place: &Place) -> Step_<Tag> {
        match self.find(place)? {
            Value::Array(tag, _) | Value::Optional(tag, _) | Value::Map(tag, _) => Ok(*tag),
            _ => Ok(Tag::default()),
        }
    }

    /// 当前这条指令是不是模组的代码，或者是从模组的代码里调进来的。
    fn metered(&self) -> bool {
        let frame = self.stack.last().unwrap();
        frame.metered || self.mod_files[self.code.funcs[frame.func].origin[frame.pc - 1].0]
    }

    fn charge(&mut self) -> Step_<()> {
        self.charge_for(self.metered())
    }

    fn charge_for(&mut self, metered: bool) -> Step_<()> {
        if self.budget == 0 {
            return Err(Trouble::Abandoned);
        }
        self.budget -= 1;
        if metered {
            if self.fuel == 0 {
                return Err(Trouble::Fuel);
            }
            self.fuel -= 1;
        }
        Ok(())
    }

    // ---- 执行 ----

    fn execute(&mut self) -> Step_<Option<Value>> {
        let code = self.code.clone();
        loop {
            let depth = self.stack.len() - 1;
            let frame = self.top();
            let at = frame.pc;
            let instr = &code.funcs[frame.func].code[at];
            frame.pc += 1;
            match instr {
                Instr::Const(dst, value) => self.set(*dst, value.clone()),
                Instr::ConstParam(dst, actual) => {
                    let value = crate::number::const_value(&actual.instance(&self.top().types));
                    self.set(*dst, value);
                }
                Instr::Copy(dst, src) => {
                    let value = self.value(*src)?;
                    self.set(*dst, value);
                }
                Instr::Bind(dst, src) => {
                    let value = self.raw(*src).clone();
                    self.set(*dst, value);
                }
                Instr::Global(dst, id) => {
                    if let Some(value) = self.consts.get(id).cloned() {
                        self.set(*dst, value);
                    } else {
                        if self.stack.iter().any(|frame| frame.constant == Some(*id)) {
                            return Err(Trouble::ConstantCycle);
                        }
                        self.charge()?;
                        let func = code.consts.iter().find(|(sym, _)| sym == id).unwrap().1;
                        let metered = self.metered() || code.mods.contains(&code.funcs[func].module);
                        let mut frame = self.frame(func, std::iter::empty(), *dst, metered);
                        frame.constant = Some(*id);
                        self.stack.push(frame);
                    }
                }

                Instr::Local(dst, src) => {
                    let place = match self.raw(*src) {
                        Value::Place(place) => place.clone(),
                        _ => Place { root: Root::Slot(depth, *src), path: vec![] },
                    };
                    self.set(*dst, Value::Place(place));
                }
                Instr::Field(dst, base, index) => {
                    let mut place = self.place(*base)?.clone();
                    self.find(&place)?;
                    place.path.push(Step::Field(*index));
                    self.set(*dst, Value::Place(place));
                }
                Instr::Index(dst, base, index) => {
                    let mut place = self.place(*base)?.clone();
                    let key = self.value(*index)?;
                    let step = match self.find(&place)? {
                        Value::Map(tag, map) => Step::Key(key.clone(), *tag, map.get(&key).map(|(entry, _)| *entry)),
                        Value::Array(era, items) => {
                            let Value::Int(index) = key else { unreachable!() };
                            let tag = usize::try_from(index).ok().and_then(|index| items.get(index)).map(|(tag, _)| *tag);
                            Step::Index(key, *era, tag)
                        }
                        _ => unreachable!(),
                    };
                    place.path.push(step);
                    self.set(*dst, Value::Place(place));
                }
                Instr::Component(dst, entity, component) => {
                    let id = self.entity(*entity)?;
                    let root = Root::Component(id, *component, self.install(id, *component));
                    self.set(*dst, Value::Place(Place { root, path: vec![] }));
                }
                Instr::Resource(dst, id) => self.set(*dst, Value::Place(Place { root: Root::Resource(*id), path: vec![] })),
                Instr::StateInstance(dst, id, arg) => {
                    let arg = code.project(arg.instance(&self.top().types));
                    let (_, _, root) = code.state_instances.iter().find(|(s, ty, _)| s == id && ty == &arg)
                        .ok_or_else(|| Trouble::Internal("找不到状态根实例".into()))?;
                    self.set(*dst, Value::Place(Place { root: Root::Resource(*root), path: vec![] }));
                }
                Instr::Inner(dst, base) => {
                    let mut place = self.place(*base)?.clone();
                    let tag = self.tag(&place)?;
                    place.path.push(Step::Inner(tag));
                    self.set(*dst, Value::Place(place));
                }
                Instr::Load(dst, src) => {
                    let value = self.find(self.place(*src)?)?.clone();
                    self.set(*dst, value);
                }
                Instr::LoadField(dst, src, fields) => {
                    let mut at = self.find(self.place(*src)?)?;
                    for index in fields {
                        at = match at {
                            Value::Record(_, items) | Value::Tuple(items) => items.get(*index as usize),
                            _ => None,
                        }
                        .ok_or(Trouble::Missing)?;
                    }
                    let value = at.clone();
                    self.set(*dst, value);
                }
                Instr::Store(dst, src) => {
                    let value = self.value(*src)?;
                    let place = self.place(*dst)?.clone();
                    self.store(&place, value)?;
                }
                Instr::Put(table, key, src) => {
                    let (key, mut value) = (self.value(*key)?, self.value(*src)?);
                    let place = self.place(*table)?.clone();
                    self.state.world.tags += 1;
                    let fresh = Tag(self.state.world.tags);
                    match self.find_mut(&place.root, &place.path)? {
                        Value::Map(_, map) => {
                            match map.entry(key) {
                                std::collections::btree_map::Entry::Occupied(mut entry) => {
                                    Self::renew(&entry.get().1, &mut value, fresh);
                                    entry.get_mut().1 = value;
                                }
                                std::collections::btree_map::Entry::Vacant(entry) => { entry.insert((fresh, value)); }
                            }
                        }
                        _ => return Err(Trouble::Internal("这里应当是表".into())),
                    }
                }
                Instr::InsertKey(dst, table, key, src) => {
                    let (key, value) = (self.value(*key)?, self.value(*src)?);
                    let place = self.place(*table)?.clone();
                    let fresh = Tag(self.state.world.tags + 1);
                    let Value::Map(_, map) = self.find_mut(&place.root, &place.path)? else { unreachable!() };
                    let inserted = if let std::collections::btree_map::Entry::Vacant(entry) = map.entry(key) {
                        entry.insert((fresh, value));
                        self.state.world.tags = fresh.0;
                        true
                    } else { false };
                    self.set(*dst, Value::Bool(inserted));
                }
                Instr::TryLoad(dst, src) => {
                    let value = match self.find(self.place(*src)?) {
                        Ok(value) => Some(Box::new(value.clone())),
                        Err(Trouble::Missing | Trouble::OutOfBounds | Trouble::MissingKey) => None,
                        Err(other) => return Err(other),
                    };
                    self.set(*dst, Value::Optional(Tag::default(), value));
                }
                Instr::Exists(dst, src) => {
                    let exists = self.find(self.place(*src)?).is_ok();
                    self.set(*dst, Value::Bool(exists));
                }
                Instr::Require(src) => { self.find(self.place(*src)?)?; }

                Instr::Record(dst, id, fields) => {
                    let fields = self.values(fields)?;
                    self.set(*dst, Value::Record(*id, fields));
                }
                Instr::Variant(dst, id, index, payload) => {
                    let payload = self.values(payload)?;
                    self.set(*dst, Value::Variant(*id, *index, payload));
                }
                Instr::Tuple(dst, items) => {
                    let items = self.values(items)?;
                    self.set(*dst, Value::Tuple(items));
                }
                Instr::Array(dst, items) => {
                    let items = self.values(items)?;
                    self.set(*dst, Value::Array(Tag::default(), items.into_iter().map(|value| (Tag::default(), value)).collect()));
                }
                Instr::Some(dst, src) => {
                    let value = self.value(*src)?;
                    self.set(*dst, Value::Optional(Tag::default(), Some(Box::new(value))));
                }
                Instr::Is(dst, src, index) => {
                    let hit = matches!(self.value(*src)?, Value::Variant(_, at, _) if at == *index);
                    self.set(*dst, Value::Bool(hit));
                }
                Instr::Part(dst, src, index) => {
                    let part = match self.value(*src)? {
                        Value::Variant(_, _, mut items) | Value::Tuple(mut items) | Value::Record(_, mut items)
                            if (*index as usize) < items.len() =>
                        {
                            items.swap_remove(*index as usize)
                        }
                        _ => return Err(Trouble::Internal("取不到这一项".into())),
                    };
                    self.set(*dst, part);
                }
                Instr::IsSome(dst, src) => {
                    let some = matches!(self.value(*src)?, Value::Optional(_, Some(_)));
                    self.set(*dst, Value::Bool(some));
                }
                Instr::Unwrap(dst, src) => match self.value(*src)? {
                    Value::Optional(_, Some(inner)) => self.set(*dst, *inner),
                    _ => return Err(Trouble::Nothing),
                },

                Instr::Bin(op, num, dst, left, right) => {
                    let value = binary(*op, *num, self.value(*left)?, self.value(*right)?)?;
                    self.set(*dst, value);
                }
                Instr::Neg(num, dst, src) => {
                    let zero = match self.value(*src)? {
                        Value::Int(_) => Value::Int(0),
                        Value::Fix(_) => Value::Fix(0),
                        _ => Value::Float(Float(-0.0)),
                    };
                    let value = binary(BinOp::Sub, Some(*num), zero, self.value(*src)?)?;
                    self.set(*dst, value);
                }
                Instr::Not(dst, src) => {
                    let value = matches!(self.value(*src)?, Value::Bool(false));
                    self.set(*dst, Value::Bool(value));
                }
                Instr::Convert(dst, src, to) => {
                    let value = convert(self.value(*src)?, *to)?;
                    self.set(*dst, value);
                }
                Instr::AdjustInt(op, dst, src, amount) => {
                    let value = wide(self.value(*src)?);
                    let amount = BigInt::from(self.int(*amount)?);
                    let result = match op {
                        Adjust::Add => value + amount,
                        Adjust::Scale => value * amount,
                        Adjust::AtLeast => value.max(amount),
                        Adjust::AtMost => value.min(amount),
                    };
                    self.set(*dst, Value::Wide(Box::new(result)));
                }
                Instr::FinishInt(dst, src, Num::Int { bits, signed, over }) => {
                    let value = wide(self.value(*src)?);
                    let (low, high) = bounds(*bits, *signed);
                    let result = match over {
                        Over::Wrap => {
                            let masked: i128 = (value & BigInt::from((1i128 << bits) - 1)).try_into().unwrap();
                            fit(Some(masked), masked, *bits, *signed, *over)?
                        }
                        Over::Saturate => Value::Int(value.clamp(low.into(), high.into()).try_into().unwrap()),
                        Over::Fault => fit(value.try_into().ok(), 0, *bits, *signed, *over)?,
                    };
                    self.set(*dst, result);
                }
                Instr::FinishInt(..) => unreachable!(),
                Instr::AdjustExact(op, dst, src, amount, kind, literal) => {
                    let value = exact(self.value(*src)?, *kind)?;
                    let amount = match literal { Some(value) => value.clone(), None => exact(self.value(*amount)?, *kind)? };
                    let result = match op {
                        Adjust::Add => value.add(&amount), Adjust::Scale => value.mul(&amount),
                        Adjust::AtLeast => value.max(amount), Adjust::AtMost => value.min(amount),
                    };
                    self.set(*dst, Value::Exact(Box::new(result)));
                }
                Instr::FinishExact(dst, src, kind) => {
                    let value = self.value(*src)?;
                    let result = match value {
                        Value::Exact(value) => match kind {
                            Num::Fix => Value::Fix(value.floor_fixed().ok_or(Trouble::Overflow)?),
                            Num::F32 => Value::Float(Float(f32::from_bits(value.float_bits(true).ok_or(Trouble::Overflow)? as u32) as f64)),
                            Num::F64 => Value::Float(Float(f64::from_bits(value.float_bits(false).ok_or(Trouble::Overflow)?))),
                            _ => unreachable!(),
                        },
                        value => value,
                    };
                    self.set(*dst, result);
                }
                Instr::Range(dst, low, high) => {
                    let range = Value::Range(self.int(*low)?, self.int(*high)?);
                    self.set(*dst, range);
                }

                Instr::ChargeBack => self.charge()?,
                Instr::ChargeAdjustment => self.charge_for(true)?,
                Instr::Jump(to) => self.top().pc = *to,
                Instr::JumpIf(test, to) => {
                    if self.value(*test)? == Value::Bool(true) {
                        self.top().pc = *to;
                    }
                }
                Instr::JumpUnless(test, to) => {
                    if self.value(*test)? != Value::Bool(true) {
                        self.top().pc = *to;
                    }
                }
                Instr::MakeFn { target, types, captures, dst } => {
                    let captures = self.values(captures)?;
                    let types = self.call_types(types);
                    self.set(*dst, Value::Function {
                        origin: code.closure_origin.clone(), target: target.clone(),
                        types: crate::code::FunctionTypes(types), captures,
                    });
                }
                Instr::CallFn { callee, args, dst } => {
                    self.charge()?;
                    let Value::Function { origin, target, types, captures } = self.value(*callee)? else { unreachable!() };
                    if origin != code.closure_origin { return Err(Trouble::Missing); }
                    let func = code.closures[&target];
                    let metered = self.metered() || code.mods.contains(&code.funcs[func].module);
                    let mut values = captures;
                    values.extend(args.iter().map(|slot| self.raw(*slot).clone()));
                    let mut frame = self.frame(func, values.into_iter(), *dst, metered);
                    frame.types = types.0;
                    self.stack.push(frame);
                }
                Instr::Call { func, args, types, dst } => {
                    self.charge()?;
                    let metered = self.metered() || code.mods.contains(&code.funcs[*func].module);
                    let args: Vec<Value> = args.iter().map(|slot| self.raw(*slot).clone()).collect();
                    let mut frame = self.frame(*func, args.into_iter(), *dst, metered);
                    frame.types = self.call_types(types);
                    self.stack.push(frame);
                }
                Instr::CallMethod { receiver, iface, method, args, dst } => {
                    self.charge()?;
                    let receiver = code.project(receiver.instance(&self.top().types));
                    let (rule, bindings) = code.implementations.iter().filter(|rule| &rule.1.iface == iface)
                        .find_map(|rule| Some((rule, crate::instances::matches(rule, &receiver, &[], &code.implementations)?)))
                        .expect("接口约束已检查");
                    let id = &rule.1.methods[method];
                    let func = code.methods[&(id.pkg.clone(), id.name.clone())];
                    let metered = self.metered() || code.mods.contains(&code.funcs[func].module);
                    let args: Vec<Value> = args.iter().map(|slot| self.raw(*slot).clone()).collect();
                    let mut frame = self.frame(func, args.into_iter(), *dst, metered);
                    frame.types = rule.0.iter().map(|param| (param.name().to_owned(), bindings[param.name()].clone())).collect();
                    self.stack.push(frame);
                }
                Instr::Extern { name, standard, args, dst, result, unit } => {
                    self.charge()?;
                    let args: Vec<Value> = args.iter().map(|slot| self.raw(*slot).clone()).collect();
                    let mut value = self.external(name, *standard, args, *unit)?;
                    if let (Value::Int(raw), Some(Num::Int { bits, signed, over })) = (&value, result) {
                        value = fit(Some(*raw), *raw, *bits, *signed, *over)?;
                    }
                    self.set(*dst, value);
                }
                Instr::Ret(src) => {
                    let value = self.value(*src)?;
                    let mut done = self.stack.pop().unwrap();
                    if let Some(id) = done.constant {
                        self.consts.insert(id, value.clone());
                    }
                    done.slots.clear();
                    self.spare.push(done.slots);
                    if self.stack.is_empty() {
                        return Ok(Some(value));
                    }
                    self.set(done.dst, value);
                }
                Instr::Sub(to) | Instr::Cleanup(to) => {
                    if matches!(instr, Instr::Sub(_)) { self.charge()?; }
                    // 从模组的代码进入下游：下游做的事也记在模组账上，直到回来。
                    let metered = self.metered();
                    let frame = self.top();
                    frame.subs.push((frame.pc, frame.metered));
                    frame.metered = metered;
                    frame.pc = *to;
                }
                Instr::Back => {
                    let frame = self.top();
                    (frame.pc, frame.metered) = frame.subs.pop().ok_or(Trouble::Internal("没有可以回去的地方".into()))?;
                }
                Instr::Unwind(depth) => {
                    let frame = self.top();
                    if let Some((_, metered)) = frame.subs.get(*depth as usize) {
                        frame.metered = *metered;
                    }
                    frame.subs.truncate(*depth as usize);
                }
                Instr::Disjoint(slots) => {
                    let places: Vec<&Place> = slots.iter().map(|slot| self.place(*slot)).collect::<Step_<_>>()?;
                    for (index, place) in places.iter().enumerate() {
                        let overlaps = |other: &&Place| {
                            other.root == place.root && other.path.iter().zip(&place.path).all(|(left, right)| left.agrees(right))
                        };
                        if places[..index].iter().any(overlaps) {
                            return Err(Trouble::Overlap);
                        }
                    }
                }

                Instr::Iter(dst, source) => {
                    let iter = self.open(source)?;
                    self.set(*dst, Value::Iter(Box::new(iter)));
                }
                Instr::Next(state, dsts, done) => {
                    let Value::Iter(mut iter) = std::mem::replace(&mut self.top().slots[*state as usize], Value::Unit) else {
                        return Err(Trouble::Internal("这里应当是一次遍历".into()));
                    };
                    let items = self.advance(&mut iter)?;
                    self.top().slots[*state as usize] = Value::Iter(iter);
                    match items {
                        Some(items) => {
                            for (dst, item) in dsts.iter().zip(items) {
                                self.set(*dst, item);
                            }
                        }
                        None => self.top().pc = *done,
                    }
                }

                Instr::Spawn(dst, components) => {
                    self.charge()?;
                    let mut entity = BTreeMap::new();
                    for value in self.values(components)? {
                        if let Value::Record(id, _) = &value {
                            self.state.world.installs += 1;
                            entity.insert(*id, (self.state.world.installs, value));
                        }
                    }
                    self.state.world.born += 1;
                    let id = self.state.world.born;
                    self.state.world.entities.insert(id, entity);
                    self.set(*dst, Value::Entity(id));
                }
                Instr::Destroy(entity) => {
                    let id = self.entity(*entity)?;
                    self.state.world.entities.remove(&id);
                }
                Instr::Attach(entity, component) => {
                    let (id, value) = (self.entity(*entity)?, self.value(*component)?);
                    self.state.world.installs += 1;
                    let install = self.state.world.installs;
                    let entity = self.state.world.entities.get_mut(&id).ok_or(Trouble::Missing)?;
                    if let Value::Record(component, _) = &value {
                        entity.insert(*component, (install, value));
                    }
                }
                Instr::Detach(entity, component) => {
                    let id = self.entity(*entity)?;
                    self.state.world.entities.get_mut(&id).ok_or(Trouble::Missing)?.remove(component);
                }
                Instr::Has(dst, entity, component) => {
                    let id = self.entity(*entity)?;
                    let has = self.state.world.entities.get(&id).is_some_and(|e| e.contains_key(component));
                    self.set(*dst, Value::Bool(has));
                }
                Instr::Emit(event) => {
                    let event = self.value(*event)?;
                    self.events.push(event);
                }
                Instr::Start(func, args, types) => {
                    self.charge()?;
                    let args = self.values(args)?;
                    let mut task = self.task_for(*func, args, self.metered());
                    task.frames[0].types = self.call_types(types);
                    self.started.push(task);
                }
                Instr::Schedule(func, args, frames, types) => {
                    let due = self.state.frame + self.int(*frames)?.max(1) as u64;
                    let args = self.values(args)?;
                    let metered = self.metered();
                    let types = self.call_types(types);
                    self.state.timers.push(Timer { due, func: *func, args, metered, types });
                }
                Instr::Yield => return Ok(None),
                Instr::Define(dst, registry, name, value) => {
                    let (Value::Text(name), value) = (self.value(*name)?, self.value(*value)?) else {
                        return Err(Trouble::Internal("条目的名字应当是文本".into()));
                    };
                    let entries = self.registries.entry(*registry).or_default();
                    let owner = self.generator.as_ref().map(|(func, _)| *func);
                    let index = match entries.iter().position(|(existing, _)| *existing == name) {
                        // 名字已经有人登记过就是错误，和装载时一样，不能悄悄覆盖。
                        Some(_) => return Err(Trouble::Internal(format!("重复登记：{name}"))),
                        None => {
                            entries.push((name, value.clone()));
                            entries.len() - 1
                        }
                    };
                    self.registry_versions.entry((*registry, index)).or_default().push((owner, value));
                    self.set(*dst, Value::Id(*registry, index as u32));
                }
                Instr::Entry(dst, registry, id) => {
                    let Value::Id(_, index) = self.value(*id)? else {
                        return Err(Trouble::Internal("这里应当是编号".into()));
                    };
                    let value = self.registry_value(*registry, index as usize).ok_or(Trouble::Missing)?.clone();
                    self.set(*dst, value);
                }
                Instr::EntryId(dst, registry, name) => {
                    let entries = self.registries.get(registry);
                    let index = entries.and_then(|entries| entries.iter().enumerate().position(|(index, (existing, _))|
                        existing == name && self.registry_value(*registry, index).is_some()));
                    // 前向引用只公开编号；尚未登记的条目不可读、不可遍历。
                    let index = index.or_else(|| code.entry_keys.get(registry)?.iter().position(|key| key == name))
                        .ok_or(Trouble::Internal(format!("注册表里没有 `{name}`")))?;
                    self.set(*dst, Value::Id(*registry, index as u32));
                }
                Instr::IdName(dst, id) => {
                    let Value::Id(registry, index) = self.value(*id)? else {
                        return Err(Trouble::Internal("这里应当是编号".into()));
                    };
                    let name = self.registries.get(&registry).and_then(|entries| entries.get(index as usize))
                        .map(|entry| entry.0.clone()).unwrap_or_else(|| code.entry_keys[&registry][index as usize].clone());
                    self.set(*dst, Value::Text(name));
                }
                Instr::Snapshot(dst) => {
                    let data = crate::save::capture_snapshot(&self.code, &self.registries, &self.state)
                        .map_err(Trouble::Internal)?;
                    self.set(*dst, Value::Snapshot(Box::new(data)));
                }
                Instr::Todo => return Err(Trouble::Todo),
            }
        }
    }

    fn values(&self, slots: &[Slot]) -> Step_<Vec<Value>> {
        slots.iter().map(|slot| self.value(*slot)).collect()
    }

    // ---- 遍历 ----

    /// 一个组件现在是第几次安装的；没有就是 0，和哪一次都对不上。
    fn install(&self, entity: u64, component: SymId) -> u64 {
        self.state.world.entities.get(&entity).and_then(|e| e.get(&component)).map_or(0, |(install, _)| *install)
    }

    /// 打开查询时符合条件的实体，连同必需组件当时的安装序号。之后新生的不在里面。
    fn candidates(&self, terms: &[(SymId, Term)]) -> Vec<Candidate> {
        let required = |entity: &BTreeMap<SymId, (u64, Value)>| {
            terms.iter().filter(|(_, term)| matches!(term, Term::Read | Term::Write)).map(|(c, _)| entity[c].0).collect()
        };
        let matching = self.state.world.entities.iter().filter(|(_, entity)| matches_terms(entity, terms));
        matching.map(|(id, entity)| (*id, required(entity))).collect()
    }

    fn open(&mut self, source: &Source) -> Step_<Iter> {
        Ok(match source {
            Source::Range(range) => match self.value(*range)? {
                Value::Range(low, high) => Iter::Range(low, high),
                _ => return Err(Trouble::Internal("这里应当是区间".into())),
            },
            Source::Sequence(place) => {
                let place = self.place(*place)?.clone();
                let keys = match self.find(&place)? {
                    Value::Map(_, map) => Some(map.keys().cloned().collect()),
                    Value::Set(set) => Some(set.iter().cloned().collect()),
                    _ => None,
                };
                Iter::Sequence(place, 0, keys)
            }
            Source::Registry(id) => Iter::Registry(*id, 0),
            Source::Query(terms) => Iter::Query(terms.clone(), self.candidates(terms), 0),
            Source::Pairs(terms) => Iter::Pairs(terms.clone(), self.candidates(terms), 0, 1),
            Source::Inputs(id) | Source::Events(id) => {
                let wanted = |value: &&Value| matches!(value, Value::Variant(owner, ..) | Value::Record(owner, _) if owner == id);
                let values = if matches!(source, Source::Events(_)) { &self.visible_events } else { &self.inputs };
                Iter::Inputs(values.iter().filter(wanted).cloned().collect(), 0)
            }
        })
    }

    /// 查询的一行：实体，然后是各项组件。走到时实体已经不符合条件、
    /// 或者必需的组件已经不是打开时的那一个，就没有这一行。
    fn row(&self, (id, installs): &Candidate, terms: &[(SymId, Term)]) -> Option<Vec<Value>> {
        let id = *id;
        let entity = self.state.world.entities.get(&id).filter(|entity| matches_terms(entity, terms))?;
        let mut row = vec![Value::Entity(id)];
        let mut installs = installs.iter();
        for (component, term) in terms {
            match term {
                Term::Read | Term::Write => {
                    let install = *installs.next()?;
                    if entity[component].0 != install {
                        return None;
                    }
                    row.push(Value::Place(Place { root: Root::Component(id, *component, install), path: vec![] }))
                }
                Term::Optional => {
                    row.push(Value::Optional(Tag::default(), entity.get(component).map(|(_, value)| Box::new(value.clone()))))
                }
                Term::Without => {}
            }
        }
        Some(row)
    }

    fn advance(&mut self, iter: &mut Iter) -> Step_<Option<Vec<Value>>> {
        Ok(match iter {
            Iter::Range(at, end) => (*at < *end).then(|| {
                *at += 1;
                vec![Value::Int(*at - 1)]
            }),
            Iter::Sequence(place, at, keys) => {
                let index = *at;
                *at += 1;
                let tag = self.tag(place)?;
                match (self.find(place)?, keys) {
                    (Value::Array(_, items), _) => items.get(index).map(|(entry, _)| {
                        let mut item = place.clone();
                        item.path.push(Step::Index(Value::Int(index as i128), tag, Some(*entry)));
                        vec![Value::Place(item)]
                    }),
                    (Value::Set(_), Some(keys)) => keys.get(index).map(|key| vec![key.clone()]),
                    (Value::Map(_, map), Some(keys)) => keys.get(index).map(|key| {
                        let mut value = place.clone();
                        // 这一行的键已经被删掉时，得到的是一个失效的位置，读写它才出故障。
                        let entry = map.get(key).map_or(Tag(u64::MAX), |(entry, _)| *entry);
                        value.path.push(Step::Key(key.clone(), tag, Some(entry)));
                        vec![key.clone(), Value::Place(value)]
                    }),
                    _ => None,
                }
            }
            Iter::Registry(id, at) => loop {
                let index = *at;
                if index as usize >= self.registries.get(id).map_or(0, Vec::len) { break None; }
                *at += 1;
                if let Some(value) = self.registry_value(*id, index as usize) {
                    break Some(vec![Value::Id(*id, index), value.clone()]);
                }
            },
            Iter::Query(terms, candidates, at) => loop {
                let Some(candidate) = candidates.get(*at) else { break None };
                *at += 1;
                if let Some(row) = self.row(candidate, terms) {
                    break Some(row);
                }
            },
            Iter::Pairs(terms, candidates, first, second) => loop {
                if *second >= candidates.len() {
                    *first += 1;
                    *second = *first + 1;
                    if *second >= candidates.len() {
                        break None;
                    }
                }
                let (a, b) = (&candidates[*first], &candidates[*second]);
                *second += 1;
                if let (Some(mut a), Some(b)) = (self.row(a, terms), self.row(b, terms)) {
                    a.extend(b);
                    break Some(a);
                }
            },
            Iter::Inputs(items, at) => {
                *at += 1;
                items.get(*at - 1).map(|item| vec![item.clone()])
            }
        })
    }

    // ---- 运行时提供的函数 ----

    fn external(&mut self, name: &str, standard: bool, args: Vec<Value>, unit: bool) -> Step_<Value> {
        // 实参里的位置先读成值；要写回去的函数自己留着位置。
        let read = |machine: &Self, value: &Value| match value {
            Value::Place(place) => machine.find(place).cloned(),
            value => Ok(value.clone()),
        };
        let values: Vec<Value> = args.iter().map(|arg| read(self, arg)).collect::<Step_<_>>()?;
        if !standard {
            return self.host_external(name, standard, values, unit);
        }
        Ok(match (name, values.as_slice()) {
            ("std.core.abs", [Value::Int(x)]) => Value::Int(x.abs()),
            ("std.core.abs", [Value::Fix(x)]) => Value::Fix(x.checked_abs().ok_or(Trouble::Overflow)?),
            ("std.core.abs", [Value::Float(x)]) => Value::Float(Float(x.0.abs())),
            ("std.core.min", [a, b]) => a.clone().min(b.clone()),
            ("std.core.max", [a, b]) => a.clone().max(b.clone()),
            ("std.core.clamp", [x, low, high]) => x.clone().max(low.clone()).min(high.clone()),
            ("std.core.floor", [Value::Fix(x)]) => Value::Fix(x & !0xffff_ffff),
            ("std.core.sin_turns", [Value::Fix(turns)]) => Value::Fix(sin_turns(*turns)),
            ("std.core.cos_turns", [Value::Fix(turns)]) => Value::Fix(sin_turns(turns.wrapping_add(1 << 30))),
            ("std.core.text_len", [Value::Text(s)]) => Value::Int(s.chars().count() as i128),
            ("std.core.text_take", [Value::Text(s), Value::Int(n)]) => {
                Value::Text(s.chars().take((*n).max(0) as usize).collect())
            }
            ("std.core.text_drop", [Value::Text(s), Value::Int(n)]) => {
                Value::Text(s.chars().skip((*n).max(0) as usize).collect())
            }
            ("std.core.text_contains", [Value::Text(s), Value::Text(p)]) => Value::Bool(s.contains(p.as_str())),
            ("std.core.format", [value, Value::Int(digits)]) => Value::Text(format_value(value, *digits as usize)),
            ("std.core.Array.len", [Value::Array(_, items)]) => Value::Int(items.len() as i128),
            ("std.core.Array.first", [Value::Array(_, items)]) => Value::Optional(Tag::default(), items.first().map(|(_, value)| Box::new(value.clone()))),
            ("std.core.Array.contains", [Value::Array(_, items), item]) => Value::Bool(items.iter().any(|(_, value)| value == item)),
            ("std.bits.bit_and", [Value::Int(a), Value::Int(b)]) => Value::Int(a & b),
            ("std.bits.bit_or", [Value::Int(a), Value::Int(b)]) => Value::Int(a | b),
            ("std.bits.bit_xor", [Value::Int(a), Value::Int(b)]) => Value::Int(a ^ b),
            ("std.bits.fix_to_bits", [Value::Fix(x)]) => Value::Int(i128::from(*x)),
            ("std.bits.fix_from_bits", [Value::Int(x)]) => Value::Fix(*x as i64),
            ("std.text.Text.codes", [Value::Text(text)]) => Value::Array(Tag::default(), text.chars()
                .map(|code| (Tag::default(), Value::Int(code as i128))).collect()),
            ("std.text.text_from_codes", [Value::Array(_, items)]) => Value::Text(items.iter().map(|(_, code)| match code {
                Value::Int(code) => u32::try_from(*code).ok().and_then(char::from_u32).unwrap_or(char::REPLACEMENT_CHARACTER),
                _ => unreachable!(),
            }).collect()),
            ("std.core.Map.has" | "std.core.OrderedMap.has", [Value::Map(_, map), key]) => Value::Bool(map.contains_key(key)),
            ("std.core.Map.len" | "std.core.OrderedMap.len", [Value::Map(_, map)]) => Value::Int(map.len() as i128),
            ("std.core.Set.has", [Value::Set(set), item]) => Value::Bool(set.contains(item)),
            ("std.core.Set.len", [Value::Set(set)]) => Value::Int(set.len() as i128),
            ("std.core.Array.pop" | "std.core.Array.clear" | "std.core.Map.remove" | "std.core.OrderedMap.remove"
                | "std.core.Set.insert" | "std.core.Set.remove", _) => {
                let Value::Place(place) = &args[0] else { unreachable!() };
                match (name, self.find_mut(&place.root, &place.path)?, values.get(1)) {
                    ("std.core.Array.pop", Value::Array(_, items), None) => Value::Optional(Tag::default(), items.pop().map(|(_, value)| Box::new(value))),
                    ("std.core.Array.clear", Value::Array(_, items), None) => { items.clear(); Value::Unit }
                    (_, Value::Map(_, map), Some(key)) => Value::Optional(Tag::default(), map.remove(key).map(|(_, value)| Box::new(value))),
                    ("std.core.Set.insert", Value::Set(set), Some(item)) => Value::Bool(set.insert(item.clone())),
                    ("std.core.Set.remove", Value::Set(set), Some(item)) => Value::Bool(set.remove(item)),
                    _ => unreachable!(),
                }
            }
            ("std.core.Array.push", [_, item]) => {
                let Value::Place(place) = &args[0] else { return Err(Trouble::Internal("这里应当是位置".into())) };
                self.state.world.tags += 1;
                let fresh = Tag(self.state.world.tags);
                match self.find_mut(&place.root, &place.path)? {
                    Value::Array(_, items) => items.push((fresh, item.clone())),
                    _ => return Err(Trouble::Internal("这里应当是数组".into())),
                }
                Value::Unit
            }
            ("std.shell.SaveSlot.custom", [Value::Text(path)]) => Value::Text(path.clone()),
            ("std.shell.save_ticket", [slot]) => Value::Tuple(vec![slot.clone()]),
            _ => return self.host_external(name, standard, values, unit),
        })
    }

    fn host_external(&mut self, name: &str, standard: bool, values: Vec<Value>, unit: bool) -> Step_<Value> {
        match self.natives.get(name) {
            Some(native) => native(&values).ok_or_else(|| Trouble::Internal(format!("外壳的 `{name}` 不接受这些实参"))),
            None if unit => {
                self.requests.push(Request { name: name.into(), standard, args: values });
                Ok(Value::Unit)
            }
            None => Err(Trouble::Internal(format!("运行时没有提供 `{name}`"))),
        }
    }
}

fn matches_terms(entity: &BTreeMap<SymId, (u64, Value)>, terms: &[(SymId, Term)]) -> bool {
    terms.iter().all(|(component, term)| match term {
        Term::Read | Term::Write => entity.contains_key(component),
        Term::Without => !entity.contains_key(component),
        Term::Optional => true,
    })
}

/// 把结果放回这种整数的范围里，或者报越界。
fn fit(value: Option<i128>, wrapped: i128, bits: u8, signed: bool, over: Over) -> Step_<Value> {
    let (low, high) = bounds(bits, signed);
    Ok(Value::Int(match (value, over) {
        (Some(value), _) if (low..=high).contains(&value) => value,
        (_, Over::Fault) => return Err(Trouble::Overflow),
        (_, Over::Wrap) => {
            let masked = wrapped & ((1i128 << bits) - 1);
            if signed && masked > high { masked - (1i128 << bits) } else { masked }
        }
        (Some(value), Over::Saturate) => value.clamp(low, high),
        // 连 128 位都装不下：只有乘法会这样，符号由两个乘数决定，这里已经丢了，按上限算。
        (None, Over::Saturate) => high,
    }))
}

fn exact(value: Value, kind: Num) -> Step_<crate::exact::Exact> {
    use crate::exact::Exact;
    match (value, kind) {
        (Value::Exact(value), _) => Ok(*value),
        (Value::Fix(raw), Num::Fix) => Ok(Exact::fixed(raw)),
        (Value::Float(Float(value)), Num::F32) => Exact::float((value as f32).to_bits().into(), true).ok_or(Trouble::Overflow),
        (Value::Float(Float(value)), Num::F64) => Exact::float(value.to_bits(), false).ok_or(Trouble::Overflow),
        _ => unreachable!(),
    }
}
fn wide(value: Value) -> BigInt {
    match value {
        Value::Int(value) => value.into(),
        Value::Wide(value) => *value,
        _ => unreachable!(),
    }
}

fn binary(op: BinOp, num: Option<Num>, left: Value, right: Value) -> Step_<Value> {
    use BinOp::*;
    match op {
        Eq | Ne => {
            let equal = match (&left, &right) {
                (Value::Float(a), Value::Float(b)) => a.0 == b.0,
                _ => left == right,
            };
            return Ok(Value::Bool(equal == (op == Eq)));
        }
        Lt | Le | Gt | Ge => {
            let order = match (&left, &right) {
                (Value::Float(a), Value::Float(b)) => a.0.partial_cmp(&b.0),
                _ => Some(left.cmp(&right)),
            };
            return Ok(Value::Bool(order.is_some_and(|order| match op {
                Lt => order.is_lt(),
                Le => order.is_le(),
                Gt => order.is_gt(),
                _ => order.is_ge(),
            })));
        }
        _ => {}
    }
    Ok(match (left, right) {
        (Value::Text(a), Value::Text(b)) if op == Add => Value::Text(a + &b),
        (Value::Int(a), Value::Int(b)) => {
            let (exact, wrapped) = match op {
                Add => (a.checked_add(b), a.wrapping_add(b)),
                Sub => (a.checked_sub(b), a.wrapping_sub(b)),
                Mul => (a.checked_mul(b), a.wrapping_mul(b)),
                Div | Rem if b == 0 => return Err(Trouble::DivideByZero),
                Div => (a.checked_div(b), a.wrapping_div(b)),
                Rem => (a.checked_rem(b), a.wrapping_rem(b)),
                Shl => (u32::try_from(b).ok().and_then(|b| a.checked_shl(b)).filter(|v| v >> b == a), a.wrapping_shl(b as u32)),
                Shr => (Some(a >> b.clamp(0, 127)), a >> b.clamp(0, 127)),
                _ => return Err(Trouble::Internal("整数不支持这种运算".into())),
            };
            match num {
                Some(Num::Int { bits, signed, over }) => fit(exact, wrapped, bits, signed, over)?,
                _ => Value::Int(exact.ok_or(Trouble::Overflow)?),
            }
        }
        (Value::Fix(a), Value::Fix(b)) => {
            let (a, b) = (a as i128, b as i128);
            let exact = match op {
                Add => a + b,
                Sub => a - b,
                Mul => (a * b) >> 32,
                Div | Rem if b == 0 => return Err(Trouble::DivideByZero),
                Div => (a << 32) / b,
                Rem => a % b,
                _ => return Err(Trouble::Internal("定点数不支持这种运算".into())),
            };
            Value::Fix(i64::try_from(exact).map_err(|_| Trouble::Overflow)?)
        }
        (Value::Float(a), Value::Float(b)) => {
            let value = match op {
                Add => a.0 + b.0,
                Sub => a.0 - b.0,
                Mul => a.0 * b.0,
                Div => a.0 / b.0,
                Rem => a.0 % b.0,
                _ => return Err(Trouble::Internal("浮点数不支持这种运算".into())),
            };
            Value::Float(Float(if num == Some(Num::F32) { value as f32 as f64 } else { value }))
        }
        _ => return Err(Trouble::Internal("这两个值不能做运算".into())),
    })
}

fn convert(value: Value, to: Num) -> Step_<Value> {
    const ONE: f64 = 4294967296.0;
    Ok(match (value, to) {
        (Value::Int(x), Num::Int { bits, signed, over }) => fit(Some(x), x, bits, signed, over)?,
        (Value::Int(x), Num::Fix) => Value::Fix(i64::try_from(x << 32).map_err(|_| Trouble::Overflow)?),
        (Value::Int(x), Num::F32) => Value::Float(Float(x as f32 as f64)),
        (Value::Int(x), _) => Value::Float(Float(x as f64)),
        // 定点数转整数向零取整。
        (Value::Fix(x), Num::Int { bits, signed, over }) => {
            let whole = (x as i128) / (1i128 << 32);
            fit(Some(whole), whole, bits, signed, over)?
        }
        (Value::Fix(x), Num::Fix) => Value::Fix(x),
        (Value::Fix(x), Num::F32) => Value::Float(Float((x as f64 / ONE) as f32 as f64)),
        (Value::Fix(x), Num::F64) => Value::Float(Float(x as f64 / ONE)),
        (Value::Float(x), Num::Int { bits, signed, over }) => {
            let whole = x.0.trunc() as i128;
            fit(Some(whole), whole, bits, signed, over)?
        }
        (Value::Float(x), Num::Fix) => Value::Fix((x.0 * ONE).round() as i64),
        (Value::Float(x), Num::F32) => Value::Float(Float(x.0 as f32 as f64)),
        (Value::Float(x), Num::F64) => Value::Float(x),
        _ => return Err(Trouble::Internal("这个值不能转成数".into())),
    })
}

/// 以圈为单位的正弦，全部用整数算，所以在哪里结果都一样。
fn sin_turns(turns: i64) -> i64 {
    const HALF_PI: i128 = 6_746_518_852; // π/2，小数部分 32 位
    let fraction = (turns as u64) & 0xffff_ffff;
    let quadrant = fraction >> 30;
    let within = (fraction & 0x3fff_ffff) as i128;
    let within = if quadrant % 2 == 1 { (1 << 30) - within } else { within };
    let x = (within * HALF_PI) >> 30;
    // 泰勒级数取到 x¹¹。
    let square = (x * x) >> 32;
    let (mut term, mut sum) = (x, x);
    for n in [6, 20, 42, 72, 110] {
        term = -((term * square) >> 32) / n;
        sum += term;
    }
    (if quadrant >= 2 { -sum } else { sum }) as i64
}

pub fn fix_to_f64(value: i64) -> f64 {
    value as f64 / 4294967296.0
}

fn format_value(value: &Value, digits: usize) -> String {
    match value {
        Value::Int(x) => x.to_string(),
        Value::Fix(x) => format!("{:.*}", digits, fix_to_f64(*x)),
        Value::Float(x) => format!("{:.*}", digits, x.0),
        Value::Text(text) => text.clone(),
        Value::Bool(value) => value.to_string(),
        other => format!("{other:?}"),
    }
}
