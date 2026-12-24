//! 优化代码的紧凑映像：第一次执行一个优化函数时，把它的字节码译成定长 16 字节的指令，由
//! 一个只碰字寄存器的循环执行。
//!
//! 字节码仍是唯一的权威形式：装载校验、缓存、挂起和恢复都只看它，映像不序列化，每条紧凑
//! 指令记着它来自哪个字节码位置，报故障、交回执行循环都换回那个位置。译码时按静态信息化简：
//! - 只由常量写过一次的寄存器当立即数用；块内传播复制和常量；
//! - 只有一条转移的块并进跳到它的地方，条件已知的转移直接接过去，对同一个字的上下界判断合成一条；
//! - 计费往后挪过不失败、不改世界的指令，相邻的合成一条（余量不够时逐次扣，故障位点不变）；
//! - 按字的取值区间去掉恒定的界内判断（循环变量的上下界由循环自己的判断给出）；
//! - 从资源根出发的字段、数组元素，和查询行上组件的字段，位置在译码时链接好；只为这种访问而算的
//!   投影不再执行。组件在循环里只绑定一次，直接用查询已经找到的那一行；
//! - 注册表行按条目编号拆成一列列的表，不再逐次复制整行；只为读回来而建的局部不再建；
//! - 结果没人读的纯指令删去（挂起点按恢复表算活）。
//!
//! 译不进映像的指令分两种：字层面的交给 `opt_step`，执行形的交回执行循环。

use super::*;
use crate::opt::{OptOp, Reinterpret, Step, eval};
use faux_exec::number::{Number, Overflow};
use faux_mid::ir::{ArithOp, ChargeClass, Cmp};
use faux_runtime::{BoundComponent, ComponentColumn, FieldSpan, ResourceArrayPlan, ResourceWordPlan};

/// 紧凑指令。寄存器是字寄存器组里的下标，转移去向是映像里的下标。
#[derive(Clone, Copy, Debug)]
enum Op {
    /// 交回执行循环。
    Exit,
    /// 由 `opt_step` 执行。
    Step,
    Word(u16, u64),
    Move(u16, u16),
    Compare(u16, Cmp, bool, u16, u16),
    CompareImm(u16, Cmp, u16, i32),
    Jump(u16),
    /// 相等、有符号小于、无符号小于。
    BranchEq(u16, u16, u16, u16),
    BranchLess(u16, u16, u16, u16),
    BranchBelow(u16, u16, u16, u16),
    BranchEqImm(u16, i32, u16, u16),
    BranchLessImm(u16, i32, u16, u16),
    /// 字减去下界后（按无符号）小于宽度。
    BranchWithin(u16, i32, u32, u16, u16),
    /// i32 算术；`*Or0` 溢出时写 0，不报故障。
    Add32(u16, u16, u16),
    Sub32(u16, u16, u16),
    Mul32(u16, u16, u16),
    Add32Imm(u16, u16, i32),
    Mul32Imm(u16, u16, i32),
    Add32Or0(u16, u16, u16),
    Sub32Or0(u16, u16, u16),
    Mul32Or0(u16, u16, u16),
    Add32ImmOr0(u16, u16, i32),
    Mul32ImmOr0(u16, u16, i32),
    /// 先乘立即数再加，两步各自溢出时写 0。
    MulAdd32Or0(u16, u16, i32, u16),
    /// 除数是非零常量，且不是 -1。
    Rem32Imm(u16, u16, i32),
    Div32Imm(u16, u16, i32),
    AddFix(u16, u16, u16),
    SubFix(u16, u16, u16),
    MulFix(u16, u16, u16),
    /// 其余整数和定点算术，运算在附表里。
    Arith(u16, u16, u16, u16),
    /// i32 转 `fix`。
    FixFrom32(u16, u16),
    /// `fix` 的整数部分（向零取整）转 i32。
    FixTo32(u16, u16),
    /// 带符号扩展：移位的位数。
    Extend(u16, u16, u8),
    Select(u16, u16, u16, u16),
    Check(Fault, u16),
    /// 计费；`Owned` 总计燃料，`Entry` 看入口的计量。
    ChargeOwned,
    ChargeEntry,
    /// 连续几次计费，各自的位置在附表里。
    ChargeOwnedMany(u16, u16),
    ChargeEntryMany(u16, u16),
    ChargeOwnedJump(u16),
    ChargeEntryJump(u16),
    /// 计一次费（总计燃料）再按有符号小于立即数转移。
    ChargeOwnedLessImm(u16, i32, u16, u16),
    /// 循环步进：加常量（溢出写 0），计一次费（总计燃料），再按有符号小于立即数转移。
    StepOwnedLessImm(u16, i16, i32, u16, u16),
    /// 同上两条，计费看入口的计量。
    ChargeEntryLessImm(u16, i32, u16, u16),
    StepEntryLessImm(u16, i16, i32, u16, u16),
    /// 单实体游标：取下一个实体去前者，取完去后者。
    NextOr(u16, u16, u16, u16),
    /// 静态资源位置上的一个字。
    LoadResource(u16, u16),
    StoreResource(u16, u16),
    /// 无符号小于非负立即数。
    BranchBelowImm(u16, i32, u16, u16),
    /// 资源数组元素里的字：位置在附表里。下标越界报 `OutOfBounds`。
    LoadElement(u16, u16, u16),
    LoadElementPair(u16, u16, u16, u16),
    StoreElement(u16, u16, u16),
    StoreElementPair(u16, u16, u16, u16),
    CheckElement(u16, u16),
    /// 推进实体游标：分支编号、实体、游标（旁寄存器）。
    NextEntity(u16, u16, u16),
    /// 取实体上的组件：绑定槽（列在附表里）、实体。
    Bind(u16, u16),
    /// 绑定的组件是否还在；后者把结果写进字寄存器。
    CheckBound(u16),
    ValidBound(u16, u16),
    /// 绑定组件里的字：绑定槽、附表里的字段。
    LoadBound(u16, u16, u16),
    LoadBoundPair(u16, u16, u16, u16),
    StoreBound(u16, u16, u16),
    StoreBoundPair(u16, u16, u16, u16),
    /// 注册表行的一列：结果、条目、附表；后者写旁寄存器。
    TableWord(u16, u16, u16),
    TableText(u16, u16, u16),
    /// 涂一格：层名（旁寄存器）、格下标、颜色。
    FillCell(u16, u16, u16, u16, u16),
    /// `fix` 向下取整；i32 与 `fix` 的绝对值。
    Floor(u16, u16),
    Abs32(u16, u16),
    AbsFix(u16, u16),
    /// 有符号字收窄到这么多位（不超过 32），越界报 `Overflow`；最后一项是目标有无符号。
    Narrow(u16, u16, u8, bool),
    /// `fix` 的整数部分收窄。
    FixToInt(u16, u16, u8, bool),
    /// `fix` 向下取整后收窄。
    FloorToInt(u16, u16, u8, bool),
    FixToF32(u16, u16),
    F32ToF64(u16, u16),
    MulF32(u16, u16, u16),
    /// 第一个加数加上后两个的积，两步各自舍入。
    AddMulF64(u16, u16, u16, u16),
    AddF64(u16, u16, u16),
    SubF64(u16, u16, u16),
    MulF64(u16, u16, u16),
    /// 其余只看字的运算：结果、三个操作数（没有的写 0）、附表。
    Eval(u16, u16, u16, u16, u16),
}

const NONE: u32 = u32::MAX;

pub(super) struct Image {
    code: Vec<Op>,
    /// 每条紧凑指令来自的字节码位置。
    pcs: Vec<u32>,
    /// 字节码位置 → 映像下标；只有会从执行循环进来的位置有值。
    entries: Vec<u32>,
    ariths: Vec<(ArithOp, Number, bool)>,
    charges: Vec<u32>,
    words: Vec<(ResourceWordPlan, u64)>,
    arrays: Vec<ResourceArrayPlan>,
    binds: Vec<Bind>,
    spans: Vec<FieldSpan>,
    tables: Vec<Column>,
    evals: Vec<OptOp>,
}

/// 一个组件绑定位点。
struct Bind {
    component: u32,
    column: ComponentColumn,
    /// 实体来自这个游标时：游标的旁寄存器、组件在查询里的序号。
    row: Option<(u16, u16)>,
}

/// 注册表行的一个叶，按条目编号减去 `first` 排。
enum Column {
    Words(u32, Vec<u64>),
    Texts(u32, Vec<Rc<Value>>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Operand {
    Reg(Reg),
    Imm(i32),
}

/// 译码中的一条指令，操作数还是字节码寄存器。
#[derive(Clone, Debug)]
enum Node {
    Word(Reg, u64),
    Move(Reg, Reg),
    Compare(Reg, Cmp, bool, Reg, Operand),
    /// 最后一项：溢出时是否报故障（否则写 0）。
    Arith(Reg, ArithOp, Number, Reg, Operand, bool),
    MulAdd(Reg, Reg, i32, Reg),
    /// i32 与 `fix` 互转，都不失败；为真时是 i32 转 `fix`。
    Convert(Reg, bool, Reg),
    Extend(Reg, Reg, u8),
    Select(Reg, Reg, Reg, Reg),
    Check(Fault, Reg),
    /// 是否总计燃料；字节码位置各一项。
    Charge(bool, Vec<u32>),
    LoadResource(Reg, u16),
    StoreResource(u16, Reg),
    /// 数组元素里的字：最后一项是它的下标投影在字节码里的位置。
    LoadElement(Reg, u16, Reg, u32),
    LoadElementPair(Reg, Reg, u16, Reg, u32),
    StoreElement(u16, Reg, Reg, u32),
    StoreElementPair(u16, Reg, Reg, Reg, u32),
    CheckElement(u16, Reg),
    NextEntity(Reg, Reg, Reg),
    /// 绑定槽、实体、实体来自的游标。
    Bind(u16, Reg, Option<Reg>),
    CheckBound(u16),
    ValidBound(Reg, u16),
    LoadBound(Reg, u16, u16),
    LoadBoundPair(Reg, Reg, u16, u16),
    StoreBound(u16, u16, Reg),
    StoreBoundPair(u16, u16, Reg, Reg),
    Table(Reg, Reg, u16),
    FillCell(Reg, Reg, [Reg; 3]),
    Floor(Reg, Reg),
    /// 是否 `fix`、源、是否可能越界。
    Abs(Reg, bool, Reg, bool),
    /// 是否从 `fix` 来、目标位数、目标有无符号。
    Narrow(Reg, Reg, bool, u8, bool),
    FloorToInt(Reg, Reg, u8, bool),
    FloatWide(Reg, faux_mid::ir::FloatOp, Reg, Reg),
    AddMul(Reg, Reg, Reg, Reg),
    FixToF32(Reg, Reg),
    F32ToF64(Reg, Reg),
    MulF32(Reg, Reg, Reg),
    /// 只看字的运算；是否不会失败。
    Eval(Reg, Vec<Reg>, bool),
    /// 交给 `opt_step`；是否可以在结果没人读时删去。
    Step(bool),
}

#[derive(Clone, Debug)]
enum End {
    Jump(usize),
    Branch(Cmp, bool, Reg, Operand, usize, usize),
    /// 有符号闭区间 [低, 高) 内去前者，否则去后者。
    Within(Reg, i32, u32, usize, usize),
    /// 交回执行循环的指令，之后可能从这些块再进来。
    Exit(Vec<usize>),
}

struct Block {
    nodes: Vec<(u32, Node)>,
    end: End,
    end_pc: u32,
    /// 恢复表里的位置：只有恢复表列出的寄存器有值，前面学到的事实不能带过来。
    resume: bool,
}

#[derive(Clone, Copy)]
enum Fact {
    Const(u64),
    Copy(Reg),
    Compare(Cmp, bool, Reg, Operand),
    /// 这个 `fix` 向下取整。
    Floor(Reg),
}

/// 译码时已知怎么走到的位置。
#[derive(Clone)]
struct Located {
    base: Base,
    path: Vec<u32>,
    /// 数组下标：放下标的寄存器、下标投影的字节码位置；之后的字段在 `inner` 里。
    index: Option<(Reg, usize)>,
    inner: Vec<u32>,
}
#[derive(Clone, Copy)]
enum Base {
    Resource(u32),
    /// 绑定槽、组件。
    Component(u16, u32),
}

/// 链接好的一次访问。
enum Access {
    Resource(u16),
    Element(u16, Reg, u32),
    Bound(u16, u16),
}

const I32: Number = Number::Integer { bits: 32, signed: true, overflow: Overflow::Check };

fn negate(cmp: Cmp) -> Cmp {
    match cmp {
        Cmp::Eq => Cmp::Ne,
        Cmp::Ne => Cmp::Eq,
        Cmp::Lt => Cmp::Ge,
        Cmp::Ge => Cmp::Lt,
        Cmp::Gt => Cmp::Le,
        Cmp::Le => Cmp::Gt,
    }
}

fn mirror(cmp: Cmp) -> Cmp {
    match cmp {
        Cmp::Lt => Cmp::Gt,
        Cmp::Gt => Cmp::Lt,
        Cmp::Le => Cmp::Ge,
        Cmp::Ge => Cmp::Le,
        same => same,
    }
}

fn compare(cmp: Cmp, signed: bool, left: u64, right: u64) -> bool {
    eval::holds(cmp, if signed { (left as i64).cmp(&(right as i64)) } else { left.cmp(&right) })
}

/// 有符号比较立即数成立的半开区间；两端用 i64 的极值表示无界。
fn interval(cmp: Cmp, imm: i32) -> Option<(i64, i64)> {
    let imm = i64::from(imm);
    match cmp {
        Cmp::Lt => Some((i64::MIN, imm)),
        Cmp::Le => Some((i64::MIN, imm + 1)),
        Cmp::Gt => Some((imm + 1, i64::MAX)),
        Cmp::Ge => Some((imm, i64::MAX)),
        Cmp::Eq | Cmp::Ne => None,
    }
}

/// 可能报除零的算术：除数不是非零常量。
fn divides(op: ArithOp, right: Operand) -> bool {
    matches!(op, ArithOp::Div | ArithOp::Rem) && !matches!(right, Operand::Imm(value) if value != 0)
}

impl Node {
    fn reads(&self, op: &Ins, mut each: impl FnMut(Reg)) {
        let mut operand = |right: &Operand| if let Operand::Reg(reg) = right { each(*reg) };
        match self {
            Node::Word(..) | Node::Charge(..) | Node::LoadResource(..) => {}
            Node::Compare(_, _, _, left, right) | Node::Arith(_, _, _, left, right, _) => {
                operand(right);
                each(*left);
            }
            Node::MulAdd(_, left, _, right) => [*left, *right].into_iter().for_each(each),
            Node::Move(_, src) | Node::Convert(_, _, src) | Node::Extend(_, src, _) | Node::Check(_, src)
            | Node::StoreResource(_, src) | Node::LoadElement(_, _, src, _) | Node::LoadElementPair(_, _, _, src, _)
            | Node::CheckElement(_, src) | Node::StoreBound(_, _, src) | Node::Table(_, src, _) | Node::Floor(_, src)
            | Node::Abs(_, _, src, _) | Node::Narrow(_, src, ..) | Node::NextEntity(_, _, src) | Node::FloorToInt(_, src, ..)
            | Node::FixToF32(_, src) | Node::F32ToF64(_, src) => each(*src),
            Node::AddMul(_, first, second, third) => [*first, *second, *third].into_iter().for_each(each),
            Node::CheckBound(_) | Node::ValidBound(..) | Node::LoadBound(..) | Node::LoadBoundPair(..) => {}
            Node::Bind(_, entity, cursor) => std::iter::once(*entity).chain(*cursor).for_each(each),
            Node::StoreElement(_, left, right, _) | Node::StoreBoundPair(_, _, left, right)
            | Node::FloatWide(_, _, left, right) | Node::MulF32(_, left, right) => [*left, *right].into_iter().for_each(each),
            Node::StoreElementPair(_, index, left, right, _) => [*index, *left, *right].into_iter().for_each(each),
            Node::FillCell(layer, index, color) => [*layer, *index].into_iter().chain(*color).for_each(each),
            Node::Eval(_, args, _) => args.iter().copied().for_each(each),
            Node::Select(_, test, yes, no) => [*test, *yes, *no].into_iter().for_each(each),
            Node::Step(_) => match op {
                Ins::Opt(op) => op.reads().into_iter().for_each(each),
                Ins::Resource(..) => {}
                _ => unreachable!(),
            },
        }
    }

    fn writes(&self, op: &Ins, mut each: impl FnMut(Reg)) {
        match self {
            Node::Word(dst, _) | Node::Move(dst, _) | Node::Compare(dst, ..) | Node::Arith(dst, ..)
            | Node::MulAdd(dst, ..) | Node::Convert(dst, ..) | Node::Extend(dst, ..) | Node::Select(dst, ..)
            | Node::LoadResource(dst, _) | Node::LoadElement(dst, ..) | Node::ValidBound(dst, _) | Node::LoadBound(dst, ..)
            | Node::Table(dst, ..) | Node::Floor(dst, _) | Node::Abs(dst, ..) | Node::Narrow(dst, ..)
            | Node::FloatWide(dst, ..) | Node::Eval(dst, ..) | Node::FloorToInt(dst, ..) | Node::AddMul(dst, ..)
            | Node::FixToF32(dst, _) | Node::F32ToF64(dst, _) | Node::MulF32(dst, ..) => each(*dst),
            Node::LoadElementPair(first, second, ..) | Node::LoadBoundPair(first, second, ..) => {
                each(*first);
                each(*second);
            }
            Node::NextEntity(tag, entity, cursor) => [*tag, *entity, *cursor].into_iter().for_each(each),
            Node::Check(..) | Node::Charge(..) | Node::StoreResource(..) | Node::StoreElement(..) | Node::StoreElementPair(..)
            | Node::CheckElement(..) | Node::Bind(..) | Node::CheckBound(_) | Node::StoreBound(..) | Node::StoreBoundPair(..)
            | Node::FillCell(..) => {}
            Node::Step(_) => match op {
                Ins::Opt(op) => op.writes().into_iter().for_each(each),
                Ins::Resource(dst, _) => each(*dst),
                _ => unreachable!(),
            },
        }
    }

    /// 不失败、不碰世界，结果没人读就可以删，也可以和计费换位。
    fn pure(&self) -> bool {
        match self {
            Node::Word(..) | Node::Move(..) | Node::Compare(..) | Node::MulAdd(..) | Node::Extend(..)
            | Node::Convert(..) | Node::Select(..) | Node::Table(..) | Node::Floor(..) | Node::FloatWide(..)
            | Node::ValidBound(..) | Node::AddMul(..) | Node::FixToF32(..) | Node::F32ToF64(..) | Node::MulF32(..) => true,
            Node::Abs(.., fails) => !fails,
            Node::Eval(_, _, pure) => *pure,
            Node::Arith(_, op, _, _, right, fails) => !fails && !divides(*op, *right),
            Node::Step(removable) => *removable,
            _ => false,
        }
    }
}

/// 结果没人读时可以删去的 `opt_step` 指令。
fn removable(op: &OptOp) -> bool {
    use OptOp::*;
    matches!(
        op,
        Entry(..) | Value(..) | Clone(..) | Float(..) | FloatCompare(..) | TotalCompare(..) | Bound(..) | Bits(..)
            | Clamp(..) | InBounds(..) | SelectSide(..) | EntryName(..) | TextPayload(..) | TextWord(..)
            | Unary(_, crate::opt::Unary::Floor | crate::opt::Unary::SinTurns | crate::opt::Unary::CosTurns
                | crate::opt::Unary::FitI32, ..)
    )
}

/// 交给执行循环的指令里只写不读的目的寄存器。只列能确定的几种。
fn destination(op: &Ins) -> Option<Reg> {
    match op {
        Ins::Read(dst, _) | Ins::Invoke { dst, .. } | Ins::Equal(dst, ..) | Ins::RegistryLookup(dst, ..)
        | Ins::IntegerRepr(dst, _) | Ins::BorrowRead(dst, _) | Ins::OpenEntities(dst, _) | Ins::OpenQuery(dst, ..)
        | Ins::Resource(dst, _) => Some(*dst),
        _ => None,
    }
}

/// 交给执行循环的指令会不会改写它提到的这个寄存器。执行形指令不区分读写，能确定只读的几种
/// 之外都当作会改写。
fn written(op: &Ins, reg: Reg) -> bool {
    match op {
        Ins::Return(_) | Ins::Branch(..) | Ins::Write(..) | Ins::Put(..) | Ins::Remove(..) | Ins::Insert(..)
        | Ins::Erase(..) | Ins::Sort(_) | Ins::Clear(_) | Ins::DestroyEntity(_) | Ins::Attach(..) | Ins::Emit(..) => false,
        op => destination(op).is_none_or(|dst| dst == reg),
    }
}

/// 不装卸组件、不生灭实体的执行形指令：绑定好的组件仍然有效。
fn steady_exit(op: &Ins) -> bool {
    matches!(op, Ins::Read(..) | Ins::Equal(..) | Ins::RegistryLookup(..) | Ins::IntegerRepr(..) | Ins::BorrowRead(..)
        | Ins::OpenEntities(..) | Ins::OpenQuery(..) | Ins::Resource(..) | Ins::Write(..) | Ins::Put(..) | Ins::Remove(..)
        | Ins::Insert(..) | Ins::Erase(..) | Ins::Sort(_) | Ins::Clear(_) | Ins::Emit(..))
}

/// 完全不改世界的指令：刚取的数组元素位置仍然有效。
fn quiet(op: &Ins) -> bool {
    match op {
        Ins::Opt(op) => !matches!(op, OptOp::StoreWord(..) | OptOp::Store(..) | OptOp::StorePair(..) | OptOp::Spawn(_)
            | OptOp::Local(..) | OptOp::TakeLocal(..) | OptOp::Release(_) | OptOp::Start(..)),
        op => matches!(op, Ins::Equal(..) | Ins::RegistryLookup(..) | Ins::IntegerRepr(..) | Ins::BorrowRead(..) | Ins::Resource(..)),
    }
}

/// 只看字寄存器、写一个字的运算；第二项是不会失败。
fn wordwise(op: &OptOp) -> Option<bool> {
    use crate::opt::Unary;
    Some(match op {
        OptOp::Float(..) | OptOp::FloatCompare(..) | OptOp::TotalCompare(..) | OptOp::Bound(..) | OptOp::Bits(..) | OptOp::Clamp(..)
        | OptOp::InBounds(..) => true,
        OptOp::Unary(_, unary, ..) => !matches!(unary, Unary::Abs),
        OptOp::Convert(..) | OptOp::Shift(_, None, ..) => false,
        _ => return None,
    })
}

/// 整数类型的值域是否都落在另一个里。
fn widens(from: Number, to: Number) -> bool {
    let (Number::Integer { bits, signed, .. }, Number::Integer { bits: wide, signed: target, .. }) = (from, to) else { return false };
    if signed == target { bits <= wide } else { target && bits < wide }
}

/// 寄存器集合。
#[derive(Clone, PartialEq)]
struct Bits(Vec<u64>);
impl Bits {
    fn new(count: usize) -> Self { Self(vec![0; count.div_ceil(64)]) }
    fn has(&self, reg: Reg) -> bool { self.0[reg / 64] >> (reg % 64) & 1 != 0 }
    fn add(&mut self, reg: Reg) { self.0[reg / 64] |= 1 << (reg % 64); }
    fn drop(&mut self, reg: Reg) { self.0[reg / 64] &= !(1 << (reg % 64)); }
    fn merge(&mut self, other: &Self) { for (left, right) in self.0.iter_mut().zip(&other.0) { *left |= right; } }
}

struct Builder<'a> {
    func: &'a Function,
    symbols: &'a [u32],
    world: &'a World,
    cfg: &'a faux_exec::ir::Config,
    /// 整个函数里只写过一次、写的是常量的寄存器。
    consts: Vec<Option<u64>>,
    /// 只写过一次、走法已知的位置寄存器。
    places: Vec<Option<Located>>,
    /// 只为读回来而建的局部，以及它的借用：里面就是这个字寄存器的值。
    aliases: Vec<Option<Reg>>,
    /// 不译的字节码位置：并进了别的指令，或者没有作用。
    skips: Vec<bool>,
    /// 注册表行的取用：条目名转换的位置 → 条目寄存器、（叶寄存器、附表）。
    tables: std::collections::BTreeMap<usize, (Reg, Vec<(Reg, u16)>)>,
    /// 有别的入口的字节码位置。
    joins: Vec<bool>,
    /// 每个寄存器被读的次数（恢复表里列出也算一次）；执行形指令提到的都算读。
    reads: Vec<u32>,
    writes: Vec<u32>,
    blocks: Vec<Block>,
    /// 字节码位置 → 以它开头的块。
    starts: Vec<usize>,
    image: Image,
}

impl Image {
    /// 译一个优化函数。寄存器或指令数超出 16 位编号的函数没有映像。
    pub(super) fn build(func: &Function, symbols: &[u32], world: &World, cfg: &faux_exec::ir::Config) -> Option<Self> {
        let limit = usize::from(u16::MAX);
        if func.registers.words >= limit || func.ops.len() * 2 >= limit {
            return None;
        }
        let mut builder = Builder {
            func,
            symbols,
            world,
            cfg,
            consts: vec![None; func.types.len()],
            places: vec![],
            aliases: vec![None; func.types.len()],
            skips: vec![false; func.ops.len()],
            tables: Default::default(),
            joins: vec![false; func.ops.len() + 1],
            reads: vec![0; func.types.len()],
            writes: vec![0; func.types.len()],
            blocks: vec![],
            starts: vec![usize::MAX; func.ops.len() + 1],
            image: Image { code: vec![], pcs: vec![], entries: vec![NONE; func.ops.len() + 1], ariths: vec![],
                charges: vec![], words: vec![], arrays: vec![], binds: vec![], spans: vec![], tables: vec![], evals: vec![] },
        };
        builder.scan()?;
        builder.split();
        builder.thread();
        builder.simplify();
        builder.bound();
        builder.thread();
        builder.merge();
        builder.step_in_place();
        builder.settle_checks();
        builder.sink_charges();
        builder.sweep();
        builder.fuse();
        builder.encode()
    }
}

impl Builder<'_> {
    /// 单次写的常量、走法已知的位置、不必建的局部和注册表行。
    fn scan(&mut self) -> Option<()> {
        let func = self.func;
        let count = func.types.len();
        self.writes[..func.params].fill(2);
        for op in &func.ops {
            match op {
                Ins::Opt(op) => {
                    op.writes().into_iter().for_each(|reg| self.writes[reg] += 1);
                    op.reads().into_iter().for_each(|reg| self.reads[reg] += 1);
                }
                other => crate::code::mentions(other, &mut |reg| {
                    self.writes[reg] += u32::from(written(other, reg));
                    if destination(other) != Some(reg) { self.reads[reg] += 1; }
                }),
            }
            for target in crate::lower::targets_mut(&mut op.clone()) { self.joins[*target] = true; }
        }
        for resume in &func.resume {
            self.joins[resume.pc] = true;
            for reg in resume.slots.iter().chain(&resume.window).flat_map(|carried| &carried.regs) { self.reads[*reg] += 1; }
        }
        let mut cursors = vec![None; count];
        for op in &func.ops {
            match op {
                Ins::Opt(OptOp::Word(dst, word)) if self.writes[*dst] == 1 => self.consts[*dst] = Some(*word),
                Ins::Opt(OptOp::NextEntity(_, entity, cursor, _)) if self.writes[*entity] == 1 => cursors[*entity] = Some(*cursor),
                _ => {}
            }
        }
        self.places = vec![None; count];
        // 定义支配使用，但编排顺序不保证先见到定义，所以扫到不再变化为止。
        loop {
            let mut changed = false;
            for (pc, op) in func.ops.iter().enumerate() {
                let symbol = self.symbols[pc];
                let (dst, place) = match op {
                    Ins::Resource(dst, _) => (*dst, Some(Located { base: Base::Resource(symbol), path: vec![], index: None, inner: vec![] })),
                    Ins::Opt(OptOp::Component(dst, entity, _)) if self.places[*dst].is_none() && self.writes[*dst] == 1 => {
                        let row = cursors[*entity].and_then(|cursor| {
                            let Ty::EntityCursor(keys) = &func.types[cursor] else { return None };
                            let field = keys.iter().position(|key| self.world.component_id(key) == symbol)?;
                            Some((self.side(cursor), field as u16))
                        });
                        let slot = u16::try_from(self.image.binds.len()).ok()?;
                        self.image.binds.push(Bind { component: symbol, column: self.world.component_column(symbol)?, row });
                        (*dst, Some(Located { base: Base::Component(slot, symbol), path: vec![], index: None, inner: vec![] }))
                    }
                    Ins::Opt(OptOp::Project(dst, src, Step::Field(_))) => (*dst, self.places[*src].clone().map(|mut place| {
                        if place.index.is_some() { place.inner.push(symbol) } else { place.path.push(symbol) }
                        place
                    })),
                    Ins::Opt(OptOp::Project(dst, src, Step::Index(index) | Step::CheckedIndex(index, _))) => {
                        (*dst, self.places[*src].clone().filter(|place| place.index.is_none() && matches!(place.base, Base::Resource(_))).map(|mut place| {
                            place.index = Some((*index, pc));
                            place
                        }))
                    }
                    _ => continue,
                };
                if self.writes[dst] == 1 && self.places[dst].is_none() && place.is_some() {
                    self.places[dst] = place;
                    changed = true;
                }
            }
            if !changed { break; }
        }
        self.find_aliases();
        self.find_tables();
        Some(())
    }

    /// 从一个字建的局部，如果只被（隔着借用）读回来，读到的就是那个字：局部、借用和它的激活都不必有。
    fn find_aliases(&mut self) {
        let func = self.func;
        let borrow = |op: &Ins| match op {
            Ins::IntegerRepr(dst, src) | Ins::BorrowRead(dst, src) => Some((*dst, *src)),
            _ => None,
        };
        let loaded = |reg: Reg| func.ops.iter().filter(|op| matches!(op, Ins::Opt(OptOp::LoadWord(_, src)) if *src == reg)).count() as u32;
        let mut kept = std::collections::BTreeSet::new();
        for (pc, op) in func.ops.iter().enumerate() {
            let (dst, src, activation) = match op {
                Ins::Opt(OptOp::Local(dst, src, _, activation, _)) => (*dst, *src, *activation),
                Ins::Opt(OptOp::TakeLocal(_, _, _, activation)) => { kept.insert(*activation); continue; }
                _ => continue,
            };
            let borrows: Vec<(usize, Reg)> = func.ops.iter().enumerate()
                .filter_map(|(at, op)| borrow(op).filter(|(_, from)| *from == dst).map(|(to, _)| (at, to))).collect();
            let simple = matches!(func.registers.entries[src], Register::Word(..)) && self.writes[src] == 1 && self.writes[dst] == 1
                && self.reads[dst] == borrows.len() as u32 + loaded(dst)
                && borrows.iter().all(|&(_, reg)| self.writes[reg] == 1 && self.reads[reg] == loaded(reg));
            if !simple { kept.insert(activation); continue; }
            self.aliases[dst] = Some(src);
            self.skips[pc] = true;
            for (at, reg) in borrows {
                self.aliases[reg] = Some(src);
                self.skips[at] = true;
            }
        }
        for (pc, op) in func.ops.iter().enumerate() {
            if let Ins::Opt(OptOp::Release(activation) | OptOp::Activate(activation)) = op && !kept.contains(activation) { self.skips[pc] = true; }
        }
    }

    /// 紧挨着的“条目名、查表、拆叶”三条合成按条目编号取列。
    fn find_tables(&mut self) {
        let func = self.func;
        for pc in 0..func.ops.len().saturating_sub(2) {
            let [Ins::Opt(OptOp::EntryName(name, entry)), Ins::RegistryLookup(row, key, rows), Ins::Opt(OptOp::Unpack(dsts, shape, src)), ..]
                = &func.ops[pc..] else { continue };
            if key != name || src != row || self.reads[*name] != 1 || self.reads[*row] != 1
                || self.joins[pc + 1] || self.joins[pc + 2] || dsts.contains(entry)
            {
                continue;
            }
            let ids = &self.world.runtime_ids().entries;
            let Some(mut found) = rows.iter().map(|(name, row)| Some((ids.resolve(name)?, row))).collect::<Option<Vec<_>>>() else { continue };
            found.sort_by_key(|(id, _)| *id);
            // 按条目编号排成稠密的列。模组新增的条目编号接在本体之后，中间的空位不属于这个注册表，不会取到，
            // 用第一行填上；空位太多时不建表。
            let (Some(&(first, filler)), Some(&(last, _))) = (found.first(), found.last()) else { continue };
            if (last - first) as usize > found.len() * 8 + 256 { continue; }
            let mut leaves = vec![];
            let mut rows = found.iter().peekable();
            if (first..=last).any(|id| {
                let row = rows.next_if(|(found, _)| *found == id).map_or(filler, |(_, row)| *row);
                let mut cells = vec![];
                let plain = opt::cells(shape, row, self.world, &mut cells);
                leaves.push(cells);
                !plain
            }) { continue; }
            let Ok(base) = u16::try_from(self.image.tables.len() + dsts.len()) else { continue };
            let base = base - dsts.len() as u16;
            for index in 0..dsts.len() {
                let text = matches!(leaves[0][index], opt::Cell::Text(_));
                self.image.tables.push(if text {
                    Column::Texts(first, leaves.iter().map(|row| match &row[index] { opt::Cell::Text(text) => text.clone(), _ => unreachable!() }).collect())
                } else {
                    Column::Words(first, leaves.iter().map(|row| match &row[index] { opt::Cell::Word(word) => *word, _ => unreachable!() }).collect())
                });
            }
            self.tables.insert(pc, (*entry, dsts.iter().copied().zip(base..).collect()));
            self.skips[pc + 1] = true;
            self.skips[pc + 2] = true;
        }
    }

    /// 在字节码位置 `at` 用一个走法已知的位置：带下标的，从取下标到这里世界和下标都不能变。
    fn reachable_place(&self, reg: Reg, at: usize) -> Option<&Located> {
        let place = self.places[reg].as_ref()?;
        if let Some((index, from)) = place.index {
            let steady = from < at && (from + 1..at).all(|pc| quiet(&self.func.ops[pc]) && match &self.func.ops[pc] {
                Ins::Opt(op) => !op.writes().contains(&index),
                other => destination(other) != Some(index),
            }) && !self.joins[from + 1..=at].contains(&true);
            if !steady { return None; }
        }
        Some(place)
    }

    /// 链接位置（再走 `more` 这些字段）上的一个字。
    fn access(&mut self, reg: Reg, more: &[u32], at: usize) -> Option<Access> {
        let mut place = self.reachable_place(reg, at)?.clone();
        if place.index.is_some() { place.inner.extend(more) } else { place.path.extend(more) }
        let data = self.world.native_read();
        match (place.base, place.index) {
            (Base::Resource(id), None) => {
                let plan = data.link_resource_word(id, &place.path).ok()?;
                data.load_resource_word(&plan).ok()?;
                self.image.words.push((plan, place.path.len() as u64));
                Some(Access::Resource(u16::try_from(self.image.words.len() - 1).ok()?))
            }
            (Base::Resource(id), Some((index, pc))) => {
                let plan = data.link_resource_array(id, &place.path, &place.inner).ok().filter(|plan| plan.width() == 1)?;
                Some(Access::Element(self.array(plan)?, index, pc as u32))
            }
            (Base::Component(slot, component), _) => {
                let span = data.link_component_word(component, &place.path).ok()?;
                self.image.spans.push(span);
                Some(Access::Bound(slot, u16::try_from(self.image.spans.len() - 1).ok()?))
            }
        }
    }

    fn array(&mut self, plan: ResourceArrayPlan) -> Option<u16> {
        self.image.arrays.push(plan);
        u16::try_from(self.image.arrays.len() - 1).ok()
    }

    /// 链接两个字段的平铺记录；第二项是存放次序与给出的次序相反。
    fn access_pair(&mut self, reg: Reg, fields: [&str; 2], at: usize) -> Option<(Access, bool)> {
        let place = self.reachable_place(reg, at)?.clone();
        let ids = &self.world.runtime_ids().fields;
        let ids = [ids.resolve(fields[0])?, ids.resolve(fields[1])?];
        let data = self.world.native_read();
        match (place.base, place.index) {
            (Base::Resource(_), None) => None,
            (Base::Resource(id), Some((index, pc))) => {
                let single = |field: u32| {
                    let inner: Vec<u32> = place.inner.iter().copied().chain([field]).collect();
                    data.link_resource_array(id, &place.path, &inner).ok().map(|plan| plan.inside())
                };
                let swapped = single(ids[0])? > single(ids[1])?;
                let plan = data.link_resource_array(id, &place.path, &place.inner).ok().filter(|plan| plan.width() == 2)?;
                Some((Access::Element(self.array(plan)?, index, pc as u32), swapped))
            }
            (Base::Component(slot, component), _) => {
                let single = |field: u32| {
                    let path: Vec<u32> = place.path.iter().copied().chain([field]).collect();
                    data.link_component_word(component, &path).ok().map(|span| span.offset())
                };
                let swapped = single(ids[0])? > single(ids[1])?;
                let span = data.link_field_span(component, &place.path).ok().filter(|span| span.width() == 2)?;
                self.image.spans.push(span);
                Some((Access::Bound(slot, u16::try_from(self.image.spans.len() - 1).ok()?), swapped))
            }
        }
    }

    /// 能放进立即数的常量。`i32::MAX` 除外：“大于它”要写成“不小于它加一”，加一就放不下了，而被比较的
    /// 可能是更宽的数。
    fn operand(&self, reg: Reg) -> Operand {
        match self.consts[reg].map(|word| i32::try_from(word as i64)) {
            Some(Ok(value)) if value != i32::MAX => Operand::Imm(value),
            _ => Operand::Reg(reg),
        }
    }

    /// 比较规整成左边是寄存器。无符号的大小比较只在转移里（`branch`）用非负立即数，否则两边都留寄存器。
    fn comparison(&self, cmp: Cmp, signed: bool, left: Reg, right: Reg, branch: bool) -> (Cmp, bool, Reg, Operand) {
        if !signed && !matches!(cmp, Cmp::Eq | Cmp::Ne)
            && !(branch && [left, right].iter().all(|reg| !matches!(self.operand(*reg), Operand::Imm(..0))))
        {
            return (cmp, signed, left, Operand::Reg(right));
        }
        match (self.operand(left), self.operand(right)) {
            (Operand::Imm(value), Operand::Reg(right)) => (mirror(cmp), signed, right, Operand::Imm(value)),
            (_, right) => (cmp, signed, left, right),
        }
    }

    fn split(&mut self) {
        let func = self.func;
        let count = func.ops.len();
        // 常量资源的根和紧跟的整读由执行循环合并处理；其余的根在这里造，没人要逻辑位置时随后删去。
        let rooted: Vec<bool> = func.ops.iter().enumerate().map(|(pc, op)| matches!((op, func.ops.get(pc + 1)),
            (Ins::Resource(dst, _), Some(Ins::Read(_, src))) if dst == src)).collect();
        let mut leader = vec![false; count + 1];
        leader[0] = true;
        let mut targets = vec![vec![]; count];
        for (pc, op) in func.ops.iter().enumerate() {
            if self.skips[pc] { continue; }
            let mut op = op.clone();
            targets[pc] = crate::lower::targets_mut(&mut op).into_iter().map(|target| *target).collect();
            for &target in &targets[pc] { leader[target] = true; }
            if !matches!(op, Ins::Opt(_) | Ins::Resource(..)) || rooted[pc] || !targets[pc].is_empty() { leader[pc + 1] = true; }
        }
        for resume in &func.resume { leader[resume.pc] = true; }
        let mut next = 0;
        for (pc, leader) in leader.iter().enumerate().take(count) {
            if *leader { self.starts[pc] = next; next += 1; }
        }
        let mut pc = 0;
        while pc < count {
            let resume = pc != 0 && func.resume.iter().any(|resume| resume.pc == pc);
            let mut nodes = vec![];
            let (end, end_pc) = loop {
                let at = pc as u32;
                let goto = |target: usize| self.starts[target];
                match &func.ops[pc] {
                    _ if self.skips[pc] => {}
                    Ins::Jump(target) => break (End::Jump(goto(*target)), at),
                    Ins::Branch(test, yes, no) => {
                        break (End::Branch(Cmp::Ne, false, *test, Operand::Imm(0), goto(*yes), goto(*no)), at);
                    }
                    Ins::Opt(OptOp::CompareBranch(cmp, signed, left, right, yes, no)) => {
                        let (cmp, signed, left, right) = self.comparison(*cmp, *signed, *left, *right, true);
                        break (End::Branch(cmp, signed, left, right, goto(*yes), goto(*no)), at);
                    }
                    Ins::Opt(OptOp::TagBranch(tag, index, yes, no)) => {
                        break (End::Branch(Cmp::Eq, false, *tag, Operand::Imm(*index as i32), goto(*yes), goto(*no)), at);
                    }
                    Ins::Opt(OptOp::ChargeJump(class, target)) => {
                        nodes.push((at, Node::Charge(!matches!(class, ChargeClass::Inherited), vec![at])));
                        break (End::Jump(goto(*target)), at);
                    }
                    Ins::Resource(..) if !rooted[pc] => nodes.push((at, Node::Step(true))),
                    Ins::Opt(op) => self.translate(pc, op, &mut nodes),
                    _ => break (End::Exit(self.after(pc, &targets[pc])), at),
                }
                pc += 1;
                if leader[pc] { break (End::Jump(self.starts[pc]), at); }
            };
            pc = end_pc as usize + 1;
            self.blocks.push(Block { nodes, end, end_pc, resume });
        }
    }

    fn after(&self, pc: usize, targets: &[usize]) -> Vec<usize> {
        let mut next: Vec<usize> = targets.iter().map(|target| self.starts[*target]).collect();
        if !matches!(self.func.ops[pc], Ins::Return(_) | Ins::Yield(_) | Ins::Back(_)) && pc + 1 < self.func.ops.len() {
            next.push(self.starts[pc + 1]);
        }
        next
    }

    /// 译一条字层面指令。位置照样可以造出来（`Step(true)`），有人要逻辑位置时才留下。
    fn translate(&mut self, pc: usize, op: &OptOp, nodes: &mut Vec<(u32, Node)>) {
        let at = pc as u32;
        if let Some((entry, leaves)) = self.tables.get(&pc) {
            nodes.extend(leaves.iter().map(|(dst, table)| (at, Node::Table(*dst, *entry, *table))));
            return;
        }
        let word = |access: Access, dst: Reg| match access {
            Access::Resource(plan) => Node::LoadResource(dst, plan),
            Access::Element(plan, index, from) => Node::LoadElement(dst, plan, index, from),
            Access::Bound(slot, span) => Node::LoadBound(dst, slot, span),
        };
        match op {
            OptOp::NextEntity(tag, entity, cursor, [0, 1]) => return nodes.push((at, Node::NextEntity(*tag, *entity, *cursor))),
            _ => {}
        }
        let direct = match op {
            OptOp::Component(dst, entity, _) => match &self.places[*dst] {
                Some(Located { base: Base::Component(slot, _), .. }) => {
                    let row = self.image.binds[usize::from(*slot)].row.is_some();
                    let cursor = row.then(|| self.func.ops.iter().find_map(|op| match op {
                        Ins::Opt(OptOp::NextEntity(_, found, cursor, _)) if found == entity => Some(*cursor),
                        _ => None,
                    })).flatten();
                    nodes.push((at, Node::Bind(*slot, *entity, cursor)));
                    Some(Node::Step(true))
                }
                _ => None,
            },
            OptOp::Project(dst, src, Step::Field(_)) if self.places[*dst].is_some() => match self.reachable_place(*src, pc) {
                Some(Located { base: Base::Component(slot, _), .. }) => {
                    nodes.push((at, Node::CheckBound(*slot)));
                    Some(Node::Step(true))
                }
                Some(_) => Some(Node::Step(true)),
                None => None,
            },
            OptOp::Project(dst, _, Step::Index(index) | Step::CheckedIndex(index, _)) => match self.places[*dst].clone() {
                Some(Located { base: Base::Resource(id), path, .. }) => {
                    let plan = self.world.native_read().link_resource_array(id, &path, &[]).ok();
                    plan.and_then(|plan| self.array(plan)).map(|plan| {
                        nodes.push((at, Node::CheckElement(plan, *index)));
                        Node::Step(true)
                    })
                }
                _ => None,
            },
            OptOp::LoadWord(dst, src) => match self.aliases[*src] {
                Some(value) => Some(Node::Move(*dst, value)),
                None => self.access(*src, &[], pc).map(|access| word(access, *dst)),
            },
            OptOp::LoadField(dst, src, _) => self.access(*src, &[self.symbols[pc]], pc).map(|access| word(access, *dst)),
            OptOp::StoreWord(dst, src) => self.access(*dst, &[], pc).map(|access| match access {
                Access::Resource(plan) => Node::StoreResource(plan, *src),
                Access::Element(plan, index, from) => Node::StoreElement(plan, index, *src, from),
                Access::Bound(slot, span) => Node::StoreBound(slot, span, *src),
            }),
            OptOp::LoadPair(first, second, src, [left, right]) => self.access_pair(*src, [left, right], pc).map(|(access, swapped)| {
                let (first, second) = if swapped { (*second, *first) } else { (*first, *second) };
                match access {
                    Access::Element(plan, index, from) => Node::LoadElementPair(first, second, plan, index, from),
                    Access::Bound(slot, span) => Node::LoadBoundPair(first, second, slot, span),
                    Access::Resource(_) => unreachable!(),
                }
            }),
            OptOp::StorePair(dst, first, second, crate::opt::Shape::Record(fields), _) => {
                self.access_pair(*dst, [&fields[0].0, &fields[1].0], pc).map(|(access, swapped)| {
                    let (first, second) = if swapped { (*second, *first) } else { (*first, *second) };
                    match access {
                        Access::Element(plan, index, from) => Node::StoreElementPair(plan, index, first, second, from),
                        Access::Bound(slot, span) => Node::StoreBoundPair(slot, span, first, second),
                        Access::Resource(_) => unreachable!(),
                    }
                })
            }
            OptOp::CheckPlace(src) => match self.reachable_place(*src, pc) {
                Some(Located { base: Base::Component(slot, _), .. }) => Some(Node::CheckBound(*slot)),
                Some(_) => return,
                None => None,
            },
            OptOp::Valid(dst, src) => match self.reachable_place(*src, pc) {
                Some(Located { base: Base::Component(slot, _), .. }) => Some(Node::ValidBound(*dst, *slot)),
                Some(_) => Some(Node::Word(*dst, 1)),
                None => None,
            },
            OptOp::FillCell(layer, index, color) => Some(Node::FillCell(*layer, *index, *color)),
            _ => None,
        };
        let node = direct.unwrap_or_else(|| self.node(pc, op));
        nodes.push((at, node));
    }

    /// 译一条只看字的指令；其余的交给 `opt_step`。
    fn node(&mut self, pc: usize, op: &OptOp) -> Node {
        use OptOp as O;
        let arith = |builder: &Self, dst: Reg, op: ArithOp, number: Number, left: Reg, right: Reg, fails: bool| {
            let small = matches!(number, Number::Integer { bits: 32, signed: true, overflow: Overflow::Check });
            if !small { return Node::Arith(dst, op, number, left, Operand::Reg(right), fails); }
            match (op, builder.operand(left), builder.operand(right)) {
                (ArithOp::Add | ArithOp::Mul, Operand::Imm(value), Operand::Reg(right)) => {
                    Node::Arith(dst, op, number, right, Operand::Imm(value), fails)
                }
                (ArithOp::Sub, _, Operand::Imm(value)) if value != i32::MIN => {
                    Node::Arith(dst, ArithOp::Add, number, left, Operand::Imm(-value), fails)
                }
                (ArithOp::Add | ArithOp::Mul, _, right @ Operand::Imm(_)) => Node::Arith(dst, op, number, left, right, fails),
                (ArithOp::Div | ArithOp::Rem, _, right @ Operand::Imm(value)) if value != 0 && value != -1 => {
                    Node::Arith(dst, op, number, left, right, false)
                }
                _ => Node::Arith(dst, op, number, left, Operand::Reg(right), fails),
            }
        };
        match op {
            O::Word(dst, word) => Node::Word(*dst, *word),
            O::Move(dst, src) => Node::Move(*dst, *src),
            O::Compare(dst, cmp, signed, left, right) => {
                let (cmp, signed, left, right) = self.comparison(*cmp, *signed, *left, *right, false);
                Node::Compare(*dst, cmp, signed, left, right)
            }
            O::IsTag(dst, tag, index) => Node::Compare(*dst, Cmp::Eq, false, *tag, Operand::Imm(*index as i32)),
            O::Arith(dst, op, number, left, right) | O::Checked(dst, op, number, left, right)
                if !matches!(op, ArithOp::Shl | ArithOp::Shr) =>
            {
                arith(self, *dst, *op, *number, *left, *right, true)
            }
            // 未溢出标志没人读：只算值。溢出时照样写 0。
            O::Overflowing(dst, ok, op, number, left, right)
                if !matches!(op, ArithOp::Shl | ArithOp::Shr) && self.reads[*ok] == 0 =>
            {
                arith(self, *dst, *op, *number, *left, *right, false)
            }
            O::Convert(dst, I32, Number::Fix, src) => Node::Convert(*dst, true, *src),
            O::Convert(dst, Number::Fix, I32, src) => Node::Convert(*dst, false, *src),
            O::Payload(dst, src, Reinterpret::Signed(width)) => Node::Extend(*dst, *src, 64 - *width),
            O::Payload(dst, src, Reinterpret::Plain) => Node::Move(*dst, *src),
            O::Select(dst, test, yes, no) => Node::Select(*dst, *test, *yes, *no),
            O::Check(kind, test) => Node::Check(*kind, *test),
            O::Charge(class) => Node::Charge(!matches!(class, ChargeClass::Inherited), vec![pc as u32]),
            O::Convert(dst, from @ Number::Integer { bits, signed, .. }, Number::Fix, src) if *bits < 32 || *bits == 32 && *signed => {
                debug_assert!(matches!(from, Number::Integer { .. }));
                Node::Convert(*dst, true, *src)
            }
            O::Convert(dst, from, to, src) if widens(*from, *to) => Node::Move(*dst, *src),
            O::Convert(dst, Number::Fix, Number::Integer { bits: bits @ ..=32, signed, overflow: Overflow::Check }, src) => {
                Node::Narrow(*dst, *src, true, *bits, *signed)
            }
            // 源是无符号 64 位时，最高位会被当成符号，不走这里。
            O::Convert(dst, Number::Integer { bits: from, signed: source, .. }, Number::Integer { bits: bits @ ..=32, signed, overflow: Overflow::Check }, src)
                if *source || *from < 64 => Node::Narrow(*dst, *src, false, *bits, *signed),
            O::Unary(dst, crate::opt::Unary::Floor, _, src) => Node::Floor(*dst, *src),
            O::Unary(dst, crate::opt::Unary::Abs, I32, src) => Node::Abs(*dst, false, *src, true),
            O::Unary(dst, crate::opt::Unary::Abs, Number::Fix, src) => Node::Abs(*dst, true, *src, true),
            O::Float(dst, op @ (faux_mid::ir::FloatOp::Add | faux_mid::ir::FloatOp::Sub | faux_mid::ir::FloatOp::Mul), false, left, right) => {
                Node::FloatWide(*dst, *op, *left, *right)
            }
            O::Convert(dst, Number::Fix, Number::F32, src) => Node::FixToF32(*dst, *src),
            O::Convert(dst, Number::F32, Number::F64, src) => Node::F32ToF64(*dst, *src),
            O::Float(dst, faux_mid::ir::FloatOp::Mul, true, left, right) => Node::MulF32(*dst, *left, *right),
            other => match wordwise(other) {
                Some(pure) => Node::Eval(other.writes()[0], other.reads(), pure),
                None => Node::Step(removable(other)),
            },
        }
    }

    /// 跳到空块的直接接到它的去向；跳到只有一条转移的块时把转移抄过来。
    fn thread(&mut self) {
        let follow = |blocks: &[Block], mut at: usize| {
            for _ in 0..blocks.len() {
                match &blocks[at] {
                    Block { nodes, end: End::Jump(next), resume: false, .. } if nodes.is_empty() && *next != at => at = *next,
                    _ => break,
                }
            }
            at
        };
        for index in 0..self.blocks.len() {
            let end = match &self.blocks[index].end {
                End::Jump(next) => {
                    let next = follow(&self.blocks, *next);
                    match &self.blocks[next] {
                        Block { nodes, end: end @ End::Branch(..), resume: false, end_pc } if nodes.is_empty() => {
                            let end = end.clone();
                            self.blocks[index].end_pc = *end_pc;
                            end
                        }
                        _ => End::Jump(next),
                    }
                }
                End::Branch(cmp, signed, left, right, yes, no) => {
                    End::Branch(*cmp, *signed, *left, *right, follow(&self.blocks, *yes), follow(&self.blocks, *no))
                }
                other => other.clone(),
            };
            self.blocks[index].end = end;
        }
    }

    fn successors(end: &End) -> Vec<usize> {
        match end {
            End::Jump(next) => vec![*next],
            End::Branch(.., yes, no) | End::Within(.., yes, no) => vec![*yes, *no],
            End::Exit(next) => next.clone(),
        }
    }

    /// 块内传播复制、常量和比较；只有一个前驱的块接着用前驱留下的事实。
    fn simplify(&mut self) {
        let mut incoming = vec![0u32; self.blocks.len()];
        incoming[0] = 1;
        for block in &self.blocks {
            for next in Self::successors(&block.end) { incoming[next] += 1; }
        }
        let mut handed: Vec<Option<Vec<(Reg, Fact)>>> = (0..self.blocks.len()).map(|_| None).collect();
        for index in 0..self.blocks.len() {
            let mut facts = handed[index].take().unwrap_or_default();
            if incoming[index] != 1 || self.blocks[index].resume { facts.clear(); }
            let mut nodes = std::mem::take(&mut self.blocks[index].nodes);
            for (pc, node) in &mut nodes {
                let op = &self.func.ops[*pc as usize];
                self.rewrite(node, &facts);
                node.writes(op, |reg| forget(&mut facts, reg));
                let fact = match node {
                    Node::Word(dst, word) => Some((*dst, Fact::Const(*word))),
                    Node::Move(dst, src) if dst != src => Some((*dst, Fact::Copy(*src))),
                    Node::Floor(dst, src) if dst != src => Some((*dst, Fact::Floor(*src))),
                    Node::Compare(dst, cmp, signed, left, right) if left != dst && *right != Operand::Reg(*dst) => {
                        Some((*dst, Fact::Compare(*cmp, *signed, *left, *right)))
                    }
                    _ => None,
                };
                if facts.len() < 48 { facts.extend(fact); }
            }
            let block = &mut self.blocks[index];
            block.nodes = nodes;
            if let End::Branch(cmp, signed, left, right, yes, no) = &block.end {
                let (mut cmp, mut signed, mut left, mut right, yes, no) = (*cmp, *signed, *left, *right, *yes, *no);
                let word = |reg: Reg| self.consts[reg].or_else(|| match find(&facts, reg) {
                    Some(Fact::Const(word)) => Some(word),
                    _ => None,
                });
                if let Some(Fact::Copy(src)) = find(&facts, left) { left = src; }
                if let Operand::Reg(reg) = right && let Some(Fact::Copy(src)) = find(&facts, reg) { right = Operand::Reg(src); }
                if right == Operand::Imm(0) && matches!(cmp, Cmp::Ne | Cmp::Eq)
                    && let Some(Fact::Compare(inner, inner_signed, inner_left, inner_right)) = find(&facts, left)
                {
                    (cmp, signed, left, right) = (if cmp == Cmp::Ne { inner } else { negate(inner) }, inner_signed, inner_left, inner_right);
                }
                let known = word(left).zip(match right {
                    Operand::Imm(value) => Some(i64::from(value) as u64),
                    Operand::Reg(reg) => word(reg),
                });
                block.end = match known {
                    Some((first, second)) => End::Jump(if compare(cmp, signed, first, second) { yes } else { no }),
                    None => End::Branch(cmp, signed, left, right, yes, no),
                };
            }
            if let End::Exit(_) = &block.end {
                let op = &self.func.ops[block.end_pc as usize];
                crate::code::mentions(op, &mut |reg| if written(op, reg) { forget(&mut facts, reg) });
            }
            for next in Self::successors(&block.end) {
                if next > index && incoming[next] == 1 { handed[next] = Some(facts.clone()); }
            }
        }
    }

    fn rewrite(&self, node: &mut Node, facts: &[(Reg, Fact)]) {
        let swap = |reg: &mut Reg| if let Some(Fact::Copy(src)) = find(facts, *reg) { *reg = src; };
        let word = |reg: Reg| self.consts[reg].or_else(|| match find(facts, reg) {
            Some(Fact::Const(word)) => Some(word),
            _ => None,
        });
        match node {
            Node::Compare(_, _, _, left, right) | Node::Arith(_, _, _, left, right, _) => {
                swap(left);
                if let Operand::Reg(reg) = right { swap(reg); }
            }
            Node::Move(_, src) | Node::Convert(_, _, src) | Node::Extend(_, src, _) | Node::Check(_, src)
            | Node::StoreResource(_, src) | Node::StoreBound(_, _, src) | Node::Table(_, src, _) | Node::Floor(_, src)
            | Node::Abs(_, _, src, _) | Node::Narrow(_, src, ..) | Node::FixToF32(_, src) | Node::F32ToF64(_, src) => swap(src),
            Node::MulF32(_, left, right) => { swap(left); swap(right); }
            Node::StoreElement(_, _, src, _) => swap(src),
            Node::StoreElementPair(_, _, left, right, _) | Node::StoreBoundPair(_, _, left, right)
            | Node::FloatWide(_, _, left, right) => { swap(left); swap(right); }
            Node::Eval(_, args, _) => args.iter_mut().for_each(swap),
            Node::FillCell(_, index, color) => { swap(index); color.iter_mut().for_each(swap); }
            Node::Select(_, test, yes, no) => { swap(test); swap(yes); swap(no); }
            _ => {}
        }
        if let Node::Narrow(dst, src, true, bits, signed) = node && let Some(Fact::Floor(from)) = find(facts, *src) {
            *node = Node::FloorToInt(*dst, from, *bits, *signed);
        }
        if let Node::Move(dst, src) = node && let Some(word) = word(*src) { *node = Node::Word(*dst, word); }
    }

    /// 各字的取值区间沿控制流传播，恒真或恒假的转移改成跳转。
    /// 循环里还在变的界放宽到函数里出现过的下一个常量，所以很快稳定，又停在循环自己的上下界上。
    fn bound(&mut self) {
        type Range = (i64, i64);
        const ANY: Range = (i64::MIN, i64::MAX);
        const INT: Range = (i32::MIN as i64, i32::MAX as i64);
        // 只跟踪被判断的寄存器和它们的值经复制、加、乘来自的寄存器；其余共用 0 号，恒为任意值。
        let mut slots = vec![0usize; self.func.types.len()];
        let mut registers = 1;
        let mut wanted: Vec<Reg> = self.blocks.iter().filter_map(|block| match block.end {
            End::Branch(_, _, left, Operand::Imm(_), ..) => Some(left),
            _ => None,
        }).collect();
        for (_, node) in self.blocks.iter().flat_map(|block| &block.nodes) {
            match node {
                Node::Compare(_, _, _, reg, Operand::Imm(_)) | Node::Check(_, reg) | Node::Abs(_, false, reg, true) => wanted.push(*reg),
                Node::Arith(_, _, number, left, right, _) if small(*number) => {
                    wanted.push(*left);
                    if let Operand::Reg(right) = right { wanted.push(*right); }
                }
                _ => {}
            }
        }
        let mut sources: Vec<(Reg, Reg)> = vec![];
        for (_, node) in self.blocks.iter().flat_map(|block| &block.nodes) {
            match node {
                Node::Move(dst, src) => sources.push((*dst, *src)),
                Node::Abs(dst, false, src, _) => sources.push((*dst, *src)),
                Node::Arith(dst, _, number, left, right, _) if small(*number) => {
                    sources.push((*dst, *left));
                    if let Operand::Reg(right) = right { sources.push((*dst, *right)); }
                }
                _ => {}
            }
        }
        sources.sort_unstable();
        while let Some(reg) = wanted.pop() {
            if slots[reg] != 0 { continue; }
            slots[reg] = registers;
            registers += 1;
            let first = sources.partition_point(|(dst, _)| *dst < reg);
            wanted.extend(sources[first..].iter().take_while(|(dst, _)| *dst == reg).map(|(_, src)| *src));
        }
        if registers == 1 || registers * self.blocks.len() > 1 << 20 { return; }
        let slots = &slots;
        // 声明成定长整数的寄存器，值域至少由类型限住。
        let declared: Vec<Range> = self.func.types.iter().map(|ty| match ty {
            Ty::Value(key) => match self.cfg.layouts.get(key).and_then(Number::of) {
                Some(Number::Integer { bits: bits @ ..=32, signed: true, .. }) => (-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1),
                Some(Number::Integer { bits: bits @ ..=32, signed: false, .. }) => (0, (1i64 << bits) - 1),
                _ => ANY,
            },
            _ => ANY,
        }).collect();
        let mut marks = vec![i64::MIN, INT.0, -1, 0, 1, INT.1, i64::MAX];
        for block in &self.blocks {
            if let End::Branch(_, _, _, Operand::Imm(imm), ..) = block.end { marks.extend([-1, 0, 1].map(|step| i64::from(imm) + step)); }
            for (_, node) in &block.nodes {
                if let Node::Word(_, word) = node { marks.push(*word as i64); }
            }
        }
        marks.sort_unstable();
        marks.dedup();
        let hull = |left: Range, right: Range| (left.0.min(right.0), left.1.max(right.1));
        let operand = |state: &[Range], right: Operand| match right {
            Operand::Imm(imm) => (i64::from(imm), i64::from(imm)),
            Operand::Reg(reg) => self.consts[reg].map_or(state[slots[reg]], |word| (word as i64, word as i64)),
        };
        // 32 位以内的整数算术的精确值域；操作数的值域不明时没有。
        let result = |op: ArithOp, left: Range, right: Range| -> Option<Range> {
            let known = |range: Range| range.0 >= INT.0 && range.1 <= i64::from(u32::MAX);
            if !known(left) || !known(right) { return None; }
            Some(match op {
                ArithOp::Add => (left.0 + right.0, left.1 + right.1),
                ArithOp::Sub => (left.0 - right.1, left.1 - right.0),
                ArithOp::Mul => {
                    let ends = [left.0 * right.0, left.0 * right.1, left.1 * right.0, left.1 * right.1];
                    (*ends.iter().min().unwrap(), *ends.iter().max().unwrap())
                }
                _ => return None,
            })
        };
        let truth = |cmp: Cmp, signed: bool, range: Range, imm: i32| -> Option<bool> {
            let imm = i64::from(imm);
            match cmp {
                Cmp::Eq | Cmp::Ne if range.1 < imm || range.0 > imm => Some(cmp == Cmp::Ne),
                Cmp::Eq | Cmp::Ne if range == (imm, imm) => Some(cmp == Cmp::Eq),
                Cmp::Lt | Cmp::Ge if signed && range.1 < imm => Some(cmp == Cmp::Lt),
                Cmp::Lt | Cmp::Ge if signed && range.0 >= imm => Some(cmp == Cmp::Ge),
                Cmp::Gt | Cmp::Le if signed && range.0 > imm => Some(cmp == Cmp::Gt),
                Cmp::Gt | Cmp::Le if signed && range.1 <= imm => Some(cmp == Cmp::Le),
                _ => None,
            }
        };
        let apply = |pc: u32, node: &Node, state: &mut Vec<Range>| {
            let value = match node {
                Node::Word(_, word) => (*word as i64, *word as i64),
                Node::Move(_, src) => state[slots[*src]],
                Node::Compare(_, cmp, signed, left, Operand::Imm(imm)) => match truth(*cmp, *signed, state[slots[*left]], *imm) {
                    Some(known) => (i64::from(known), i64::from(known)),
                    None => (0, 1),
                },
                Node::Compare(..) | Node::ValidBound(..) => (0, 1),
                Node::Arith(dst, op, number, left, right, fails) if small(*number) => {
                    let (low, high) = match *number { I32 => INT, _ => declared[*dst] };
                    match result(*op, state[slots[*left]], operand(state, *right)) {
                        Some(range) if range.0 >= low && range.1 <= high => range,
                        // 可能越界：报故障的算术之后仍在类型范围里，不报的写 0。
                        Some(range) if range.0 <= high && range.1 >= low => {
                            let range = (range.0.max(low), range.1.min(high));
                            if *fails { range } else { hull(range, (0, 0)) }
                        }
                        _ => (low, high),
                    }
                }
                Node::Abs(_, false, src, _) => {
                    let range = state[slots[*src]];
                    if range.0 >= 0 { range } else { (0, range.1.max(range.0.saturating_neg())) }
                }
                Node::Narrow(_, _, _, bits, true) | Node::FloorToInt(_, _, bits, true) => (-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1),
                Node::Narrow(_, _, _, bits, false) | Node::FloorToInt(_, _, bits, false) => (0, (1i64 << bits) - 1),
                _ => ANY,
            };
            node.writes(&self.func.ops[pc as usize], |reg| if slots[reg] != 0 {
                let typed = declared[reg];
                state[slots[reg]] = (value.0.max(typed.0), value.1.min(typed.1));
            });
            // 分支编号只有“没有”和“有”两种。
            if let Node::NextEntity(tag, ..) = node && slots[*tag] != 0 { state[slots[*tag]] = (0, 1); }
        };
        let transfer = |block: &Block, state: &mut Vec<Range>| {
            for (pc, node) in &block.nodes { apply(*pc, node, state); }
            if let End::Exit(_) = block.end {
                let op = &self.func.ops[block.end_pc as usize];
                crate::code::mentions(op, &mut |reg| if slots[reg] != 0 && written(op, reg) { state[slots[reg]] = ANY });
            }
        };
        // 块尾和被判断的寄存器同值的寄存器：之后没有改写过的复制。
        let equals = |block: &Block, tested: Reg| -> Vec<Reg> {
            let mut same = vec![tested];
            let mut changed: Vec<Reg> = vec![];
            for (pc, node) in block.nodes.iter().rev() {
                if let Node::Move(dst, src) = node && !changed.contains(dst) && !changed.contains(src) {
                    if same.contains(src) && !same.contains(dst) { same.push(*dst); } else if same.contains(dst) && !same.contains(src) { same.push(*src); }
                }
                node.writes(&self.func.ops[*pc as usize], |reg| changed.push(reg));
                if changed.contains(&tested) { break; }
            }
            same
        };
        let decide = |block: &Block, state: &[Range]| -> Option<bool> {
            let End::Branch(cmp, signed, left, Operand::Imm(imm), ..) = block.end else { return None };
            truth(cmp, signed, state[slots[left]], imm)
        };
        let mut states: Vec<Option<Vec<Range>>> = vec![None; self.blocks.len()];
        let mut visits = vec![0u32; self.blocks.len()];
        let mut queue = std::collections::BTreeSet::from([0]);
        states[0] = Some(vec![ANY; registers]);
        for resume in &self.func.resume {
            let start = self.starts[resume.pc];
            states[start] = Some(vec![ANY; registers]);
            queue.insert(start);
        }
        while let Some(index) = queue.pop_first() {
            let block = &self.blocks[index];
            let mut state = states[index].clone().unwrap();
            transfer(block, &mut state);
            let edges: Vec<(usize, Option<(Vec<Reg>, Range)>)> = match &block.end {
                End::Branch(cmp, signed, left, Operand::Imm(imm), yes, no) => {
                    let decided = decide(block, &state);
                    [(*yes, *cmp, true), (*no, negate(*cmp), false)].into_iter()
                        .filter(|(.., taken)| decided.is_none_or(|known| known == *taken))
                        .map(|(next, cmp, _)| {
                            let range = match cmp {
                                Cmp::Eq => Some((i64::from(*imm), i64::from(*imm))),
                                Cmp::Ne => {
                                    // 去掉恰好是端点的那个值。
                                    let (range, imm) = (state[slots[*left]], i64::from(*imm));
                                    if range.0 == imm && range.1 > imm { Some((imm + 1, range.1)) }
                                    else if range.1 == imm && range.0 < imm { Some((range.0, imm - 1)) }
                                    else { None }
                                }
                                Cmp::Lt if !signed => Some((0, i64::from(*imm) - 1)),
                                Cmp::Le if !signed => Some((0, i64::from(*imm))),
                                _ if !signed => None,
                                _ => interval(cmp, *imm).map(|(low, high)| (low, if high == i64::MAX { high } else { high - 1 })),
                            };
                            (next, range.map(|range| (equals(block, *left), range)))
                        })
                        .collect()
                }
                end => Self::successors(end).into_iter().map(|next| (next, None)).collect(),
            };
            for (next, refine) in edges {
                let mut out = state.clone();
                if let Some((regs, range)) = refine {
                    for slot in regs.into_iter().map(|reg| slots[reg]).filter(|slot| *slot != 0) {
                        out[slot] = (out[slot].0.max(range.0), out[slot].1.min(range.1));
                    }
                }
                let changed = match &mut states[next] {
                    None => { states[next] = Some(out); true }
                    Some(known) => {
                        let mut changed = false;
                        for (old, new) in known.iter_mut().zip(out) {
                            let mut merged = hull(*old, new);
                            if merged == *old { continue; }
                            if visits[next] > 1 {
                                if merged.0 < old.0 { merged.0 = marks[marks.partition_point(|mark| *mark <= merged.0) - 1]; }
                                if merged.1 > old.1 { merged.1 = marks[marks.partition_point(|mark| *mark < merged.1)]; }
                            }
                            *old = merged;
                            changed = true;
                        }
                        changed
                    }
                };
                if changed { visits[next] += 1; queue.insert(next); }
            }
        }
        let mut results = vec![];
        for (index, block) in self.blocks.iter().enumerate() {
            let Some(state) = &states[index] else { continue };
            let mut state = state.clone();
            let mut nodes = Vec::with_capacity(block.nodes.len());
            for (pc, node) in &block.nodes {
                match node {
                    // 不会越界的算术不必报故障，之后的计费就能合并；落在 i32 里的都按 i32 算。
                    Node::Arith(dst, op, number, left, right, _)
                        if small(*number) && result(*op, state[slots[*left]], operand(&state, *right))
                            .is_some_and(|range| range.0 >= INT.0.max(low_of(*number)) && range.1 <= INT.1.min(high_of(*number)))
                            && state[slots[*left]].1 <= INT.1 && operand(&state, *right).1 <= INT.1 =>
                    {
                        let right = match right {
                            Operand::Reg(reg) => self.operand(*reg),
                            imm => *imm,
                        };
                        let (op, right) = match (*op, right) {
                            (ArithOp::Sub, Operand::Imm(value)) if value != i32::MIN => (ArithOp::Add, Operand::Imm(-value)),
                            (op @ ArithOp::Sub, Operand::Imm(_)) => (op, Operand::Reg(match node { Node::Arith(.., Operand::Reg(reg), _) => *reg, _ => unreachable!() })),
                            other => other,
                        };
                        nodes.push((*pc, Node::Arith(*dst, op, I32, *left, right, false)));
                    }
                    Node::Abs(dst, false, src, true) if state[slots[*src]].0 > INT.0 => nodes.push((*pc, Node::Abs(*dst, false, *src, false))),
                    Node::Check(_, reg) if state[slots[*reg]].0 > 0 || state[slots[*reg]].1 < 0 => continue,
                    Node::Compare(dst, cmp, signed, left, Operand::Imm(imm)) => nodes.push((*pc, match truth(*cmp, *signed, state[slots[*left]], *imm) {
                        Some(known) => Node::Word(*dst, u64::from(known)),
                        None => node.clone(),
                    })),
                    node => nodes.push((*pc, node.clone())),
                }
                apply(*pc, node, &mut state);
            }
            let end = match block.end {
                End::Branch(cmp, signed, left, right, yes, no) => match decide(block, &state) {
                    Some(known) => Some(End::Jump(if known { yes } else { no })),
                    // 非负的字，无符号比较就是有符号比较。
                    None if !signed && matches!(right, Operand::Imm(_)) && state[slots[left]].0 >= 0 => Some(End::Branch(cmp, true, left, right, yes, no)),
                    None => None,
                },
                _ => None,
            };
            results.push((index, nodes, end));
        }
        for (index, nodes, end) in results {
            self.blocks[index].nodes = nodes;
            if let Some(end) = end { self.blocks[index].end = end; }
        }
    }

    /// 只有一个前驱、由它直接跳来的块并进前驱。
    fn merge(&mut self) {
        let reachable = self.reachable();
        let mut incoming = vec![0u32; self.blocks.len()];
        incoming[0] = 2;
        for resume in &self.func.resume { incoming[self.starts[resume.pc]] = 2; }
        for (block, _) in self.blocks.iter().zip(&reachable).filter(|(_, reachable)| **reachable) {
            // 从执行循环进来的块要有自己的入口。
            let weight = if matches!(block.end, End::Exit(_)) { 2 } else { 1 };
            for next in Self::successors(&block.end) { incoming[next] += weight; }
        }
        for index in 0..self.blocks.len() {
            if !reachable[index] { continue; }
            while let End::Jump(next) = self.blocks[index].end && next != index && incoming[next] == 1 {
                let nodes = std::mem::take(&mut self.blocks[next].nodes);
                self.blocks[index].nodes.extend(nodes);
                self.blocks[index].end = self.blocks[next].end.clone();
                self.blocks[index].end_pc = self.blocks[next].end_pc;
                // 并走的块不再可达；它的去向由前驱接手，入边数不变。
                incoming[next] = 0;
                self.blocks[next].end = End::Jump(next);
            }
        }
    }

    /// 循环头上先算好的 `n = x + k` 在回边上写回 `x`：如果到那里 `x` 还没变过，就在 `x` 上原地加，
    /// 之后的判断也看 `x`；`n` 没有别人读时随后删去。
    fn step_in_place(&mut self) {
        let mut sums = std::collections::BTreeMap::new();
        for (_, node) in self.blocks.iter().flat_map(|block| &block.nodes) {
            if let Node::Arith(next, ArithOp::Add, I32, from, Operand::Imm(step), _) = node && self.writes[*next] == 1 && next != from {
                sums.insert(*next, (*from, *step));
            }
        }
        let pairs: std::collections::BTreeSet<(Reg, Reg)> = self.blocks.iter().flat_map(|block| &block.nodes).filter_map(|(_, node)| match node {
            Node::Move(dst, next) if sums.get(next).is_some_and(|(from, _)| from == dst) => Some((*next, *dst)),
            _ => None,
        }).collect();
        for (next, from) in pairs {
            let step = sums[&next].1;
            // `n = x + k` 是否成立：算出 `n` 时成立，改写 `x` 后不成立；各入边都成立才算成立。
            let walk = |block: &Block, mut holds: bool| {
                for (pc, node) in &block.nodes {
                    let mut hit = false;
                    node.writes(&self.func.ops[*pc as usize], |reg| hit |= reg == from || reg == next);
                    if hit { holds = matches!(node, Node::Arith(dst, ArithOp::Add, ..) if *dst == next); }
                }
                if let End::Exit(_) = block.end {
                    let op = &self.func.ops[block.end_pc as usize];
                    crate::code::mentions(op, &mut |reg| if (reg == from || reg == next) && written(op, reg) { holds = false });
                }
                holds
            };
            let mut entry = vec![true; self.blocks.len()];
            entry[0] = false;
            for resume in &self.func.resume { entry[self.starts[resume.pc]] = false; }
            loop {
                let mut changed = false;
                for (index, block) in self.blocks.iter().enumerate() {
                    if walk(block, entry[index]) { continue; }
                    for successor in Self::successors(&block.end) { changed |= std::mem::replace(&mut entry[successor], false); }
                }
                if !changed { break; }
            }
            for (index, block) in self.blocks.iter_mut().enumerate() {
                let mut holds = entry[index];
                let mut same = false;
                for (pc, node) in &mut block.nodes {
                    if holds && matches!(node, Node::Move(dst, src) if *dst == from && *src == next) {
                        *node = Node::Arith(from, ArithOp::Add, I32, from, Operand::Imm(step), false);
                        (holds, same) = (false, true);
                        continue;
                    }
                    let mut hit = false;
                    node.writes(&self.func.ops[*pc as usize], |reg| hit |= reg == from || reg == next);
                    if hit {
                        holds = matches!(node, Node::Arith(dst, ArithOp::Add, ..) if *dst == next);
                        same = false;
                    }
                }
                if same && let End::Branch(_, _, left, ..) = &mut block.end && *left == next { *left = from; }
            }
        }
    }

    /// 绑定过或查过的组件，在能装卸组件的指令之前不必再查；元素读写自己会查下标，紧挨着的那次单独检查并进它。
    fn settle_checks(&mut self) {
        let slots = self.image.binds.len();
        let walk = |block: &Block, valid: &mut Vec<bool>, mut drop: Option<&mut Vec<bool>>| {
            for (_, node) in &block.nodes {
                let (checked, redundant) = match node {
                    Node::Bind(slot, ..) | Node::LoadBound(_, slot, _) | Node::LoadBoundPair(_, _, slot, _)
                    | Node::StoreBound(slot, ..) | Node::StoreBoundPair(slot, ..) => (Some(*slot), false),
                    Node::CheckBound(slot) => (Some(*slot), valid[usize::from(*slot)]),
                    Node::ValidBound(_, slot) => (None, valid[usize::from(*slot)]),
                    _ => (None, false),
                };
                if let Some(slot) = checked { valid[usize::from(slot)] = true; }
                if let Some(drop) = drop.as_deref_mut() { drop.push(redundant); }
            }
            if let End::Exit(_) = block.end && !steady_exit(&self.func.ops[block.end_pc as usize]) { valid.fill(false); }
        };
        if slots != 0 {
            let mut entry = vec![vec![true; slots]; self.blocks.len()];
            entry[0].fill(false);
            for resume in &self.func.resume { entry[self.starts[resume.pc]].fill(false); }
            loop {
                let mut changed = false;
                for (index, block) in self.blocks.iter().enumerate() {
                    let mut valid = entry[index].clone();
                    walk(block, &mut valid, None);
                    for next in Self::successors(&block.end) {
                        for (old, new) in entry[next].iter_mut().zip(&valid) {
                            if *old && !new { *old = false; changed = true; }
                        }
                    }
                }
                if !changed { break; }
            }
            let mut drops = vec![];
            for (index, block) in self.blocks.iter().enumerate() {
                let mut drop = vec![];
                walk(block, &mut entry[index], Some(&mut drop));
                drops.push(drop);
            }
            for (block, drop) in self.blocks.iter_mut().zip(drops) {
                let mut drop = drop.into_iter();
                block.nodes.retain_mut(|(_, node)| {
                    let redundant = drop.next().unwrap();
                    match node {
                        Node::CheckBound(_) => !redundant,
                        Node::ValidBound(dst, _) => { if redundant { *node = Node::Word(*dst, 1); } true }
                        _ => true,
                    }
                });
            }
        }
        for block in &mut self.blocks {
            let mut at = 0;
            while at < block.nodes.len() {
                if let (pc, Node::CheckBound(slot)) = block.nodes[at]
                    && let Some(next) = (at + 1..block.nodes.len()).find(|&next| !block.nodes[next].1.pure())
                    && let Node::LoadBound(_, other, _) | Node::LoadBoundPair(_, _, other, _) | Node::StoreBound(other, ..)
                        | Node::StoreBoundPair(other, ..) = block.nodes[next].1
                    && slot == other
                {
                    block.nodes[next].0 = pc;
                    block.nodes.remove(at);
                    continue;
                }
                if let (pc, Node::CheckElement(_, index)) = block.nodes[at]
                    && let Some(next) = (at + 1..block.nodes.len()).find(|&next| !block.nodes[next].1.pure())
                    && let Node::LoadElement(_, _, reg, from) | Node::LoadElementPair(_, _, _, reg, from)
                        | Node::StoreElement(_, reg, _, from) | Node::StoreElementPair(_, reg, _, _, from) = block.nodes[next].1
                    && reg == index && from == pc
                    && block.nodes[at + 1..next].iter().all(|(pc, node)| {
                        let mut kept = true;
                        node.writes(&self.func.ops[*pc as usize], |reg| kept &= reg != index);
                        kept
                    })
                {
                    block.nodes[next].0 = pc;
                    block.nodes.remove(at);
                    continue;
                }
                at += 1;
            }
        }
    }

    /// 计费往后挪到下一条可能失败或碰世界的指令之前，相邻的合起来。
    fn sink_charges(&mut self) {
        for block in &mut self.blocks {
            let mut out: Vec<(u32, Node)> = Vec::with_capacity(block.nodes.len());
            let mut held: Option<(u32, bool, Vec<u32>)> = None;
            for (pc, node) in block.nodes.drain(..) {
                match node {
                    Node::Charge(owned, mut pcs) => match &mut held {
                        Some((_, same, list)) if *same == owned => list.append(&mut pcs),
                        _ => {
                            if let Some((pc, owned, list)) = held.replace((pc, owned, pcs)) { out.push((pc, Node::Charge(owned, list))); }
                        }
                    },
                    node => {
                        if !node.pure() && let Some((pc, owned, list)) = held.take() { out.push((pc, Node::Charge(owned, list))); }
                        out.push((pc, node));
                    }
                }
            }
            if let Some((pc, owned, list)) = held { out.push((pc, Node::Charge(owned, list))); }
            block.nodes = out;
        }
    }

    /// 从块 0 和执行循环会进来的地方能走到的块。
    fn reachable(&self) -> Vec<bool> {
        let mut seen = vec![false; self.blocks.len()];
        let mut queue = vec![0];
        queue.extend(self.func.resume.iter().map(|resume| self.starts[resume.pc]));
        while let Some(index) = queue.pop() {
            if !std::mem::replace(&mut seen[index], true) { queue.extend(Self::successors(&self.blocks[index].end)); }
        }
        seen
    }

    fn end_reads(&self, block: &Block, mut each: impl FnMut(Reg)) {
        match &block.end {
            End::Branch(_, _, left, right, ..) => {
                each(*left);
                if let Operand::Reg(reg) = right { each(*reg); }
            }
            End::Within(left, ..) => each(*left),
            End::Exit(_) => {
                let op = &self.func.ops[block.end_pc as usize];
                crate::code::mentions(op, &mut |reg| if destination(op) != Some(reg) { each(reg) });
            }
            End::Jump(_) => {}
        }
    }

    /// 各块出口处活着的寄存器。
    fn live_out(&self) -> Vec<Bits> {
        let count = self.func.types.len();
        let mut carried = vec![None; self.blocks.len()];
        for resume in self.func.resume.iter().filter(|resume| resume.pc != 0) {
            let mut bits = Bits::new(count);
            for reg in resume.slots.iter().chain(&resume.window).flat_map(|carried| &carried.regs) { bits.add(*reg); }
            if let Some((_, reg)) = &resume.result { bits.add(*reg); }
            carried[self.starts[resume.pc]] = Some(bits);
        }
        let mut entry = vec![Bits::new(count); self.blocks.len()];
        let mut out = vec![Bits::new(count); self.blocks.len()];
        loop {
            let mut changed = false;
            for (index, block) in self.blocks.iter().enumerate().rev() {
                let mut live = Bits::new(count);
                for next in Self::successors(&block.end) { live.merge(&entry[next]); }
                out[index] = live.clone();
                self.end_reads(block, |reg| live.add(reg));
                for (pc, node) in block.nodes.iter().rev() {
                    let op = &self.func.ops[*pc as usize];
                    let mut used = !node.pure();
                    node.writes(op, |reg| used |= live.has(reg));
                    if !used { continue; }
                    node.writes(op, |reg| live.drop(reg));
                    node.reads(op, |reg| live.add(reg));
                }
                if let Some(bits) = &carried[index] { live.merge(bits); }
                if live != entry[index] { entry[index] = live; changed = true; }
            }
            if !changed { break; }
        }
        out
    }

    /// 删去结果没人读的纯指令，乘加合成一条。
    fn sweep(&mut self) {
        let outs = self.live_out();
        for (index, mut live) in outs.into_iter().enumerate() {
            self.end_reads(&self.blocks[index], |reg| live.add(reg));
            let mut nodes = std::mem::take(&mut self.blocks[index].nodes);
            let mut kept: Vec<(u32, Node)> = Vec::with_capacity(nodes.len());
            while let Some((pc, mut node)) = nodes.pop() {
                let op = &self.func.ops[pc as usize];
                let mut used = !node.pure();
                node.writes(op, |reg| used |= live.has(reg));
                if !used { continue; }
                node.writes(op, |reg| live.drop(reg));
                if let Node::Arith(dst, ArithOp::Add, I32, left, Operand::Reg(right), false) = node {
                    for (product, other) in [(left, right), (right, left)] {
                        if product == other || live.has(product) { continue; }
                        let Some(at) = nodes.iter().rposition(|(pc, node)| {
                            let mut hit = false;
                            node.writes(&self.func.ops[*pc as usize], |reg| hit |= reg == product);
                            hit
                        }) else { continue };
                        let Node::Arith(_, ArithOp::Mul, I32, source, Operand::Imm(scale), false) = nodes[at].1 else { continue };
                        // 乘法挪到加法处：中间不能有人读积，也不能改写乘数。
                        let blocked = source == product || nodes[at + 1..].iter().any(|(pc, node)| {
                            let op = &self.func.ops[*pc as usize];
                            let mut hit = false;
                            node.reads(op, |reg| hit |= reg == product);
                            node.writes(op, |reg| hit |= reg == source);
                            hit
                        });
                        if blocked { continue; }
                        nodes.remove(at);
                        node = Node::MulAdd(dst, source, scale, other);
                        break;
                    }
                }
                if let Node::FloatWide(dst, faux_mid::ir::FloatOp::Add, left, right) = node
                    && left != right && !live.has(right)
                    && let Some(&(_, Node::FloatWide(product, faux_mid::ir::FloatOp::Mul, first, second))) = nodes.last()
                    && product == right && first != product && second != product
                {
                    nodes.pop();
                    node = Node::AddMul(dst, left, first, second);
                }
                node.reads(op, |reg| live.add(reg));
                kept.push((pc, node));
            }
            kept.reverse();
            self.blocks[index].nodes = kept;
        }
    }

    /// 对同一个字的连续上下界判断，不成立时去同一处的，合成一条区间判断。
    fn fuse(&mut self) {
        self.thread();
        for index in 0..self.blocks.len() {
            let End::Branch(cmp, true, reg, Operand::Imm(imm), yes, no) = self.blocks[index].end else { continue };
            let Some(first) = interval(cmp, imm) else { continue };
            let Some(other) = interval(negate(cmp), imm) else { continue };
            for (range, inside, outside) in [(first, yes, no), (other, no, yes)] {
                let Block { nodes, end: End::Branch(cmp, true, next, Operand::Imm(imm), yes, no), resume: false, .. } = &self.blocks[inside] else { continue };
                if !nodes.is_empty() || *next != reg || inside == index { continue; }
                let (cmp, target) = if *no == outside { (*cmp, *yes) } else if *yes == outside { (negate(*cmp), *no) } else { continue };
                let Some(second) = interval(cmp, *imm) else { continue };
                let (low, high) = (range.0.max(second.0), range.1.min(second.1));
                if let (Ok(low), Ok(_)) = (i32::try_from(low), i32::try_from(high)) && high > i64::from(low) {
                    self.blocks[index].end = End::Within(reg, low, (high - i64::from(low)) as u32, target, outside);
                    break;
                }
            }
        }
    }

    fn word(&self, reg: Reg) -> u16 {
        let Register::Word(index, _) = self.func.registers.entries[reg] else { unreachable!("{} 不是字寄存器", self.func.names[reg]) };
        index as u16
    }

    fn side(&self, reg: Reg) -> u16 {
        let Register::Side(index) = self.func.registers.entries[reg] else { unreachable!("{} 不是旁寄存器", self.func.names[reg]) };
        index as u16
    }

    fn encode(mut self) -> Option<Image> {
        let reachable = self.reachable();
        // 化简之后每个寄存器还被读几次；挂起时要用的不算可省。
        let mut reads = vec![0u32; self.func.types.len()];
        for (block, _) in self.blocks.iter().zip(&reachable).filter(|(_, reachable)| **reachable) {
            for (pc, node) in &block.nodes { node.reads(&self.func.ops[*pc as usize], |reg| reads[reg] += 1); }
            self.end_reads(block, |reg| reads[reg] += 1);
        }
        for reg in self.func.resume.iter().flat_map(|resume| resume.slots.iter().chain(&resume.window)).flat_map(|carried| &carried.regs) {
            reads[*reg] += 1;
        }
        let mut entry = vec![0u16; self.blocks.len()];
        let mut code: Vec<Op> = vec![];
        let mut pcs: Vec<u32> = vec![];
        for index in 0..self.blocks.len() {
            if !reachable[index] { continue; }
            entry[index] = code.len() as u16;
            let next = (index + 1..self.blocks.len()).find(|&next| reachable[next]);
            let mut nodes = std::mem::take(&mut self.blocks[index].nodes);
            // 块尾的计费和转移合成一条。
            let mut tail = None;
            if let Some((pc, Node::Charge(owned, list))) = nodes.last() && list.len() == 1 {
                tail = match &self.blocks[index].end {
                    End::Jump(target) if Some(*target) != next => {
                        Some(if *owned { Op::ChargeOwnedJump(*target as u16) } else { Op::ChargeEntryJump(*target as u16) })
                    }
                    End::Branch(cmp @ (Cmp::Lt | Cmp::Ge), true, left, Operand::Imm(imm), yes, no) => {
                        let (yes, no) = if *cmp == Cmp::Lt { (*yes, *no) } else { (*no, *yes) };
                        let (left, yes, no) = (self.word(*left), yes as u16, no as u16);
                        Some(if *owned { Op::ChargeOwnedLessImm(left, *imm, yes, no) } else { Op::ChargeEntryLessImm(left, *imm, yes, no) })
                    }
                    _ => None,
                }.map(|op| (*pc, op));
                if tail.is_some() { nodes.pop(); }
            }
            if let Some((_, Op::ChargeOwnedLessImm(reg, imm, yes, no) | Op::ChargeEntryLessImm(reg, imm, yes, no))) = tail
                && let Some((_, Node::Arith(dst, ArithOp::Add, I32, from, Operand::Imm(step), false))) = nodes.last()
                && dst == from && self.word(*dst) == reg && let Ok(step) = i16::try_from(*step)
            {
                tail = tail.map(|(pc, op)| (pc, match op {
                    Op::ChargeOwnedLessImm(..) => Op::StepOwnedLessImm(reg, step, imm, yes, no),
                    _ => Op::StepEntryLessImm(reg, step, imm, yes, no),
                }));
                nodes.pop();
            }
            // 推进游标后紧跟着只看“有没有”的转移，分支编号没有别人读。
            if let Some((pc, Node::NextEntity(tag, entity, cursor))) = nodes.last()
                && reads[*tag] == 1
                && let End::Branch(cmp @ (Cmp::Eq | Cmp::Ne), _, left, Operand::Imm(imm @ (0 | 1)), yes, no) = &self.blocks[index].end
                && left == tag
            {
                // 编号为 1 是取到了。
                let found = (*cmp == Cmp::Eq) == (*imm == 1);
                let (some, none) = if found { (*yes, *no) } else { (*no, *yes) };
                tail = Some((*pc, Op::NextOr(self.word(*entity), self.side(*cursor), some as u16, none as u16)));
                nodes.pop();
            }
            for (pc, node) in &nodes {
                code.push(self.op(*pc, node)?);
                pcs.push(*pc);
            }
            let block = &self.blocks[index];
            let (pc, op) = match tail {
                Some(tail) => tail,
                None => (block.end_pc, match &block.end {
                    End::Jump(target) if Some(*target) == next => continue,
                    End::Jump(target) => Op::Jump(*target as u16),
                    End::Exit(_) => Op::Exit,
                    End::Within(reg, low, width, yes, no) => Op::BranchWithin(self.word(*reg), *low, *width, *yes as u16, *no as u16),
                    End::Branch(cmp, signed, left, right, yes, no) => self.branch(*cmp, *signed, *left, *right, *yes as u16, *no as u16),
                }),
            };
            code.push(op);
            pcs.push(pc);
        }
        if code.len() >= usize::from(u16::MAX) { return None; }
        for op in &mut code {
            match op {
                Op::Jump(target) | Op::ChargeOwnedJump(target) | Op::ChargeEntryJump(target) => *target = entry[usize::from(*target)],
                Op::BranchEq(.., yes, no) | Op::BranchLess(.., yes, no) | Op::BranchBelow(.., yes, no)
                | Op::BranchEqImm(.., yes, no) | Op::BranchBelowImm(.., yes, no) | Op::BranchLessImm(.., yes, no) | Op::BranchWithin(.., yes, no)
                | Op::ChargeOwnedLessImm(.., yes, no) | Op::StepOwnedLessImm(.., yes, no)
                | Op::ChargeEntryLessImm(.., yes, no) | Op::StepEntryLessImm(.., yes, no) | Op::NextOr(.., yes, no) => {
                    (*yes, *no) = (entry[usize::from(*yes)], entry[usize::from(*no)]);
                }
                _ => {}
            }
        }
        for (pc, &start) in self.starts.iter().enumerate() {
            if start != usize::MAX && reachable[start] { self.image.entries[pc] = u32::from(entry[start]); }
        }
        self.image.code = code;
        self.image.pcs = pcs;
        Some(self.image)
    }

    fn op(&mut self, pc: u32, node: &Node) -> Option<Op> {
        Some(match node {
            Node::Word(dst, word) => Op::Word(self.word(*dst), *word),
            Node::Move(dst, src) => Op::Move(self.word(*dst), self.word(*src)),
            Node::Compare(dst, cmp, signed, left, Operand::Reg(right)) => {
                Op::Compare(self.word(*dst), *cmp, *signed, self.word(*left), self.word(*right))
            }
            // 能当立即数的比较要么有符号，要么只比相等，按 i64 比都对。
            Node::Compare(dst, cmp, _, left, Operand::Imm(imm)) => Op::CompareImm(self.word(*dst), *cmp, self.word(*left), *imm),
            Node::Arith(dst, op, number, left, right, fails) => {
                let (dst, left) = (self.word(*dst), self.word(*left));
                let right = match right {
                    Operand::Imm(imm) => return Some(match (op, fails) {
                        (ArithOp::Add, true) => Op::Add32Imm(dst, left, *imm),
                        (ArithOp::Add, false) => Op::Add32ImmOr0(dst, left, *imm),
                        (ArithOp::Mul, true) => Op::Mul32Imm(dst, left, *imm),
                        (ArithOp::Mul, false) => Op::Mul32ImmOr0(dst, left, *imm),
                        (ArithOp::Div, _) => Op::Div32Imm(dst, left, *imm),
                        (ArithOp::Rem, _) => Op::Rem32Imm(dst, left, *imm),
                        _ => unreachable!(),
                    }),
                    Operand::Reg(right) => self.word(*right),
                };
                match (op, *number, fails) {
                    (ArithOp::Add, I32, true) => Op::Add32(dst, left, right),
                    (ArithOp::Add, I32, false) => Op::Add32Or0(dst, left, right),
                    (ArithOp::Sub, I32, true) => Op::Sub32(dst, left, right),
                    (ArithOp::Sub, I32, false) => Op::Sub32Or0(dst, left, right),
                    (ArithOp::Mul, I32, true) => Op::Mul32(dst, left, right),
                    (ArithOp::Mul, I32, false) => Op::Mul32Or0(dst, left, right),
                    (ArithOp::Add, Number::Fix, true) => Op::AddFix(dst, left, right),
                    (ArithOp::Sub, Number::Fix, true) => Op::SubFix(dst, left, right),
                    (ArithOp::Mul, Number::Fix, true) => Op::MulFix(dst, left, right),
                    _ => {
                        let entry = (*op, *number, *fails);
                        let at = self.image.ariths.iter().position(|other| *other == entry).unwrap_or_else(|| {
                            self.image.ariths.push(entry);
                            self.image.ariths.len() - 1
                        });
                        Op::Arith(dst, left, right, at as u16)
                    }
                }
            }
            Node::MulAdd(dst, left, scale, right) => Op::MulAdd32Or0(self.word(*dst), self.word(*left), *scale, self.word(*right)),
            Node::Convert(dst, true, src) => Op::FixFrom32(self.word(*dst), self.word(*src)),
            Node::Convert(dst, false, src) => Op::FixTo32(self.word(*dst), self.word(*src)),
            Node::Extend(dst, src, shift) => Op::Extend(self.word(*dst), self.word(*src), *shift),
            Node::Select(dst, test, yes, no) => Op::Select(self.word(*dst), self.word(*test), self.word(*yes), self.word(*no)),
            Node::Check(kind, test) => Op::Check(*kind, self.word(*test)),
            Node::Charge(owned, list) => match (owned, list.len()) {
                (true, 1) => Op::ChargeOwned,
                (false, 1) => Op::ChargeEntry,
                (owned, count) => {
                    let at = u16::try_from(self.image.charges.len()).ok()?;
                    self.image.charges.extend(list);
                    if *owned { Op::ChargeOwnedMany(at, count as u16) } else { Op::ChargeEntryMany(at, count as u16) }
                }
            },
            Node::LoadResource(dst, plan) => Op::LoadResource(self.word(*dst), *plan),
            Node::StoreResource(plan, src) => Op::StoreResource(*plan, self.word(*src)),
            Node::LoadElement(dst, plan, index, _) => Op::LoadElement(self.word(*dst), *plan, self.word(*index)),
            Node::LoadElementPair(first, second, plan, index, _) => {
                Op::LoadElementPair(self.word(*first), self.word(*second), *plan, self.word(*index))
            }
            Node::StoreElement(plan, index, src, _) => Op::StoreElement(*plan, self.word(*index), self.word(*src)),
            Node::StoreElementPair(plan, index, first, second, _) => {
                Op::StoreElementPair(*plan, self.word(*index), self.word(*first), self.word(*second))
            }
            Node::CheckElement(plan, index) => Op::CheckElement(*plan, self.word(*index)),
            Node::NextEntity(tag, entity, cursor) => Op::NextEntity(self.word(*tag), self.word(*entity), self.side(*cursor)),
            Node::Bind(slot, entity, _) => Op::Bind(*slot, self.word(*entity)),
            Node::CheckBound(slot) => Op::CheckBound(*slot),
            Node::ValidBound(dst, slot) => Op::ValidBound(self.word(*dst), *slot),
            Node::LoadBound(dst, slot, span) => Op::LoadBound(self.word(*dst), *slot, *span),
            Node::LoadBoundPair(first, second, slot, span) => Op::LoadBoundPair(self.word(*first), self.word(*second), *slot, *span),
            Node::StoreBound(slot, span, src) => Op::StoreBound(*slot, *span, self.word(*src)),
            Node::StoreBoundPair(slot, span, first, second) => Op::StoreBoundPair(*slot, *span, self.word(*first), self.word(*second)),
            Node::Table(dst, entry, table) => match self.image.tables[usize::from(*table)] {
                Column::Words(..) => Op::TableWord(self.word(*dst), self.word(*entry), *table),
                Column::Texts(..) => Op::TableText(self.side(*dst), self.word(*entry), *table),
            },
            Node::FillCell(layer, index, [red, green, blue]) => {
                Op::FillCell(self.side(*layer), self.word(*index), self.word(*red), self.word(*green), self.word(*blue))
            }
            Node::Floor(dst, src) => Op::Floor(self.word(*dst), self.word(*src)),
            Node::Abs(dst, false, src, _) => Op::Abs32(self.word(*dst), self.word(*src)),
            Node::Abs(dst, true, src, _) => Op::AbsFix(self.word(*dst), self.word(*src)),
            Node::Narrow(dst, src, false, bits, signed) => Op::Narrow(self.word(*dst), self.word(*src), *bits, *signed),
            Node::Narrow(dst, src, true, bits, signed) => Op::FixToInt(self.word(*dst), self.word(*src), *bits, *signed),
            Node::FloorToInt(dst, src, bits, signed) => Op::FloorToInt(self.word(*dst), self.word(*src), *bits, *signed),
            Node::AddMul(dst, first, second, third) => {
                Op::AddMulF64(self.word(*dst), self.word(*first), self.word(*second), self.word(*third))
            }
            Node::FixToF32(dst, src) => Op::FixToF32(self.word(*dst), self.word(*src)),
            Node::F32ToF64(dst, src) => Op::F32ToF64(self.word(*dst), self.word(*src)),
            Node::MulF32(dst, left, right) => Op::MulF32(self.word(*dst), self.word(*left), self.word(*right)),
            Node::FloatWide(dst, op, left, right) => {
                let (dst, left, right) = (self.word(*dst), self.word(*left), self.word(*right));
                match op {
                    faux_mid::ir::FloatOp::Add => Op::AddF64(dst, left, right),
                    faux_mid::ir::FloatOp::Sub => Op::SubF64(dst, left, right),
                    _ => Op::MulF64(dst, left, right),
                }
            }
            Node::Eval(dst, args, _) => {
                let Ins::Opt(op) = &self.func.ops[pc as usize] else { unreachable!() };
                self.image.evals.push(op.clone());
                let at = u16::try_from(self.image.evals.len() - 1).ok()?;
                let arg = |index: usize| args.get(index).map_or(0, |reg| self.word(*reg));
                Op::Eval(self.word(*dst), arg(0), arg(1), arg(2), at)
            }
            Node::Step(_) => Op::Step,
        })
    }

    fn branch(&self, cmp: Cmp, signed: bool, left: Reg, right: Operand, yes: u16, no: u16) -> Op {
        let first = self.word(left);
        // 无符号的立即数都非负。
        let less = |imm: i32, yes: u16, no: u16| if signed { Op::BranchLessImm(first, imm, yes, no) } else { Op::BranchBelowImm(first, imm, yes, no) };
        match (cmp, right) {
            (Cmp::Eq, Operand::Imm(imm)) => Op::BranchEqImm(first, imm, yes, no),
            (Cmp::Ne, Operand::Imm(imm)) => Op::BranchEqImm(first, imm, no, yes),
            (Cmp::Lt, Operand::Imm(imm)) => less(imm, yes, no),
            (Cmp::Ge, Operand::Imm(imm)) => less(imm, no, yes),
            (Cmp::Gt, Operand::Imm(imm)) => less(imm + 1, no, yes),
            (Cmp::Le, Operand::Imm(imm)) => less(imm + 1, yes, no),
            (cmp, Operand::Reg(right)) => {
                let second = self.word(right);
                let less = if signed { Op::BranchLess } else { Op::BranchBelow };
                match cmp {
                    Cmp::Eq => Op::BranchEq(first, second, yes, no),
                    Cmp::Ne => Op::BranchEq(first, second, no, yes),
                    Cmp::Lt => less(first, second, yes, no),
                    Cmp::Ge => less(first, second, no, yes),
                    Cmp::Gt => less(second, first, yes, no),
                    Cmp::Le => less(second, first, no, yes),
                }
            }
        }
    }
}

fn find(facts: &[(Reg, Fact)], reg: Reg) -> Option<Fact> {
    facts.iter().find(|(known, _)| *known == reg).map(|(_, fact)| *fact)
}

/// 寄存器被改写：关于它的和引用它的事实都作废。
fn forget(facts: &mut Vec<(Reg, Fact)>, reg: Reg) {
    facts.retain(|(known, fact)| *known != reg && match fact {
        Fact::Const(_) => true,
        Fact::Copy(src) | Fact::Floor(src) => *src != reg,
        Fact::Compare(_, _, left, right) => *left != reg && *right != Operand::Reg(reg),
    });
}

/// 带检查的、不超过 32 位的整数。
fn small(number: Number) -> bool {
    matches!(number, Number::Integer { bits: ..=32, overflow: Overflow::Check, .. })
}
fn low_of(number: Number) -> i64 {
    let Number::Integer { bits, signed, .. } = number else { unreachable!() };
    if signed { -(1i64 << (bits - 1)) } else { 0 }
}
fn high_of(number: Number) -> i64 {
    let Number::Integer { bits, signed, .. } = number else { unreachable!() };
    if signed { (1i64 << (bits - 1)) - 1 } else { (1i64 << bits) - 1 }
}

/// 收窄到不超过 32 位；放不下时没有值。
#[inline(always)]
fn narrow(value: i64, bits: u8, signed: bool) -> Option<u64> {
    let fits = if signed {
        let shift = 64 - u32::from(bits);
        (value << shift) >> shift == value
    } else {
        value as u64 >> bits == 0
    };
    fits.then_some(value as u64)
}

/// 循环停下的原因。
enum Stop {
    Exit,
    Step,
    /// 在这个字节码位置失败。
    Fault(Fault, u32),
}

impl Driver<'_> {
    /// 执行优化函数，停在下一条交给执行循环的指令上。
    pub(super) fn run_opt(&mut self, frame: &mut Frame, func: &Function) -> Result<(), Failure> {
        let linked = &mut self.hot.images[frame.func];
        let image = match linked {
            Some(image) => image.clone(),
            None => {
                let image = Rc::new(Image::build(func, &self.hot.symbols[frame.func], &self.world, &self.code.cfg));
                #[cfg(feature = "count")]
                if let (Some(image), Ok(names)) = (image.as_ref(), std::env::var("FAUX_VM_DUMP"))
                    && names.split(',').any(|name| func.name.contains(name))
                {
                    eprintln!("== {} 紧凑映像", func.name);
                    for (ip, op) in image.code.iter().enumerate() {
                        eprintln!("{ip:4} {op:?} @{} {}", image.pcs[ip], func.labels[image.pcs[ip] as usize]);
                    }
                }
                linked.insert(image).clone()
            }
        };
        let Some(image) = image.as_ref() else { return self.run_plain(frame, func) };
        let metered = frame.owner.is_some();
        let code = image.code.as_slice();
        let mut ip = image.entries[frame.pc] as usize;
        let bounds = &mut frame.regs.active().bounds;
        if bounds.len() < image.binds.len() { bounds.resize(image.binds.len(), BoundComponent::DEAD); }
        loop {
            let stop = self.run_words(image, code, &mut ip, metered, &mut *frame.regs.active());
            let pc = image.pcs[ip - 1] as usize;
            let failed = match stop {
                Stop::Exit => {
                    frame.pc = pc;
                    return Ok(());
                }
                Stop::Step => {
                    let op = match &func.ops[pc] {
                        Ins::Opt(op) => op,
                        Ins::Resource(dst, _) => {
                            let root = Root::Resource(self.hot.symbols[frame.func][pc]);
                            frame.regs.set(*dst, Slot::Location(Place { root, path: vec![] }));
                            continue;
                        }
                        _ => unreachable!(),
                    };
                    match self.opt_step(frame, pc, op) {
                        Ok(()) => continue,
                        Err(kind) => (kind, pc),
                    }
                }
                Stop::Fault(kind, pc) => (kind, pc as usize),
            };
            let (kind, pc) = failed;
            return Err(Failure { kind, frame: self.frame - 1, segment: self.segment, site: func.sites[pc].clone() });
        }
    }

    fn run_words(&mut self, image: &Image, code: &[Op], at: &mut usize, metered: bool, banks: &mut Banks) -> Stop {
        let Banks { words, side, bounds, .. } = banks;
        let (words, side, bounds) = (words.as_mut_slice(), side.as_mut_slice(), bounds.as_mut_slice());
        let (mut budget, mut fuel) = (self.budget, self.fuel);
        let mut ip = *at;
        macro_rules! get { ($reg:expr) => { words[usize::from($reg)] }; }
        macro_rules! int { ($reg:expr) => { words[usize::from($reg)] as i32 }; }
        macro_rules! set { ($dst:expr, $value:expr) => {{ let value = $value; words[usize::from($dst)] = value; }}; }
        macro_rules! put { ($dst:expr, $value:expr) => {{ let value: i32 = $value; words[usize::from($dst)] = i64::from(value) as u64; }}; }
        macro_rules! stop { ($kind:expr) => { break Stop::Fault($kind, image.pcs[ip - 1]) }; }
        macro_rules! checked { ($value:expr) => { match $value { Some(value) => value, None => stop!(Fault::Overflow) } }; }
        macro_rules! jump { ($test:expr, $yes:expr, $no:expr) => { ip = usize::from(if $test { $yes } else { $no }) }; }
        macro_rules! world { ($result:expr) => { match $result { Ok(value) => value, Err(kind) => stop!(kind) } }; }
        macro_rules! element {
            ($plan:expr, $index:expr) => {
                match self.world.native_read().load_resource_element(&image.arrays[usize::from($plan)], get!($index) as i64) {
                    Ok(Some(row)) => row,
                    Ok(None) => stop!(Fault::OutOfBounds),
                    Err(_) => stop!(Fault::InvalidLocation),
                }
            };
        }
        macro_rules! bound {
            ($slot:expr, $span:expr) => {
                match self.world.native_read().bound_row_words(bounds[usize::from($slot)], &image.spans[usize::from($span)]) {
                    Ok(row) => row,
                    Err(_) => stop!(Fault::InvalidLocation),
                }
            };
        }
        macro_rules! holds {
            ($slot:expr) => {
                self.world.native_read().check_bound_component(bounds[usize::from($slot)], &image.binds[usize::from($slot)].column).is_ok()
            };
        }
        macro_rules! charge {
            ($fuel:expr) => {{
                if budget == 0 { stop!(Fault::Abandoned); }
                budget -= 1;
                if $fuel {
                    if fuel == 0 { stop!(Fault::FuelExhausted); }
                    fuel -= 1;
                }
            }};
        }
        macro_rules! charges {
            ($at:expr, $count:expr, $fuel:expr) => {{
                let count = u64::from($count);
                if budget >= count && (!$fuel || fuel >= count) {
                    budget -= count;
                    if $fuel { fuel -= count; }
                } else {
                    // 余量撑不到最后一次：先用尽的那一次报故障，同一次里先看预算。
                    let short = $fuel && fuel < budget;
                    let (kind, done) = if short { (Fault::FuelExhausted, fuel) } else { (Fault::Abandoned, budget) };
                    budget -= done + u64::from(short);
                    if $fuel { fuel -= done; }
                    break Stop::Fault(kind, image.charges[usize::from($at) + done as usize]);
                }
            }};
        }
        let stop = loop {
            let op = code[ip];
            ip += 1;
            if cfg!(feature = "count") { self.count += 1; }
            match op {
                Op::Exit => break Stop::Exit,
                Op::Step => break Stop::Step,
                Op::Word(dst, word) => set!(dst, word),
                Op::Move(dst, src) => set!(dst, get!(src)),
                Op::Compare(dst, cmp, signed, left, right) => set!(dst, u64::from(compare(cmp, signed, get!(left), get!(right)))),
                Op::CompareImm(dst, cmp, left, imm) => set!(dst, u64::from(compare(cmp, true, get!(left), i64::from(imm) as u64))),
                Op::Jump(target) => ip = usize::from(target),
                Op::BranchEq(left, right, yes, no) => jump!(get!(left) == get!(right), yes, no),
                Op::BranchLess(left, right, yes, no) => jump!((get!(left) as i64) < get!(right) as i64, yes, no),
                Op::BranchBelow(left, right, yes, no) => jump!(get!(left) < get!(right), yes, no),
                Op::BranchEqImm(left, imm, yes, no) => jump!(get!(left) == i64::from(imm) as u64, yes, no),
                Op::BranchLessImm(left, imm, yes, no) => jump!((get!(left) as i64) < i64::from(imm), yes, no),
                Op::BranchWithin(left, low, width, yes, no) => {
                    jump!((get!(left) as i64).wrapping_sub(i64::from(low)) as u64 <= u64::from(width) - 1, yes, no)
                }
                Op::Add32(dst, left, right) => put!(dst, checked!(int!(left).checked_add(int!(right)))),
                Op::Sub32(dst, left, right) => put!(dst, checked!(int!(left).checked_sub(int!(right)))),
                Op::Mul32(dst, left, right) => put!(dst, checked!(int!(left).checked_mul(int!(right)))),
                Op::Add32Imm(dst, left, imm) => put!(dst, checked!(int!(left).checked_add(imm))),
                Op::Mul32Imm(dst, left, imm) => put!(dst, checked!(int!(left).checked_mul(imm))),
                Op::Add32Or0(dst, left, right) => put!(dst, int!(left).checked_add(int!(right)).unwrap_or(0)),
                Op::Sub32Or0(dst, left, right) => put!(dst, int!(left).checked_sub(int!(right)).unwrap_or(0)),
                Op::Mul32Or0(dst, left, right) => put!(dst, int!(left).checked_mul(int!(right)).unwrap_or(0)),
                Op::Add32ImmOr0(dst, left, imm) => put!(dst, int!(left).checked_add(imm).unwrap_or(0)),
                Op::Mul32ImmOr0(dst, left, imm) => put!(dst, int!(left).checked_mul(imm).unwrap_or(0)),
                Op::MulAdd32Or0(dst, left, scale, right) => {
                    put!(dst, int!(left).checked_mul(scale).unwrap_or(0).checked_add(int!(right)).unwrap_or(0))
                }
                Op::Rem32Imm(dst, left, imm) => put!(dst, int!(left).wrapping_rem(imm)),
                Op::Div32Imm(dst, left, imm) => put!(dst, int!(left).wrapping_div(imm)),
                Op::AddFix(dst, left, right) => set!(dst, checked!((get!(left) as i64).checked_add(get!(right) as i64)) as u64),
                Op::SubFix(dst, left, right) => set!(dst, checked!((get!(left) as i64).checked_sub(get!(right) as i64)) as u64),
                Op::MulFix(dst, left, right) => {
                    let wide = (i128::from(get!(left) as i64) * i128::from(get!(right) as i64)) >> 32;
                    set!(dst, checked!(i64::try_from(wide).ok()) as u64)
                }
                Op::Arith(dst, left, right, entry) => {
                    let (op, number, fails) = image.ariths[usize::from(entry)];
                    match eval::arith(op, number, get!(left), get!(right)) {
                        Ok(value) => set!(dst, value),
                        Err(Fault::Overflow) if !fails => set!(dst, 0),
                        Err(kind) => stop!(kind),
                    }
                }
                Op::FixFrom32(dst, src) => set!(dst, (i64::from(int!(src)) << 32) as u64),
                Op::FixTo32(dst, src) => set!(dst, (get!(src) as i64 / (1 << 32)) as u64),
                Op::Extend(dst, src, shift) => set!(dst, (((get!(src) << shift) as i64) >> shift) as u64),
                Op::Select(dst, test, yes, no) => set!(dst, if get!(test) != 0 { get!(yes) } else { get!(no) }),
                Op::Check(kind, test) => if get!(test) == 0 { stop!(kind) },
                Op::ChargeOwned => charge!(true),
                Op::ChargeEntry => charge!(metered),
                Op::ChargeOwnedMany(at, count) => charges!(at, count, true),
                Op::ChargeEntryMany(at, count) => charges!(at, count, metered),
                Op::ChargeOwnedJump(target) => {
                    charge!(true);
                    ip = usize::from(target);
                }
                Op::ChargeEntryJump(target) => {
                    charge!(metered);
                    ip = usize::from(target);
                }
                Op::ChargeOwnedLessImm(left, imm, yes, no) => {
                    charge!(true);
                    jump!((get!(left) as i64) < i64::from(imm), yes, no)
                }
                Op::StepOwnedLessImm(reg, step, imm, yes, no) => {
                    put!(reg, int!(reg).checked_add(i32::from(step)).unwrap_or(0));
                    charge!(true);
                    jump!((get!(reg) as i64) < i64::from(imm), yes, no)
                }
                Op::ChargeEntryLessImm(left, imm, yes, no) => {
                    charge!(metered);
                    jump!((get!(left) as i64) < i64::from(imm), yes, no)
                }
                Op::StepEntryLessImm(reg, step, imm, yes, no) => {
                    put!(reg, int!(reg).checked_add(i32::from(step)).unwrap_or(0));
                    charge!(metered);
                    jump!((get!(reg) as i64) < i64::from(imm), yes, no)
                }
                Op::NextOr(entity, cursor, some, none) => {
                    let Slot::Entities(rows) = &mut side[usize::from(cursor)] else { unreachable!() };
                    match self.world.next_entity(rows) {
                        Some(next) => { set!(entity, next); ip = usize::from(some); }
                        None => { set!(entity, 0); ip = usize::from(none); }
                    }
                }
                Op::LoadResource(dst, plan) => {
                    match self.world.native_read().load_resource_word(&image.words[usize::from(plan)].0) {
                        Ok(word) => set!(dst, word),
                        Err(_) => stop!(Fault::InvalidLocation),
                    }
                }
                Op::StoreResource(plan, src) => {
                    let (plan, witnesses) = &image.words[usize::from(plan)];
                    if let Err(kind) = self.world.store_resource_word(plan, *witnesses, get!(src)) { stop!(kind) }
                }
                Op::BranchBelowImm(left, imm, yes, no) => jump!(get!(left) < imm as u64, yes, no),
                Op::LoadElement(dst, plan, index) => set!(dst, element!(plan, index)[0]),
                Op::LoadElementPair(first, second, plan, index) => {
                    let row = element!(plan, index);
                    let pair = [row[0], row[1]];
                    set!(first, pair[0]);
                    set!(second, pair[1]);
                }
                Op::CheckElement(plan, index) => { element!(plan, index); }
                Op::StoreElement(plan, index, src) => {
                    world!(self.world.write_element(&image.arrays[usize::from(plan)], get!(index) as i64, &[get!(src)]))
                }
                Op::StoreElementPair(plan, index, first, second) => {
                    world!(self.world.write_element(&image.arrays[usize::from(plan)], get!(index) as i64, &[get!(first), get!(second)]))
                }
                Op::NextEntity(tag, entity, cursor) => {
                    let Slot::Entities(rows) = &mut side[usize::from(cursor)] else { unreachable!() };
                    let next = self.world.next_entity(rows);
                    set!(tag, u64::from(next.is_some()));
                    set!(entity, next.unwrap_or(0));
                }
                Op::Bind(slot, entity) => {
                    let bind = &image.binds[usize::from(slot)];
                    let entity = get!(entity);
                    bounds[usize::from(slot)] = world!(match bind.row.map(|(cursor, field)| (&side[usize::from(cursor)], field)) {
                        Some((Slot::Entities(rows), field)) => {
                            self.world.bind_row(rows, usize::from(field), entity, &bind.column, bind.component)
                        }
                        _ => self.world.bind_component(entity, &bind.column),
                    });
                }
                Op::CheckBound(slot) => if !holds!(slot) { stop!(Fault::InvalidLocation) },
                Op::ValidBound(dst, slot) => set!(dst, u64::from(holds!(slot))),
                Op::LoadBound(dst, slot, span) => set!(dst, bound!(slot, span)[0]),
                Op::LoadBoundPair(first, second, slot, span) => {
                    let row = bound!(slot, span);
                    let pair = [row[0], row[1]];
                    set!(first, pair[0]);
                    set!(second, pair[1]);
                }
                Op::StoreBound(slot, span, src) => {
                    world!(self.world.write_bound_word_span(bounds[usize::from(slot)], &image.spans[usize::from(span)], get!(src)))
                }
                Op::StoreBoundPair(slot, span, first, second) => {
                    world!(self.world.write_bound_pair(bounds[usize::from(slot)], &image.spans[usize::from(span)], [get!(first), get!(second)]))
                }
                Op::TableWord(dst, entry, table) => {
                    let Column::Words(first, column) = &image.tables[usize::from(table)] else { unreachable!() };
                    set!(dst, column[(get!(entry) - u64::from(*first)) as usize])
                }
                Op::TableText(dst, entry, table) => {
                    let Column::Texts(first, column) = &image.tables[usize::from(table)] else { unreachable!() };
                    side[usize::from(dst)] = Slot::Shared(column[(get!(entry) - u64::from(*first)) as usize].clone());
                }
                Op::FillCell(layer, index, red, green, blue) => {
                    let layer = match &side[usize::from(layer)] {
                        Slot::Shared(text) => text.clone(),
                        other => Rc::new(other.borrowed().cloned().expect("文本寄存器为空")),
                    };
                    let color = [red, green, blue].map(|reg| f64::from_bits(get!(reg)));
                    self.effects.push(Effect::Overlay(Overlay::FillCell { layer, index: get!(index) as u32, color }));
                }
                Op::Floor(dst, src) => set!(dst, get!(src) & !0xffff_ffff),
                Op::Abs32(dst, src) => put!(dst, checked!(int!(src).checked_abs())),
                Op::AbsFix(dst, src) => set!(dst, checked!((get!(src) as i64).checked_abs()) as u64),
                Op::Narrow(dst, src, bits, signed) => {
                    let value = get!(src) as i64;
                    set!(dst, checked!(narrow(value, bits, signed)))
                }
                Op::FixToInt(dst, src, bits, signed) => {
                    let value = get!(src) as i64 / (1 << 32);
                    set!(dst, checked!(narrow(value, bits, signed)))
                }
                Op::FloorToInt(dst, src, bits, signed) => {
                    let value = get!(src) as i64 >> 32;
                    set!(dst, checked!(narrow(value, bits, signed)))
                }
                // 与 `convert` 相同：先换成 f64，再舍入到 f32。
                Op::FixToF32(dst, src) => set!(dst, eval::float(true, (get!(src) as i64) as f64 / (1u64 << 32) as f64)),
                Op::F32ToF64(dst, src) => set!(dst, eval::real(true, get!(src)).to_bits()),
                Op::MulF32(dst, left, right) => set!(dst, eval::float(true, eval::real(true, get!(left)) * eval::real(true, get!(right)))),
                Op::AddMulF64(dst, first, second, third) => {
                    set!(dst, (f64::from_bits(get!(first)) + f64::from_bits(get!(second)) * f64::from_bits(get!(third))).to_bits())
                }
                Op::AddF64(dst, left, right) => set!(dst, (f64::from_bits(get!(left)) + f64::from_bits(get!(right))).to_bits()),
                Op::SubF64(dst, left, right) => set!(dst, (f64::from_bits(get!(left)) - f64::from_bits(get!(right))).to_bits()),
                Op::MulF64(dst, left, right) => set!(dst, (f64::from_bits(get!(left)) * f64::from_bits(get!(right))).to_bits()),
                Op::Eval(dst, first, second, third, entry) => {
                    match opt::evaluate(&image.evals[usize::from(entry)], [get!(first), get!(second), get!(third)]) {
                        Ok(value) => set!(dst, value),
                        Err(kind) => stop!(kind),
                    }
                }
            }
        };
        (self.budget, self.fuel) = (budget, fuel);
        *at = ip;
        stop
    }
}
