//! 求值器：在执行形的世界模型上直接执行优化形，并与参考执行器做段级差分。
//!
//! 值。字是执行形的 JSON 表示，分支编号写分支名；裸字是 64 位无符号数；位置和不透明值是执行形的
//! 操作数原样。承载一个槽的一列值与执行形操作数之间按槽类型换算：平铺记录按字段名拼接各叶；
//! 和型是分支编号加载荷宽度个裸字（有符号整数符号扩展，无符号整数零扩展，`fix`、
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
//! 比较。两边从同一初态出发逐帧推进，每帧比较结果、故障、余额、出箱、快照、世界和任务。世界按值比较，见证号
//! 和激活号用两张单射表（参考 → 被测）比较：首次配对时登记，再次出现必须一致，冲突即不等；帧回滚
//! 时表一起回滚。任务只在挂起时有内容，比较帧状态里的槽：被测一侧的每个槽参考一侧都要有且相等。

pub mod replay;

use crate::ir::*;
use faux_exec::{
    abi::{Id, Layout, Names, Ty},
    ir::{Op as ExecOp, Program, Site},
    model::{Body, Cell, Fault, Outcome, Place, Projection, Root, World},
    number::{Number, NumericOp, Overflow},
    reference::{
        self, Addresses, Event, ExecutionFault, ExternFn, ExternHandler, FrameEffects, FrameMeter,
        HostRequest, Launch, Operand, Outbox, Segment, Status, Stepped, Stepper, StoredSave, Task,
        addresses, commit_saves,
    },
    snapshot::Snapshots,
};
use serde_json::{Value, json};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt,
    sync::Arc,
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
#[derive(Clone)]
struct Index {
    blocks: BTreeMap<BlockId, usize>,
    resumes: BTreeMap<Site, BlockId>,
    types: Vec<Option<Type>>,
}

/// 求值所需的不变部分：优化形模块、它由之构形的执行形程序、各函数的索引。
#[derive(Clone)]
pub struct Machine<'a> {
    pub module: &'a Module,
    pub program: &'a Program,
    index: Arc<BTreeMap<Id, Index>>,
    region_slots: Arc<BTreeMap<Id, Names<Ty>>>,
    addresses: Arc<Addresses<'a>>,
    empty_externs: Arc<BTreeMap<String, ExternFn>>,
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
    /// 当前执行激活里的内联帧 → 该帧的局部激活号。
    frames: BTreeMap<FrameId, u64>,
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
    /// 已经执行过的检查，按函数和条件累计；故障回滚不撤销计数。
    pub check_counts: BTreeMap<(Id, ValueId), usize>,
    /// 已经执行过的世界读，按函数和位置累计；故障回滚不撤销计数。
    pub load_counts: BTreeMap<(Id, ValueId), usize>,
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

/// 检查已拆出的访问仍用同一份世界模型。前置条件不成立表示优化形错误。
fn access<T>(result: Outcome<T>, function: &str, site: Option<&Site>) -> Result<T, Failure> {
    match result {
        Ok(value) => Ok(value),
        Err(fault) => trap(function, site, format!("访问的前置条件不成立：{fault:?}")),
    }
}

fn place_layout(ty: &Type) -> &Id {
    let Type::Place(_, layout) = ty else {
        unreachable!("{ty:?} 不是位置类型")
    };
    layout
}

fn optional_ty(ty: &Type) -> Ty {
    match ty {
        Type::Word(Scalar::Tag(layout)) => Ty::Value(layout.clone()),
        Type::Opaque(ty @ (Ty::Value(_) | Ty::Maybe(_))) => ty.clone(),
        _ => unreachable!("{ty:?} 不是可选结果"),
    }
}

fn integer(value: &Value) -> i128 {
    value
        .as_i64()
        .map(i128::from)
        .or_else(|| value.as_u64().map(i128::from))
        .unwrap()
}

fn spend(budget: &mut u64, fuel: &mut u64, metered: bool) -> Result<(), Fault> {
    if *budget == 0 {
        return Err(Fault::Abandoned);
    }
    *budget -= 1;
    if metered {
        if *fuel == 0 {
            return Err(Fault::FuelExhausted);
        }
        *fuel -= 1;
    }
    Ok(())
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
                let resumes = function
                    .blocks
                    .iter()
                    .filter_map(|block| match &block.end.term {
                        Term::Yield { state, next }
                        | Term::Call {
                            state: Some(state),
                            next,
                            ..
                        }
                        | Term::Next {
                            state: Some(state),
                            next,
                            ..
                        } => Some((state.resume.clone(), next.block)),
                        _ => None,
                    })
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
                (
                    name.clone(),
                    Index {
                        blocks,
                        resumes,
                        types,
                    },
                )
            })
            .collect();
        let region_slots = program
            .regions
            .keys()
            .map(|id| (id.clone(), slot_types(program, id)))
            .collect();
        Self {
            module,
            program,
            index: Arc::new(index),
            region_slots: Arc::new(region_slots),
            addresses: Arc::new(addresses(program)),
            empty_externs: Arc::new(BTreeMap::new()),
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
            frames: BTreeMap::from([(FrameId(0), activation)]),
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
        self.start_with_owner(None)
    }

    /// 以指定的入口继承归属构造初态：入口区域无静态归属时沿袭该归属。
    pub fn start_with_owner(&self, owner: Option<Id>) -> State {
        let config = &self.program.config;
        State {
            world: World::new(config),
            task: vec![self.activation(&config.entry, 1, owner, false, None, vec![])],
            frame: 0,
            serial: 1,
            check_counts: BTreeMap::new(),
            load_counts: BTreeMap::new(),
            texts: vec![],
        }
    }

    /// 从规范任务恢复求值器状态；调用方负责给出世界、帧号和激活号计数下界。
    pub fn restore(&self, task: &Task, frame: u64, serial: u64) -> Result<State, Failure> {
        if task.session != self.program.config.session || task.schema != "exec.1" {
            return trap(&self.program.config.entry, None, "续体的会话或格式不符");
        }
        if task.segments.is_empty() {
            return trap(&self.program.config.entry, None, "任务已结束");
        }
        let serial = task
            .segments
            .iter()
            .map(|segment| segment.activation)
            .fold(serial, u64::max);
        let mut state = State {
            world: World::default(),
            task: vec![],
            frame,
            serial,
            check_counts: BTreeMap::new(),
            load_counts: BTreeMap::new(),
            texts: vec![],
        };
        for segment in &task.segments {
            let function = self.function(&segment.region);
            let types = &self.region_slots[&segment.region];
            let mut activation = self.activation(
                &segment.region,
                segment.activation,
                segment.owner.clone(),
                segment.layer,
                segment.result.clone(),
                vec![],
            );
            activation.owner = segment.owner.clone();
            if let Some(block) = self.index[&segment.region].resumes.get(&segment.point) {
                let body = &function.blocks[self.index[&segment.region].blocks[block]];
                let region = &self.program.regions[&segment.region];
                let Some(resume) = region
                    .steps
                    .iter()
                    .position(|step| step.site == segment.point)
                else {
                    return trap(&segment.region, Some(&segment.point), "恢复点不在区域里");
                };
                let Some(pc) = resume.checked_sub(1) else {
                    return trap(&segment.region, Some(&segment.point), "恢复点没有前驱");
                };
                let liveness = faux_exec::live::analyze(self.program, region);
                let saved_names = liveness.saved(pc);
                let mut slots = Names::new();
                for name in saved_names {
                    let Some(operand) = segment.slots.get(name) else {
                        return trap(
                            &segment.region,
                            Some(&segment.point),
                            format!("帧状态缺槽 {name}"),
                        );
                    };
                    let Some(ty) = types.get(name) else {
                        return trap(
                            &segment.region,
                            Some(&segment.point),
                            format!("帧状态槽类型未知 {name}"),
                        );
                    };
                    slots.insert(name.clone(), state.encode(self, ty, operand.clone()));
                }
                let params = &region.header.signature.params;
                if segment.window.len() != params.len()
                    || params
                        .iter()
                        .any(|(name, _)| !segment.window.contains_key(name))
                {
                    return trap(&segment.region, Some(&segment.point), "参数窗口不完整");
                }
                let mut window = Names::new();
                for (name, ty) in params {
                    let operand = &segment.window[name];
                    window.insert(name.clone(), state.encode(self, ty, operand.clone()));
                }
                let saved_values = slots.values().flatten().count();
                let window_values = window.values().flatten().count();
                let result_values = match &region.steps[pc].op {
                    ExecOp::Call(result, ..) | ExecOp::Next(result, ..) => {
                        let Some(Ty::Value(layout)) = types.get(result) else {
                            return trap(
                                &segment.region,
                                Some(&segment.point),
                                format!("挂起结果槽类型未知 {result}"),
                            );
                        };
                        self.leaves(layout).len()
                    }
                    _ => 0,
                };
                if saved_values + window_values + result_values != body.params.len() {
                    return trap(
                        &segment.region,
                        Some(&segment.point),
                        format!(
                            "恢复实参数量不符：{saved_values} + {window_values} + {result_values} != {}",
                            body.params.len()
                        ),
                    );
                }
                let mut args = vec![];
                args.extend(slots.values().flatten().cloned());
                args.extend(window.values().flatten().cloned());
                activation.resume = Some(Resume {
                    block: *block,
                    args,
                    saved: Some(Saved {
                        point: segment.point.clone(),
                        slots,
                        window,
                    }),
                });
            } else {
                let region = &self.program.regions[&segment.region];
                if segment.point != region.steps[0].site {
                    return trap(&segment.region, Some(&segment.point), "恢复点没有帧状态");
                }
                let params = &region.header.signature.params;
                if segment.window.len() != params.len()
                    || params
                        .iter()
                        .any(|(name, _)| !segment.window.contains_key(name))
                {
                    return trap(&segment.region, Some(&segment.point), "参数窗口不完整");
                }
                let mut args = vec![];
                for (name, ty) in params {
                    let operand = &segment.window[name];
                    args.extend(state.encode(self, ty, operand.clone()));
                }
                activation.resume = Some(Resume {
                    block: function.blocks[0].id,
                    args,
                    saved: None,
                });
            }
            state.task.push(activation);
        }
        Ok(state)
    }

    /// 布局能否平铺成字：含数组、表或存档票的不能。
    fn flat(&self, layout: &str) -> bool {
        match &self.layouts()[layout] {
            shape @ (Layout::Record(_) | Layout::Sum(_)) => {
                shape.member_types().into_iter().all(|ty| self.flat(ty))
            }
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

    fn frame_activation(&self, frame: FrameId) -> u64 {
        self.top().frames[&frame]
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
            Type::Word(Scalar::Number(Number::Integer { .. })) => integer(value) as u64,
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

    fn data(
        &self,
        machine: &Machine,
        layout: &Id,
        values: &[ValueId],
        site: Option<&Site>,
    ) -> Result<Value, Failure> {
        let Operand::Data(value) =
            self.decode(machine, &Ty::Value(layout.clone()), &self.all(values), site)?
        else {
            unreachable!("值操作数不是数据")
        };
        Ok(value)
    }

    fn optional(&mut self, machine: &Machine, ty: &Ty, value: Option<Value>) -> Vec<Datum> {
        let value = match value {
            Some(value) => json!({"some": value}),
            None if matches!(ty, Ty::Maybe(_)) => Value::Null,
            None => json!({"none": {}}),
        };
        self.encode(machine, ty, Operand::Data(value))
    }

    fn map_key(
        &self,
        machine: &Machine,
        layout: &Id,
        key: ValueId,
        site: Option<&Site>,
    ) -> Result<Projection, Failure> {
        let key = self.word(key, site)?;
        Ok(match &machine.layouts()[layout] {
            Layout::Map(_) => Projection::Key(key.as_i64().unwrap() as i32),
            Layout::RegistryMap(..) => Projection::RegistryKey(key.as_str().unwrap().into()),
            _ => unreachable!("{layout} 不是表"),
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
        self.advance_observed(machine, meter, segment)
            .map(|(status, _)| status)
    }

    fn advance_observed(
        &mut self,
        machine: &Machine,
        meter: &mut FrameMeter,
        segment: u64,
    ) -> Result<(Status, FrameEffects), Failure> {
        self.advance_recorded(machine, meter, segment, &mut None)
    }

    fn advance_recorded(
        &mut self,
        machine: &Machine,
        meter: &mut FrameMeter,
        segment: u64,
        recorder: &mut Option<replay::Recorder>,
    ) -> Result<(Status, FrameEffects), Failure> {
        assert!(!self.task.is_empty(), "任务已结束");
        let checkpoint = self.clone();
        self.frame += 1;
        let mut stepper = Stepper::new(machine.program, meter.budget, meter.fuel, segment)
            .with_context(
                Arc::clone(&machine.addresses),
                vec![],
                vec![],
                vec![],
                Snapshots::default(),
                Arc::clone(&machine.empty_externs),
                None,
            );
        if let Some(recorder) = recorder {
            recorder.begin(
                vec![],
                vec![],
                vec![],
                Snapshots::default(),
                Arc::clone(&machine.empty_externs),
                None,
            );
        }
        let status = (|| {
            if self.frame > 1
                && let Some(id) = &machine.program.config.before_resume
            {
                let pending = std::mem::take(&mut self.task);
                self.serial += 1;
                let system = machine.activation(id, self.serial, None, false, None, vec![]);
                self.task.push(system);
                if let Some(recorder) = recorder {
                    recorder.capture(self, machine, &stepper, replay::EntryKind::Root);
                }
                let status = self.execute_recorded(machine, &mut stepper, recorder)?;
                assert!(matches!(status, Status::Done(_)), "帧首系统不得让出");
                self.task = pending;
                stepper.segment += 1;
            }
            if let Some(recorder) = recorder {
                let kind = if self
                    .task
                    .last()
                    .unwrap()
                    .resume
                    .as_ref()
                    .is_some_and(|resume| resume.saved.is_some())
                {
                    replay::EntryKind::Resume
                } else {
                    replay::EntryKind::Root
                };
                recorder.capture(self, machine, &stepper, kind);
            }
            self.execute_recorded(machine, &mut stepper, recorder)
        })();
        match status {
            Ok(status) => {
                meter.budget = stepper.budget;
                meter.fuel = stepper.fuel;
                Ok((status, stepper.into_effects()))
            }
            Err(failure) => {
                // 计数是要报的量具，回滚状态时不把它一起撤掉。
                let check_counts = std::mem::take(&mut self.check_counts);
                let load_counts = std::mem::take(&mut self.load_counts);
                *self = checkpoint;
                self.check_counts = check_counts;
                self.load_counts = load_counts;
                Err(failure)
            }
        }
    }

    fn execute_recorded(
        &mut self,
        machine: &Machine,
        stepper: &mut Stepper,
        recorder: &mut Option<replay::Recorder>,
    ) -> Result<Status, Failure> {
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
                self.inst(machine, stepper, function, &name, inst, recorder)?;
            }
            if let Some(status) =
                self.end(machine, stepper, function, &name, &block.end, recorder)?
            {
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
        recorder: &mut Option<replay::Recorder>,
    ) -> Result<(Stepped, Names<Operand>), Failure> {
        let region = &function.frames[at.frame.0 as usize].region;
        let types = &machine.region_slots[region];
        let mut slots = Names::new();
        for (slot, values) in &raw.inputs {
            let operand = self.decode(machine, &types[slot], &self.all(values), Some(&at.site))?;
            slots.insert(slot.clone(), operand);
        }
        let callback = if recorder.is_some()
            && let ExecOp::ExternCall(_, name, args, _) = &raw.op
        {
            let values = args
                .iter()
                .map(|arg| match &slots[arg] {
                    Operand::Data(value) => value.clone(),
                    other => unreachable!("外部调用实参不是值：{other:?}"),
                })
                .collect();
            Some((name.clone(), values))
        } else {
            None
        };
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
        if let Some((name, values)) = callback
            && let Some(recorder) = recorder
            && (stepped.is_ok() || matches!(&stepped, Err(fault) if fault.kind == Fault::HostError))
        {
            recorder.callback(&name, values);
        }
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
        let types = &machine.region_slots[region];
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
        recorder: &mut Option<replay::Recorder>,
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
            Literal(region, step, leaf) => {
                vec![Datum::Word(crate::build::literal(machine.program, region, *step, *leaf))]
            }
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
            NarrowI32(a) => {
                let Ok(value) = i32::try_from(integer(&word(self, *a)?)) else {
                    return trap(name, site, "收窄的整数超出 i32 范围");
                };
                vec![Datum::Word(json!(value))]
            }
            IndexInBounds(index, len, inclusive) => {
                let index = integer(&word(self, *index)?);
                let len = integer(&word(self, *len)?);
                vec![Datum::Word(json!(
                    index >= 0 && (index < len || *inclusive && index == len)
                ))]
            }
            Select(test, yes, no) => {
                vec![self.get(if self.flag(*test, site)? { *yes } else { *no })]
            }
            BorrowRead(place) => vec![self.get(*place)],
            PackOptional(values) => {
                let ty = optional_ty(result_ty(0));
                let layout = match &ty {
                    Ty::Maybe(layout) => layout,
                    Ty::Value(layout) => {
                        let Layout::Sum(arms) = &machine.layouts()[layout] else {
                            unreachable!()
                        };
                        &arms["some"]
                    }
                    _ => unreachable!(),
                };
                let value = values
                    .as_ref()
                    .map(|values| self.data(machine, layout, values, site))
                    .transpose()?;
                self.optional(machine, &ty, value)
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
                *self
                    .check_counts
                    .entry((name.to_owned(), *test))
                    .or_default() += 1;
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
            ReadLedger => vec![
                Datum::Word(json!(stepper.budget)),
                Datum::Word(json!(stepper.fuel)),
            ],
            WriteLedger(budget, fuel) => {
                stepper.budget = word(self, *budget)?.as_u64().unwrap();
                stepper.fuel = word(self, *fuel)?.as_u64().unwrap();
                vec![]
            }
            ChargeLocal(class, budget, fuel) => {
                let at = at.unwrap();
                let metered = match class {
                    ChargeClass::Forced | ChargeClass::Owned => true,
                    ChargeClass::Inherited => self.owner(function, at.frame).is_some(),
                };
                let mut budget = word(self, *budget)?.as_u64().unwrap();
                let mut fuel = word(self, *fuel)?.as_u64().unwrap();
                if let Err(kind) = spend(&mut budget, &mut fuel, metered) {
                    return Err(self.fault(stepper, kind, at));
                }
                vec![Datum::Word(json!(budget)), Datum::Word(json!(fuel))]
            }
            // 守卫覆盖的扣减：余额不够说明守卫的上界算错了，按断言失败陷入。
            DebitLocal(class, budget, fuel, _) => {
                let at = at.unwrap();
                let metered = match class {
                    ChargeClass::Forced | ChargeClass::Owned => true,
                    ChargeClass::Inherited => self.owner(function, at.frame).is_some(),
                };
                let mut budget = word(self, *budget)?.as_u64().unwrap();
                let mut fuel = word(self, *fuel)?.as_u64().unwrap();
                if spend(&mut budget, &mut fuel, metered).is_err() {
                    return trap(name, site, "批量预检覆盖的计费余额不足");
                }
                vec![Datum::Word(json!(budget)), Datum::Word(json!(fuel))]
            }
            MeterGuard(budget, owned, inherited) => {
                let count = |state: &Self, value| word(state, value).map(|v| v.as_u64().unwrap());
                let (budget, owned, inherited) = (
                    count(self, *budget)?,
                    count(self, *owned)?,
                    count(self, *inherited)?,
                );
                let metered = self.owner(function, FrameId(0)).is_some();
                let ok = stepper.budget >= budget
                    && owned
                        .checked_add(if metered { inherited } else { 0 })
                        .is_some_and(|fuel| stepper.fuel >= fuel);
                vec![Datum::Word(json!(ok))]
            }
            MeterGuardLocal(limit, owned, inherited, budget, fuel) => {
                let count = |state: &Self, value| word(state, value).map(|v| v.as_u64().unwrap());
                let (limit, owned, inherited, balance_budget, balance_fuel) = (
                    count(self, *limit)?,
                    count(self, *owned)?,
                    count(self, *inherited)?,
                    count(self, *budget)?,
                    count(self, *fuel)?,
                );
                let metered = self.owner(function, FrameId(0)).is_some();
                let ok = balance_budget >= limit
                    && owned
                        .checked_add(if metered { inherited } else { 0 })
                        .is_some_and(|fuel| balance_fuel >= fuel);
                vec![Datum::Word(json!(ok))]
            }
            Resource(resource) => vec![Datum::Operand(Operand::Place(Place {
                root: Root::Resource(resource.clone()),
                path: vec![],
            }))],
            Component(entity, component) => {
                let entity = word(self, *entity)?.as_u64().unwrap();
                let root = access(self.world.component(entity, component), name, site)?;
                vec![Datum::Operand(Operand::Place(Place { root, path: vec![] }))]
            }
            Local(init) => {
                let layout = place_layout(result_ty(0));
                let value = self.data(machine, layout, init, site)?;
                let activation = self.frame_activation(at.unwrap().frame);
                let place = self
                    .world
                    .local(activation, layout, &value, &machine.program.config);
                vec![Datum::Operand(Operand::Place(place))]
            }
            Valid(place) => {
                let place = self.place(*place);
                vec![Datum::Word(json!(self.world.cell(&place).is_ok()))]
            }
            CanTakeLocal(place) => {
                let place = self.place(*place);
                let valid = place.is_whole_local(self.frame_activation(at.unwrap().frame))
                    && self.world.cell(&place).is_ok();
                vec![Datum::Word(json!(valid))]
            }
            EnterInline(frame) => {
                // 展开的下层不建新激活：它的局部属于调用它的那一层的激活。
                let info = &function.frames[frame.0 as usize];
                let activation = if info.layer {
                    self.frame_activation(info.caller.as_ref().unwrap().frame)
                } else {
                    self.serial += 1;
                    self.serial
                };
                self.task
                    .last_mut()
                    .unwrap()
                    .frames
                    .insert(*frame, activation);
                vec![]
            }
            LeaveInline(frame) => {
                let activation = self.task.last_mut().unwrap().frames.remove(frame).unwrap();
                if !function.frames[frame.0 as usize].layer {
                    self.world.leave(activation);
                }
                vec![]
            }
            Len(place) => {
                let place = self.place(*place);
                let cell = access(self.world.cell(&place), name, site)?;
                let len = match cell.body() {
                    Body::Array(items) => items.len(),
                    Body::Map(items) => items.len(),
                    Body::RegistryMap(items) => items.len(),
                    other => unreachable!("求长度的格子不是数组或表：{other:?}"),
                };
                let value = json!(len);
                if !number(result_ty(0)).fits(&value) {
                    return trap(name, site, "容器长度超出结果类型范围");
                }
                vec![Datum::Word(value)]
            }
            Tag(place) => {
                let place = self.place(*place);
                let Body::Sum(tag, _) = access(self.world.cell(&place), name, site)?.body() else {
                    unreachable!("查分支编号的格子不是和型")
                };
                vec![Datum::Word(json!(tag))]
            }
            Installed(entity, component) => {
                let entity = word(self, *entity)?.as_u64().unwrap();
                vec![Datum::Word(json!(
                    self.world.component(entity, component).is_ok()
                ))]
            }
            Alive(entity) => {
                let entity = word(self, *entity)?.as_u64().unwrap();
                vec![Datum::Word(json!(self.world.entities().contains(&entity)))]
            }
            HasKey(map, key) => {
                let key = self.map_key(machine, place_layout(ty(*map)), *key, site)?;
                let place = self.place(*map);
                let exists = access(self.world.has_child(&place, &key), name, site)?;
                vec![Datum::Word(json!(exists))]
            }
            ArrayContains(array, values) => {
                let Layout::Array(item) = &machine.layouts()[place_layout(ty(*array))] else {
                    unreachable!()
                };
                let place = self.place(*array);
                let items = access(self.world.read(&place), name, site)?;
                let item = self.data(machine, item, values, site)?;
                vec![Datum::Word(json!(
                    items.as_array().unwrap().contains(&item)
                ))]
            }
            ProjField(base, _) | ProjCase(base, _) | ProjIndex(base, _) | ProjKey(base, _) => {
                let projection = match &inst.op {
                    ProjField(_, field) => Projection::Field(field.clone()),
                    ProjCase(_, arm) => Projection::Case(arm.clone()),
                    ProjIndex(_, index) => {
                        let Ok(index) = i32::try_from(integer(&word(self, *index)?)) else {
                            return trap(name, site, "投影的下标超出 i32 范围");
                        };
                        Projection::Index(index)
                    }
                    ProjKey(_, key) => {
                        self.map_key(machine, place_layout(ty(*base)), *key, site)?
                    }
                    _ => unreachable!(),
                };
                let parent = self.place(*base);
                let place = access(self.world.project(parent, projection), name, site)?;
                vec![Datum::Operand(Operand::Place(place))]
            }
            Load(place) | TakeLocal(place) => {
                if matches!(inst.op, Load(..)) {
                    *self
                        .load_counts
                        .entry((name.to_owned(), *place))
                        .or_default() += 1;
                }
                let layout = place_layout(ty(*place));
                let place = self.place(*place);
                let value = if matches!(inst.op, TakeLocal(..)) {
                    let activation = self.frame_activation(at.unwrap().frame);
                    self.world.take_local(activation, &place)
                } else {
                    self.world.read(&place)
                };
                let value = access(value, name, site)?;
                self.encode(machine, &Ty::Value(layout.clone()), Operand::Data(value))
            }
            Store(place, values) => {
                let layout = place_layout(ty(*place));
                let value = self.data(machine, layout, values, site)?;
                let place = self.place(*place);
                access(
                    self.world
                        .write(&place, layout, &value, &machine.program.config),
                    name,
                    site,
                )?;
                vec![]
            }
            Push(array, values) | Insert(array, _, values) => {
                let Layout::Array(item) = &machine.layouts()[place_layout(ty(*array))] else {
                    unreachable!()
                };
                let value = self.data(machine, item, values, site)?;
                let place = self.place(*array);
                let cfg = &machine.program.config;
                let result = if let Insert(_, index, _) = &inst.op {
                    let index = word(self, *index)?.as_i64().unwrap() as i32;
                    self.world.resize(&place, index, Some((item, &value)), cfg)
                } else {
                    self.world.push(&place, item, &value, cfg)
                };
                access(result, name, site)?;
                vec![]
            }
            Erase(array, index) => {
                let index = word(self, *index)?.as_i64().unwrap() as i32;
                let place = self.place(*array);
                access(
                    self.world
                        .resize(&place, index, None, &machine.program.config),
                    name,
                    site,
                )?;
                vec![]
            }
            Sort(array) | Clear(array) => {
                let place = self.place(*array);
                access(
                    self.world.reorder(&place, matches!(inst.op, Clear(..))),
                    name,
                    site,
                )?;
                vec![]
            }
            Put(map, key, values) => {
                let layout = place_layout(ty(*map));
                let key = self.map_key(machine, layout, *key, site)?;
                let (Layout::Map(item) | Layout::RegistryMap(_, item)) = &machine.layouts()[layout]
                else {
                    unreachable!()
                };
                let value = self.data(machine, item, values, site)?;
                let place = self.place(*map);
                let cfg = &machine.program.config;
                let result = match key {
                    Projection::Key(key) => self.world.put(&place, key, item, &value, cfg),
                    Projection::RegistryKey(key) => {
                        self.world.put_registry_key(&place, key, item, &value, cfg)
                    }
                    _ => unreachable!(),
                };
                access(result, name, site)?;
                vec![]
            }
            Pop(_) | Remove(..) => {
                let value = match &inst.op {
                    Pop(array) => {
                        let place = self.place(*array);
                        self.world.pop(&place)
                    }
                    Remove(map, key) => {
                        let key = self.map_key(machine, place_layout(ty(*map)), *key, site)?;
                        let place = self.place(*map);
                        match key {
                            Projection::Key(key) => self.world.take_key(&place, key),
                            Projection::RegistryKey(key) => {
                                self.world.take_registry_key(&place, &key)
                            }
                            _ => unreachable!(),
                        }
                    }
                    _ => unreachable!(),
                };
                let value = access(value, name, site)?;
                if let Some((_, ty)) = inst.results.first() {
                    self.optional(machine, &optional_ty(ty), value)
                } else {
                    vec![]
                }
            }
            Attach(entity, component, values) => {
                let entity = word(self, *entity)?.as_u64().unwrap();
                let cfg = &machine.program.config;
                let value = self.data(machine, &cfg.components[component], values, site)?;
                self.world.replace_component(entity, component, &value, cfg);
                vec![]
            }
            Detach(entity, component) => {
                let entity = word(self, *entity)?.as_u64().unwrap();
                self.world.remove_component(entity, component);
                vec![]
            }
            Destroy(entity) => {
                let entity = word(self, *entity)?.as_u64().unwrap();
                self.world.destroy(entity);
                vec![]
            }
            Spawn => {
                let entity = self
                    .world
                    .spawn()
                    .map_err(|kind| self.fault(stepper, kind, at.unwrap()))?;
                vec![Datum::Word(json!(entity))]
            }
            Schedule {
                target,
                args,
                delay,
            } => {
                let params = &machine.program.regions[target].header.signature.params;
                let args: Names<Operand> = params
                    .iter()
                    .map(|(param, ty)| {
                        let operand = self.decode(machine, ty, &self.all(&args[param]), site)?;
                        Ok((param.clone(), operand))
                    })
                    .collect::<Result<_, _>>()?;
                let delay = word(self, *delay)?.as_i64().unwrap() as i32;
                let at = at.unwrap();
                let owner = self.owner(function, at.frame);
                if let Some(recorder) = recorder {
                    stepper
                        .schedule(
                            self.frame - 1,
                            delay,
                            target.clone(),
                            args.clone(),
                            owner.clone(),
                        )
                        .map_err(|kind| self.fault(stepper, kind, at))?;
                    recorder.schedule(self.frame - 1, delay, target.clone(), args, owner);
                } else {
                    stepper
                        .schedule(self.frame - 1, delay, target.clone(), args, owner)
                        .map_err(|kind| self.fault(stepper, kind, at))?;
                }
                vec![]
            }
            Snapshot => {
                let handle = stepper
                    .snapshot(&self.world, self.frame - 1)
                    .map_err(|kind| self.fault(stepper, kind, at.unwrap()))?;
                if let Some(recorder) = recorder {
                    recorder.snapshot(&self.world, self.frame - 1, handle);
                }
                vec![Datum::Word(json!(handle))]
            }
            RawOp { raw, outputs } => {
                let at = at.unwrap();
                let (_, slots) = self.raw(machine, stepper, function, raw, at, recorder)?;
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
        stepper: &Stepper,
        function: &Function,
        at: &At,
        target: &str,
        passed: &Names<Vec<ValueId>>,
        state: &Option<FrameState>,
        next: &Target,
        layer: bool,
        recorder: &mut Option<replay::Recorder>,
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
        if let Some(recorder) = recorder {
            recorder.capture(
                self,
                machine,
                stepper,
                if layer {
                    replay::EntryKind::Layer
                } else {
                    replay::EntryKind::Call
                },
            );
        }
    }

    fn end(
        &mut self,
        machine: &Machine,
        stepper: &mut Stepper,
        function: &Function,
        name: &str,
        end: &Terminator,
        recorder: &mut Option<replay::Recorder>,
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
                self.enter(
                    machine, stepper, function, at, callee, args, state, next, false, recorder,
                );
            }
            Term::Next {
                lower,
                window,
                state,
                next,
            } => {
                let at = end.at.as_ref().unwrap();
                self.enter(
                    machine, stepper, function, at, lower, window, state, next, true, recorder,
                );
            }
            Term::RawTerm {
                raw,
                normal,
                exhausted,
            } => {
                let at = end.at.as_ref().unwrap();
                let (stepped, slots) = self.raw(machine, stepper, function, raw, at, recorder)?;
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

    /// 挂起或待命中的任务换成执行形的段：已挂起取等待处帧状态，刚入队取入口参数窗口。
    pub fn segments(&self, machine: &Machine) -> Result<Vec<Segment>, Failure> {
        self.task
            .iter()
            .map(|activation| {
                let resume = activation.resume.as_ref().expect("没有挂起的激活");
                let types = &machine.region_slots[&activation.function];
                let decode = |values: &Names<Vec<Datum>>| {
                    values
                        .iter()
                        .map(|(name, values)| {
                            let operand = self.decode(machine, &types[name], values, None)?;
                            Ok((name.clone(), operand))
                        })
                        .collect::<Result<Names<Operand>, Failure>>()
                };
                match resume.saved.as_ref() {
                    Some(saved) => Ok(Segment {
                        activation: activation.activation,
                        region: activation.function.clone(),
                        point: saved.point.clone(),
                        result: activation.result.clone(),
                        layer: activation.layer,
                        window: decode(&saved.window)?,
                        slots: decode(&saved.slots)?,
                        owner: activation.owner.clone(),
                    }),
                    None => {
                        let region = &machine.program.regions[&activation.function];
                        let mut rest = resume.args.as_slice();
                        let mut window = Names::new();
                        for (name, ty) in &region.header.signature.params {
                            let width = match ty {
                                Ty::Value(layout) if machine.flat(layout) => {
                                    machine.leaves(layout).len()
                                }
                                _ => 1,
                            };
                            let (head, tail) = rest.split_at(width);
                            rest = tail;
                            window.insert(name.clone(), self.decode(machine, ty, head, None)?);
                        }
                        assert!(rest.is_empty(), "{} 入口实参数量不符", activation.function);
                        Ok(Segment {
                            activation: activation.activation,
                            region: activation.function.clone(),
                            point: region.steps[0].site.clone(),
                            result: activation.result.clone(),
                            layer: activation.layer,
                            slots: window.clone(),
                            window,
                            owner: activation.owner.clone(),
                        })
                    }
                }
            })
            .collect()
    }
}

#[derive(Clone)]
struct EvalTask {
    activations: Vec<Activation>,
    texts: Vec<String>,
}

/// 多段会话求值器，对应 `faux_exec::reference::Session`。
#[derive(Clone)]
pub struct Session<'a> {
    pub machine: Machine<'a>,
    addresses: Arc<Addresses<'a>>,
    pub world: World,
    pub frame: u64,
    pub events: Vec<Event>,
    pub output: Vec<String>,
    pub log: Vec<String>,
    pub overlay: Vec<Value>,
    pub host_requests: Vec<HostRequest>,
    pub saves: Vec<StoredSave>,
    externs: Arc<BTreeMap<String, ExternFn>>,
    extern_handler: Option<ExternHandler>,
    queue: Vec<EvalTask>,
    timers: Vec<(u64, Launch)>,
    snapshots: Snapshots,
    published: Vec<(u64, Event)>,
    serial: u64,
    inputs: Vec<Event>,
    recorder: Option<replay::Recorder>,
}

impl<'a> Session<'a> {
    pub fn new(module: &'a Module, program: &'a Program) -> Result<Self, String> {
        program.check()?;
        Ok(Self {
            machine: Machine::new(module, program),
            addresses: Arc::new(addresses(program)),
            world: World::new(&program.config),
            frame: 0,
            events: vec![],
            output: vec![],
            log: vec![],
            overlay: vec![],
            host_requests: vec![],
            saves: vec![],
            externs: Arc::new(BTreeMap::new()),
            extern_handler: None,
            queue: vec![],
            timers: vec![],
            snapshots: Snapshots::default(),
            published: vec![],
            serial: 0,
            inputs: vec![],
            recorder: None,
        })
    }

    /// 开始截取此后真实执行路径上的区域入口。
    pub fn record_entries(&mut self) {
        self.recorder = Some(replay::Recorder::default());
    }

    /// 取出截取结果，并停止记录。
    pub fn take_recording(&mut self) -> Option<replay::Recording> {
        self.recorder.take().map(replay::Recorder::finish)
    }

    pub fn register_extern(&mut self, name: impl Into<String>, handler: ExternFn) {
        Arc::make_mut(&mut self.externs).insert(name.into(), handler);
    }

    pub fn register_externs(
        &mut self,
        handlers: impl IntoIterator<Item = (impl Into<String>, ExternFn)>,
    ) {
        let map = Arc::make_mut(&mut self.externs);
        for (name, handler) in handlers {
            map.insert(name.into(), handler);
        }
    }

    pub fn set_extern_handler(&mut self, handler: Option<ExternHandler>) {
        self.extern_handler = handler;
    }

    pub fn timers(&self) -> &[(u64, Launch)] {
        &self.timers
    }

    pub fn published(&self) -> &[(u64, Event)] {
        &self.published
    }

    /// 把所有挂起任务转换成执行形 `Task`，供差分核对。
    pub fn tasks(&self) -> Result<Vec<Task>, Failure> {
        self.queue
            .iter()
            .map(|task| self.canonical_task(task))
            .collect()
    }

    fn canonical_task(&self, task: &EvalTask) -> Result<Task, Failure> {
        let state = State {
            world: World::default(),
            task: task.activations.clone(),
            frame: self.frame,
            serial: self.serial,
            check_counts: BTreeMap::new(),
            load_counts: BTreeMap::new(),
            texts: task.texts.clone(),
        };
        Ok(Task {
            session: self.machine.program.config.session.clone(),
            schema: "exec.1".into(),
            segments: state.segments(&self.machine)?,
        })
    }

    /// 保存所有挂起任务，并把它们从队列中取走。
    pub fn save_suspended<T>(
        &mut self,
        mut encode: impl FnMut(&Task) -> Result<T, String>,
    ) -> Result<Vec<T>, String> {
        let saved = self
            .queue
            .iter()
            .map(|task| {
                let canonical = self
                    .canonical_task(task)
                    .map_err(|failure| format!("挂起任务换不回执行形：{failure:?}"))?;
                encode(&canonical)
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.queue.clear();
        Ok(saved)
    }

    /// 从规范任务恢复挂起队列。
    pub fn restore_suspended(&mut self, queue: Vec<Task>) -> Result<(), String> {
        if !self.queue.is_empty() {
            return Err("恢复续体前任务队列必须为空".into());
        }
        let mut restored = Vec::with_capacity(queue.len());
        let mut serial = self.serial;
        for task in queue {
            if task.session != self.machine.program.config.session || task.schema != "exec.1" {
                return Err("续体的会话或格式不符".into());
            }
            let state = self
                .machine
                .restore(&task, self.frame, serial)
                .map_err(|failure| format!("挂起任务换不回优化形：{failure:?}"))?;
            serial = state.serial;
            restored.push(EvalTask {
                activations: state.task,
                texts: state.texts,
            });
        }
        self.serial = serial;
        self.queue = restored;
        Ok(())
    }

    fn launch(&mut self, launch: Launch) -> EvalTask {
        self.serial += 1;
        let params = &self.machine.function(&launch.target).header.signature.params;
        let mut state = State {
            world: World::default(),
            task: vec![],
            frame: 0,
            serial: self.serial,
            check_counts: BTreeMap::new(),
            load_counts: BTreeMap::new(),
            texts: vec![],
        };
        let args = params
            .iter()
            .flat_map(|(param, ty)| state.encode(&self.machine, ty, launch.args[param].clone()))
            .collect();
        EvalTask {
            activations: vec![self.machine.activation(
                &launch.target,
                self.serial,
                launch.owner,
                false,
                None,
                args,
            )],
            texts: state.texts,
        }
    }

    fn run_segment(
        &mut self,
        task: EvalTask,
        position: u64,
        meter: &mut FrameMeter,
        visible: &[Event],
    ) -> Result<(Option<EvalTask>, Outbox), Failure> {
        let mut state = State {
            world: std::mem::take(&mut self.world),
            task: task.activations,
            frame: self.frame + 1,
            serial: self.serial,
            check_counts: BTreeMap::new(),
            load_counts: BTreeMap::new(),
            texts: task.texts,
        };
        let snapshots = self.recorder.as_ref().map(|_| self.snapshots.clone());
        let mut stepper = Stepper::new(self.machine.program, meter.budget, meter.fuel, position)
            .with_context(
                Arc::clone(&self.addresses),
                visible.to_vec(),
                self.inputs.clone(),
                self.timers.clone(),
                std::mem::take(&mut self.snapshots),
                Arc::clone(&self.externs),
                self.extern_handler.clone(),
            );
        if let Some(recorder) = &mut self.recorder {
            recorder.begin(
                visible.to_vec(),
                self.inputs.clone(),
                self.timers.clone(),
                snapshots.unwrap(),
                Arc::clone(&self.externs),
                self.extern_handler.clone(),
            );
            let kind = if state
                .task
                .last()
                .unwrap()
                .resume
                .as_ref()
                .is_some_and(|resume| resume.saved.is_some())
            {
                replay::EntryKind::Resume
            } else {
                replay::EntryKind::Root
            };
            recorder.capture(&state, &self.machine, &stepper, kind);
        }
        let status = state.execute_recorded(&self.machine, &mut stepper, &mut self.recorder);
        self.world = state.world;
        self.serial = state.serial;
        meter.budget = stepper.budget;
        meter.fuel = stepper.fuel;
        let effects = stepper.into_effects();
        self.snapshots = effects.snapshots;
        status.map(|status| {
            (
                (status == Status::Suspended).then_some(EvalTask {
                    activations: state.task,
                    texts: state.texts,
                }),
                effects.outbox,
            )
        })
    }

    pub fn root(
        &mut self,
        target: &str,
        position: u64,
        view: bool,
        mut meter: FrameMeter,
    ) -> Result<Result<(), Failure>, String> {
        if !self
            .machine
            .program
            .regions
            .get(target)
            .is_some_and(|region| region.header.signature.params.is_empty())
        {
            return Err("根入口不存在或需要参数".into());
        }
        let mut pending = self.clone();
        let task = pending.launch(Launch {
            target: target.into(),
            args: Names::new(),
            owner: None,
        });
        let visible = if view {
            pending.events.clone()
        } else {
            vec![]
        };
        let waiting = std::mem::take(&mut pending.timers);
        match pending.run_segment(task, position, &mut meter, &visible) {
            Ok((sleeping, outbox)) => {
                pending.events.extend(outbox.events);
                pending.output.extend(outbox.output);
                if view {
                    pending.overlay.extend(outbox.overlay);
                }
                pending.host_requests.extend(outbox.host_requests);
                commit_saves(
                    pending.frame,
                    &mut pending.log,
                    &mut pending.saves,
                    outbox.saves,
                );
                pending.timers = waiting;
                pending.timers.extend(outbox.timers);
                for launch in outbox.started {
                    let task = pending.launch(launch);
                    pending.queue.push(task);
                }
                pending.queue.extend(sleeping);
                pending.snapshots.clear();
                *self = pending;
                Ok(Ok(()))
            }
            Err(failure) => Ok(Err(failure)),
        }
    }

    pub fn step(
        &mut self,
        systems: &[Id],
        inputs: Vec<Event>,
        mut meter: FrameMeter,
    ) -> Result<Result<u64, Failure>, String> {
        let program = self.machine.program;
        if !systems.iter().all(|id| {
            program
                .regions
                .get(id)
                .is_some_and(|region| region.header.signature.params.is_empty())
        }) {
            return Err("系统入口不存在或需要参数".into());
        }
        if !inputs.iter().all(|input| {
            program.config.layouts.contains_key(&input.layout)
                && faux_exec::check::fits(&input.value, &input.layout, &program.config.layouts)
        }) {
            return Err("外壳输入不合布局".into());
        }
        let mut pending = self.clone();
        pending.inputs = inputs;
        pending.host_requests.clear();
        let (due, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut pending.timers)
            .into_iter()
            .partition(|(due, _)| *due <= pending.frame);
        pending.timers = waiting;
        let mut roots = VecDeque::new();
        roots.extend(due.into_iter().map(|(_, launch)| launch));
        roots.extend(systems.iter().map(|target| Launch {
            target: target.clone(),
            args: Names::new(),
            owner: None,
        }));
        let mut queue = VecDeque::from(std::mem::take(&mut pending.queue));
        let mut published = Vec::new();
        let mut position = 0;
        while let Some(task) = roots
            .pop_front()
            .map(|launch| pending.launch(launch))
            .or_else(|| queue.pop_front())
        {
            let visible = self
                .published
                .iter()
                .filter(|(index, _)| *index >= position)
                .chain(&published)
                .map(|(_, event)| event.clone())
                .collect::<Vec<_>>();
            let (sleeping, outbox) =
                match pending.run_segment(task, position, &mut meter, &visible) {
                    Ok(result) => result,
                    Err(failure) => return Ok(Err(failure)),
                };
            pending.queue.extend(sleeping);
            pending.timers.extend(outbox.timers);
            pending.output.extend(outbox.output);
            pending.host_requests.extend(outbox.host_requests);
            commit_saves(
                pending.frame,
                &mut pending.log,
                &mut pending.saves,
                outbox.saves,
            );
            published.extend(outbox.events.into_iter().map(|event| (position, event)));
            for launch in outbox.started {
                let task = pending.launch(launch);
                queue.push_back(task);
            }
            position += 1;
        }
        pending.events = published.iter().map(|(_, event)| event.clone()).collect();
        pending.overlay.clear();
        pending.published = published;
        pending.frame += 1;
        pending.snapshots.clear();
        *self = pending;
        Ok(Ok(position))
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

    /// 整套会话状态逐项比较：帧号、出箱、日志、存档、定时器、挂起任务和世界。
    pub fn session(
        &mut self,
        reference: &reference::Session,
        tested: &Session,
    ) -> Result<(), String> {
        same(&reference.frame, &tested.frame, "帧号")?;
        same(&reference.events, &tested.events, "事件出箱")?;
        same(&reference.published(), &tested.published(), "发布事件")?;
        same(&reference.output, &tested.output, "输出出箱")?;
        same(&reference.log, &tested.log, "日志")?;
        same(&reference.overlay, &tested.overlay, "表现出箱")?;
        same(&reference.host_requests, &tested.host_requests, "宿主请求")?;
        same(&reference.saves, &tested.saves, "存档请求")?;
        let ref_timers = reference.timers();
        let test_timers = tested.timers();
        same(&ref_timers.len(), &test_timers.len(), "定时动作个数")?;
        for ((d1, l1), (d2, l2)) in ref_timers.iter().zip(test_timers) {
            same(d1, d2, "定时到期帧")?;
            same(&(&l1.target, &l1.owner), &(&l2.target, &l2.owner), "定时目标")?;
            same(
                &l1.args.keys().collect::<Vec<_>>(),
                &l2.args.keys().collect(),
                "定时实参",
            )?;
            for (name, operand) in &l1.args {
                self.operand(operand, &l2.args[name])?;
            }
        }
        let ref_tasks = reference.tasks();
        let test_tasks = tested
            .tasks()
            .map_err(|failure| format!("挂起任务换不回执行形：{failure:?}"))?;
        same(&ref_tasks.len(), &test_tasks.len(), "挂起任务数")?;
        for (a, b) in ref_tasks.iter().zip(&test_tasks) {
            same(&(&a.session, &a.schema), &(&b.session, &b.schema), "任务头")?;
            self.task(&a.segments, &b.segments)?;
        }
        self.world(&reference.world, &tested.world)
    }
}

/// 会话级差分：参考会话和求值器会话从同一程序出发逐帧推进并比较。
pub struct SessionDiffer<'a> {
    pub reference: reference::Session<'a>,
    pub tested: Session<'a>,
    pairing: Pairing,
}

impl<'a> SessionDiffer<'a> {
    pub fn new(program: &'a Program, module: &'a Module) -> Result<Self, String> {
        Ok(Self {
            reference: reference::Session::new(program)?,
            tested: Session::new(module, program)?,
            pairing: Pairing::default(),
        })
    }

    pub fn register_extern(&mut self, name: impl Into<String>, handler: ExternFn) {
        let name = name.into();
        self.reference.register_extern(name.clone(), handler);
        self.tested.register_extern(name, handler);
    }

    pub fn register_externs(
        &mut self,
        handlers: impl IntoIterator<Item = (impl Into<String>, ExternFn)> + Clone,
    ) {
        self.reference.register_externs(handlers.clone());
        self.tested.register_externs(handlers);
    }

    pub fn set_extern_handler(&mut self, handler: Option<ExternHandler>) {
        self.reference.set_extern_handler(handler.clone());
        self.tested.set_extern_handler(handler);
    }

    pub fn root(
        &mut self,
        target: &str,
        position: u64,
        view: bool,
        meter: FrameMeter,
    ) -> Result<Result<(), ExecutionFault>, String> {
        let ref_res = self.reference.root(
            target,
            position,
            view,
            FrameMeter {
                budget: meter.budget,
                fuel: meter.fuel,
            },
        )?;
        let test_res = self.tested.root(target, position, view, meter)?;
        let frame = self.reference.frame;
        match (ref_res, test_res) {
            (_, Err(Failure::Trap(trap))) => Err(format!("第 {frame} 帧根入口 {target} 陷入：{trap}")),
            (Err(a), Err(Failure::Fault(b))) => {
                same(&a, &b, "故障")?;
                self.pairing
                    .clone()
                    .session(&self.reference, &self.tested)
                    .map_err(|err| format!("第 {frame} 帧回滚后的会话：{err}"))?;
                Ok(Err(a))
            }
            (Ok(()), Ok(())) => {
                self.pairing
                    .session(&self.reference, &self.tested)
                    .map_err(|err| format!("第 {frame} 帧根入口 {target}：{err}"))?;
                Ok(Ok(()))
            }
            (a, b) => Err(format!("第 {frame} 帧根入口 {target} 结果不同：参考 {a:?}，被测 {b:?}")),
        }
    }

    pub fn step(
        &mut self,
        systems: &[Id],
        inputs: Vec<Event>,
        meter: FrameMeter,
    ) -> Result<Result<u64, ExecutionFault>, String> {
        let ref_res = self.reference.step(
            systems,
            inputs.clone(),
            FrameMeter {
                budget: meter.budget,
                fuel: meter.fuel,
            },
        )?;
        let test_res = self.tested.step(systems, inputs, meter)?;
        let frame = self.reference.frame;
        match (ref_res, test_res) {
            (_, Err(Failure::Trap(trap))) => Err(format!("第 {frame} 帧陷入：{trap}")),
            (Err(a), Err(Failure::Fault(b))) => {
                same(&a, &b, "故障")?;
                self.pairing
                    .clone()
                    .session(&self.reference, &self.tested)
                    .map_err(|err| format!("第 {frame} 帧回滚后的会话：{err}"))?;
                Ok(Err(a))
            }
            (Ok(a), Ok(b)) => {
                same(&a, &b, "段数")?;
                self.pairing
                    .session(&self.reference, &self.tested)
                    .map_err(|err| format!("第 {frame} 帧会话：{err}"))?;
                Ok(Ok(a))
            }
            (a, b) => Err(format!("第 {frame} 帧结果不同：参考 {a:?}，被测 {b:?}")),
        }
    }

    pub fn views(
        &mut self,
        views: &[Id],
        segments: u64,
        meter: FrameMeter,
    ) -> Result<Vec<Result<(), ExecutionFault>>, String> {
        let mut ref_view = self.reference.clone();
        let mut test_view = self.tested.clone();
        test_view.recorder = None;
        ref_view.frame -= 1;
        test_view.frame -= 1;
        let frame = ref_view.frame;
        let mut results = vec![];
        for (index, id) in views.iter().enumerate() {
            let pos = segments + index as u64;
            let ref_res = ref_view.root(
                id,
                pos,
                true,
                FrameMeter {
                    budget: meter.budget,
                    fuel: meter.fuel,
                },
            )?;
            let test_res = test_view.root(
                id,
                pos,
                true,
                FrameMeter {
                    budget: meter.budget,
                    fuel: meter.fuel,
                },
            )?;
            let res = match (ref_res, test_res) {
                (_, Err(Failure::Trap(trap))) => {
                    return Err(format!("第 {frame} 帧表现 {id} 陷入：{trap}"));
                }
                (Err(a), Err(Failure::Fault(b))) => {
                    same(&a, &b, "表现故障")?;
                    Err(a)
                }
                (Ok(()), Ok(())) => Ok(()),
                (a, b) => {
                    return Err(format!(
                        "第 {frame} 帧表现 {id} 结果不同：参考 {a:?}，被测 {b:?}"
                    ));
                }
            };
            self.pairing
                .clone()
                .session(&ref_view, &test_view)
                .map_err(|err| format!("第 {frame} 帧表现 {id}：{err}"))?;
            results.push(res);
        }
        self.reference.output = ref_view.output;
        self.reference.overlay = ref_view.overlay;
        self.reference.host_requests = ref_view.host_requests;
        self.tested.output = test_view.output;
        self.tested.overlay = test_view.overlay;
        self.tested.host_requests = test_view.host_requests;
        Ok(results)
    }
}

/// 一帧的结果：参考执行器给的状态或故障，以及帧末余额。
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub outcome: Result<Status, ExecutionFault>,
    pub budget: u64,
    pub fuel: u64,
}

/// 借 `Stepper` 推进参考执行器一帧：不构造轨迹字符串且复用地址表，
/// 语义与 `reference::State::advance_observed` 一致。
pub(crate) fn advance_reference(
    state: &mut reference::State,
    machine: &Machine,
    meter: &mut FrameMeter,
    segment: u64,
) -> Result<Result<(Status, FrameEffects), ExecutionFault>, String> {
    let program = machine.program;
    if state.task.session != program.config.session || state.task.schema != "exec.1" {
        return Err("续体的会话或格式不符".into());
    }
    if state.task.segments.is_empty() {
        return Err("任务已结束".into());
    }
    let checkpoint = state.clone();
    state.frame += 1;
    let mut stepper = Stepper::new(program, meter.budget, meter.fuel, segment).with_context(
        Arc::clone(&machine.addresses),
        vec![],
        vec![],
        vec![],
        Snapshots::default(),
        Arc::clone(&machine.empty_externs),
        None,
    );
    let run = |state: &mut reference::State,
               stepper: &mut Stepper|
     -> Result<Status, ExecutionFault> {
        loop {
            match stepper.step(state)? {
                Stepped::Next { .. } => {}
                Stepped::Stop(status) => return Ok(status),
            }
        }
    };
    let status = (|| -> Result<Status, ExecutionFault> {
        if state.frame > 1
            && let Some(id) = &program.config.before_resume
        {
            let pending = std::mem::take(&mut state.task.segments);
            state.serial += 1;
            let region = &program.regions[id];
            state.task.segments.push(Segment {
                activation: state.serial,
                region: id.clone(),
                point: region.steps[0].site.clone(),
                result: None,
                layer: false,
                slots: Names::new(),
                window: Names::new(),
                owner: region.header.owner.clone(),
            });
            let status = run(state, &mut stepper)?;
            assert!(matches!(status, Status::Done(_)), "帧首系统不得让出");
            state.task.segments = pending;
            stepper.segment += 1;
        }
        run(state, &mut stepper)
    })();
    match status {
        Ok(status) => {
            if status == Status::Suspended {
                let bytes = serde_json::to_vec(&state.task).unwrap();
                state.task = serde_json::from_slice(&bytes).unwrap();
            }
            meter.budget = stepper.budget;
            meter.fuel = stepper.fuel;
            Ok(Ok((status, stepper.into_effects())))
        }
        Err(fault) => {
            *state = checkpoint;
            Ok(Err(fault))
        }
    }
}

/// 段级差分：参考执行器和求值器从同一初态出发，逐帧推进并比较。
#[derive(Clone)]
pub struct Differ<'a> {
    program: &'a Program,
    pub(crate) machine: Machine<'a>,
    pub reference: reference::State,
    pub tested: State,
    pairing: Pairing,
    recorder: Option<replay::Recorder>,
}

impl<'a> Differ<'a> {
    pub fn new(program: &'a Program, module: &'a Module) -> Result<Self, String> {
        Self::new_with_owner(program, module, None)
    }

    /// 以指定的入口继承归属初始化差分器：入口区域无静态归属时沿袭该归属，
    /// 对应入口计量开（`Some`）与关（`None`）两种模式。
    pub fn new_with_owner(
        program: &'a Program,
        module: &'a Module,
        owner: Option<Id>,
    ) -> Result<Self, String> {
        let mut reference = program.start()?;
        if let Some(segment) = reference.task.segments.first_mut()
            && segment.owner.is_none()
        {
            segment.owner = owner.clone();
        }
        let machine = Machine::new(module, program);
        let tested = machine.start_with_owner(owner);
        Ok(Self {
            program,
            reference,
            tested,
            machine,
            pairing: Pairing::default(),
            recorder: None,
        })
    }

    /// 开始截取此后真实执行路径上的区域入口。
    pub fn record_entries(&mut self) {
        self.recorder = Some(replay::Recorder::default());
    }

    /// 取出截取结果，并停止记录。
    pub fn take_recording(&mut self) -> Option<replay::Recording> {
        self.recorder.take().map(replay::Recorder::finish)
    }

    /// 两边各推进一帧，给定这一帧的预算和燃料。一致时返回这一帧的结果，不一致时说明哪里不同。
    pub fn advance(&mut self, budget: u64, fuel: u64) -> Result<Frame, String> {
        let mut meter = FrameMeter { budget, fuel };
        let reference = advance_reference(&mut self.reference, &self.machine, &mut meter, 0)?;
        let mut other = FrameMeter { budget, fuel };
        let tested = self
            .tested
            .advance_recorded(&self.machine, &mut other, 0, &mut self.recorder);
        let frame = self.reference.frame;
        match (reference, tested) {
            (_, Err(Failure::Trap(trap))) => Err(format!("第 {frame} 帧陷入：{trap}")),
            (Err(a), Err(Failure::Fault(b))) => {
                same(&a, &b, "故障")?;
                same(
                    &(meter.budget, meter.fuel, self.reference.frame),
                    &(other.budget, other.fuel, self.tested.frame),
                    "回滚后的余额与帧号",
                )?;
                self.pairing
                    .clone()
                    .world(&self.reference.world, &self.tested.world)
                    .map_err(|err| format!("第 {frame} 帧回滚后的世界：{err}"))?;
                Ok(Frame {
                    outcome: Err(a),
                    budget: meter.budget,
                    fuel: meter.fuel,
                })
            }
            (Ok((a, effects)), Ok((b, tested_effects))) => {
                same(&a, &b, "段的结果")?;
                same(&effects, &tested_effects, "出箱与快照")?;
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
