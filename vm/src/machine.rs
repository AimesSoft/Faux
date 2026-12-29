use crate::code::*;
use faux_exec::external::{Call as ExternalCall, TypedHandler, by_name};
use crate::runtime::World;
use faux_exec::{
    abi::{Layout, QueryAccess, Ty},
    ir::Site,
    model::{Fault, Outcome},
    reference::{Operand, Segment, Status, Task},
    resume::Saved,
};
use faux_runtime::{Place, Root, Step as Projection};
use serde_json::{Value, json};
mod compact;
mod hot;
mod flat_leaf;
mod mixed;
#[cfg(feature = "portable")]
mod portable;
#[cfg(feature = "portable")]
pub(crate) mod whole;
pub use mixed::*;
mod numeric;
mod opt;
mod simulation;
pub use simulation::Simulation;
use std::rc::Rc;
use std::sync::Arc;

/// 通用强类型宿主请求（无返回值外部函数未注册同步回调时产生，零 JSON 分配）。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HostRequest {
    pub call: String,
    pub args: Vec<faux_runtime::Value>,
    /// 产生本次请求的执行形。泛型外调以调用点的实例化参数为准。
    #[serde(default)]
    pub params: Arc<[String]>,
    /// 早期请求缺少结果布局。只有签名唯一时才能从程序补全。
    #[serde(default)]
    pub result: std::borrow::Cow<'static, str>,
}

impl HostRequest {
    pub fn new(
        call: String,
        args: Vec<faux_runtime::Value>,
        params: Arc<[String]>,
        result: &str,
    ) -> Self {
        // 常见的无返回值通知不需要为结果布局分配字符串。
        let result = match result {
            "unit" => std::borrow::Cow::Borrowed("unit"),
            other => std::borrow::Cow::Owned(other.to_owned()),
        };
        Self { call, args, params, result }
    }
}

/// 通用同步外部函数回调（按全限定函数名分发，返回 `None` 表示未拦截）。
pub type ExternHandler = Arc<
    dyn Fn(&str, &[faux_runtime::Value]) -> Option<Result<faux_runtime::Value, String>>
        + Send
        + Sync,
>;

/// 表现域交给外壳的一项输出。最密的涂色保留原值，要规范形式时才由 [`Overlay::value`] 拼 JSON。
#[derive(Clone, Debug)]
pub enum Overlay {
    /// 层名（文本）、格下标、颜色三个分量。
    FillCell { layer: Rc<Value>, index: u32, color: [f64; 3] },
    /// 已是规范形式的其他输出。
    Call(Value),
}

impl Overlay {
    /// 规范形式，与参考执行器的出箱逐字段相同；不是有限数的分量写 0。
    pub fn value(&self) -> Value {
        match self {
            Self::FillCell { layer, index, color } => {
                let color = color.map(|value| Value::from(if value.is_finite() { value } else { 0.0 }));
                json!({"call": faux_exec::ir::OVERLAY_FILL_CELL, "args": [layer, index, color]})
            }
            Self::Call(value) => value.clone(),
        }
    }
}

impl serde::Serialize for Overlay {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.value().serialize(serializer)
    }
}

impl PartialEq<Value> for Overlay {
    fn eq(&self, other: &Value) -> bool {
        match self {
            Self::Call(value) => value == other,
            fill => fill.value() == *other,
        }
    }
}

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
    Shared(Rc<Value>),
    /// 平铺成字的记录或和型；要 JSON 时才换，换过的留着。
    Flat(Rc<Flat>),
    Pair(u64, Rc<[String; 2]>),
    WidePair([i64; 2], Rc<[String; 2]>),
    MaybeEntity(Option<u64>),
    Location(Place),
    FieldLocation(Root, Rc<hot::FieldLocation>),
    Cursor(crate::runtime::Rows),
    Entities(crate::runtime::Entities),
    ArrayCursor(Place, i32),
    FrozenCursor(Rc<[Value]>, usize),
    /// 一批共用行里的一行，内容是记录或和型。
    Row(Rc<[Value]>, u32),
    Block(usize),
    Offset(usize, usize),
}
struct Flat {
    words: Box<[u64]>,
    shape: Rc<crate::opt::Shape>,
    value: std::cell::OnceCell<Value>,
}
impl Flat {
    fn value(&self) -> &Value { self.value.get_or_init(|| opt::plain_value(&self.shape, &self.words)) }
}
impl Slot {
    fn materialized(&self) -> std::borrow::Cow<'_, Place> {
        match self {
            Self::FieldLocation(root, plan) => std::borrow::Cow::Owned(Place { root: *root, path: vec![(Projection::Field(plan.field), (0, 0))] }),
            slot => std::borrow::Cow::Borrowed(slot.place()),
        }
    }
    fn overlaps(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::FieldLocation(root, left), Self::FieldLocation(second, right)) => root == second && left.field == right.field,
            (Self::FieldLocation(root, plan), Self::Location(place)) | (Self::Location(place), Self::FieldLocation(root, plan)) => {
                *root == place.root && (place.path.is_empty() || place.path.first() == Some(&(Projection::Field(plan.field), (0, 0))))
            }
            _ => self.place().overlaps(other.place()),
        }
    }
    fn bytes(&self) -> u64 {
        match self {
            Self::Cell(_) | Self::Pair(..) => 8,
            Self::WidePair(..) => 16,
            Self::MaybeEntity(Some(_)) => 8,
            Self::Object(value) => crate::runtime::payload(value),
            Self::Shared(_) | Self::Flat(_) => 0,
            _ => 0,
        }
    }
    fn data(value: Value, ty: &Ty) -> Self {
        match ty {
            Ty::Value(key) if key == "i32" => Self::Cell(value.as_i64().unwrap() as u64),
            Ty::Value(key) if key == "bool" => Self::Cell(value.as_bool().unwrap() as u64),
            _ => Self::object(value),
        }
    }
    fn object(value: Value) -> Self {
        match value {
            Value::Array(_) | Value::Object(_) | Value::String(_) => Self::Shared(Rc::new(value)),
            _ => Self::Object(value),
        }
    }
    fn borrowed(&self) -> Option<&Value> {
        match self {
            Self::Shared(value) => Some(value),
            Self::Flat(flat) => Some(flat.value()),
            Self::Row(rows, index) => Some(&rows[*index as usize]),
            Self::Object(value) => Some(value),
            _ => None,
        }
    }
    fn value(&self, ty: &Ty) -> Value {
        match self {
            Self::Pair(bits, keys) => json!({&keys[0]: *bits as i32, &keys[1]: (*bits >> 32) as i32}),
            Self::WidePair(words, keys) => json!({&keys[0]: words[0], &keys[1]: words[1]}),
            Self::MaybeEntity(Some(entity)) => json!({"some":entity}),
            Self::MaybeEntity(None) => json!({"none":{}}),
            Self::Cell(bits) if matches!(ty,Ty::Value(key) if key=="bool") => Value::from(*bits != 0),
            Self::Cell(bits) => Value::from(*bits as i32),
            Self::Object(value) => value.clone(),
            Self::Shared(value) => value.as_ref().clone(),
            Self::Flat(flat) => flat.value().clone(),
            Self::Row(rows, index) => rows[*index as usize].clone(),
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
    owner: Option<usize>,
    result: Option<Reg>,
    layer: bool,
    window: Option<Rc<Vec<Slot>>>,
    regs: Registers,
    blocks: Vec<Vec<u64>>,
    native: Option<mixed::NativeState>,
}
impl Frame {
    fn new(
        code: &Code,
        func: usize,
        activation: u64,
        owner: Option<usize>,
        result: Option<Reg>,
        layer: bool,
        window: Vec<Slot>,
    ) -> Self {
        let func_decl = &code.funcs[func];
        let original = (func_decl.lower.is_some() || func_decl.suspendable)
            .then(|| Rc::new(window.clone()));
        let regs = Registers::new(&code.funcs[func], window, Banks::default());
        Self {
            func,
            pc: 0,
            activation,
            owner: code.funcs[func].owner.as_ref().map(|_| func).or(owner),
            result,
            layer,
            window: original,
            regs,
            blocks: vec![],
            native: None,
        }
    }

    fn to_segment(&self, code: &Code, world: &World, parent: Option<(&Function, usize)>) -> Segment {
        let func = &code.funcs[self.func];
        if func.optimized {
            return self.optimized_segment(code, world, parent);
        }
        let window: faux_exec::abi::Names<Operand> = if self.pc == 0 {
            (0..func.params)
                .map(|reg| {
                    (
                        func.names[reg].clone(),
                        canonical_operand(&self.regs.get(reg), &func.types[reg], &code.cfg, world),
                    )
                })
                .collect()
        } else {
            self.window
                .as_ref()
                .expect("可挂起帧必须保留入口窗口")
                .iter()
                .enumerate()
                .map(|(reg, slot)| {
                    (
                        func.names[reg].clone(),
                        canonical_operand(slot, &func.types[reg], &code.cfg, world),
                    )
                })
                .collect()
        };
        let slots = if self.pc == 0 {
            window.clone()
        } else {
            func.resume_slots[self.pc]
                .iter()
                .map(|name| {
                    let reg = register(func, name);
                    (
                        name.clone(),
                        canonical_operand(&self.regs.get(reg), &func.types[reg], &code.cfg, world),
                    )
                })
                .collect()
        };
        Segment {
            activation: self.activation,
            region: func.name.clone(),
            point: func.sites[self.pc].clone(),
            result: self.result.map(|reg| result_name(parent, reg)),
            layer: self.layer,
            window,
            slots,
            owner: self.owner.and_then(|func| code.funcs[func].owner.clone()),
        }
    }

    /// 优化函数的帧换成规范段：恢复点、活槽和参数窗口都按恢复表取。
    fn optimized_segment(&self, code: &Code, world: &World, parent: Option<(&Function, usize)>) -> Segment {
        let func = &code.funcs[self.func];
        let resume = func.resume.iter().find(|resume| resume.pc == self.pc).expect("挂起后继不在恢复表里");
        let params = || (0..func.params).map(|reg| {
            (func.names[reg].clone(), canonical_operand(&self.regs.get(reg), &func.types[reg], &code.cfg, world))
        }).collect::<faux_exec::abi::Names<Operand>>();
        let window = if self.pc == 0 {
            params()
        } else {
            self.window
                .as_ref()
                .expect("可挂起帧必须保留入口窗口")
                .iter()
                .enumerate()
                .map(|(reg, slot)| (func.names[reg].clone(), canonical_operand(slot, &func.types[reg], &code.cfg, world)))
                .collect()
        };
        let slots = if self.pc == 0 {
            window.clone()
        } else {
            resume.slots.iter().map(|carried| (carried.name.clone(), carried_operand(carried, &self.regs, &code.cfg, world))).collect()
        };
        Segment {
            activation: self.activation,
            region: func.name.clone(),
            point: resume.point.clone(),
            result: self.result.map(|reg| result_name(parent, reg)),
            layer: self.layer,
            window,
            slots,
            owner: self.owner.and_then(|func| code.funcs[func].owner.clone()),
        }
    }

    /// 规范段恢复成优化函数的帧：按恢复点找到挂起后继，活槽和窗口写回承载它们的寄存器。
    fn optimized_frame(code: &Code, world: &mut World, segment: Segment, parent: Option<(&Function, usize)>,
        func_index: usize) -> Result<Self, String>
    {
        let func = &code.funcs[func_index];
        let resume = func.resume.iter().find(|resume| resume.point == segment.point).ok_or("逻辑恢复点不存在")?;
        let mut args = vec![Slot::Empty; func.params];
        for (reg, name) in func.names[..func.params].iter().enumerate() {
            let operand = segment.window.get(name).ok_or("规范帧缺少参数窗口")?;
            args[reg] = restore_slot(operand.clone(), &func.types[reg], world, &code.cfg)?;
        }
        let result = segment.result.as_deref().map(|name| result_register(parent, name)).transpose()?;
        let owner = segment
            .owner
            .map(|owner| {
                code.funcs
                    .iter()
                    .position(|func| func.owner.as_deref() == Some(owner.as_str()))
                    .ok_or("续体的计量归属不存在")
            })
            .transpose()?;
        let mut frame = Self::new(code, func_index, segment.activation, owner, result, segment.layer, args);
        frame.pc = resume.pc;
        if resume.pc != 0 {
            for carried in &resume.slots {
                let operand = segment.slots.get(&carried.name).ok_or("规范帧缺少活槽")?;
                restore_carried(carried, operand.clone(), &mut frame.regs, world, &code.cfg)?;
            }
            for carried in &resume.window {
                let operand = segment.window.get(&carried.name).ok_or("规范帧缺少参数窗口")?;
                restore_carried(carried, operand.clone(), &mut frame.regs, world, &code.cfg)?;
            }
        }
        Ok(frame)
    }

    fn from_segment(
        code: &Code,
        world: &mut World,
        segment: Segment,
        parent: Option<(&Function, usize)>,
    ) -> Result<Self, String> {
        let func_index = code
            .funcs
            .iter()
            .position(|func| func.name == segment.region)
            .ok_or("续体的区域不存在")?;
        let func = &code.funcs[func_index];
        if func.optimized {
            return Self::optimized_frame(code, world, segment, parent, func_index);
        }
        let parent_frame = parent;
        let pc = func
            .sites
            .iter()
            .position(|site| *site == segment.point)
            .ok_or("逻辑恢复点不存在")?;
        if pc != 0 && !func.resume_points[pc] {
            return Err("逻辑恢复点不是挂起后继".into());
        }
        if pc != 0 {
            for name in &func.resume_slots[pc] {
                if !segment.slots.contains_key(name) {
                    return Err("规范帧缺少活槽".into());
                }
            }
        }
        let mut args = vec![Slot::Empty; func.params];
        for (reg, name) in func.names[..func.params].iter().enumerate() {
            let operand = segment.window.get(name).ok_or("规范帧缺少参数窗口")?;
            args[reg] = restore_slot(operand.clone(), &func.types[reg], world, &code.cfg)?;
        }
        let result = segment
            .result
            .as_deref()
            .map(|name| result_register(parent_frame, name))
            .transpose()?;
        let owner = segment
            .owner
            .map(|owner| {
                code.funcs
                    .iter()
                    .position(|func| func.owner.as_deref() == Some(owner.as_str()))
                    .ok_or("续体的计量归属不存在")
            })
            .transpose()?;
        let mut frame = Self::new(
            code,
            func_index,
            segment.activation,
            owner,
            result,
            segment.layer,
            args,
        );
        frame.pc = pc;
        for (name, operand) in segment.slots {
            let reg = func
                .names
                .iter()
                .position(|slot| slot == &name)
                .ok_or("规范帧槽不存在")?;
            frame.regs.set(reg, restore_slot(operand, &func.types[reg], world, &code.cfg)?);
        }
        Ok(frame)
    }
}

/// 共用的常量值放进寄存器：成块的值不复制。
fn shared_row(value: Rc<Value>, ty: &Ty) -> Slot {
    match &*value {
        Value::Array(_) | Value::Object(_) | Value::String(_) => Slot::Shared(value),
        value => Slot::data(value.clone(), ty),
    }
}

/// 子帧的挂起结果在调用者里的槽名：优化的调用者按它挂起后继的恢复表取。
fn result_name(parent: Option<(&Function, usize)>, reg: Reg) -> String {
    let (parent, pc) = parent.expect("非根帧必须属于调用者");
    if parent.optimized {
        let resume = parent.resume.iter().find(|resume| resume.pc == pc).expect("挂起后继不在恢复表里");
        let (name, target) = resume.result.as_ref().expect("挂起后继没有调用结果");
        debug_assert_eq!(*target, reg);
        name.clone()
    } else {
        parent.names[reg].clone()
    }
}

/// 规范段的结果槽名换成调用者里接收返回值的寄存器。
fn result_register(parent: Option<(&Function, usize)>, name: &str) -> Result<Reg, String> {
    let (parent, pc) = parent.ok_or("根帧不能有挂起结果")?;
    if parent.optimized {
        let resume = parent.resume.iter().find(|resume| resume.pc == pc).ok_or("挂起后继不在恢复表里")?;
        match &resume.result {
            Some((slot, reg)) if slot == name => Ok(*reg),
            _ => Err("挂起结果槽不存在".into()),
        }
    } else {
        parent.names.iter().position(|slot| slot == name).ok_or_else(|| "挂起结果槽不存在".into())
    }
}

/// 恢复表里一个槽的规范操作数：平铺的叶拼回执行形的值。
fn carried_operand(carried: &crate::opt::Carried, regs: &Registers, cfg: &faux_exec::ir::Config, world: &World) -> Operand {
    match &carried.shape {
        None => canonical_operand(&regs.get(carried.regs[0]), &carried.ty, cfg, world),
        Some(shape) => Operand::Data(opt::pack(shape, regs, &mut carried.regs.iter(), world)),
    }
}

fn restore_carried(carried: &crate::opt::Carried, operand: Operand, regs: &mut Registers, world: &mut World, cfg: &faux_exec::ir::Config) -> Result<(), String> {
    match &carried.shape {
        None => {
            let slot = restore_slot(operand, &carried.ty, world, cfg)?;
            regs.set(carried.regs[0], slot);
        }
        Some(shape) => {
            let Operand::Data(value) = operand else { return Err("规范帧槽类型不符".into()) };
            opt::unpack(shape, &value, regs, &mut carried.regs.iter(), world);
        }
    }
    Ok(())
}

fn register(func: &Function, name: &str) -> Reg {
    func.names.iter().position(|slot| slot == name).expect("规范帧槽不存在")
}

fn canonical_operand(slot: &Slot, ty: &Ty, cfg: &faux_exec::ir::Config, world: &World) -> Operand {
    match ty {
        Ty::Value(_) | Ty::Maybe(_) => Operand::Data(slot.value(ty)),
        Ty::Inout(_) | Ty::ReadOnly(_) => {
            Operand::Place(world.canonical_place(&slot.materialized(), cfg))
        }
        Ty::Cursor(_) => {
            let Slot::Cursor(rows) = slot else { unreachable!() };
            Operand::Cursor { candidates: rows.candidates().into_iter().map(|root| world.canonical_root(root)).collect(), index: rows.next }
        }
        Ty::EntityCursor(_) => {
            let Slot::Entities(rows) = slot else { unreachable!() };
            Operand::EntityCursor {
                candidates: rows.candidates().into_iter().map(|(entity, roots)| {
                    (entity, roots.into_iter().map(|root| world.canonical_root(root)).collect())
                }).collect(),
                index: rows.first,
            }
        }
        Ty::QueryCursor(_, _) => {
            let Slot::Entities(rows) = slot else { unreachable!() };
            Operand::QueryCursor {
                candidates: rows.candidates().into_iter().map(|(entity, roots)| {
                    (entity, roots.into_iter().map(|root| world.canonical_root(root)).collect())
                }).collect(),
                first: rows.first,
                second: rows.second,
            }
        }
        Ty::InputCursor(_) | Ty::FrozenCursor(_) => {
            let Slot::FrozenCursor(items, index) = slot else { unreachable!() };
            Operand::InputCursor { items: items.to_vec(), index: *index }
        }
        Ty::ArrayCursor(_, _) => {
            let Slot::ArrayCursor(place, index) = slot else { unreachable!() };
            Operand::ArrayCursor {
                place: world.canonical_place(place, cfg),
                index: usize::try_from(*index).expect("数组游标下标不能为负"),
            }
        }
    }
}

fn restore_slot(
    operand: Operand,
    ty: &Ty,
    world: &mut World,
    cfg: &faux_exec::ir::Config,
) -> Result<Slot, String> {
    match (ty, operand) {
        (Ty::Value(_) | Ty::Maybe(_), Operand::Data(value)) => Ok(Slot::data(value, ty)),
        (Ty::Inout(_) | Ty::ReadOnly(_), Operand::Place(place)) => {
            Ok(Slot::Location(world.runtime_place(&place, cfg)))
        }
        (Ty::Cursor(_), Operand::Cursor { candidates, index }) => {
            Ok(Slot::Cursor(world.restore_cursor(candidates, index)))
        }
        (Ty::EntityCursor(keys), Operand::EntityCursor { candidates, index }) => {
            let terms = keys.iter().cloned().map(|key| (key, QueryAccess::Read)).collect::<Vec<_>>();
            Ok(Slot::Entities(world.restore_entities(&terms, candidates, index, index + 1)))
        }
        (Ty::QueryCursor(terms, _), Operand::QueryCursor { candidates, first, second }) => {
            Ok(Slot::Entities(world.restore_entities(terms, candidates, first, second)))
        }
        (Ty::InputCursor(_) | Ty::FrozenCursor(_), Operand::InputCursor { items, index }) => {
            Ok(Slot::FrozenCursor(items.into(), index))
        }
        (Ty::ArrayCursor(_, _), Operand::ArrayCursor { place, index }) => Ok(Slot::ArrayCursor(
            world.runtime_place(&place, cfg),
            i32::try_from(index).map_err(|_| "数组游标下标溢出")?,
        )),
        _ => Err("规范帧槽类型不符".into()),
    }
}
/// 进程内挂起的一个激活：只留继续执行还要用的寄存器，位置仍是运行时位置。
#[derive(Clone)]
struct Parked {
    func: usize,
    pc: usize,
    activation: u64,
    owner: Option<usize>,
    result: Option<Reg>,
    layer: bool,
    window: Option<Rc<Vec<Slot>>>,
    slots: Vec<(Reg, Slot)>,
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
#[derive(Clone, Default)]
struct Stack {
    head: Option<Frozen>,
    frames: Vec<Frame>,
}
impl Stack {
    #[cfg(feature = "portable")]
    fn has_suspendable(&self, code: &Code) -> bool {
        let frozen = self.head.as_ref().map(|head| {
            let mut head = Some(head);
            std::iter::from_fn(move || {
                let current = head?;
                head = current.chunk.parent.as_ref();
                Some(current)
            })
        });
        self.frames
            .iter()
            .map(|frame| frame.func)
            .chain(
                frozen
                    .into_iter()
                    .flatten()
                    .flat_map(|frozen| &frozen.chunk.frames[..frozen.len])
                    .map(|frame| frame.func),
            )
            .any(|func| code.funcs[func].suspendable)
    }

    fn max_activation(&self) -> u64 {
        let frozen = self.head.as_ref().map(|head| {
            let mut head = Some(head);
            std::iter::from_fn(move || {
                let current = head?;
                head = current.chunk.parent.as_ref();
                Some(current)
            })
        });
        self.frames
            .iter()
            .map(|frame| frame.activation)
            .chain(
                frozen
                    .into_iter()
                    .flatten()
                    .flat_map(|frozen| &frozen.chunk.frames[..frozen.len])
                    .map(|frame| frame.activation),
            )
            .max()
            .unwrap_or(0)
    }

    /// 全部激活，根在前。
    fn all(&self) -> Vec<&Frame> {
        let mut frames = vec![self.frames.as_slice()];
        let mut head = self.head.as_ref();
        while let Some(frozen) = head {
            frames.push(&frozen.chunk.frames[..frozen.len]);
            head = frozen.chunk.parent.as_ref();
        }
        frames.into_iter().rev().flatten().collect()
    }
    fn has_native(&self) -> bool {
        self.frames.iter().any(|frame| frame.native.is_some())
            || self.head.as_ref().is_some_and(|head| {
                let mut head = Some(head);
                std::iter::from_fn(|| {
                    let current = head?;
                    head = current.chunk.parent.as_ref();
                    Some(current)
                })
                .any(|frozen| {
                    frozen.chunk.frames[..frozen.len]
                        .iter()
                        .any(|frame| frame.native.is_some())
                })
            })
    }

    #[inline]
    fn last_mut(&mut self) -> Option<&mut Frame> {
        if self.frames.is_empty() { self.thaw()?; }
        self.frames.last_mut()
    }
    #[cold]
    fn thaw(&mut self) -> Option<()> {
            let top = self.head.as_mut()?;
            if top.len == top.chunk.frames.len() && Rc::strong_count(&top.chunk) == 1 {
                let top = self.head.take().unwrap();
                let chunk = Rc::try_unwrap(top.chunk).ok().unwrap();
                self.head = chunk.parent;
                self.frames = chunk.frames;
                return Some(());
            }
            top.len -= 1;
            let frame = &top.chunk.frames[top.len];
            let source = match &frame.regs.storage {
                RegisterStorage::Active(_) => Frozen { chunk: top.chunk.clone(), len: top.len + 1 },
                RegisterStorage::Borrowed(source) => source.clone(),
            };
            self.frames.push(Frame {
                func: frame.func, pc: frame.pc, activation: frame.activation, owner: frame.owner,
                result: frame.result, layer: frame.layer, window: frame.window.clone(),
                blocks: frame.blocks.clone(), regs: Registers { layout: frame.regs.layout.clone(), storage: RegisterStorage::Borrowed(source), copied: frame.regs.copied, query_places: vec![] },
                native: frame.native.clone(),
            });
            if top.len == 0 {
                self.head = top.chunk.parent.clone()
            }
        Some(())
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
#[derive(Clone, Default)]
struct Banks {
    words: Vec<u64>,
    live: Vec<u64>,
    side: Vec<Slot>,
    /// 紧凑映像绑定的组件；只在帧内有效，每次用之前都先绑定，不进续体。
    bounds: Vec<faux_runtime::BoundComponent>,
}
impl WordLayout {
    fn decode(self, bits: u64) -> Slot {
        match self {
            Self::Int | Self::Bool => Slot::Cell(bits),
            Self::BoolObject => Slot::Object(Value::from(bits != 0)),
            Self::Signed32 => Slot::Object(Value::from(bits as i32)),
            Self::Signed => Slot::Object(Value::from(bits as i64)),
            Self::Unsigned => Slot::Object(Value::from(bits)),
        }
    }

    fn encode(self, value: Value) -> u64 {
        match self {
            Self::Bool | Self::BoolObject => value.as_bool().unwrap() as u64,
            Self::Int | Self::Signed32 | Self::Signed => value.as_i64().unwrap() as u64,
            Self::Unsigned => value.as_u64().unwrap(),
        }
    }
}
impl Banks {
    #[inline]
    fn write_word(&mut self, index: usize, bits: u64) {
        self.words[index] = bits;
        self.live[index / 64] |= 1 << (index % 64);
    }
}
#[derive(Clone)]
enum RegisterStorage { Active(Banks), Borrowed(Frozen) }
#[derive(Clone)]
struct Registers {
    layout: Rc<RegisterLayout>,
    storage: RegisterStorage,
    copied: u64,
    query_places: Vec<(Reg, faux_runtime::BoundComponent, Option<Rc<hot::FieldLocation>>)>,
}
impl Registers {
    fn new(func: &Function, args: Vec<Slot>, banks: Banks) -> Self {
        let mut regs = Self { layout: func.registers.clone(), storage: RegisterStorage::Active(banks), copied: 0, query_places: vec![] };
        regs.reset(func);
        for (reg, value) in args.into_iter().enumerate() { regs.set(reg, value); }
        regs
    }
    fn reset(&mut self, func: &Function) {
        self.query_places.clear();
        // 优化代码的初始化由装载时的流检查保证，紧凑映像写字寄存器时不记，这里直接算全有值。
        let live = if func.optimized { !0 } else { 0 };
        if Rc::ptr_eq(&self.layout, &func.registers)
            && let RegisterStorage::Active(banks) = &mut self.storage
            && banks.words.len() == func.registers.words
            && banks.side.len() == func.registers.sides
        {
            banks.live.fill(live);
            banks.side.fill_with(|| Slot::Empty);
            self.copied = 0;
            return;
        }
        self.layout = func.registers.clone();
        let banks = self.active();
        banks.words.resize(func.registers.words, 0);
        banks.live.clear();
        banks.live.resize(func.registers.words.div_ceil(64), live);
        banks.side.clear();
        banks.side.resize(func.registers.sides, Slot::Empty);
        self.copied = 0;
    }
    fn bind_query_place(&mut self, reg: Reg, bound: faux_runtime::BoundComponent, field: Option<Rc<hot::FieldLocation>>) {
        if let Some(entry) = self.query_places.iter_mut().find(|(slot, ..)| *slot == reg) {
            *entry = (reg, bound, field);
        } else {
            self.query_places.push((reg, bound, field));
        }
    }
    fn query_place(&self, reg: Reg) -> Option<(faux_runtime::BoundComponent, Option<&hot::FieldLocation>)> {
        let (_, bound, field) = self.query_places.iter().find(|(slot, ..)| *slot == reg)?;
        if let Slot::FieldLocation(root, current) = self.side(reg)
            && *root == bound.root()
            && field.as_ref().is_some_and(|plan| Rc::ptr_eq(plan, current))
        {
            return Some((*bound, Some(current)));
        }
        let Slot::Location(place) = self.side(reg) else { return None };
        if place.root != bound.root() { return None; }
        match (field.as_deref(), place.path.as_slice()) {
            (None, []) => Some((*bound, None)),
            (Some(plan), [(Projection::Field(field), (0, 0))]) if *field == plan.field => Some((*bound, Some(plan))),
            _ => None,
        }
    }
    #[inline]
    fn banks(&self) -> &Banks {
        match &self.storage {
            RegisterStorage::Active(banks) => banks,
            RegisterStorage::Borrowed(source) => source.chunk.frames[source.len - 1].regs.banks(),
        }
    }
    #[inline]
    fn active(&mut self) -> &mut Banks {
        if let RegisterStorage::Borrowed(_) = self.storage { self.detach(); }
        let RegisterStorage::Active(banks) = &mut self.storage else { unreachable!() };
        banks
    }
    fn len(&self) -> usize { self.layout.entries.len() }
    #[inline]
    fn get(&self, reg: Reg) -> std::borrow::Cow<'_, Slot> {
        let banks = self.banks();
        match self.layout.entries[reg] {
            Register::Word(index, layout) => std::borrow::Cow::Owned(if banks.live[index / 64] & (1 << (index % 64)) != 0 {
                layout.decode(banks.words[index])
            } else { Slot::Empty }),
            Register::Side(index) => std::borrow::Cow::Borrowed(&banks.side[index]),
        }
    }
    #[inline]
    fn side(&self, reg: Reg) -> &Slot {
        let Register::Side(index) = self.layout.entries[reg] else { unreachable!() };
        &self.banks().side[index]
    }
    #[inline]
    fn side_mut(&mut self, reg: Reg) -> &mut Slot {
        let Register::Side(index) = self.layout.entries[reg] else { unreachable!() };
        &mut self.active().side[index]
    }
    #[inline]
    fn projection_slots(&mut self, dst: Reg, src: Reg) -> Option<(&Slot, &mut Place)> {
        let Register::Side(output) = self.layout.entries[dst] else { unreachable!() };
        let Register::Side(input) = self.layout.entries[src] else { unreachable!() };
        if output == input || !matches!(&self.banks().side[output], Slot::Location(_)) {
            return None;
        }
        let slots = &mut self.active().side;
        let (parent, target) = if input < output {
            let (before, after) = slots.split_at_mut(output);
            (&before[input], &mut after[0])
        } else {
            let (before, after) = slots.split_at_mut(input);
            (&after[0], &mut before[output])
        };
        let Slot::Location(target) = target else { unreachable!() };
        Some((parent, target))
    }
    #[inline]
    fn borrowed(&self, reg: Reg) -> Option<&Value> {
        match self.layout.entries[reg] {
            Register::Word(..) => None,
            Register::Side(index) => self.banks().side[index].borrowed(),
        }
    }
    #[inline]
    fn value(&self, reg: Reg, ty: &Ty) -> Value {
        let banks = self.banks();
        match self.layout.entries[reg] {
            Register::Word(index, layout) => {
                assert!(banks.live[index / 64] & (1 << (index % 64)) != 0, "读取未赋值的值槽");
                let bits = banks.words[index];
                match layout {
                    WordLayout::Bool | WordLayout::BoolObject => Value::from(bits != 0),
                    WordLayout::Int | WordLayout::Signed32 => Value::from(bits as i32),
                    WordLayout::Signed => Value::from(bits as i64),
                    WordLayout::Unsigned => Value::from(bits),
                }
            }
            Register::Side(index) => banks.side[index].value(ty),
        }
    }
    #[inline]
    fn word(&self, reg: Reg) -> u64 {
        match self.layout.entries[reg] {
            Register::Word(index, _) => {
                let banks = self.banks();
                debug_assert!(banks.live[index / 64] & (1 << (index % 64)) != 0);
                banks.words[index]
            }
            Register::Side(_) => unreachable!(),
        }
    }
    #[inline]
    fn integer(&self, reg: Reg) -> i32 {
        self.word(reg) as i32
    }
    #[inline]
    fn set_word(&mut self, reg: Reg, bits: u64) {
        let Register::Word(index, _) = self.layout.entries[reg] else { unreachable!() };
        self.active().write_word(index, bits);
    }
    #[inline]
    fn is_word(&self, reg: Reg) -> bool {
        matches!(self.layout.entries[reg], Register::Word(..))
    }
    #[inline]
    fn set(&mut self, reg: Reg, value: Slot) {
        match self.layout.entries[reg] {
            Register::Word(index, layout) => {
                let banks = self.active();
                let bit = 1 << (index % 64);
                let bits = match value {
                    Slot::Cell(word) => word,
                    Slot::Object(value) => layout.encode(value),
                    Slot::Empty => { banks.live[index / 64] &= !bit; return; }
                    _ => unreachable!(),
                };
                banks.write_word(index, bits);
            }
            Register::Side(index) => self.active().side[index] = value,
        }
    }
    fn take(&mut self, reg: Reg) -> Slot {
        match self.layout.entries[reg] {
            Register::Word(..) => {
                let value = self.get(reg).into_owned();
                self.set(reg, Slot::Empty);
                value
            }
            Register::Side(_) => std::mem::replace(self.side_mut(reg), Slot::Empty),
        }
    }
    #[cold]
    fn detach(&mut self) {
        let banks = self.banks().clone();
        self.copied += banks.live.iter().map(|bits| u64::from(bits.count_ones()) * 8).sum::<u64>()
            + banks.side.iter().map(Slot::bytes).sum::<u64>();
        self.storage = RegisterStorage::Active(banks);
    }
}
impl Code {
    fn suspend(&self, stack: Stack, world: &World) -> Saved {
        self.save(self.segments(&stack, world))
    }
    fn segments(&self, stack: &Stack, world: &World) -> Vec<Segment> {
        let mut segments = Vec::new();
        let frames = stack.all();
        for (index, frame) in frames.iter().enumerate() {
            let parent = index.checked_sub(1).map(|parent| (&self.funcs[frames[parent].func], frames[parent].pc));
            segments.push(frame.to_segment(self, world, parent));
        }
        segments
    }
    fn save(&self, segments: Vec<Segment>) -> Saved {
        Saved::from_task(
            Task {
                session: self.cfg.session.clone(),
                schema: "exec.1".into(),
                segments,
            },
            &self.schemas,
        )
        .expect("规范帧必须属于当前会话")
    }
    /// 挂起的激活继续执行时还要用的寄存器。
    fn kept(&self, frame: &Frame) -> Vec<Reg> {
        let func = &self.funcs[frame.func];
        if frame.pc == 0 {
            (0..func.params).collect()
        } else if func.optimized {
            let resume = func.resume.iter().find(|resume| resume.pc == frame.pc).expect("挂起后继不在恢复表里");
            resume.slots.iter().chain(&resume.window).flat_map(|carried| carried.regs.iter().copied()).collect()
        } else {
            func.resume_slots[frame.pc].iter().map(|name| register(func, name)).collect()
        }
    }
    /// 挂起并收回续体里已经取不到的局部。`stack` 须是任务的全部激活，没有原生帧。
    fn park(&self, stack: &Stack, world: &mut World) -> Vec<Parked> {
        let parked: Vec<Parked> = stack.all().into_iter().map(|frame| {
            let slots = self.kept(frame).into_iter().map(|reg| (reg, match frame.regs.get(reg).into_owned() {
                slot @ Slot::FieldLocation(..) => Slot::Location(slot.materialized().into_owned()),
                slot => slot,
            })).collect();
            Parked { func: frame.func, pc: frame.pc, activation: frame.activation, owner: frame.owner,
                result: frame.result, layer: frame.layer, window: frame.window.clone(), slots }
        }).collect();
        let live: Vec<u64> = parked.iter().flat_map(|frame| {
            frame.slots.iter().map(|(_, slot)| slot).chain(frame.window.iter().flat_map(|window| window.iter()))
        }).filter_map(|slot| match slot {
            Slot::Location(Place { root: Root::Local(identity, _), .. })
            | Slot::FieldLocation(Root::Local(identity, _), _)
            | Slot::ArrayCursor(Place { root: Root::Local(identity, _), .. }, _) => Some(*identity),
            _ => None,
        }).collect();
        for frame in &parked { world.retain_locals(frame.activation, &live); }
        parked
    }
    fn resume(&self, saved: Saved, world: &mut World) -> Result<Stack, String> {
        self.resume_into(saved, world, Vec::new())
    }
    fn resume_into(&self, saved: Saved, world: &mut World, mut frames: Vec<Frame>) -> Result<Stack, String> {
        let task = saved.restore_with(&self.cfg.session, &self.schemas)?;
        frames.reserve(task.segments.len());
        for (index, segment) in task.segments.into_iter().enumerate() {
            let parent = index.checked_sub(1).map(|parent| (&self.funcs[frames[parent].func], frames[parent].pc));
            frames.push(Frame::from_segment(self, world, segment, parent)?);
        }
        Ok(Stack { head: None, frames })
    }
}
/// 按布局分组，组内保持到达次序。各处都按布局取输入，不看不同布局之间的次序。
fn group_inputs(inputs: Vec<faux_exec::reference::Event>) -> Vec<(String, Rc<[Value]>)> {
    let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
    for faux_exec::reference::Event { layout, value } in inputs {
        match groups.iter_mut().find(|(name, _)| *name == layout) {
            Some((_, values)) => values.push(value),
            None => groups.push((layout, vec![value])),
        }
    }
    groups.into_iter().map(|(layout, values)| (layout, values.into())).collect()
}
fn inputs_of(inputs: &[(String, Rc<[Value]>)], layout: &str) -> Rc<[Value]> {
    inputs.iter().find(|(name, _)| name == layout).map_or_else(|| [].into(), |(_, values)| values.clone())
}
struct Driver<'a> {
    routes: Option<mixed::Routes>,
    mixed_identity: Option<Rc<()>>,
    // 程序入口随会话复用。位置、任务和查询跟随当前世界，读档后失效。
    mixed_world_id: Option<std::sync::Arc<()>>,
    mixed_commit: Option<Rc<std::cell::Cell<bool>>>,
    #[cfg(feature = "portable")]
    portable: Vec<portable::VerifiedImage>,
    #[cfg(feature = "portable")]
    whole: whole::Host<'a>,
    whole_entries: u64,
    portable_entries: u64,
    portable_steps: u64,
    hot: hot::Engine,
    code: &'a Code,
    fits: crate::fits::Fits,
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
    batch_payload: BatchPayload,
    started: Vec<Stack>,
    ready: std::collections::VecDeque<Stack>,
    suspended: Vec<Stack>,
    /// 同一函数只留一个空闲帧。按编号找到它，不在恢复深调用栈时反复扫描。
    task_frame_index: Vec<Option<usize>>,
    task_frames: Vec<Frame>,
    /// 原生入口的帧用的空寄存器组。
    bare: Registers,
    call_slots: Vec<Banks>,
    argument_slots: Vec<Slot>,
    task_stacks: Vec<Vec<Frame>>,
    /// 本帧输入，按布局分组，组内保持到达次序。
    inputs: Vec<(String, Rc<[Value]>)>,
    visible_events: Option<Vec<faux_exec::reference::Event>>,
    publish_events: bool,
    event_pending: bool,
    launches: Vec<(Option<u64>, Launch)>,
    launch_windows: Vec<Vec<Slot>>,
    effects: Vec<Effect>,
    snapshots: Vec<crate::save::SaveData>,
    save_meta: crate::save::SaveMeta,
    // 编码错误只影响实际拍照，不能丢掉该项或阻止业务定时动作继续执行。
    active_timers: Vec<Result<crate::save::SavedTimer, String>>,
    dropped_tasks: usize,
    extern_handler: Option<TypedHandler<faux_runtime::Value>>,
}
enum Effect {
    Print(String),
    Save(String, String, Option<Box<crate::save::SaveData>>),
    Overlay(Overlay),
    HostRequest(HostRequest),
}
enum SegmentExit {
    Returned(Slot, usize, Reg),
    Native(Value),
    Suspended,
}
impl SegmentExit {
    fn value(self, code: &Code) -> Value {
        match self {
            Self::Returned(slot, func, src) => slot.value(&code.funcs[func].types[src]),
            Self::Native(value) => value,
            Self::Suspended => unreachable!(),
        }
    }

    fn integer(self, code: &Code) -> i32 {
        match self {
            Self::Returned(Slot::Cell(bits), func, src)
                if matches!(&code.funcs[func].types[src], Ty::Value(layout) if layout == "i32") => bits as i32,
            Self::Returned(Slot::Object(value), ..) | Self::Native(value) => {
                value.as_i64().expect("吞吐批次要求整数结果") as i32
            }
            _ => panic!("吞吐批次要求整数结果"),
        }
    }
}

/// 批次累计的传输量。安装分项包含写入计划缓冲及交给世界的字节；绑定分项
/// 单独计元数据，不计入旧的逻辑载荷总数。平铺页撤销不是逻辑载荷。
#[derive(Default, serde::Serialize)]
pub struct BatchPayload {
    pub slots: u64,
    pub install: u64,
    pub world: u64,
    pub query_bound_entities: u64,
    pub query_bound_roots: u64,
    pub flat_undo: u64,
}
#[derive(Clone)]
struct Launch {
    target: usize,
    owner: Option<usize>,
    args: Vec<Slot>,
}
pub(crate) struct DirectCall {
    target: usize,
    words: Vec<(usize, usize)>,
    sides: Vec<(usize, usize)>,
    exclusive: Vec<usize>,
    live: Box<[u64]>,
}
impl DirectCall {
    fn link(code: &Code, caller: &Function, op: &Ins) -> Option<Self> {
        let Ins::Enter { target, layer: false, args, .. } = op else { return None };
        let callee = &code.funcs[*target];
        // 可挂起的被调者要保留入口窗口（挂起时存进规范帧），不走直接调用。
        if callee.lower.is_some() || callee.suspendable { return None; }
        let mut plan = Self { target: *target, words: vec![], sides: vec![], exclusive: vec![],
            live: vec![if callee.optimized { !0 } else { 0 }; callee.registers.words.div_ceil(64)].into_boxed_slice() };
        for &(arg, src) in args {
            match (callee.registers.entries[arg], caller.registers.entries[src]) {
                (Register::Word(dst, _), Register::Word(src, _)) => {
                    plan.words.push((dst, src));
                    plan.live[dst / 64] |= 1 << (dst % 64);
                }
                (Register::Side(dst), Register::Side(src)) => {
                    plan.sides.push((dst, src));
                    if matches!(callee.types[arg], Ty::Inout(_)) { plan.exclusive.push(src); }
                }
                _ => return None,
            }
        }
        Some(plan)
    }

    #[inline(never)]
    fn enter(&self, callee: &Function, regs: &Registers, owner: Option<usize>, dst: Reg, phase: &mut u32,
        budget: &mut u64, fuel: &mut u64, serial: &mut u64, pool: &mut Vec<Banks>, copied: &mut u64) -> Outcome<Frame> {
        let source = regs.banks();
        for (index, &slot) in self.exclusive.iter().enumerate() {
            if self.exclusive[..index].iter().any(|&other| source.side[slot].overlaps(&source.side[other])) {
                return Err(Fault::OverlappingInout);
            }
        }
        *phase = 1;
        *budget = budget.checked_sub(1).ok_or(Fault::Abandoned)?;
        if owner.is_some() {
            *fuel = fuel.checked_sub(1).ok_or(Fault::FuelExhausted)?;
        }
        *serial += 1;
        let mut target = pool.pop().unwrap_or_default();
        target.words.resize(callee.registers.words, 0);
        target.live.resize(self.live.len(), 0);
        target.live.copy_from_slice(&self.live);
        target.side.resize(callee.registers.sides, Slot::Empty);
        for &(dst, src) in &self.words { target.words[dst] = source.words[src]; }
        *copied += self.words.len() as u64 * 8;
        for &(dst, src) in &self.sides {
            let value = &source.side[src];
            *copied += value.bytes();
            target.side[dst] = value.clone();
        }
        let child = Registers { layout: callee.registers.clone(), storage: RegisterStorage::Active(target), copied: 0, query_places: vec![] };
        Ok(Frame { func: self.target, pc: 0, activation: *serial,
            owner: callee.owner.as_ref().map(|_| self.target).or(owner), result: Some(dst),
            layer: false, window: None, regs: child, blocks: vec![], native: None })
    }
}
impl Code {
    pub(crate) fn link_direct_calls(&mut self) {
        self.direct_calls = self.funcs.iter().map(|func| {
            func.ops.iter().map(|op| DirectCall::link(self, func, op)).collect()
        }).collect();
    }
}
impl Driver<'_> {
    fn encode_launch_timer(
        &self,
        due_frame: u64,
        launch: &Launch,
    ) -> Result<crate::save::SavedTimer, String> {
        let func = &self.code.funcs[launch.target];
        let mut args = Vec::with_capacity(launch.args.len());
        for (idx, slot) in launch.args.iter().enumerate() {
            let ty = &func.types[idx];
            let Ty::Value(layout_name) = ty else {
                return Err(format!("定时函数 `{}` 的第 {idx} 个参数不是值类型", func.name));
            };
            let json_val = slot.value(ty);
            let rt_val = self.world.pack_value(&json_val, &self.code.cfg, layout_name);
            args.push(crate::save::encode_rt_value(
                &self.code.cfg,
                self.world.runtime_ids(),
                layout_name,
                &rt_val,
                &self.save_meta,
            )?);
        }
        Ok(crate::save::SavedTimer {
            due_frame,
            func: crate::save::to_dot_name(&func.name),
            args,
            metered: launch.owner.is_some(),
        })
    }

    fn capture_snapshot(&mut self) -> Result<u64, String> {
        let mut timers = self.active_timers.iter().cloned().collect::<Result<Vec<_>, _>>()?;
        for (due, launch) in &self.launches {
            if let Some(due_frame) = due {
                timers.push(self.encode_launch_timer(*due_frame, launch)?);
            }
        }
        let save = crate::save::capture_world_with_dropped(
            self.code,
            &self.world,
            self.frame.saturating_sub(1),
            &timers,
            self.dropped_tasks,
            &self.save_meta,
        )?;
        let handle = self.snapshots.len() as u64;
        self.snapshots.push(save);
        Ok(handle)
    }

    fn take_snapshot(&mut self, handle: u64) -> Option<crate::save::SaveData> {
        self.snapshots.get(handle as usize).cloned()
    }

    fn resolve_call(&self, target: usize, owner: Option<usize>) -> (usize, Option<mixed::NativeState>) {
        self.routes.as_ref().map_or((target, None), |routes| routes.resolve(target, owner.is_some()))
    }
    fn start_task(
        &mut self,
        target: usize,
        owner: Option<usize>,
        args: Option<(&[(Reg, Reg)], &Registers)>,
    ) -> Stack {
        self.serial += 1;
        let mut frame = self.reuse_frame(target, self.serial, owner, false);
        let slots = &mut frame.regs;
        if let Some((args, regs)) = args {
            for &(arg, src) in args {
                if frame.window.is_none() && regs.is_word(src) && slots.is_word(arg) {
                    slots.set_word(arg, regs.word(src));
                    self.copied += 8;
                    continue;
                }
                let value = regs.get(src);
                let bytes = value.bytes();
                if let Some(window) = &mut frame.window {
                    self.copied += bytes;
                    Rc::make_mut(window)[arg] = value.as_ref().clone();
                }
                self.copied += bytes;
                slots.set(arg, value.into_owned());
            }
        }
        self.stack_with(frame)
    }
    fn reuse_frame(&mut self, target: usize, activation: u64, owner: Option<usize>, layer: bool) -> Frame {
        let func = &self.code.funcs[target];
        let mut frame = if let Some(index) = self.task_frame_index[target].take() {
            let frame = self.task_frames.swap_remove(index);
            if let Some(moved) = self.task_frames.get(index) {
                self.task_frame_index[moved.func] = Some(index);
            }
            frame
        } else {
            Frame::new(self.code, target, activation, None, None, layer, vec![])
        };
        frame.func = target;
        frame.pc = 0;
        frame.activation = activation;
        frame.owner = func.owner.as_ref().map(|_| target).or(owner);
        frame.result = None;
        frame.layer = layer;
        frame.regs.copied = 0;
        frame.blocks.clear();
        frame.native = None;
        if func.lower.is_none() && !func.suspendable {
            frame.window = None;
        } else {
            Rc::make_mut(frame.window.get_or_insert_with(Default::default)).resize(func.params, Slot::Empty);
        }
        frame.regs.reset(func);
        frame
    }
    // 取消挂起子树或从同一续体重试时，可能归还没有从池里取过的帧。
    fn recycle_frame(&mut self, mut frame: Frame) {
        let RegisterStorage::Active(banks) = &mut frame.regs.storage else { return };
        if self.task_frame_index[frame.func].is_some() { return; }
        // 只留容量。参数窗口可能与停放的续体共享，不能清空续体里的值。
        banks.side.clear();
        frame.regs.query_places.clear();
        frame.blocks.clear();
        if let Some(window) = &mut frame.window {
            if let Some(slots) = Rc::get_mut(window) {
                slots.clear();
            } else {
                frame.window = None;
            }
        }
        self.task_frame_index[frame.func] = Some(self.task_frames.len());
        self.task_frames.push(frame);
    }
    /// 任务在混合会话里挂起。游标的候选按世界当时的索引取，跨帧须换成规范形。
    fn sleep(&mut self, mut stack: Stack) -> mixed::VmStack {
        if stack.has_native() { return mixed::VmStack::Runtime(stack); }
        let parked = self.code.park(&stack, &mut self.world);
        let cursor = |slot: &Slot| matches!(slot, Slot::Cursor(_) | Slot::Entities(_));
        if parked.iter().any(|frame| frame.slots.iter().any(|(_, slot)| cursor(slot))) {
            return mixed::VmStack::Canonical(self.code.suspend(stack, &self.world));
        }
        for frame in stack.frames.drain(..) { self.recycle_frame(frame); }
        self.task_stacks.push(stack.frames);
        mixed::VmStack::Parked(parked.into())
    }
    fn unpark(&mut self, parked: &[Parked]) -> Stack {
        let mut frames = self.task_stacks.pop().unwrap_or_default();
        for saved in parked {
            let mut frame = self.reuse_frame(saved.func, saved.activation, saved.owner, saved.layer);
            frame.pc = saved.pc;
            frame.result = saved.result;
            frame.window = saved.window.clone();
            for (reg, slot) in &saved.slots { frame.regs.set(*reg, slot.clone()); }
            frames.push(frame);
        }
        Stack { head: None, frames }
    }
    fn stack_with(&mut self, frame: Frame) -> Stack {
        let mut frames = self.task_stacks.pop().unwrap_or_default();
        frames.push(frame);
        Stack {head: None, frames}
    }
    fn launch(&mut self, mut launch: Launch) -> Stack {
        self.serial += 1;
        let mut frame = self.reuse_frame(launch.target, self.serial, launch.owner, false);
        if let Some(window) = &mut frame.window {
            Rc::make_mut(window).clone_from(&launch.args);
        }
        for (reg, value) in launch.args.drain(..).enumerate() { frame.regs.set(reg, value); }
        Self::recycle_launch_window(&mut self.launch_windows, launch.args);
        self.stack_with(frame)
    }
    /// 没有参数的原生入口：帧只登记激活，不备寄存器。
    fn launch_native(&mut self, target: usize, native: mixed::NativeState) -> Stack {
        self.serial += 1;
        let frame = Frame { func: target, pc: 0, activation: self.serial,
            owner: self.code.funcs[target].owner.as_ref().map(|_| target), result: None, layer: false, window: None,
            regs: self.bare.clone(), blocks: vec![], native: Some(native) };
        self.stack_with(frame)
    }
    fn launch_borrowed(&mut self, target: usize, launch: &Launch) -> Stack {
        self.serial += 1;
        let mut frame = self.reuse_frame(target, self.serial, launch.owner, false);
        if let Some(window) = &mut frame.window {
            Rc::make_mut(window).clone_from(&launch.args);
        }
        for (reg, value) in launch.args.iter().enumerate() { frame.regs.set(reg, value.clone()); }
        self.stack_with(frame)
    }
    fn recycle_launch_window(pool: &mut Vec<Vec<Slot>>, mut window: Vec<Slot>) {
        if window.capacity() != 0 {
            window.clear();
            pool.push(window);
        }
    }
    fn recycle_launches(&mut self) {
        for (_, launch) in self.launches.drain(..) {
            Self::recycle_launch_window(&mut self.launch_windows, launch.args);
        }
    }
    fn unit<const TRACE: bool, const FAST: bool>(&mut self) -> Result<SegmentExit, Failure> {
        let mut waiting = Vec::<Saved>::new();
        loop {
            let status = self.advance::<TRACE, FAST>(&mut waiting)?;
            if let Some(result) = status {
                return Ok(result);
            }
        }
    }
    fn advance<const TRACE: bool, const FAST: bool>(
        &mut self,
        waiting: &mut Vec<Saved>,
    ) -> Result<Option<SegmentExit>, Failure> {
        let serial = self.serial;
        let mut next = vec![];
        self.frame += 1;
        self.segment = 0;
        self.budget = self.code.cfg.budget;
        self.fuel = self.code.cfg.fuel;
        self.world.begin();
        let mut last = None;
        let mut ready = std::mem::take(&mut self.ready);
        let result = (|| {
            if let Some(func) = if waiting.is_empty() && self.suspended.is_empty() {
                Some(self.code.root)
            } else {
                self.code.before
            } {
                let stack = if FAST && !TRACE {
                    self.start_task(func, None, None)
                } else {
                    self.launch(Launch { target: func, owner: None, args: vec![] })
                };
                ready.push_back(stack);
            }
            if TRACE {
                let restored = waiting
                    .iter()
                    .cloned()
                    .map(|saved| self.code.resume(saved, &mut self.world).unwrap())
                    .collect::<Vec<_>>();
                if let Some(activation) = restored.iter().map(Stack::max_activation).max() {
                    self.serial = self.serial.max(activation);
                }
                ready.extend(restored);
            } else {
                ready.extend(self.suspended.drain(..));
            }
            while let Some(mut task) = ready.pop_front() {
                let status = self.execute::<TRACE, FAST>(&mut task)?;
                if !self.started.is_empty() {
                    ready.extend(self.started.drain(..));
                }
                if matches!(status, SegmentExit::Suspended) {
                    if TRACE {
                        next.push(self.code.suspend(task, &self.world));
                    } else {
                        self.suspended.push(task);
                    }
                } else {
                    last = Some(status);
                    if FAST && !TRACE && task.frames.capacity() != 0 {
                        self.task_stacks.push(task.frames);
                    }
                }
                self.segment += 1;
            }
            Ok(())
        })();
        ready.clear();
        self.ready = ready;
        if let Err(failure) = result {
            self.world.rollback();
            self.started.clear();
            self.suspended.clear();
            self.effects.clear();
            self.snapshots.clear();
            if TRACE {
                self.trace.push(format!("rollback {}", self.frame));
            }
            self.serial = serial;
            self.frame -= 1;
            return Err(failure);
        }
        if !TRACE {
            self.batch_payload.flat_undo += self.world.native_read().flat_undo_bytes() as u64;
        }
        self.world.commit(!next.is_empty() || !self.suspended.is_empty());
        self.snapshots.clear();
        if TRACE {
            self.trace.push(format!("commit {}", self.frame));
        }
        *waiting = next;
        if waiting.is_empty() && self.suspended.is_empty() {
            Ok(Some(last.unwrap()))
        } else {
            Ok(None)
        }
    }
    fn execute<const TRACE: bool, const FAST: bool>(
        &mut self,
        stack: &mut Stack,
    ) -> Result<SegmentExit, Failure> {
        let previous = crate::count::switch(crate::count::Owner::Vm);
        let result = self.execute_stack::<TRACE, FAST>(stack);
        crate::count::flush(self.count);
        crate::count::switch(previous);
        result
    }
    fn execute_stack<const TRACE: bool, const FAST: bool>(
        &mut self,
        stack: &mut Stack,
    ) -> Result<SegmentExit, Failure> {
        let mut memo_fill = None;
        // 只有刚退回原生调用者的这一轮持有结果。真实挂起时尚未返回，
        // 工作栈只需保存可重复调用的 AfterCall。
        let mut native_result = None;
        #[cfg(feature = "count")]
        let mut spans = crate::count::PendingSpans::default();
        loop {
            #[cfg(feature = "portable")]
            let canonical_stack = self.mixed_identity.is_none() && stack.has_suspendable(self.code);
            let frame = stack.last_mut().unwrap();
            crate::count::seen(self.code, frame.func, self.count);
            let func = &self.code.funcs[frame.func];
            #[cfg(feature = "portable")]
            if FAST && !TRACE && !canonical_stack && !self.code.leaf_cache && self.mixed_identity.is_none() && frame.native.is_none()
                && frame.pc == 0 && memo_fill.is_none() && self.whole.can_enter(frame.func, &self.world, self.publish_events)
            {
                self.whole_entries += 1;
                let value = self.whole.run(frame, func, &mut self.world,
                    &mut self.budget, &mut self.fuel, &mut self.event_pending, self.frame - 1, self.segment)?;
                let exited = stack.frames.pop().unwrap();
                if !exited.layer { self.world.leave(exited.activation); }
                if let Some(parent) = stack.last_mut() {
                    value.store(&mut parent.regs, exited.result.unwrap(), func, &self.whole.empty);
                    if !exited.layer && exited.window.is_none()
                        && let RegisterStorage::Active(mut slots) = exited.regs.storage
                    {
                        slots.side.clear();
                        self.call_slots.push(slots);
                    }
                    continue;
                }
                self.recycle_frame(exited);
                return Ok(SegmentExit::Native(value.value()));
            }
            if let Some(native) = frame.native.take() {
                let crossing = frame.result.is_some() && matches!(native, mixed::NativeState::Enter(_));
                if crossing { crate::count::crossing(true); }
                #[cfg(feature = "count")]
                let span = if matches!(native, mixed::NativeState::AfterCall(_)) {
                    spans.resume(stack.frames.len())
                } else {
                    crossing.then(|| {
                        let parent = stack.frames.iter().rev().nth(1)?;
                        let caller = &self.code.funcs[parent.func];
                        let pc = parent.pc.checked_sub(1)?;
                        let unsplit = matches!(caller.ops.get(pc), Some(Ins::Enter { .. }));
                        Some(crate::count::enter_value(&caller.name, caller.sites.get(pc), unsplit, &func.name))
                    }).flatten()
                };
                #[cfg(feature = "count")]
                let frame = stack.last_mut().unwrap();
                let args = match &native {
                    mixed::NativeState::Enter(_) => Some(func.types[..func.params].iter().enumerate().map(|(reg, ty)| {
                        let value = frame.regs.get(reg);
                        match ty {
                            Ty::Value(_) => MixedArgument::Value(value.value(ty)),
                            Ty::Inout(_) | Ty::ReadOnly(_) => MixedArgument::Place(value.materialized().into_owned()),
                            _ => unreachable!(),
                        }
                    }).collect()),
                    mixed::NativeState::Resume(..) | mixed::NativeState::AfterCall(_) => None,
                };
                let mut context = MixedNativeContext {
                    driver: self, activation: frame.activation, owner: frame.owner, target: frame.func,
                    suspended: None, child: None,
                    #[cfg(feature = "count")]
                    child_span: None,
                };
                let previous = if matches!(native, mixed::NativeState::AfterCall(_)) {
                    crate::count::flush(context.driver.count);
                    crate::count::switch(crate::count::Owner::Native)
                } else {
                    crate::count::enter_native(context.driver.count)
                };
                let result = match native {
                    mixed::NativeState::Enter(handler) => handler(&mut context, args.unwrap()),
                    mixed::NativeState::Resume(resume, _) => resume(&mut context),
                    mixed::NativeState::AfterCall(resume) => resume(&mut context, native_result.take().unwrap()),
                };
                crate::count::switch(previous);
                let result = result?;
                // 同步入口的调用方没有恢复点。宿主若违反已发布的返回契约，此次工作须回滚。
                let invalid = || Failure {
                    kind: Fault::HostError,
                    frame: context.driver.frame - 1,
                    segment: context.driver.segment,
                    site: func.sites.first().cloned().unwrap_or_else(|| Site { node: func.name.clone(), ordinal: 0 }),
                };
                match (result, context.child) {
                    (MixedNativeOutcome::Call(resume), Some(child)) => {
                        if child.native.is_none() { crate::count::crossing(false); }
                        frame.native = Some(mixed::NativeState::AfterCall(resume));
                        #[cfg(feature = "count")]
                        spans.save(stack.frames.len(), span, context.child_span);
                        stack.frames.push(child);
                        continue;
                    }
                    (MixedNativeOutcome::Suspended(resume), None) => {
                        if !func.suspendable { return Err(invalid()); }
                        frame.native = Some(mixed::NativeState::Resume(resume, context.suspended));
                        return Ok(SegmentExit::Suspended);
                    }
                    (MixedNativeOutcome::Returned(value), None) => {
                        if !context.driver.fits.internal(&value, &func.result, context.driver.snapshots.len()) { return Err(invalid()); }
                        let exited = stack.frames.pop().unwrap();
                        if !exited.layer { self.world.leave(exited.activation); }
                        let Some(parent) = stack.last_mut() else {
                            if FAST && !TRACE && exited.regs.len() != 0 {
                                self.recycle_frame(exited);
                            }
                            return Ok(SegmentExit::Native(value));
                        };
                        if let Some(dst) = exited.result {
                            parent.regs.set(dst, Slot::data(value, &Ty::Value(func.result.clone())));
                        } else {
                            native_result = Some(value);
                        }
                        continue;
                    }
                    _ => return Err(invalid()),
                }
            }
            if func.optimized {
                self.run_opt(frame, func)?;
            }
            let pc = frame.pc;
            if FAST && !TRACE && self.routes.is_some()
                && matches!(func.ops[pc], Ins::Invoke { .. } | Ins::Enter { .. })
                && self.call_words(frame, func)?
            {
                continue;
            }
            let entry = if FAST && !TRACE { self.hot.entries[frame.func][pc] } else { hot::Entry::Ordinary };
            #[cfg(feature = "portable")]
            if entry == hot::Entry::Portable {
                let mut meter = portable::Meter { budget: self.budget, fuel: self.fuel, metered: frame.owner.is_some() };
                let exit = self.portable[frame.func].enter(frame.regs.active(), pc, &mut meter);
                self.budget = meter.budget;
                self.fuel = meter.fuel;
                self.count += exit.steps;
                self.copied += exit.copied;
                self.portable_entries += 1;
                self.portable_steps += exit.steps;
                frame.pc = exit.pc;
                if let Some(kind) = exit.fault {
                    return Err(Failure { kind, frame: self.frame - 1, segment: self.segment, site: func.sites[exit.pc].clone() });
                }
                continue;
            }
            if entry == hot::Entry::Spawn {
                let plan = self.hot.spawns[frame.func][pc].as_ref().unwrap();
                self.count += 1;
                let metered = frame.owner.is_some();
                let fail = |kind, phase| Failure {
                    kind,
                    frame: self.frame - 1,
                    segment: self.segment,
                    site: Site {
                        node: func.sites[pc + 1].node.clone(),
                        ordinal: func.sites[pc + 1].ordinal + phase,
                    },
                };
                self.budget = self.budget.checked_sub(1).ok_or_else(|| fail(Fault::Abandoned, 0))?;
                if metered {
                    self.fuel = self.fuel.checked_sub(1).ok_or_else(|| fail(Fault::FuelExhausted, 0))?;
                }
                self.serial += 1;
                self.world.install_words_with(self.serial, &plan.install, |words| {
                    for (word, &reg) in words.iter_mut().zip(&plan.inputs) {
                        *word = frame.regs.word(reg);
                    }
                }).map_err(|kind| fail(kind, 1))?;
                self.batch_payload.install += plan.inputs.len() as u64 * 8;
                frame.pc += 2;
                continue;
            }
            if entry == hot::Entry::Column {
                let plan = self.hot.columns[frame.func][pc].as_ref().unwrap();
                let mut total = frame.regs.integer(plan.total);
                let mut last = None;
                let mut fault = None;
                let mut wrote = 0;
                let metered = frame.owner.is_some();
                #[cfg(feature = "portable")]
                if let Some((left, right)) = &plan.pages {
                    let mut state = portable::ColumnState {
                        budget: self.budget, fuel: self.fuel, last: 0, right: 0,
                        total, metered: u32::from(metered),
                    };
                    let mut ran = false;
                    if self.world.native_data().visit_flat_update_pages(&plan.query, left, right, |words, mask, stride, left, right| {
                        ran |= mask != 0;
                        fault = state.update_page(words, mask, stride, left, right).err();
                        if fault.is_none() { wrote += mask.count_ones() as u64; }
                        fault.is_none()
                    }) {
                        (self.budget, self.fuel) = (state.budget, state.fuel);
                        self.count += 1;
                        if let Some((kind, offset)) = fault {
                            return Err(Failure { kind, frame: self.frame - 1, segment: self.segment, site: func.sites[pc + offset].clone() });
                        }
                        if ran {
                            self.world.advance_clock(wrote);
                            frame.regs.set_word(plan.lhs, state.last);
                            frame.regs.set_word(plan.rhs, state.right);
                            frame.regs.set_word(plan.total, state.total as u64);
                        }
                        frame.pc = plan.end;
                        continue;
                    }
                }
                self.world
                    .visit_pair(&plan.query, plan.offsets, |left, right| {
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
                wrote += 1;
                        value as u64
                    });
                self.count += 1;
                if let Some((kind, offset)) = fault {
                    return Err(Failure {
                        kind,
                        frame: self.frame - 1,
                        segment: self.segment,
                        site: func.sites[pc + offset].clone(),
                    });
                }
                self.world.advance_clock(wrote);
                if let Some((left, right)) = last {
                    frame.regs.set(plan.lhs, Slot::Cell(left as u64));
                    frame.regs.set(plan.rhs, Slot::Cell(right));
                    frame.regs.set(plan.total, Slot::Cell(total as u64))
                }
                frame.pc = plan.end;
                continue;
            }
            if entry == hot::Entry::ResourceAdd {
                let add = self.hot.resource_adds[frame.func][pc].as_ref().unwrap();
                if add.prefix == 1 && func.suspendable {
                    let Ins::Resource(place, _) = &func.ops[pc] else { unreachable!() };
                    frame.regs.set(*place, Slot::Location(Place {
                        root: Root::Resource(self.hot.symbols[frame.func][pc]),
                        path: vec![],
                    }));
                }
                let pc = pc + add.prefix;
                let (plan, witnesses) = self.hot.resource_words[frame.func][pc].as_ref().unwrap();
                let fail = |kind, offset: usize| Failure {
                    kind, frame: self.frame - 1, segment: self.segment,
                    site: func.sites[pc + offset].clone(),
                };
                self.count += 1;
                let bits = self.world.native_read().load_resource_word(plan)
                    .map_err(|_| fail(Fault::InvalidLocation, 0))?;
                self.world.copied += 8;
                self.world.witnesses += witnesses;
                let other = if add.other == add.loaded { bits as i32 } else { frame.regs.integer(add.other) };
                let result = (bits as i32).checked_add(other).ok_or_else(|| fail(Fault::Overflow, 1))? as u64;
                self.world.store_resource_word(plan, *witnesses, result).map_err(|kind| fail(kind, 2))?;
                if add.save_loaded { frame.regs.set_word(add.loaded, bits); }
                if add.save_result { frame.regs.set_word(add.result, result); }
                frame.pc = pc + 3;
                continue;
            }
            if entry == hot::Entry::Words {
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
                        frame: self.frame - 1,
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
                    regs.value(*$reg, &func.types[*$reg])
                };
            }
            macro_rules! int {
                ($reg:expr) => {
                    regs.integer(*$reg)
                };
            }
            macro_rules! place {
                ($reg:expr) => {
                    &*regs.side(*$reg).materialized()
                };
            }
            macro_rules! store {
                ($dst:expr,$value:expr) => {{
                    let value = $value;
                    if matches!(value, Slot::Location(_)) {
                        self.places += 1;
                    }
                    regs.set(*$dst, value);
                    if TRACE && matches!(*regs.get(*$dst), Slot::Object(_) | Slot::Shared(_) | Slot::Flat(_) | Slot::Cell(_)) {
                        suffix!(" {}", val!($dst));
                    }
                }};
            }
            macro_rules! store_word {
                ($dst:expr,$bits:expr) => {{
                    regs.set_word(*$dst, $bits);
                    suffix!(" {}", val!($dst));
                }};
            }
            let result = (|| -> Outcome<()> {
                use Ins::*;
                let cfg = &self.code.cfg;
                let index = |value: Value| {
                    value
                        .as_i64()
                        .and_then(|num| i32::try_from(num).ok())
                        .ok_or(Fault::InvalidLocation)
                };
                macro_rules! key {
                    ($base:expr, $key:expr) => {{
                        let (Ty::Inout(layout) | Ty::ReadOnly(layout)) = &func.types[*$base] else {
                            unreachable!()
                        };
                        let Layout::Map(ty, _) = &cfg.layouts[layout] else { unreachable!() };
                        if ty == "i32" { int!($key).into() } else { self.world.key(&val!($key), cfg, ty) }
                    }};
                }
                let number = |reg: Reg| self.hot.numbers[frame.func][reg].unwrap();
                let optional = |result| match result {
                    Ok(value) => Ok(json!({"some":value})),
                    Err(Fault::InvalidLocation) => Ok(json!({"none":{}})),
                    Err(error) => Err(error),
                };
                match op {
                    Mark => (),
                    Builtin(dst, builtin, args, charged) => {
                        use faux_exec::{ir::Builtin::*, number::Number};
                        if *charged {
                            mark!("Disjoint");
                            emit!();
                            phase += 1;
                            mark!("Builtin");
                            self.budget = self.budget.checked_sub(1).ok_or(Fault::Abandoned)?;
                            if frame.owner.is_some() {
                                self.fuel = self.fuel.checked_sub(1).ok_or(Fault::FuelExhausted)?;
                            }
                            mark!("Charge");
                            emit!();
                            phase += 1;
                            mark!("Builtin");
                        }
                        let some_type = || {
                            let Layout::Sum(cases) = &cfg.layouts[layout(*dst)] else {
                                unreachable!()
                            };
                            &cases["some"]
                        };
                        let opt = |value: Option<Value>| match value {
                            Some(value) => json!({"some":value}),
                            None => json!({"none":{}}),
                        };
                        let value = match (builtin, args.as_slice()) {
                            (ArrayLength | ArrayFirst | ArrayContains | ArrayPush | ArrayPop | ArrayClear, [array, ..])
                                if FAST && !TRACE && self.hot.frame_locals[frame.func][*array] => {
                                let items = regs.borrowed(*array).and_then(Value::as_array).ok_or(Fault::InvalidLocation)?;
                                match builtin {
                                    ArrayLength => json!(i32::try_from(items.len()).expect("集合长度超过 i32")),
                                    ArrayFirst => opt(items.first().cloned()),
                                    ArrayContains => json!(items.contains(&val!(&args[1]))),
                                    _ => {
                                        let pushed = (*builtin == ArrayPush).then(|| val!(&args[1]));
                                        let value = match regs.side_mut(*array) {
                                            Slot::Object(value) => value,
                                            Slot::Shared(value) => Rc::make_mut(value),
                                            _ => unreachable!(),
                                        };
                                        let items = value.as_array_mut().unwrap();
                                        match builtin {
                                            ArrayPush => { items.push(pushed.unwrap()); json!({}) }
                                            ArrayClear => { items.clear(); json!({}) }
                                            ArrayPop => opt(items.pop()),
                                            _ => unreachable!(),
                                        }
                                    }
                                }
                            }
                            (Abs, [src]) => number(*src).abs(&val!(src))?,
                            (Floor, [src]) => json!(val!(src).as_i64().unwrap() & !0xffff_ffff),
                            (SinTurns | CosTurns, [src]) => {
                                json!(numeric::trig_turns(*builtin, val!(src).as_i64().unwrap()))
                            }
                            (Min | Max, [left, right]) | (Clamp, [left, right, _]) => {
                                let shape = number(*left);
                                numeric::bound(*builtin, val!(left), val!(right),
                                    || val!(&args[2]), |left, right| numeric::order(shape, left, right))
                            }
                            (Format, [src, digits]) => {
                                let raw = val!(src);
                                match &cfg.layouts[layout(*src)] {
                                    Layout::Text => raw,
                                    Layout::Bool => json!(raw.as_bool().unwrap().to_string()),
                                    shape => match Number::of(shape).unwrap() {
                                        Number::Integer { .. } => json!(raw.to_string()),
                                        number => {
                                            let digits = usize::try_from(int!(digits))
                                                .map_err(|_| Fault::Overflow)?;
                                            if digits as u64 > self.budget {
                                                return Err(Fault::Abandoned);
                                            }
                                            json!(format!(
                                                "{:.digits$}",
                                                numeric::real(number, &raw)
                                            ))
                                        }
                                    },
                                }
                            }
                            (TextLength, [src]) => json!(val!(src).as_str().unwrap().chars().count() as i32),
                            (TextTake, [src, count]) => {
                                let n = val!(count).as_i64().unwrap().max(0) as usize;
                                json!(val!(src).as_str().unwrap().chars().take(n).collect::<String>())
                            }
                            (TextDrop, [src, count]) => {
                                let n = val!(count).as_i64().unwrap().max(0) as usize;
                                json!(val!(src).as_str().unwrap().chars().skip(n).collect::<String>())
                            }
                            (TextContains, [src, part]) => {
                                json!(val!(src).as_str().unwrap().contains(val!(part).as_str().unwrap()))
                            }
                            (TextConcat, [left, right]) => json!(
                                val!(left).as_str().unwrap().to_owned()
                                    + val!(right).as_str().unwrap()
                            ),
                            (EntryName | SaveSlot | IssueTicket | FixBits | FixFromBits, [src]) => val!(src),
                            (BitAnd | BitOr | BitXor, [left, right]) => {
                                faux_exec::builtin::bitwise(*builtin, &val!(left), &val!(right))
                            }
                            (TextCodes, [src]) => faux_exec::builtin::codes(&val!(src)),
                            (TextFromCodes, [src]) => faux_exec::builtin::from_codes(&val!(src)),
                            (Print, [src]) => {
                                self.effects
                                    .push(Effect::Print(val!(src).as_str().unwrap().to_owned()));
                                json!({})
                            }
                            (WriteSave, [ticket, slot, snapshot]) => {
                                let snap = val!(snapshot)
                                    .as_u64()
                                    .and_then(|handle| self.take_snapshot(handle))
                                    .map(Box::new);
                                self.effects.push(Effect::Save(
                                    val!(ticket).as_str().unwrap().to_owned(),
                                    val!(slot).as_str().unwrap().to_owned(),
                                    snap,
                                ));
                                regs.set(*ticket, Slot::Empty);
                                json!({})
                            }
                            (FillCell, [layer, index, color]) => {
                                let color = val!(color);
                                let fields =
                                    ["0", "1", "2"].map(|field| Number::F64.to_dump(&color[field]));
                                self.effects.push(Effect::Overlay(Overlay::Call(json!({"call":faux_exec::ir::OVERLAY_FILL_CELL,"args":[val!(layer),val!(index),json!(fields)]}))));
                                json!({})
                            }
                            (PanelText, [panel, text]) => {
                                self.effects.push(Effect::Overlay(Overlay::Call(json!({"call":faux_exec::ir::OVERLAY_PANEL_TEXT,"args":[val!(panel),val!(text)]}))));
                                json!({})
                            }
                            (ArrayLength, [array]) => {
                                json!(self.world.collection_len(place!(array))?)
                            }
                            (ArrayFirst, [array]) => {
                                opt(self.world.array_first(place!(array), cfg, some_type())?)
                            }
                            (ArrayContains, [array, src]) => {
                                let (Ty::ReadOnly(ty) | Ty::Inout(ty)) = &func.types[*array] else {
                                    unreachable!()
                                };
                                json!(
                                    self.world
                                        .read(place!(array), cfg, ty)?
                                        .as_array()
                                        .unwrap()
                                        .contains(&val!(src))
                                )
                            }
                            (ArrayClear, [array]) => {
                                self.world.reorder(place!(array), true)?;
                                json!({})
                            }
                            (ArrayPush, [array, src]) => {
                                self.world.array_push(
                                    place!(array),
                                    &val!(src),
                                    cfg,
                                    layout(*src),
                                )?;
                                json!({})
                            }
                            (ArrayPop, [array]) => {
                                opt(self.world.array_pop(place!(array), cfg, some_type())?)
                            }
                            (MapRemove, [map, key]) => opt(self.world.remove_value(
                                place!(map),
                                key!(map, key),
                                cfg,
                                some_type(),
                            )?),
                            (MapKeys, [map]) => {
                                let (Ty::Inout(layout) | Ty::ReadOnly(layout)) = &func.types[*map] else { unreachable!() };
                                let Layout::Map(ty, _) = &cfg.layouts[layout] else { unreachable!() };
                                self.world.map_keys(place!(map), cfg, ty)?
                            }
                            (MapLength, [map]) => {
                                json!(self.world.collection_len(place!(map))?)
                            }
                            (ColorRgb, [red, green, blue]) => {
                                let channel =
                                    |src: &Reg| numeric::real(Number::F32, &val!(src)).to_bits();
                                json!({"0":channel(red), "1":channel(green), "2":channel(blue)})
                            }
                            (ColorMix, [first, second, ratio]) => {
                                let (first, second) = (val!(first), val!(second));
                                let ratio = numeric::real(Number::F32, &val!(ratio));
                                let channel = |field: &str| {
                                    let start = numeric::real(Number::F64, &first[field]);
                                    let end = numeric::real(Number::F64, &second[field]);
                                    (start + (end - start) * ratio).to_bits()
                                };
                                json!({"0":channel("0"), "1":channel("1"), "2":channel("2")})
                            }
                            _ => unreachable!(),
                        };
                        store!(dst, Slot::data(value, &func.types[*dst]));
                    }
                    ExternCall(dst, name, args, charged) => {
                        if *charged {
                            mark!("Disjoint");
                            emit!();
                            phase += 1;
                            mark!("ExternCall");
                            self.budget = self.budget.checked_sub(1).ok_or(Fault::Abandoned)?;
                            if frame.owner.is_some() {
                                self.fuel =
                                    self.fuel.checked_sub(1).ok_or(Fault::FuelExhausted)?;
                            }
                            mark!("Charge");
                            emit!();
                            phase += 1;
                            mark!("ExternCall");
                        }
                        let mut arg_values = Vec::with_capacity(args.len());
                        for &arg in args {
                            let val = match regs.layout.entries[arg] {
                                Register::Word(_, word_layout) => {
                                    let bits = regs.word(arg);
                                    let canonical = match word_layout {
                                        WordLayout::Int | WordLayout::Signed32 => {
                                            (bits as i32) as i64 as u64
                                        }
                                        WordLayout::Bool | WordLayout::BoolObject => {
                                            u64::from(bits != 0)
                                        }
                                        WordLayout::Signed | WordLayout::Unsigned => bits,
                                    };
                                    faux_runtime::Value::Word(canonical)
                                }
                                Register::Side(_) => {
                                    let arg_layout = layout(arg);
                                    if cfg.layouts[arg_layout] == Layout::Text
                                        && let Some(Value::String(text)) = regs.borrowed(arg)
                                    {
                                        faux_runtime::Value::Text(text.clone())
                                    } else {
                                        self.world.pack_value(&val!(&arg), cfg, arg_layout)
                                    }
                                }
                            };
                            arg_values.push(val);
                        }
                        let params = &self.hot.external_params[self.hot.symbols[frame.func][pc] as usize];
                        let dst_layout = layout(*dst);
                        let site = ExternalCall { name, params, result: dst_layout };
                        let handled = self.extern_handler.as_ref().and_then(|handler| {
                            // 外调期间宿主可以同步启动另一实例，其累计指令数独立。
                            crate::count::flush(self.count);
                            handler(site, &arg_values)
                        });
                        match handled {
                            Some(Ok(value)) => {
                                if !self.world.value_fits(&value, cfg, dst_layout) {
                                    return Err(Fault::HostError);
                                }
                                match (regs.layout.entries[*dst], &value) {
                                    (
                                        Register::Word(_, word_layout),
                                        faux_runtime::Value::Word(bits),
                                    ) => {
                                        let stored = match word_layout {
                                            WordLayout::Int | WordLayout::Signed32 => {
                                                (*bits as i32) as i64 as u64
                                            }
                                            WordLayout::Bool | WordLayout::BoolObject => {
                                                u64::from(*bits != 0)
                                            }
                                            WordLayout::Signed => match faux_exec::number::Number::of(
                                                &cfg.layouts[dst_layout],
                                            ) {
                                                Some(faux_exec::number::Number::Integer {
                                                    bits: width,
                                                    signed: true,
                                                    ..
                                                }) if width < 64 => {
                                                    let shift = 64 - width;
                                                    (((*bits << shift) as i64) >> shift) as u64
                                                }
                                                _ => *bits,
                                            },
                                            WordLayout::Unsigned => *bits,
                                        };
                                        store_word!(dst, stored);
                                    }
                                    _ => {
                                        let unpacked =
                                            self.world.unpack_value(&value, cfg, dst_layout);
                                        store!(dst, Slot::data(unpacked, &func.types[*dst]));
                                    }
                                }
                            }
                            Some(Err(_)) => return Err(Fault::HostError),
                            None => {
                                if matches!(cfg.layouts.get(dst_layout), Some(Layout::Record(fields)) if fields.is_empty())
                                {
                                    self.effects.push(Effect::HostRequest(HostRequest::new(
                                        name.clone(), arg_values, params.clone(), dst_layout,
                                    )));
                                    store!(dst, Slot::object(Value::Object(Default::default())));
                                } else {
                                    return Err(Fault::HostError);
                                }
                            }
                        }
                    }
                    Charge => {
                        self.budget = self.budget.checked_sub(1).ok_or(Fault::Abandoned)?;
                        self.fuel = self.fuel.checked_sub(1).ok_or(Fault::FuelExhausted)?;
                        suffix!(" {}/{}", self.budget, self.fuel);
                    }
                    ChargeNext | GuardInout(_, _) => {
                        mark!("Disjoint");
                        if let GuardInout(slots, _) = op {
                            for (index, src) in slots.iter().enumerate() {
                                if slots[..index].iter().any(|other| regs.get(*src).overlaps(&*regs.get(*other))) {
                                    return Err(Fault::OverlappingInout);
                                }
                            }
                        }
                        if !matches!(op, GuardInout(_, false)) {
                            emit!();
                            phase += 1;
                            self.budget = self.budget.checked_sub(1).ok_or(Fault::Abandoned)?;
                            self.fuel = self.fuel.checked_sub(1).ok_or(Fault::FuelExhausted)?;
                            mark!("Charge");
                            emit!();
                            phase += 1;
                            mark!("ChargeNext");
                        }
                    }
                    TakeLocal(dst, src) if FAST && !TRACE && self.hot.frame_locals[frame.func][*src] => {
                        let value = regs.take(*src);
                        if matches!(value, Slot::Empty) { return Err(Fault::InvalidLocation); }
                        regs.set(*dst, value);
                    }
                    TakeLocal(dst, src) => {
                        let value = self.world.take_local(
                            frame.activation,
                            place!(src),
                            cfg,
                            layout(*dst),
                        )?;
                        regs.set(*src, Slot::Empty);
                        store!(dst, Slot::data(value, &func.types[*dst]));
                    }
                    Todo => return Err(Fault::Todo),
                    Snapshot(dst) => {
                        let handle = self.capture_snapshot().map_err(|_| Fault::HostError)?;
                        store!(dst, Slot::Object(json!(handle)));
                    }
                    PackSum(dst, tag, src) => store!(dst, Slot::object(json!({tag: val!(src)}))),
                    IsCase(dst, src, tag) => {
                        store!(dst, Slot::Cell(val!(src).get(tag).is_some() as u64))
                    }
                    BorrowRead(dst, src) | IntegerRepr(dst, src) => {
                        regs.set(*dst, regs.get(*src).into_owned());
                        self.places += 1;
                    }
                    ProbePlace(dst, src, step, end) => {
                        let base = place!(src);
                        let target = match step {
                            Project::Identity => {
                                self.world.check_place(base).map(|()| base.clone())
                            }
                            Project::Field(_) => self
                                .world
                                .project(base, Projection::Field(self.hot.symbols[frame.func][pc])),
                            Project::Case(_) => self
                                .world
                                .project(base, Projection::Case(self.hot.symbols[frame.func][pc])),
                            Project::Index(key) => index(val!(key))
                                .and_then(|key| self.world.project(base, Projection::Index(key))),
                            Project::Key(key) => {
                                self.world.project(base, Projection::Key(key!(src, key)))
                            }
                        };
                        match target {
                            Ok(place) => store!(dst, Slot::Location(place)),
                            Err(Fault::InvalidLocation) => frame.pc = *end,
                            Err(fault) => return Err(fault),
                        }
                    }
                    ProbeIndex(dst, src, key) => {
                        let (Ty::Inout(ty) | Ty::ReadOnly(ty)) = &func.types[*src] else {
                            unreachable!()
                        };
                        let projection = match &cfg.layouts[ty] {
                            Layout::Array(_) | Layout::FixedArray(..) => {
                                index(val!(key)).map(Projection::Index)
                            }
                            Layout::Map(..) => {
                                Ok(Projection::Key(key!(src, key)))
                            }
                            _ => unreachable!(),
                        };
                        let Ty::Value(ty) = &func.types[*dst] else {
                            unreachable!()
                        };
                        let Layout::Sum(cases) = &cfg.layouts[ty] else {
                            unreachable!()
                        };
                        let value = projection
                            .and_then(|step| self.world.project(place!(src), step))
                            .and_then(|place| self.world.read(&place, cfg, &cases["some"]));
                        store!(dst, Slot::object(optional(value)?));
                    }
                    OpenArray(dst, src, _) => {
                        let place = place!(src);
                        self.world.collection_len(place)?;
                        store!(dst, Slot::ArrayCursor(place.clone(), 0));
                    }
                    AdvanceArray(cursor, dst, end) => {
                        let Slot::ArrayCursor(place, index) = regs.side_mut(*cursor) else {
                            unreachable!()
                        };
                        if *index < self.world.collection_len(place)? {
                            let item = self.world.project(place, Projection::Index(*index))?;
                            *index += 1;
                            store!(dst, Slot::Location(item));
                        } else {
                            frame.pc = *end;
                        }
                    }
                    OpenFrozen(dst, _, rows) => store!(dst, Slot::FrozenCursor(rows.clone(), 0)),
                    OpenInputs(dst, ty) => {
                        let rows = inputs_of(&self.inputs, ty);
                        store!(dst, Slot::FrozenCursor(rows, 0));
                    }
                    AdvanceFrozen(cursor, dst, end) if FAST && !TRACE && !func.suspendable => {
                        let Slot::FrozenCursor(rows, index) = regs.side_mut(*cursor) else { unreachable!() };
                        if *index < rows.len() {
                            let row = self.world.frozen_row(rows, *index);
                            *index += 1;
                            if let Some(dst) = dst {
                                let value = shared_row(row, &func.types[*dst]);
                                store!(dst, value);
                            }
                        } else {
                            frame.pc = *end;
                        }
                    }
                    AdvanceFrozen(cursor, dst, end) | AdvanceInput(cursor, dst, end) => {
                        let Slot::FrozenCursor(rows, index) = regs.side_mut(*cursor) else {
                            unreachable!()
                        };
                        if let Some(row) = rows.get(*index) {
                            *index += 1;
                            if let Some(dst) = dst {
                                store!(dst, match row {
                                    Value::Object(_) if !TRACE => Slot::Row(rows.clone(), *index as u32 - 1),
                                    row => Slot::data(row.clone(), &func.types[*dst]),
                                });
                            }
                        } else {
                            frame.pc = *end;
                        }
                    }
                    RegistryLookup(dst, key, rows) => {
                        let key = val!(key);
                        store!(
                            dst,
                            Slot::data(rows[key.as_str().unwrap()].clone(), &func.types[*dst])
                        );
                    }
                    Emit(ty, src) => {
                        if self.publish_events {
                            self.world.emit(self.segment, ty, &val!(src), cfg);
                            self.event_pending = true;
                        }
                    }
                    Events(dst, ty) => {
                        let events = if let Some(events) = &self.visible_events {
                            events.iter().filter(|event| &event.layout == ty)
                                .map(|event| event.value.clone()).collect()
                        } else if self.publish_events {
                            self.world.events(self.segment, ty, cfg)
                        } else {
                            Value::Array(vec![])
                        };
                        store!(dst, Slot::Object(events));
                    }
                    Add64(dst, left, right) => {
                        let sum = (regs.word(*left) as i64)
                            .checked_add(regs.word(*right) as i64)
                            .ok_or(Fault::Overflow)?;
                        store_word!(dst, sum as u64);
                    }
                    Adjust(dst, src, coefficients, conditional) => {
                        let number = number(*src);
                        let result = if conditional.is_empty() {
                            numeric::adjust(number, &val!(src), coefficients)?
                        } else {
                            let [Some(delta), Some(scale), floor, cap] = coefficients else { unreachable!() };
                            let exact = |text: &String| text.parse().unwrap();
                            number.adjust_enabled(
                                &val!(src), &exact(delta), &exact(scale), floor.as_ref().map(exact), cap.as_ref().map(exact),
                                conditional.iter().filter(|(flag, _)| regs.integer(*flag) != 0)
                                    .map(|(_, n)| n.parse(number).unwrap()),
                            )?
                        };
                        store!(dst, Slot::data(result, &func.types[*dst]));
                    }
                    Arithmetic32(dst, kind, left, right) => {
                        use faux_exec::ir::IntArithmetic::*;
                        let (left, right) = (int!(left), int!(right));
                        if right == 0 && matches!(kind, Div | Rem) {
                            return Err(Fault::DivideZero);
                        }
                        let result = match kind {
                            Sub => left.checked_sub(right),
                            Mul => left.checked_mul(right),
                            Div => left.checked_div(right),
                            Rem => Some(left.wrapping_rem(right)),
                        }
                        .ok_or(Fault::Overflow)?;
                        store_word!(dst, result as u64);
                    }
                    Numeric(dst, kind, left, right) => {
                        let result = number(*left).binary(*kind, &val!(left), &val!(right))?;
                        store!(dst, Slot::data(result, &func.types[*dst]));
                    }
                    Convert(dst, src) => {
                        let result = number(*src).convert(&val!(src), number(*dst))?;
                        store!(dst, Slot::data(result, &func.types[*dst]));
                    }
                    Equal(dst, left, right, negate) => {
                        if let (Slot::MaybeEntity(first), Slot::MaybeEntity(second)) = (&*regs.get(*left), &*regs.get(*right)) {
                            regs.set(*dst, Slot::Cell(((first == second) != *negate) as u64));
                            return Ok(());
                        }
                        let same = match (regs.borrowed(*left), regs.borrowed(*right)) {
                            (Some(left), Some(right)) => left == right,
                            _ => val!(left) == val!(right),
                        };
                        store!(dst, Slot::Cell((same != *negate) as u64));
                    }
                    Literal(dst, value) => {
                        if FAST && !TRACE && let Some((dst, words)) = &self.hot.literal_blocks[frame.func][pc] {
                            regs.set(*dst, Slot::Block(frame.blocks.len()));
                            frame.blocks.push(words.to_vec());
                            self.copied += words.len() as u64 * 8;
                            frame.pc += 1;
                            return Ok(());
                        }
                        self.copied += crate::runtime::payload(value);
                        store!(dst, Slot::data(value.clone(), &func.types[*dst]));
                    }
                    Const(dst, value) => {
                        self.copied += crate::runtime::payload(value);
                        store!(dst, Slot::data(value.clone(), &func.types[*dst]));
                    }
                    Record(dst, args) if FAST && !TRACE && self.hot.pairs[frame.func][*dst].is_some() => {
                        let part = |reg| match &*regs.get(reg) {
                            Slot::Cell(bits) => *bits as u32,
                            Slot::Object(value) => value.as_i64().unwrap() as u32,
                            _ => unreachable!(),
                        };
                        let bits = u64::from(part(args[0].1)) | (u64::from(part(args[1].1)) << 32);
                        let bits = bits.rotate_left(self.hot.pair_shifts[frame.func][pc].into());
                        regs.set(*dst, Slot::Pair(bits, self.hot.pairs[frame.func][*dst].as_ref().unwrap().clone()));
                    }
                    Record(dst, args) => {
                        if FAST && !TRACE && let Some(keys) = &self.hot.wide_pairs[frame.func][*dst] {
                            let mut words = [val!(&args[0].1).as_i64().unwrap(), val!(&args[1].1).as_i64().unwrap()];
                            if self.hot.pair_shifts[frame.func][pc] != 0 { words.swap(0, 1); }
                            regs.set(*dst, Slot::WidePair(words, keys.clone()));
                            return Ok(());
                        }
                        let mut fields = serde_json::Map::new();
                        for (key, src) in args {
                            self.copied += regs.get(*src).bytes();
                            fields.insert(key.clone(), val!(src));
                        }
                        store!(dst, Slot::object(Value::Object(fields)));
                    }
                    Fixed(kind, dst, left, right) => {
                        use crate::code::Fixed as F;
                        let Slot::Cell(lhs) = *regs.get(*left) else {
                            unreachable!()
                        };
                        let Slot::Cell(rhs) = *regs.get(*right) else {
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
                        regs.set(*dst, Slot::Cell(word as u64));
                        suffix!(" {word}");
                    }
                    Start { dst, target, args } => {
                        let owner = frame.owner.and_then(|idx| self.code.funcs[idx].owner.as_deref()).unwrap_or("base");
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
                        let task = self.start_task(*target, frame.owner, Some((args, regs)));
                        self.started.push(task);
                        regs.set(*dst, Slot::Cell(0));
                    }
                    Queue(target, args, delay) => {
                        let due = if let Some(delay) = delay {
                            Some(
                                (self.frame - 1)
                                    .checked_add(int!(delay).max(1) as u64)
                                    .ok_or(Fault::Overflow)?,
                            )
                        } else {
                            self.budget = self.budget.checked_sub(1).ok_or(Fault::Abandoned)?;
                            if frame.owner.is_some() {
                                self.fuel = self.fuel.checked_sub(1).ok_or(Fault::FuelExhausted)?;
                            }
                            mark!("Charge");
                            emit!();
                            phase += 1;
                            mark!("Start");
                            None
                        };
                        if self.publish_events {
                            let params = self.code.funcs[*target].params;
                            let mut window = if params == 0 { vec![] } else {
                                self.launch_windows.pop().unwrap_or_default()
                            };
                            window.resize(params, Slot::Empty);
                            for (arg, src) in args {
                                self.copied += regs.get(*src).bytes();
                                window[*arg] = regs.get(*src).into_owned();
                            }
                            self.launches.push((
                                due,
                                Launch {
                                    target: *target,
                                    owner: frame.owner,
                                    args: window,
                                },
                            ));
                        }
                    }
                    Local(dst, src) | ReadOnlyLocal(dst, src) if FAST && !TRACE && self.hot.frame_locals[frame.func][*dst] => {
                        let value = if cfg.layouts[layout(*src)] == Layout::SaveTicket {
                            regs.take(*src)
                        } else { regs.get(*src).into_owned() };
                        regs.set(*dst, value);
                    }
                    Local(dst, src) if FAST && func.direct[pc].is_some() => {
                        if let Slot::Pair(bits, _) = *regs.get(*src) {
                            let words = vec![bits as i32 as u64, (bits >> 32) as i32 as u64];
                            self.copied += 16;
                            regs.set(*dst, Slot::Block(frame.blocks.len()));
                            frame.blocks.push(words);
                            return Ok(());
                        }
                        let Some(value) = regs.borrowed(*src) else {
                            unreachable!()
                        };
                        // 直接下标按布局的成员顺序编排。
                        let words: Vec<_> = match value {
                            Value::Array(items) => {
                                items.iter().map(|v| v.as_i64().unwrap() as u64).collect()
                            }
                            Value::Object(fields) => {
                                let Ty::Value(ty) = &func.types[*src] else { unreachable!() };
                                let Layout::Record(layout) = &cfg.layouts[ty] else { unreachable!() };
                                layout.keys().map(|key| fields[key].as_i64().unwrap() as u64).collect()
                            }
                            _ => unreachable!(),
                        };
                        self.copied += words.len() as u64 * 8;
                        regs.set(*dst, Slot::Block(frame.blocks.len()));
                        frame.blocks.push(words);
                    }
                    Field(dst, src, _) if FAST && matches!(*regs.get(*src), Slot::Block(_)) => {
                        let Slot::Block(block) = *regs.get(*src) else {
                            unreachable!()
                        };
                        regs.set(*dst, Slot::Offset(block, func.direct[pc].unwrap()));
                    }
                    Index(dst, src, key) if FAST && matches!(*regs.get(*src), Slot::Block(_)) => {
                        let Slot::Block(block) = *regs.get(*src) else {
                            unreachable!()
                        };
                        let index = int!(key) as usize;
                        if index >= frame.blocks[block].len() {
                            return Err(Fault::OutOfBounds);
                        }
                        regs.set(*dst, Slot::Offset(block, index));
                    }
                    Read(dst, src) if FAST && matches!(*regs.get(*src), Slot::Offset(..)) => {
                        let Slot::Offset(block, index) = *regs.get(*src) else {
                            unreachable!()
                        };
                        store!(dst, Slot::Cell(frame.blocks[block][index]));
                    }
                    Write(dst, src) if FAST && matches!(*regs.get(*dst), Slot::Offset(..)) => {
                        let Slot::Offset(block, index) = *regs.get(*dst) else {
                            unreachable!()
                        };
                        frame.blocks[block][index] = int!(src) as u64;
                        suffix!(" {}", int!(src));
                    }
                    Spawn(key, src) => {
                        let owner = frame.owner.and_then(|idx| self.code.funcs[idx].owner.as_deref()).unwrap_or("base");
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
                    SpawnEntity(dst) => {
                        self.budget = self.budget.checked_sub(1).ok_or(Fault::Abandoned)?;
                        if frame.owner.is_some() {
                            self.fuel = self.fuel.checked_sub(1).ok_or(Fault::FuelExhausted)?;
                        }
                        mark!("Charge");
                        emit!();
                        phase += 1;
                        mark!("Spawn");
                        store_word!(dst, self.world.spawn_entity()?);
                    }
                    DestroyEntity(src) => self.world.destroy_entity(regs.word(*src)),
                    Attach(src, key, value) => {
                        self.world
                            .attach(regs.word(*src), key, &val!(value), cfg)?
                    }
                    DetachEntity(src, key) => self.world.detach_entity(regs.word(*src), key)?,
                    EntityComponent(dst, src, _, _, end) => {
                        match self.world.entity_place(regs.word(*src), self.hot.symbols[frame.func][pc]) {
                            Ok(place) => store!(dst, Slot::Location(place)),
                            Err(Fault::InvalidLocation) if end.is_some() => frame.pc = end.unwrap(),
                            Err(error) => return Err(error),
                        }
                    }
                    ProbeComponent(dst, src, key) => {
                        let value = self
                            .world
                            .entity_place(regs.word(*src), self.hot.symbols[frame.func][pc])
                            .and_then(|place| self.world.read(&place, cfg, &cfg.components[key]));
                        store!(dst, Slot::object(optional(value)?));
                    }
                    OpenEntities(dst, _) | OpenQuery(dst, _, _) => {
                        let query = self.hot.queries[frame.func][pc].as_ref().unwrap();
                        store!(dst, Slot::Entities(self.world.linked_entities(query)));
                    }
                    AdvanceEntity(dst, src) => {
                        let Slot::Entities(rows) = regs.side_mut(*src) else {
                            unreachable!()
                        };
                        let out = self.world.advance_entities(rows, false);
                        if FAST && !TRACE {
                            let entity = out.and_then(|row|row[0]);
                            if let Some(plan) = self.hot.entity_loops[frame.func][pc] {
                                let [value,local,actual,none,test] = plan.writes;
                                for reg in [value,local,actual].into_iter().flatten() { regs.set(reg, Slot::MaybeEntity(entity)); }
                                if let Some(reg) = none { regs.set(reg, Slot::MaybeEntity(None)); }
                                if let Some(reg) = test { regs.set(reg, Slot::Cell(u64::from(entity.is_none() != plan.inverted))); }
                                frame.pc = if entity.is_none() {plan.none} else {plan.some};
                            } else { regs.set(*dst, Slot::MaybeEntity(entity)); }
                            return Ok(());
                        }
                        store!(
                            dst,
                            Slot::object(match out {
                                Some([Some(entity), _]) => json!({"some":entity}),
                                _ => json!({"none":{}}),
                            })
                        );
                    }
                    AdvanceQuery(src, _, end) => {
                        let plan = self.hot.query_steps[frame.func][pc].as_ref().unwrap();
                        let Slot::Entities(rows) = regs.side_mut(*src) else {
                            unreachable!()
                        };
                        if let Some(entities) = self.world.advance_entity_rows(rows, plan.pairs)
                        {
                            for (row, output) in entities.into_iter().flatten().zip(&plan.rows) {
                                if let Some(dst) = output.entity {
                                    regs.set_word(dst, row.entity);
                                    self.batch_payload.query_bound_entities += 1;
                                }
                                for binding in &output.bindings {
                                    match binding {
                                        hot::QueryBinding::Optional(dst, component, layout) => {
                                            let value = self.world.entity_place(row.entity, *component)
                                                .and_then(|place| self.world.read(&place, cfg, layout));
                                            regs.set(*dst, Slot::Object(optional(value)?));
                                        }
                                        hot::QueryBinding::Required(dst, required) => {
                                            let Slot::Entities(rows) = regs.side(*src) else { unreachable!() };
                                            let bound = rows.bound(row, *required);
                                            let root = bound.root();
                                            regs.set(*dst, Slot::Location(Place { root, path: vec![] }));
                                            if FAST && !TRACE { regs.bind_query_place(*dst, bound, None); }
                                            self.places += 1;
                                            self.batch_payload.query_bound_roots += 1;
                                        }
                                    }
                                }
                            }
                        } else {
                            frame.pc = *end;
                        }
                    }
                    DestroyRow(src) => {
                        let place = place!(src);
                        self.world.destroy_row(place)?;
                    }
                    MulImm(dst, src, imm) => store!(
                        dst,
                        Slot::Cell(int!(src).checked_mul(*imm).ok_or(Fault::Overflow)? as u64)
                    ),
                    RemImm(dst, src, imm) => store_word!(dst, (int!(src) % imm) as u64),
                    Int(dst, num) => store_word!(dst, *num as u64),
                    Add(dst, left, right) => store_word!(
                        dst,
                        int!(left).checked_add(int!(right)).ok_or(Fault::Overflow)? as u64
                    ),
                    Less(dst, left, right) => {
                        store_word!(dst, (int!(left) < int!(right)) as u64)
                    }
                    Copy(dst, src) if !TRACE && regs.is_word(*src) => {
                        self.copied += 8;
                        regs.set_word(*dst, regs.word(*src));
                    }
                    Copy(dst, src) => {
                        self.copied += regs.get(*src).bytes();
                        store!(dst, regs.get(*src).into_owned());
                    }
                    Move(dst, src) => {
                        let moved = regs.take(*src);
                        store!(dst, moved);
                    }
                    Local(dst, src) | ReadOnlyLocal(dst, src) => {
                        // 位置不会活过本帧时，常量行的只读局部可以一直用同一个。
                        if FAST && !TRACE && !func.suspendable && matches!(op, ReadOnlyLocal(..)) {
                            let shared = match &*regs.get(*src) { Slot::Shared(value) => Some(value.clone()), _ => None };
                            if let Some(place) = shared.and_then(|value| self.world.frozen_local(&value, layout(*src), cfg)) {
                                store!(dst, Slot::Location(place));
                                return Ok(());
                            }
                        }
                        let place =
                            self.world
                                .local(frame.activation, layout(*src), &val!(src), cfg);
                        if cfg.layouts[layout(*src)] == faux_exec::abi::Layout::SaveTicket {
                            regs.set(*src, Slot::Empty);
                        }
                        store!(dst, Slot::Location(place));
                    }
                    Resource(_, _) if FAST && !TRACE && self.hot.constant_reads[frame.func][pc].is_some() => {
                        let (dst, value) = self.hot.constant_reads[frame.func][pc].as_ref().unwrap();
                        regs.set(*dst, value.clone());
                        frame.pc += 1;
                    }
                    Resource(dst, _) => store!(
                        dst,
                        Slot::Location(Place {
                            root: Root::Resource(self.hot.symbols[frame.func][pc]),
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
                    Field(_, src, key) | Case(_, src, key) if FAST && !TRACE && self.hot.frame_locals[frame.func][*src] => {
                        let Ins::Read(dst, _) = func.ops[frame.pc] else { unreachable!() };
                        if let Slot::MaybeEntity(entity) = *regs.get(*src) {
                            regs.set(dst, match (entity, key.as_str()) {
                                (Some(entity), "some") => Slot::Object(Value::from(entity)),
                                (None, "none") => Slot::object(json!({})),
                                _ => return Err(Fault::InvalidLocation),
                            });
                            frame.pc += 1;
                            return Ok(());
                        }
                        if let Slot::WidePair(words, _) = *regs.get(*src) {
                            let index = usize::from(self.hot.pair_shifts[frame.func][pc] != 0);
                            regs.set(dst, Slot::data(Value::from(words[index]), &func.types[dst]));
                            self.copied += 8;
                            frame.pc += 1;
                            return Ok(());
                        }
                        if let Slot::Pair(bits, _) = *regs.get(*src) {
                            let shift = self.hot.pair_shifts[frame.func][pc];
                            regs.set(dst, Slot::data(Value::from((bits >> shift) as i32), &func.types[dst]));
                            self.copied += 8;
                            frame.pc += 1;
                            return Ok(());
                        }
                        let Some(record) = regs.borrowed(*src) else { return Err(Fault::InvalidLocation) };
                        let value = record.get(key).ok_or(Fault::InvalidLocation)?.clone();
                        self.copied += crate::runtime::payload(&value);
                        regs.set(dst, Slot::data(value, &func.types[dst]));
                        frame.pc += 1;
                    }
                    Field(dst, src, _) if FAST && !TRACE && self.hot.locations[frame.func][pc].is_some()
                        && matches!(regs.query_place(*src), Some((_, None))) => {
                        let (bound, _) = regs.query_place(*src).unwrap();
                        let field = self.hot.symbols[frame.func][pc];
                        let plan = self.hot.locations[frame.func][pc].as_ref().unwrap();
                        if let Some(check) = &plan.bound_check
                            && matches!(bound.root(), Root::Component(_, id, _) if id == plan.component)
                        {
                            self.world.check_bound_field(bound, check)?;
                            regs.set(*dst, Slot::FieldLocation(bound.root(), plan.clone()));
                            regs.bind_query_place(*dst, bound, Some(plan.clone()));
                            self.places += 1;
                            return Ok(());
                        }
                        if let Some((_, target)) = regs.projection_slots(*dst, *src) {
                            self.world.project_bound_field_into(bound, field, target)?;
                        } else {
                            let mut target = Place { root: bound.root(), path: vec![] };
                            self.world.project_bound_field_into(bound, field, &mut target)?;
                            regs.set(*dst, Slot::Location(target));
                        }
                        if let Some(plan) = &self.hot.locations[frame.func][pc]
                            && plan.bound.is_some() && matches!(bound.root(), Root::Component(_, id, _) if id == plan.component) {
                            regs.bind_query_place(*dst, bound, Some(plan.clone()));
                        }
                        self.places += 1;
                    }
                    Field(_, src, _) if FAST && !TRACE && self.hot.field_reads[frame.func][pc].is_some() => {
                        let (dst,span) = self.hot.field_reads[frame.func][pc].as_ref().unwrap();
                        let dst = *dst;
                        let place = place!(src);
                        let bits = if let Some((component, span)) = span && place.path.is_empty()
                            && matches!(place.root, Root::Component(_, id, _) if id == *component) {
                            self.world.read_linked_word(place.root, span)?
                        } else { self.world.read_field_word(place, self.hot.symbols[frame.func][pc])? };
                        regs.set_word(dst, bits);
                        frame.pc += 1;
                    }
                    Field(dst, src, _) | Case(dst, src, _) => {
                        if FAST && !TRACE && let Some((source,component,span)) = self.hot.field_stores[frame.func][pc].as_ref()
                            && let Slot::Location(place) = &*regs.get(*src) && place.path.is_empty()
                            && matches!(place.root,Root::Component(_,id,_) if id == *component)
                        {
                            self.world.store_linked_word(place.root,span,regs.word(*source))?;
                            frame.pc += 1;
                            return Ok(());
                        }
                        let step = if matches!(op, Field(..)) {
                            if FAST && !TRACE && let Some(plan) = &self.hot.locations[frame.func][pc]
                                && let Slot::Location(parent) = &*regs.get(*src) && parent.path.is_empty()
                                && matches!(parent.root, Root::Component(_, id, _) if id == plan.component) {
                                let root = parent.root;
                                self.world.linked_words(root, &plan.span)?;
                                regs.set(*dst, Slot::FieldLocation(root, plan.clone()));
                                self.places += 1;
                                return Ok(())
                            }
                            Projection::Field(self.hot.symbols[frame.func][pc])
                        } else {
                            Projection::Case(self.hot.symbols[frame.func][pc])
                        };
                        if FAST && !TRACE && let Some((parent, target)) = regs.projection_slots(*dst, *src) {
                            self.world.project_into(&parent.materialized(), step, target)?;
                            self.places += 1;
                        } else {
                            store!(dst, Slot::Location(self.world.project(place!(src), step)?));
                        }
                    }
                    Index(dst, src, key) => {
                        let index = index(val!(key)).map_err(|_| Fault::OutOfBounds)?;
                        if FAST && !TRACE && let Some((parent, target)) = regs.projection_slots(*dst, *src) {
                            self.world.project_into(&parent.materialized(), Projection::Index(index), target)?;
                            self.places += 1;
                        } else {
                            store!(dst, Slot::Location(self.world.project_index(place!(src), index)?));
                        }
                    }
                    Key(dst, src, key) => {
                        let step = Projection::Key(key!(src, key));
                        if FAST && !TRACE && let Some((parent, target)) = regs.projection_slots(*dst, *src) {
                            self.world.project_into(&parent.materialized(), step, target)?;
                            self.places += 1;
                        } else {
                            store!(dst, Slot::Location(self.world.project_key(place!(src), step)?));
                        }
                    }
                    KeyPlace(dst, src, key) => {
                        let key = key!(src, key);
                        store!(dst, Slot::Location(self.world.key_place(place!(src), key)?));
                    }
                    Read(dst, src) if FAST && !TRACE && self.hot.frame_locals[frame.func][*src] => {
                        if matches!(*regs.get(*src), Slot::Empty) { return Err(Fault::InvalidLocation); }
                        self.copied += regs.get(*src).bytes();
                        regs.set(*dst, regs.get(*src).into_owned());
                    }
                    Write(dst, src) if FAST && !TRACE && self.hot.frame_locals[frame.func][*dst] => {
                        if matches!(*regs.get(*dst), Slot::Empty) { return Err(Fault::InvalidLocation); }
                        self.copied += regs.get(*src).bytes();
                        regs.set(*dst, regs.get(*src).into_owned());
                    }
                    Read(dst, src)
                        if FAST && !TRACE && matches!(*regs.get(*src), Slot::FieldLocation(..)) => {
                        let Slot::FieldLocation(root, plan) = &*regs.get(*src) else { unreachable!() };
                        if plan.bound_check.is_some() && let Some((bound, Some(plan))) = regs.query_place(*src) {
                            let bits = self.world.read_bound_word(bound, plan.bound.as_ref().unwrap())?;
                            regs.set_word(*dst, bits);
                            return Ok(());
                        }
                        let words = self.world.linked_words(*root, &plan.span)?;
                        if regs.is_word(*dst) {
                            let bits = words[0];
                            self.world.copied += words.len() as u64 * 8;
                            regs.set_word(*dst, bits);
                            return Ok(());
                        }
                        let value = if let Some(keys) = &self.hot.pairs[frame.func][*dst] {
                            Slot::Pair(u64::from(words[0] as u32) | (words[1] << 32), keys.clone())
                        } else if let Some(keys) = &self.hot.wide_pairs[frame.func][*dst] {
                            Slot::WidePair([words[0] as i64, words[1] as i64], keys.clone())
                        } else {
                            regs.set(*dst, Slot::data(self.world.read_typed(place!(src), cfg, self.hot.symbols[frame.func][pc])?, &func.types[*dst]));
                            return Ok(());
                        };
                        self.world.copied += words.len() as u64 * 8;
                        regs.set(*dst, value);
                    }
                    Read(dst, src) if FAST && !TRACE && regs.is_word(*dst) => {
                        if let Some((plan, witnesses)) = &self.hot.resource_words[frame.func][pc] {
                            let bits = self.world.native_read().load_resource_word(plan).map_err(|_| Fault::InvalidLocation)?;
                            self.world.copied += 8;
                            self.world.witnesses += witnesses;
                            regs.set_word(*dst, bits);
                            return Ok(());
                        }
                        if let Some((bound, Some(plan))) = regs.query_place(*src) {
                            let bits = self.world.read_bound_word(bound, plan.bound.as_ref().unwrap())?;
                            regs.set_word(*dst, bits);
                            return Ok(());
                        }
                        let place = place!(src);
                        #[cfg(feature = "portable")]
                        if self.code.portable_enabled
                            && let [(Projection::Index(index), stamp)] = place.path.as_slice()
                            && let Ok(index) = usize::try_from(*index)
                        {
                            let root = faux_runtime::Place { root: place.root, path: Vec::new() };
                            let page = index / faux_runtime::ARRAY_PAGE_ROWS;
                            // 旧连续布局和固定数组没有分页借用，仍走执行形的读操作。
                            if let Ok(Some(result)) = self.world.native_read().with_array_page(&root, page, |page| {
                                let epoch = if stamp.0 == 0 { page.epoch } else { stamp.0 };
                                (page.width == 1).then(|| portable::array_read(page, index, (epoch, stamp.1)))
                            }) {
                                self.world.witnesses += 1 + u64::from(matches!(root.root, Root::Component(..)));
                                self.world.copied += 8;
                                regs.set_word(*dst, result?);
                                return Ok(());
                            }
                        }
                        let bits = self.world.read_word(place)?;
                        regs.set_word(*dst, bits);
                    }
                    Read(dst, src) if FAST && !TRACE && self.hot.pairs[frame.func][*dst].is_some() => {
                        let bits = self.world.read_pair_i32(place!(src))?;
                        store!(dst, Slot::Pair(bits, self.hot.pairs[frame.func][*dst].as_ref().unwrap().clone()));
                    }
                    Read(dst, src) if FAST && !TRACE && self.hot.wide_pairs[frame.func][*dst].is_some() => {
                        let mut words = self.world.read_signed_pair(place!(src))?;
                        if self.hot.pair_shifts[frame.func][pc] != 0 { words.swap(0, 1); }
                        store!(dst, Slot::WidePair(words, self.hot.wide_pairs[frame.func][*dst].as_ref().unwrap().clone()));
                    }
                    Read(dst, src) if FAST && !TRACE => {
                        let symbol = self.hot.symbols[frame.func][pc];
                        if !func.suspendable && let Some(value) = self.world.frozen_read(place!(src), cfg, symbol) {
                            store!(dst, shared_row(value?, &func.types[*dst]));
                            return Ok(());
                        }
                        store!(dst, Slot::data(self.world.read_typed(place!(src), cfg, symbol)?, &func.types[*dst]))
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
                    Write(_, src) if FAST && !TRACE && regs.is_word(*src)
                        && self.hot.resource_words[frame.func][pc].is_some() => {
                        let (plan, witnesses) = self.hot.resource_words[frame.func][pc].as_ref().unwrap();
                        self.world.store_resource_word(plan, *witnesses, regs.word(*src))?;
                    }
                    Write(dst, src) if FAST && !TRACE && matches!(*regs.get(*dst), Slot::FieldLocation(..)) => {
                        let Slot::FieldLocation(root, plan) = &*regs.get(*dst) else { unreachable!() };
                        if plan.bound_check.is_some() && let Some((bound, Some(plan))) = regs.query_place(*dst) {
                            self.world.write_bound_word(bound, plan.bound.as_ref().unwrap(), regs.word(*src))?;
                            return Ok(());
                        }
                        match &*regs.get(*src) {
                            Slot::Cell(word) => self.world.store_linked_word(*root, &plan.span, *word)?,
                            Slot::Pair(bits, _) => self.world.store_linked_pair(*root, &plan.span, [*bits as i32 as u64, (*bits >> 32) as i32 as u64])?,
                            Slot::WidePair(words, _) => self.world.store_linked_pair(*root, &plan.span, words.map(|word| word as u64))?,
                            Slot::Object(value) if value.is_number() || value.is_boolean() => {
                                let word = value.as_u64().or_else(|| value.as_i64().map(|n| n as u64)).or_else(|| value.as_bool().map(u64::from)).unwrap();
                                self.world.store_linked_word(*root, &plan.span, word)?;
                            }
                            _ => self.world.write(place!(dst), layout(*src), &val!(src), cfg)?,
                        }
                    }
                    Write(dst, src) if FAST && !TRACE && regs.is_word(*src) => {
                        if let Some((bound, Some(plan))) = regs.query_place(*dst) {
                            self.world.write_bound_word(bound, plan.bound.as_ref().unwrap(), regs.word(*src))?;
                            return Ok(());
                        }
                        let place = place!(dst);
                        let word = regs.word(*src);
                        #[cfg(feature = "portable")]
                        if self.code.portable_enabled
                            && matches!(place.path.last(), Some((Projection::Index(_), _)))
                            && self.world.native_data().with_array_element_page_mut(place, |page, row| {
                                debug_assert_eq!(page.width, 1);
                                page.words[row] = word;
                            }).is_ok()
                        {
                            self.world.witnesses += place.path.len() as u64 + u64::from(matches!(place.root, Root::Component(..)));
                            self.world.copied += 8;
                            return Ok(());
                        }
                        self.world.write_word(place, word)?;
                    }
                    Write(dst, src) => {
                        if FAST && !TRACE {
                            let words = match &*regs.get(*src) {
                                Slot::Pair(bits, _) => Some([*bits as i32 as i64, (*bits >> 32) as i32 as i64]),
                                Slot::WidePair(words, _) => Some(*words),
                                _ => None,
                            };
                            if let Some(mut words) = words {
                                if self.hot.pair_shifts[frame.func][pc] != 0 { words.swap(0, 1); }
                                if self.world.store_signed_pair(place!(dst), words)? { return Ok(()) }
                            }
                        }
                        let value = val!(src);
                        self.world.write(place!(dst), layout(*src), &value, cfg)?;
                        suffix!(" {value}");
                    }
                    Put(dst, key, src) => self.world.put(
                        place!(dst),
                        key!(dst, key),
                        layout(*src),
                        &val!(src),
                        cfg,
                    )?,
                    Remove(dst, key) => self.world.remove(place!(dst), key!(dst, key))?,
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
                    Open(dst, _) => {
                        let query = self.hot.queries[frame.func][pc].as_ref().unwrap();
                        store!(dst, Slot::Cursor(self.world.open(query)));
                    }
                    Row(dst, cur, end) => {
                        let Slot::Cursor(rows) = regs.side_mut(*cur) else {
                            unreachable!()
                        };
                        if let Some(place) = self.world.row(rows) {
                            self.batch_payload.query_bound_roots += 1;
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
                            if FAST && !TRACE && self.routes.is_none() && self.code.leaf_cache && !*layer && args.len() == callee.params
                                && let Some(cache) = &self.hot.memo[*target]
                                && let Some((key, bucket)) = hot::memo_key(regs, args)
                            {
                                self.hot.probes += 1;
                                let caller_fuel = u64::from(frame.owner.is_some());
                                if let Some(hit) = &cache[bucket] && hit.key == key
                                    && self.budget > hit.budget && self.fuel >= caller_fuel
                                    && (callee.owner.is_none() && caller_fuel == 0 || self.fuel - caller_fuel >= hit.budget)
                                {
                                    self.hot.hits += 1;
                                    self.budget -= hit.budget + 1;
                                    self.fuel -= caller_fuel + if callee.owner.is_some() || caller_fuel != 0 {hit.budget} else {0};
                                    self.serial += 1;
                                    regs.set(*dst, hit.value.clone());
                                    return Ok(());
                                }
                                memo_fill = Some((*target, bucket, key, self.budget));
                            }
                            if FAST && !TRACE && self.routes.is_none() && !*layer && args.len() == callee.params
                                && let Some(plan) = &self.hot.flat_leaves[*target]
                            {
                                let caller_charge = u64::from(frame.owner.is_some());
                                let fuel = caller_charge + u64::from(caller_charge != 0 || callee.owner.is_some()) * plan.charges;
                                if self.budget > plan.charges && self.fuel >= fuel
                                    && let Some(value) = plan.run(&mut self.hot.leaf_words, regs, args)
                                {
                                    self.budget -= 1 + plan.charges;
                                    self.fuel -= fuel;
                                    self.serial += 1;
                                    if let Some((target, bucket, key, _)) = memo_fill.take() {
                                        self.hot.memo[target].as_mut().unwrap()[bucket] = Some(hot::Memo {key,budget:plan.charges,value:value.clone()});
                                    }
                                    regs.set(*dst, value);
                                    return Ok(());
                                }
                            }
                            if FAST && !TRACE && self.routes.is_none()
                                && let Some(plan) = &self.code.direct_calls[frame.func][pc]
                            {
                                enter = Some(plan.enter(callee, regs, frame.owner, *dst, &mut phase,
                                    &mut self.budget, &mut self.fuel, &mut self.serial, &mut self.call_slots, &mut self.copied)?);
                                return Ok(());
                            }
                            if FAST && !TRACE && !*layer && callee.lower.is_none()
                                && callee.types[..callee.params].iter().all(|ty| matches!(ty, Ty::Value(_)))
                            {
                                phase = 1;
                                self.budget = self.budget.checked_sub(1).ok_or(Fault::Abandoned)?;
                                if frame.owner.is_some() {
                                    self.fuel = self.fuel.checked_sub(1).ok_or(Fault::FuelExhausted)?;
                                }
                                let (target, native) = self.resolve_call(*target, frame.owner);
                                let callee = &self.code.funcs[target];
                                self.serial += 1;
                                let banks = self.call_slots.pop().unwrap_or_default();
                                let mut child = Registers::new(callee, vec![], banks);
                                let mut window = (callee.lower.is_some() || callee.suspendable)
                                    .then(|| vec![Slot::Empty; callee.params]);
                                for &(arg, src) in args {
                                    if window.is_none() && regs.is_word(src) && child.is_word(arg) {
                                        child.set_word(arg, regs.word(src));
                                        self.copied += 8;
                                    } else {
                                        let value = regs.get(src).into_owned();
                                        let bytes = value.bytes();
                                        if let Some(window) = &mut window {
                                            window[arg] = value.clone();
                                            self.copied += bytes;
                                        }
                                        self.copied += bytes;
                                        child.set(arg, value);
                                    }
                                }
                                enter = Some(Frame { func: target, pc: 0, activation: self.serial,
                                    owner: callee.owner.as_ref().map(|_| target).or(frame.owner), result: Some(*dst),
                                    layer: false, window: window.map(Rc::new), regs: child, blocks: vec![], native });
                                return Ok(());
                            }
                            let mut storage = std::mem::take(&mut self.argument_slots);
                            storage.clear();
                            let window = &mut storage;
                            if *layer {
                                let original = frame.window.as_deref().unwrap();
                                self.copied += original.iter().map(Slot::bytes).sum::<u64>();
                                window.clone_from(original);
                            } else {
                                window.resize(callee.params, Slot::Empty);
                            }
                            for (arg, src) in args {
                                self.copied += regs.get(*src).bytes();
                                window[*arg] = regs.get(*src).into_owned();
                            }
                            mark!("Disjoint");
                            for (index, ty) in callee.types[..callee.params].iter().enumerate() {
                                if matches!(ty, Ty::Inout(_))
                                    && (0..index).any(|other| {
                                        matches!(callee.types[other], Ty::Inout(_))
                                            && window[index].overlaps(&window[other])
                                    })
                                {
                                    return Err(Fault::OverlappingInout);
                                }
                            }
                            emit!();
                            phase += 1;
                            prepared = Some((*target, *dst, *layer, storage));
                        }
                        let owner = frame.owner.and_then(|idx| self.code.funcs[idx].owner.as_deref()).unwrap_or("base");
                        mark!("Charge {owner}");
                        self.budget = self.budget.checked_sub(1).ok_or(Fault::Abandoned)?;
                        if frame.owner.is_some() {
                            self.fuel = self.fuel.checked_sub(1).ok_or(Fault::FuelExhausted)?;
                        }
                        suffix!(" {}/{}", self.budget, self.fuel);
                        emit!();
                        phase += 1;
                        if let Some((target, dst, layer, mut window)) = prepared {
                            let (target, native) = self.resolve_call(target, frame.owner);
                            if self.code.funcs[target].lower.is_some() {
                                self.copied += window.iter().map(Slot::bytes).sum::<u64>();
                            }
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
                            let callee = &self.code.funcs[target];
                            let original = (callee.lower.is_some() || callee.suspendable)
                                .then(|| Rc::new(window.clone()));
                            let banks = if FAST && !TRACE && !layer && callee.lower.is_none() {
                                self.call_slots.pop().unwrap_or_default()
                            } else { Banks::default() };
                            let mut regs = Registers::new(callee, vec![], banks);
                            for (reg, value) in window.drain(..).enumerate() { regs.set(reg, value); }
                            self.argument_slots = window;
                            enter = Some(Frame { func: target, pc: 0, activation,
                                owner: callee.owner.as_ref().map(|_| target).or(frame.owner), result: Some(dst), layer,
                                window: original, regs, blocks: vec![], native });
                        } else if let Back(target) = op {
                            frame.pc = *target;
                            mark!("Back");
                        }
                    }
                    Invoke { dst, target, layer, args } => {
                        let (target, native) = self.resolve_call(*target, frame.owner);
                        let callee = &self.code.funcs[target];
                        let activation = if *layer {
                            frame.activation
                        } else {
                            self.serial += 1;
                            self.serial
                        };
                        mark!("{} {}", if *layer { "Next" } else { "Call" }, callee.name);
                        let keep = callee.lower.is_some() || callee.suspendable;
                        let banks = if FAST && !TRACE && !*layer && callee.lower.is_none() {
                            self.call_slots.pop().unwrap_or_default()
                        } else { Banks::default() };
                        let mut child = Registers::new(callee, vec![], banks);
                        let mut window = keep.then(|| vec![Slot::Empty; callee.params]);
                        for &(arg, src) in args {
                            if window.is_none() && regs.is_word(src) && child.is_word(arg) {
                                child.set_word(arg, regs.word(src));
                                self.copied += 8;
                                continue;
                            }
                            let value = regs.get(src).into_owned();
                            self.copied += value.bytes();
                            if let Some(window) = &mut window {
                                window[arg] = value.clone();
                            }
                            child.set(arg, value);
                        }
                        enter = Some(Frame { func: target, pc: 0, activation,
                            owner: callee.owner.as_ref().map(|_| target).or(frame.owner), result: Some(*dst),
                            layer: *layer, window: window.map(Rc::new), regs: child, blocks: vec![], native });
                    }
                    Opt(_) => unreachable!("优化指令由紧凑循环执行"),
                    Yield(next) => {
                        frame.pc = *next;
                        yielded = true;
                    }
                    Return(src) => {
                        suffix!(" {}", val!(src));
                        returned = Some((*src, regs.take(*src)));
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
                    let owner = frame.owner.and_then(|idx| self.code.funcs[idx].owner.as_deref()).unwrap_or("base").to_owned();
                    let chain = stack.chain(self.code);
                    suffix!(" ! {kind:?} owner={owner} chain={chain}");
                    emit!();
                }
                return Err(Failure {
                    kind,
                    frame: self.frame - 1,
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
                if let Some((target, bucket, key, start)) = memo_fill.take() {
                    debug_assert_eq!(exited.func, target);
                    self.hot.memo[target].as_mut().unwrap()[bucket] = Some(hot::Memo {
                        key, budget: start - self.budget - 1, value: value.clone(),
                    });
                }
                self.copied += exited.regs.copied;
                if !exited.layer {
                    self.world.leave(exited.activation);
                }
                if let Some(parent) = stack.last_mut() {
                    if let Some(dst) = exited.result {
                        parent.regs.set(dst, value);
                    } else {
                        native_result = Some(value.value(&func.types[src]));
                        // defer_call 与独立入口同样使用 reuse_frame，没有从 call_slots 借寄存器。
                        self.recycle_frame(exited);
                        continue;
                    }
                    if FAST && !TRACE && !exited.layer && exited.window.is_none() {
                        if let RegisterStorage::Active(mut slots) = exited.regs.storage {
                            slots.side.clear();
                            self.call_slots.push(slots);
                        }
                    }
                } else {
                    let status = SegmentExit::Returned(value, exited.func, src);
                    if FAST && !TRACE { self.recycle_frame(exited); }
                    return Ok(status);
                }
            } else if let Some(child) = enter {
                stack.frames.push(child)
            } else if yielded {
                return Ok(SegmentExit::Suspended);
            } else if FAST
                && let Ins::Less(dst, ..) = op
                && let Some(Ins::Branch(test, yes, no)) = func.ops.get(pc + 1)
                && dst == test
            {
                let frame = stack.last_mut().unwrap();
                frame.pc = if frame.regs.integer(*test) != 0 {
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
            Ok(result) => (Status::Done(result.value(self)), None),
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
        self.driver_with(World::new(self))
    }
    /// 用给定的世界建驱动；快路径的表按这份字节码重新链接。
    fn driver_with(&self, mut world: World) -> Driver<'_> {
        #[allow(unused_mut)]
        let mut hot = hot::Engine::new(self, &mut world);
        #[cfg(feature = "portable")]
        let portable = if self.portable_enabled {
            self.funcs.iter().zip(&mut hot.entries).map(|(func, entries)| {
                let image = portable::VerifiedImage::new(func, &self.cfg, |pc| !func.optimized && entries[pc] == hot::Entry::Ordinary);
                for (pc, entry) in entries.iter_mut().enumerate() {
                    if image.starts(pc) {
                        *entry = hot::Entry::Portable;
                    }
                }
                image
            }).collect()
        } else { Vec::new() };
        Driver {
            routes: None,
            mixed_identity: None,
            mixed_world_id: None,
            mixed_commit: None,
            #[cfg(feature = "portable")]
            portable,
            #[cfg(feature = "portable")]
            whole: whole::Host::new(self, &world),
            whole_entries: 0,
            portable_entries: 0,
            portable_steps: 0,
            hot,
            code: self,
            fits: crate::fits::Fits::new(&self.cfg.layouts),
            world,
            trace: vec![],
            frame: 0,
            segment: 0,
            serial: faux_exec::reference::initial_serial(&self.cfg),
            budget: 0,
            fuel: 0,
            count: 0,
            places: 0,
            copied: 0,
            batch_payload: BatchPayload::default(),
            started: vec![],
            ready: std::collections::VecDeque::new(),
            suspended: vec![],
            task_frame_index: vec![None; self.funcs.len()],
            task_frames: vec![],
            bare: Registers { layout: Rc::new(RegisterLayout { entries: vec![], words: 0, sides: 0 }),
                storage: RegisterStorage::Active(Banks::default()), copied: 0, query_places: vec![] },
            call_slots: vec![],
            argument_slots: vec![],
            task_stacks: vec![],
            inputs: vec![],
            visible_events: None,
            publish_events: false,
            event_pending: false,
            launches: vec![],
            launch_windows: vec![],
            effects: vec![],
            snapshots: vec![],
            save_meta: crate::save::SaveMeta::default(),
            active_timers: vec![],
            dropped_tasks: 0,
            extern_handler: None,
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
        self.batch_meter_detail::<FAST>(count, alloc).map(|(ns, total, metrics, alloc, _)| (ns, total, metrics, alloc))
    }

    pub fn batch_meter_detail<const FAST: bool>(
        &self,
        count: usize,
        alloc: impl Fn() -> u64,
    ) -> Result<(u128, i32, [u64; 4], u64, BatchPayload), Failure> {
        let mut driver = self.driver();
        let before = alloc();
        let start = std::time::Instant::now();
        let mut total = 0;
        for _ in 0..count {
            total = driver.unit::<false, FAST>()?.integer(self);
        }
        driver.batch_payload.slots = driver.copied;
        driver.batch_payload.world = driver.world.copied;
        Ok((
            start.elapsed().as_nanos(),
            total,
            [
                driver.count,
                driver.places,
                driver.world.witnesses,
                driver.batch_payload.slots + driver.batch_payload.install + driver.batch_payload.world,
            ],
            alloc() - before,
            driver.batch_payload,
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
        let result = self.driver.advance::<true, true>(&mut self.waiting)
            .map(|result| result.map_or(Status::Suspended, |exit| Status::Done(exit.value(self.driver.code))));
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
    fn canonical_resume_restores_stack_and_window() {
        let code = crate::compile_text(include_str!("../../exec/samples/default.exec")).unwrap();
        let mut driver = code.driver();
        let mut waiting = vec![];
        assert!(driver.advance::<true, true>(&mut waiting).unwrap().is_none());
        let saved = waiting.pop().unwrap();
        let encoded = saved.encode().unwrap();
        let value: Value = serde_json::from_slice(&encoded).unwrap();
        let segments = value["task"]["segments"].as_array().unwrap();
        assert_eq!(segments.len(), 3);
        let body = segments.last().unwrap();
        assert_eq!(body["region"], "body");
        assert_eq!(body["window"]["x"], json!({"Data": 5}));
        assert_eq!(body["window"]["y"], json!({"Data": 1}));
        assert_eq!(body["slots"]["x"], json!({"Data": 5}));
        let mut restored = code.resume(saved.clone(), &mut driver.world).unwrap();
        assert_eq!(restored.chain(&code), "main/old/body");
        let top = restored.last_mut().unwrap();
        assert_eq!(top.regs.integer(register(&code.funcs[top.func], "x")), 5);
        assert_eq!(top.regs.integer(register(&code.funcs[top.func], "y")), 1);
        assert_eq!(code.suspend(restored, &driver.world).encode().unwrap(), encoded);
    }
    #[test]
    fn changed_resume_schema() {
        let text = include_str!("../../exec/samples/default.exec");
        let source = crate::compile_text(text).unwrap();
        let mut driver = source.driver();
        let mut waiting = vec![];
        assert!(driver.advance::<true, true>(&mut waiting).unwrap().is_none());
        let changed = crate::compile_text(&text.replace("[\"x\",4]", "[\"x\",5]")).unwrap();
        let mut changed_world = World::new(&changed);
        assert!(changed.resume(waiting[0].clone(), &mut changed_world).is_err());

        let mut same = crate::compile_text(text).unwrap();
        same.version += 1;
        let mut same_world = World::new(&same);
        assert!(same.resume(waiting[0].clone(), &mut same_world).is_ok());
    }
}
