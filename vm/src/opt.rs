//! 优化代码的指令和值的平铺。
//!
//! 装载时中端把执行形区域优化成 SSA 形，再降级成本模块的指令（见 `lower.rs`）。降级后的函数
//! 仍是一个 `Function`，寄存器分字寄存器和旁寄存器两类：字寄存器放一个 64 位的叶（各种数、布尔、
//! 实体、快照、注册表条目的会话编号、和型的分支序号、和型的裸字载荷），旁寄存器放位置、游标、
//! 文本和不平铺的值。优化代码里的执行形指令（原样操作、调用、返回、跳转）仍按寄存器的执行形
//! 槽类型解释；字层面的运算是 `Ins::Opt` 里的这些指令，由执行循环里的紧凑循环直接执行。
//!
//! 字的表示：有符号整数是符号扩展的 64 位补码，无符号整数零扩展，`fix` 是 Q32.32 的 64 位，
//! 浮点是位模式（`f32` 零扩展），布尔是 0 或 1，注册表条目是会话的条目编号，分支编号是和型里
//! 分支按名字排序的序号。和型载荷的裸字就是该叶的字表示，所以载荷解释只需按宽度做符号扩展。

use faux_exec::{
    abi::Ty,
    ir::Site,
    model::Fault,
    number::Number,
};
use faux_mid::ir::{ArithOp, ChargeClass, Cmp, FloatOp};
use serde::{Deserialize, Serialize};

use crate::code::Reg;

/// 一个叶的种类：决定字和执行形 JSON 值之间怎样换算。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Leaf {
    Number(Number),
    Bool,
    Entity,
    Snapshot,
    /// 注册表条目：字是会话条目编号，JSON 是条目名。
    Registry,
    /// 文本：放在旁寄存器里，原样是 JSON 字符串。
    Text,
    /// 和型分支编号：字是分支序号，JSON 是分支名；列出按名字排序的分支。
    Tag(Vec<String>),
}

/// 平铺布局的形状：叶的顺序同中端的平铺（记录按字段名，和型是分支编号加最宽分支那么多个裸字）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Shape {
    Leaf(Leaf),
    Record(Vec<(String, Shape)>),
    /// 各分支的形状（按名字排序）与载荷宽度。
    Sum(Vec<(String, Shape)>, usize),
}

impl Shape {
    /// 叶的个数。
    pub(crate) fn width(&self) -> usize {
        match self {
            Self::Leaf(_) => 1,
            Self::Record(fields) => fields.iter().map(|(_, shape)| shape.width()).sum(),
            Self::Sum(_, width) => 1 + width,
        }
    }

    /// 记录或和型，而且每个叶只凭字本身就能换成 JSON：不含文本和条目。
    pub(crate) fn plain(&self) -> bool {
        fn leaves(shape: &Shape) -> bool {
            match shape {
                Shape::Leaf(leaf) => !matches!(leaf, Leaf::Text | Leaf::Registry),
                Shape::Record(fields) | Shape::Sum(fields, _) => fields.iter().all(|(_, shape)| leaves(shape)),
            }
        }
        !matches!(self, Self::Leaf(_)) && leaves(self)
    }

    /// 全由数、布尔和句柄组成的记录：各叶的字与原生区域的字窗口逐一相同。和型的分支编号两边不同，不在此列。
    pub(crate) fn record(layout: &str, cfg: &faux_exec::ir::Config) -> Option<Self> {
        use faux_exec::abi::Layout;
        fn shape(layout: &str, cfg: &faux_exec::ir::Config) -> Option<Shape> {
            Some(Shape::Leaf(match &cfg.layouts[layout] {
                Layout::Record(_) => return Shape::record(layout, cfg),
                Layout::Bool => Leaf::Bool,
                Layout::Entity => Leaf::Entity,
                Layout::Snapshot => Leaf::Snapshot,
                other => Leaf::Number(Number::of(other)?),
            }))
        }
        let Layout::Record(fields) = &cfg.layouts[layout] else { return None };
        fields.iter().map(|(field, ty)| Some((field.clone(), shape(ty, cfg)?))).collect::<Option<_>>().map(Self::Record)
    }
}

/// 载荷裸字解释成叶时的做法。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Reinterpret {
    /// 按位宽做符号扩展。
    Signed(u8),
    /// 原样。
    Plain,
}

/// 单操作数的数值运算。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Unary {
    Abs,
    /// `fix` 向下取整。
    Floor,
    SinTurns,
    CosTurns,
    /// 整数是否落在 i32 内。
    FitI32,
}

/// 位置的一步投影。字段和分支的编号在装载时按会话编号表解析（`hot.symbols`）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Step {
    Field(String),
    Case(String),
    /// 数组下标：放 i32 的字寄存器。
    Index(Reg),
    /// 数组下标，先查下标是否落在 i32 内（越界报 `OutOfBounds`）：下标寄存器、下标是否有符号。
    CheckedIndex(Reg, bool),
    /// 整数键的表：放 i32 的字寄存器。
    Key(Reg),
    /// 注册表键的表：放条目编号的字寄存器。
    Entry(Reg),
}

/// 优化代码的字层面指令。故障都在本条指令的位点报，不加相位。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum OptOp {
    /// 字常量。
    Word(Reg, u64),
    /// 注册表条目常量；条目编号在装载时解析。
    Entry(Reg, String),
    /// 旁寄存器里的执行形常量（文本、不平铺的值）。
    Value(Reg, std::rc::Rc<serde_json::Value>),
    /// 字复制。
    Move(Reg, Reg),
    /// 旁寄存器复制。
    Clone(Reg, Reg),
    /// 整数、定点、布尔、实体、条目、分支编号的比较：结果、谓词、是否有符号、左、右。
    Compare(Reg, Cmp, bool, Reg, Reg),
    /// 不失败的整数或定点算术（回绕、饱和，或已由检查证明不溢出的）：结果、运算、数类型、左、右。
    Arith(Reg, ArithOp, Number, Reg, Reg),
    /// 带检查的算术：溢出时报 `Overflow`。
    Checked(Reg, ArithOp, Number, Reg, Reg),
    /// 报告溢出的算术：值、未溢出、运算、数类型、左、右。
    Overflowing(Reg, Reg, ArithOp, Number, Reg, Reg),
    /// 整数移位：值、报告溢出时的未溢出标志（没有时按数类型的溢出策略，带检查的报 `Overflow`）、
    /// 左移或右移、左操作数的数类型、右操作数是否有符号、左、右。
    Shift(Reg, Option<Reg>, ArithOp, Number, bool, Reg, Reg),
    /// 浮点算术：结果、运算、是否单精度、左、右。
    Float(Reg, FloatOp, bool, Reg, Reg),
    /// IEEE 浮点比较：结果、谓词、是否单精度、左、右。
    FloatCompare(Reg, Cmp, bool, Reg, Reg),
    /// 全序浮点比较。
    TotalCompare(Reg, Cmp, bool, Reg, Reg),
    /// 数值转换：结果、源类型、目标类型、源。目标是带检查的整数时越界报 `Overflow`。
    Convert(Reg, Number, Number, Reg),
    /// 单操作数运算：结果、运算、数类型、源；`Abs` 越界报 `Overflow`。
    Unary(Reg, Unary, Number, Reg),
    /// 最小值或最大值（`true` 为最大）。
    Bound(Reg, bool, Number, Reg, Reg),
    /// 规范字上的逐位与、或、异或：结果、哪一种、左、右。
    Bits(Reg, faux_exec::ir::Builtin, Reg, Reg),
    /// 夹取：结果、数类型、值、下界、上界。
    Clamp(Reg, Number, Reg, Reg, Reg),
    /// 下标是否落在长度内：结果、下标、长度、是否允许等于长度、下标是否有符号。
    InBounds(Reg, Reg, Reg, bool, bool),
    /// 字选择：结果、条件、真、假。
    Select(Reg, Reg, Reg, Reg),
    /// 旁寄存器选择。
    SelectSide(Reg, Reg, Reg, Reg),
    /// 分支编号是否等于给定序号。
    IsTag(Reg, Reg, u64),
    /// 载荷裸字解释成叶。
    Payload(Reg, Reg, Reinterpret),
    /// 载荷裸字换回文本：旁寄存器、字寄存器。和型载荷里的文本以本帧文本表的编号放在字里，
    /// 编号不跨帧，所以只有不会挂起的函数这样平铺。
    TextPayload(Reg, Reg),
    /// 文本放进和型载荷：登记到本帧文本表，字寄存器里放编号。
    TextWord(Reg, Reg),
    /// 条件为假时以该种类在本位点失败。
    Check(Fault, Reg),
    /// 按类别计一次费。
    Charge(ChargeClass),
    /// 这些位置两两不重叠。
    Disjoint(Reg, Vec<Reg>),
    /// 进入内联帧：分配一个局部激活号。
    Activate(Reg),
    /// 离开内联帧：结束该激活号的局部。
    Release(Reg),
    /// 平铺的叶拼成执行形的值：目标旁寄存器（或字寄存器）、形状、各叶。
    Pack(Reg, std::rc::Rc<Shape>, Vec<Reg>),
    /// 执行形的值拆成叶：各叶、形状、源寄存器。
    Unpack(Vec<Reg>, std::rc::Rc<Shape>, Reg),
    /// 注册表条目字换成执行形的条目名（旁寄存器）。
    EntryName(Reg, Reg),
    /// 位置是否有效。
    Valid(Reg, Reg),
    /// 位置无效时在本位点报 `InvalidLocation`。
    CheckPlace(Reg),
    /// 已检查过的投影：结果、源位置、一步。
    Project(Reg, Reg, Step),
    /// 数组或表的长度（u64 字）。
    Len(Reg, Reg),
    /// 读一个标量位置到字寄存器。
    LoadWord(Reg, Reg),
    /// 读平铺位置到各叶：各叶、形状、布局名、位置。
    Load(Vec<Reg>, Shape, String, Reg),
    /// 写一个标量位置。
    StoreWord(Reg, Reg),
    /// 整值写平铺位置：位置、形状、布局名、各叶。
    Store(Reg, Shape, String, Vec<Reg>),
    /// 实体上是否装有该组件（组件编号在装载时解析）。
    Installed(Reg, Reg, String),
    /// 实体上该组件的根位置（前面已检查安装）。
    Component(Reg, Reg, String),
    /// 和型位置当前的分支序号：结果、和型布局名、位置。
    Tag(Reg, String, Reg),
    /// 有效的表位置上是否有这个键：结果、表位置、键。
    HasKey(Reg, Reg, Step),
    /// 内联帧里新建局部：结果位置、初值（执行形的值）、布局名、内联帧激活号寄存器、是否只读。
    Local(Reg, Reg, String, Reg, bool),
    /// 取走内联帧里的整个局部：结果（执行形的值）、位置、布局名、内联帧激活号寄存器。
    TakeLocal(Reg, Reg, String, Reg),
    /// 实体是否存活。
    Alive(Reg, Reg),
    /// 新建实体；出生号溢出时失败。
    Spawn(Reg),
    /// 启动任务：目标函数、参数（被调者参数序号、寄存器）。
    Start(usize, Vec<(usize, Reg)>),
    /// 读两个有符号字段（各自是 i64、`fix` 或带符号整数）的记录：前、后两个字段（按名字序）、位置、
    /// 两个字段名。读不成时（扩展列等）退回一般的读。
    LoadPair(Reg, Reg, Reg, [String; 2]),
    /// 整值写这样的记录：位置、前、后两个字段、形状、布局名。写不成时退回一般的写。
    StorePair(Reg, Reg, Reg, Shape, String),
    /// 推进实体游标：分支编号（`none` 或 `some` 的序号）、实体、游标、[`none` 序号, `some` 序号]。
    NextEntity(Reg, Reg, Reg, [u64; 2]),
    /// 给表现出箱加一格涂色：层名（文本）、格下标、颜色三个分量（字段 "0"、"1"、"2" 的 f64）。
    FillCell(Reg, Reg, [Reg; 3]),
    /// 读记录位置上一个标量字段：结果、记录位置、字段名（编号装载时解析）。
    LoadField(Reg, Reg, String),
    /// 比较后转移：谓词、是否有符号、左、右、成立时去向、否则去向。
    CompareBranch(Cmp, bool, Reg, Reg, usize, usize),
    /// 按分支编号转移：分支编号、序号、相等时去向、否则去向。
    TagBranch(Reg, u64, usize, usize),
    /// 计一次费后跳转（回边）。
    ChargeJump(ChargeClass, usize),
}

impl OptOp {
    /// 转移指令的去向。
    pub(crate) fn targets_mut(&mut self) -> Vec<&mut usize> {
        match self {
            OptOp::CompareBranch(_, _, _, _, yes, no) | OptOp::TagBranch(_, _, yes, no) => vec![yes, no],
            OptOp::ChargeJump(_, target) => vec![target],
            _ => vec![],
        }
    }

    /// 读的寄存器。
    pub(crate) fn reads(&self) -> Vec<Reg> {
        use OptOp::*;
        match self {
            Word(..) | Entry(..) | Value(..) | Charge(_) | Activate(_) => vec![],
            Move(_, src) | Clone(_, src) | Convert(_, _, _, src) | Unary(_, _, _, src)
            | IsTag(_, src, _) | Payload(_, src, _) | TextPayload(_, src) | TextWord(_, src) | Check(_, src) | Release(src)
            | Unpack(_, _, src) | EntryName(_, src) | Valid(_, src) | CheckPlace(src)
            | Len(_, src) | LoadWord(_, src) | Load(_, _, _, src) | Installed(_, src, _)
            | Component(_, src, _) | Tag(_, _, src) => vec![*src],
            Compare(_, _, _, left, right) | Arith(_, _, _, left, right)
            | Checked(_, _, _, left, right) | Overflowing(_, _, _, _, left, right)
            | Float(_, _, _, left, right) | FloatCompare(_, _, _, left, right)
            | TotalCompare(_, _, _, left, right) | Bound(_, _, _, left, right) | Bits(_, _, left, right)
            | InBounds(_, left, right, ..) | StoreWord(left, right)
            | Shift(_, _, _, _, _, left, right) => vec![*left, *right],
            Clamp(_, _, value, low, high) => vec![*value, *low, *high],
            Select(_, test, yes, no) | SelectSide(_, test, yes, no) => vec![*test, *yes, *no],
            Disjoint(_, places) | Pack(_, _, places) => places.clone(),
            Local(_, src, _, activation, _) | TakeLocal(_, src, _, activation) => vec![*src, *activation],
            Alive(_, src) | LoadPair(_, _, src, _) => vec![*src],
            StorePair(place, left, right, ..) => vec![*place, *left, *right],
            NextEntity(_, _, cursor, _) => vec![*cursor],
            FillCell(layer, index, color) => vec![*layer, *index, color[0], color[1], color[2]],
            LoadField(_, src, _) => vec![*src],
            CompareBranch(_, _, left, right, ..) => vec![*left, *right],
            TagBranch(tag, ..) => vec![*tag],
            ChargeJump(..) => vec![],
            Spawn(_) => vec![],
            Start(_, args) => args.iter().map(|(_, src)| *src).collect(),
            Project(_, src, step) | HasKey(_, src, step) => match step {
                Step::Index(key) | Step::Key(key) | Step::Entry(key) | Step::CheckedIndex(key, _) => vec![*src, *key],
                Step::Field(_) | Step::Case(_) => vec![*src],
            },
            Store(place, _, _, srcs) => std::iter::once(*place).chain(srcs.iter().copied()).collect(),
        }
    }

    /// 写的寄存器。
    pub(crate) fn writes(&self) -> Vec<Reg> {
        use OptOp::*;
        match self {
            Word(dst, _) | Entry(dst, _) | Value(dst, _) | Move(dst, _) | Clone(dst, _)
            | Compare(dst, ..) | Arith(dst, ..) | Checked(dst, ..) | Float(dst, ..)
            | FloatCompare(dst, ..) | TotalCompare(dst, ..) | Convert(dst, ..) | Unary(dst, ..)
            | Bound(dst, ..) | Bits(dst, ..) | Clamp(dst, ..) | InBounds(dst, ..) | Select(dst, ..)
            | SelectSide(dst, ..) | IsTag(dst, ..) | Payload(dst, ..) | TextPayload(dst, _) | TextWord(dst, _) | Disjoint(dst, _)
            | Activate(dst) | Pack(dst, ..) | EntryName(dst, _) | Valid(dst, _) | Project(dst, ..)
            | Len(dst, _) | LoadWord(dst, _) | Installed(dst, ..) | Component(dst, ..)
            | Tag(dst, ..) | HasKey(dst, ..) | Local(dst, ..) | TakeLocal(dst, ..) | Alive(dst, _)
            | Spawn(dst) => vec![*dst],
            Start(..) | StorePair(..) | FillCell(..) | CompareBranch(..) | TagBranch(..) | ChargeJump(..) => vec![],
            LoadField(dst, ..) => vec![*dst],
            LoadPair(left, right, ..) => vec![*left, *right],
            NextEntity(tag, entity, cursor, _) => vec![*tag, *entity, *cursor],
            Overflowing(value, ok, ..) | Shift(value, Some(ok), ..) => vec![*value, *ok],
            Shift(value, None, ..) => vec![*value],
            Unpack(dsts, ..) | Load(dsts, ..) => dsts.clone(),
            Check(..) | Charge(_) | Release(_) | CheckPlace(_) | StoreWord(..) | Store(..) => vec![],
        }
    }
}

/// 规范帧里的一个槽在优化代码里由哪些寄存器承载。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Carried {
    pub name: String,
    pub ty: Ty,
    /// 平铺的值按这个形状拆在多个字寄存器里；没有时整个槽在一个寄存器里，表示同执行形。
    pub shape: Option<Shape>,
    pub regs: Vec<Reg>,
}

/// 优化函数的一个挂起后继：任务在这里挂起，恢复后从这里继续。挂起点之后的代码只读这里列出的寄存器。
/// `pc` 为 0 的一项是还没开始执行的帧，恢复点是执行形区域的第一步。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Resume {
    /// 挂起后继在优化代码里的位置。
    pub pc: usize,
    /// 规范恢复点：执行形挂起后继的位点。
    pub point: Site,
    /// 规范活槽。
    pub slots: Vec<Carried>,
    /// 参数窗口里挂起点之后还要用的参数。
    pub window: Vec<Carried>,
    /// 挂起调用的结果槽名，及被调者返回时整值写进的寄存器（调用指令的目标）。
    pub result: Option<(String, Reg)>,
}

/// 字层面运算的语义，逐条对照 `faux_exec::number`：整数在 i128 上算出精确值再按溢出策略收回，
/// `fix` 是 Q32.32，浮点先换成 f64 计算再按目标精度取位模式。执行和装载时的常量折叠共用。
pub(crate) mod eval {
    use faux_exec::{
        model::{Fault, Outcome},
        number::{Number, Overflow},
    };
    use faux_mid::ir::{ArithOp, Cmp};
    const SCALE: i128 = 1 << 32;

    pub(crate) fn holds(cmp: Cmp, order: std::cmp::Ordering) -> bool {
        match cmp {
            Cmp::Eq => order.is_eq(),
            Cmp::Ne => order.is_ne(),
            Cmp::Lt => order.is_lt(),
            Cmp::Le => order.is_le(),
            Cmp::Gt => order.is_gt(),
            Cmp::Ge => order.is_ge(),
        }
    }

    /// 字按数类型读成 i128。
    pub(crate) fn wide(number: Number, word: u64) -> i128 {
        match number {
            Number::Integer { signed: false, .. } => i128::from(word),
            _ => i128::from(word as i64),
        }
    }

    pub(crate) fn bounds(bits: u8, signed: bool) -> (i128, i128) {
        if signed {
            (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
        } else {
            (0, (1i128 << bits) - 1)
        }
    }

    /// 同 `faux_exec::number::fit`，结果是字。
    pub(crate) fn fit(exact: Option<i128>, wrapped: i128, bits: u8, signed: bool, overflow: Overflow) -> Outcome<u64> {
        let (min, max) = bounds(bits, signed);
        let result = match (exact, overflow) {
            (Some(exact), _) if (min..=max).contains(&exact) => exact,
            (_, Overflow::Check) => return Err(Fault::Overflow),
            (exact, Overflow::Saturate) => exact.map_or(max, |value| value.clamp(min, max)),
            (_, Overflow::Wrap) => {
                let low = wrapped & ((1i128 << bits) - 1);
                if signed && low > max { low - (1i128 << bits) } else { low }
            }
        };
        Ok(if signed { result as i64 as u64 } else { result as u64 })
    }

    /// 同 `Number::binary` 的算术部分；除数为零报 `DivideZero`。
    pub(crate) fn arith(op: ArithOp, number: Number, left: u64, right: u64) -> Outcome<u64> {
        match number {
            Number::Integer { bits: 32, signed: true, overflow: Overflow::Check } if !matches!(op, ArithOp::Shl | ArithOp::Shr) => {
                let (left, right) = (left as i64 as i32, right as i64 as i32);
                let result = match op {
                    ArithOp::Add => left.checked_add(right),
                    ArithOp::Sub => left.checked_sub(right),
                    ArithOp::Mul => left.checked_mul(right),
                    ArithOp::Div | ArithOp::Rem if right == 0 => return Err(Fault::DivideZero),
                    ArithOp::Div => left.checked_div(right),
                    ArithOp::Rem => left.checked_rem(right),
                    _ => unreachable!(),
                };
                result.map(|value| value as i64 as u64).ok_or(Fault::Overflow)
            }
            // 64 位回绕：符号不影响低 64 位。
            Number::Integer { bits: 64, overflow: Overflow::Wrap, .. } if matches!(op, ArithOp::Add | ArithOp::Sub | ArithOp::Mul) => {
                Ok(match op {
                    ArithOp::Add => left.wrapping_add(right),
                    ArithOp::Sub => left.wrapping_sub(right),
                    _ => left.wrapping_mul(right),
                })
            }
            Number::Integer { bits, signed, overflow } => {
                // 32 位以内的加减和无符号除法在 64 位里算就是精确值；落在范围里就不必走宽算术。
                if bits <= 32 && (right != 0 || !matches!(op, ArithOp::Div | ArithOp::Rem)) {
                    let (left, right) = (left as i64, right as i64);
                    let exact = match op {
                        ArithOp::Add => left + right,
                        ArithOp::Sub => left - right,
                        ArithOp::Div => left / right,
                        ArithOp::Rem => left % right,
                        _ => i64::MIN,
                    };
                    let (min, max) = if signed { (-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1) } else { (0, (1i64 << bits) - 1) };
                    if (min..=max).contains(&exact) { return Ok(exact as u64); }
                }
                if !signed && right != 0 && matches!(op, ArithOp::Div | ArithOp::Rem) {
                    return Ok(if op == ArithOp::Div { left / right } else { left % right });
                }
                let (left, right) = (wide(number, left), wide(number, right));
                if matches!(op, ArithOp::Div | ArithOp::Rem) && right == 0 {
                    return Err(Fault::DivideZero);
                }
                let (exact, wrapped) = match op {
                    ArithOp::Add => (left.checked_add(right), left.wrapping_add(right)),
                    ArithOp::Sub => (left.checked_sub(right), left.wrapping_sub(right)),
                    ArithOp::Mul => (left.checked_mul(right), left.wrapping_mul(right)),
                    ArithOp::Div => (left.checked_div(right), left.wrapping_div(right)),
                    ArithOp::Rem => (left.checked_rem(right), left.wrapping_rem(right)),
                    ArithOp::Shl | ArithOp::Shr => unreachable!("移位不降级"),
                };
                fit(exact, wrapped, bits, signed, overflow)
            }
            Number::Fix => {
                let (left, right) = (i128::from(left as i64), i128::from(right as i64));
                if matches!(op, ArithOp::Div | ArithOp::Rem) && right == 0 {
                    return Err(Fault::DivideZero);
                }
                let exact = match op {
                    ArithOp::Add => left + right,
                    ArithOp::Sub => left - right,
                    ArithOp::Mul => (left * right) >> 32,
                    ArithOp::Div => (left << 32) / right,
                    ArithOp::Rem => left % right,
                    ArithOp::Shl | ArithOp::Shr => unreachable!(),
                };
                i64::try_from(exact).map(|value| value as u64).map_err(|_| Fault::Overflow)
            }
            Number::F32 | Number::F64 => unreachable!("浮点走 Float"),
        }
    }

    /// 同 `Number::binary` 的移位：右操作数按自己的符号读。
    pub(crate) fn shift(op: ArithOp, number: Number, right_signed: bool, left: u64, right: u64) -> Outcome<u64> {
        let Number::Integer { bits, signed, overflow } = number else { unreachable!("移位只用于整数") };
        let left = wide(number, left);
        let right = if right_signed { i128::from(right as i64) } else { i128::from(right) };
        let (exact, wrapped) = match op {
            ArithOp::Shl => (
                u32::try_from(right).ok().and_then(|count| left.checked_shl(count).filter(|value| value >> count == left)),
                left.wrapping_shl(right as u32),
            ),
            ArithOp::Shr => {
                let value = left >> right.clamp(0, 127);
                (Some(value), value)
            }
            _ => unreachable!(),
        };
        fit(exact, wrapped, bits, signed, overflow)
    }

    pub(crate) fn real(single: bool, word: u64) -> f64 {
        if single { f32::from_bits(word as u32) as f64 } else { f64::from_bits(word) }
    }

    pub(crate) fn float(single: bool, value: f64) -> u64 {
        if single { u64::from((value as f32).to_bits()) } else { value.to_bits() }
    }

    pub(crate) fn number_real(number: Number, word: u64) -> f64 {
        match number {
            Number::F32 => real(true, word),
            Number::F64 => real(false, word),
            _ => unreachable!(),
        }
    }

    /// 同 `Number::convert`。
    pub(crate) fn convert(from: Number, to: Number, word: u64) -> Outcome<u64> {
        let whole = || match from {
            Number::Integer { .. } => wide(from, word),
            Number::Fix => i128::from(word as i64) / SCALE,
            _ => number_real(from, word).trunc() as i128,
        };
        match to {
            Number::Integer { bits, signed, overflow } => {
                let whole = whole();
                fit(Some(whole), whole, bits, signed, overflow)
            }
            Number::Fix => Ok(match from {
                Number::Integer { .. } => i64::try_from(whole() * SCALE).map_err(|_| Fault::Overflow)? as u64,
                Number::Fix => word,
                _ => (number_real(from, word) * SCALE as f64).round() as i64 as u64,
            }),
            Number::F32 | Number::F64 => {
                let single = to == Number::F32;
                Ok(match from {
                    Number::Integer { .. } if single => u64::from((whole() as f32).to_bits()),
                    Number::Integer { .. } => float(false, whole() as f64),
                    Number::Fix => float(single, (word as i64) as f64 / SCALE as f64),
                    _ => float(single, number_real(from, word)),
                })
            }
        }
    }

    pub(crate) fn order(number: Number, left: u64, right: u64) -> std::cmp::Ordering {
        match number {
            Number::F32 | Number::F64 => number_real(number, left).total_cmp(&number_real(number, right)),
            _ => wide(number, left).cmp(&wide(number, right)),
        }
    }
}
