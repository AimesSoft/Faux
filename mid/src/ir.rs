//! 优化形的数据结构。
//!
//! 函数由带参数的基本块组成。值是 SSA 值：每个值恰好在一处定义（块参数或指令结果），
//! 定义处同时写明类型。平铺记录不是值，构形时拆成叶；和型拆成分支编号加若干裸字载荷；
//! 叶的顺序与原生后端的字平铺顺序相同。凡是"承载一个执行形槽"的地方（调用实参、
//! 原样指令的输入、帧状态）都写成槽名到一列值：平铺值按叶展开成多个，其余一个。
//!
//! 原样指令的每个出口都列出执行形操作在这条边上实际写的槽：`RawOp` 只有一个出口，写出的值
//! 是它的结果；`RawTerm` 的正常出口和耗尽出口各自写出的值依次是该出口后继的前几个参数。
//! 游标推进在耗尽边上也可能推进游标，这时耗尽出口带推进后的游标。

use faux_exec::{
    abi::{Fact, Id, Names, Ty},
    ir::{Config, Header, Op as ExecOp, Site},
    model::Fault,
    number::Number,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::{fmt, str::FromStr};

/// 带前缀的编号：文本写作前缀加十进制数，如 `v3`、`b0`、`f1`。
macro_rules! numbered {
    ($(#[$doc:meta])* $name:ident, $prefix:literal) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub u32);
        impl fmt::Display for $name {
            fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(out, concat!($prefix, "{}"), self.0)
            }
        }
        impl FromStr for $name {
            type Err = String;
            fn from_str(text: &str) -> Result<Self, String> {
                let digits = text
                    .strip_prefix($prefix)
                    .ok_or_else(|| format!(concat!("编号缺前缀 ", $prefix, "：{}"), text))?;
                let number: u32 = digits.parse().map_err(|_| format!("编号不合法：{text}"))?;
                if number.to_string() != digits {
                    return Err(format!("编号不是规范写法：{text}"));
                }
                Ok(Self(number))
            }
        }
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                String::deserialize(deserializer)?
                    .parse()
                    .map_err(serde::de::Error::custom)
            }
        }
    };
}

numbered!(
    /// SSA 值号。
    ValueId,
    "v"
);
numbered!(
    /// 块号。块按函数里的排列打印，第一个块是入口。
    BlockId,
    "b"
);
numbered!(
    /// 内联帧号，指向函数的内联帧表；函数本体是 `f0`。
    FrameId,
    "f"
);

/// 字的语义类型。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scalar {
    /// 各宽度整数（带溢出策略）、`fix`、`f32`、`f64`，沿用执行形的数字类型。
    Number(Number),
    Bool,
    Entity,
    /// 注册表编号；名字是注册表布局。
    Registry(Id),
    /// 文本句柄。
    Text,
    /// 快照句柄。
    Snapshot,
    /// 和型的分支编号；名字是和型布局。
    Tag(Id),
}

/// 位置的权限，对应执行形槽类型的 `Inout` 与 `ReadOnly`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Access {
    Inout,
    ReadOnly,
}

/// 值的类型。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    /// 字：一个机器字的标量，带语义类型。
    Word(Scalar),
    /// 裸字：无语义类型的 64 位。只作和型载荷，经 `Payload` 在已知分支下解释成字。
    Bits,
    /// 位置：根加静态投影加已求值的动态操作数，见证随值携带；名字是所指的布局。
    Place(Access, Id),
    /// 不透明值：非平铺的值和各种游标，只做复制传播；类型沿用执行形的槽类型。
    Opaque(Ty),
}

/// 整数比较、浮点比较的谓词。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cmp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// 整数与 `fix` 的算术。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArithOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Shl,
    Shr,
}

/// 不报告溢出的算术在溢出时的做法。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OnOverflow {
    Wrap,
    Saturate,
}

/// 浮点算术。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FloatOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

/// 计费的类别，决定是否计燃料。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChargeClass {
    /// 强制：`Charge(site)`、`ChargeNext`、`GuardInout(_, true)` 及由 `Next` 拆出的计费；计燃料。
    Forced,
    /// 已归属：所在内联帧静态地有归属；计燃料。
    Owned,
    /// 沿袭入口：所在内联帧静态地无归属，是否计燃料取决于入口的计量模式。
    Inherited,
}

/// `Assume` 的凭据。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Evidence {
    /// 静态证明：值域。
    Range,
    /// 静态证明：支配它的同条件检查，其间无杀死。
    Dominated,
    /// 静态证明：结构性恒真。
    Structural,
    /// 守卫加原序回退：指令只在这个守卫条件成立的一侧。
    Guard(ValueId),
    /// 冻结前提。
    Premise(Fact),
}

/// 位点与内联帧：可失败指令、世界写、出箱指令都带。位点任何变换都不改，克隆的副本带同一位点。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct At {
    pub site: Site,
    pub frame: FrameId,
}

/// 原样指令包着的执行形操作及其输入。槽名按指令所在内联帧的区域的槽表解释。效果按最保守登记。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Raw {
    /// 原操作。
    pub op: ExecOp,
    /// 原操作读的槽 → 承载它的值。
    pub inputs: Names<Vec<ValueId>>,
}

/// 原样终结指令的一个出口：原操作在这条边上实际写的槽，及去向。
/// 写出的值依次承载这些槽（平铺值按叶展开），是后继的前几个参数，后面接跳转里给的值。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exit {
    /// 这条边上写的槽，按输出顺序；原地推进的游标既是输入也是输出。
    pub outputs: Vec<Id>,
    pub target: Target,
}

/// 帧状态：挂起点保存的规范段内容，对应 `faux_exec::reference::Segment`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameState {
    /// 恢复后继的位点。
    pub resume: Site,
    /// 规范活槽 → 承载它的值、位置或游标。
    pub slots: Names<Vec<ValueId>>,
    /// 参数窗口：本层进入时的完整窗口。
    pub window: Names<Vec<ValueId>>,
    /// 挂起调用的结果槽名。
    pub result: Option<Id>,
    /// 计量归属；没有时沿袭入口。
    pub owner: Option<Id>,
}

/// 跳到一个块并给它的参数传值。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "(BlockId, Vec<ValueId>)", into = "(BlockId, Vec<ValueId>)")]
pub struct Target {
    pub block: BlockId,
    pub args: Vec<ValueId>,
}
impl From<(BlockId, Vec<ValueId>)> for Target {
    fn from((block, args): (BlockId, Vec<ValueId>)) -> Self {
        Self { block, args }
    }
}
impl From<Target> for (BlockId, Vec<ValueId>) {
    fn from(target: Target) -> Self {
        (target.block, target.args)
    }
}

/// 普通指令。结果的个数和类型写在指令的定义处。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Op {
    // —— 纯全函数：只依赖操作数 ——
    /// 常量（对应执行形的 `Const`），类型取结果类型。值的写法同执行形；裸字写成 64 位无符号数。
    Const(Value),
    /// 装载时才定值的字面量：区域、步号、平铺后的第几个叶；值取自会话程序在这一步的字面量。
    /// 只出现在读表版里，任何遍都不能推断它的值；被内联后仍指向原来的区域。
    Literal(Id, u32, u32),
    /// 整数与 `fix` 比较，结果是布尔。
    Icmp(Cmp, ValueId, ValueId),
    /// 回绕或饱和算术。
    Arith(ArithOp, OnOverflow, ValueId, ValueId),
    /// 报告溢出的算术：结果是（值，未溢出）；未溢出为假时值没有意义。
    OvArith(ArithOp, ValueId, ValueId),
    /// 整数是否落在 i32 内。
    FitI32(ValueId),
    /// 把已通过 i32 范围检查的整数收窄。
    NarrowI32(ValueId),
    /// 整数下标、容器长度、是否允许等于长度（插入）。
    IndexInBounds(ValueId, ValueId, bool),
    /// 条件为真取前者，否则取后者。
    Select(ValueId, ValueId, ValueId),
    /// 只读借用沿用原位置的见证。
    BorrowRead(ValueId),
    /// 探测结果：有值时承载载荷的各叶；缺失时取可选布局的空分支或 `Maybe` 的空值。
    PackOptional(Option<Vec<ValueId>>),
    /// 分支编号是不是这个分支。
    IsCase(ValueId, Id),
    /// 裸字在已知分支下解释成该分支载荷的第几个叶：裸字、和型布局、分支、叶序号（从 0 数）。
    /// 结果类型是该分支布局平铺后的那个叶。
    Payload(ValueId, Id, Id, u32),
    /// 整数与 `fix` 的最小值。
    Min(ValueId, ValueId),
    /// 整数与 `fix` 的最大值。
    Max(ValueId, ValueId),
    /// 整数与 `fix` 的夹取：值、下界、上界。
    Clamp(ValueId, ValueId, ValueId),
    /// `fix` 向下取整。
    Floor(ValueId),
    /// `fix` 以圈为单位的正弦。
    SinTurns(ValueId),
    /// 重叠门禁：这些位置两两不重叠。只比较根和带见证的路径，不读世界。
    Disjoint(Vec<ValueId>),

    // —— 浮点：三种比较是三条不同的指令，互不替换；不做代数化简 ——
    /// 按位相等（`Equal`）。
    EqBits(ValueId, ValueId),
    /// IEEE 比较（`Numeric` 的比较）。
    Fcmp(Cmp, ValueId, ValueId),
    /// 全序比较（`Min/Max/Clamp` 用的顺序）。
    TotalCmp(Cmp, ValueId, ValueId),
    /// 浮点算术。
    Farith(FloatOp, ValueId, ValueId),
    /// 涉及浮点的、不会失败的数字转换；目标类型取结果类型。
    Fconvert(ValueId),

    // —— 检查 ——
    /// 条件为真时通过，为假时以该种类在本位点失败。
    Check(Fault, ValueId),
    /// 凭凭据删去的检查在原处留下的断言：种类、条件、凭据。
    Assume(Fault, ValueId, Evidence),

    // —— 计费 ——
    /// 先看预算再按类别看燃料，各减一。
    Charge(ChargeClass),
    /// 批量预检：预算、强制加已归属的燃料、沿袭入口的燃料三个上界是否都够，结果是布尔。
    MeterGuard(ValueId, ValueId, ValueId),
    /// 读取当前两本账；结果依次是预算、燃料。
    ReadLedger,
    /// 把两本账的局部值写回；参数依次是预算、燃料。
    WriteLedger(ValueId, ValueId),
    /// 对局部余额计一次费；结果依次是扣减后的预算、燃料，故障时不写回。
    ChargeLocal(ChargeClass, ValueId, ValueId),
    /// 用局部余额做批量预检；前三个参数同 `MeterGuard`，后两个是预算、燃料。
    MeterGuardLocal(ValueId, ValueId, ValueId, ValueId, ValueId),
    /// 批量预检已经覆盖的计费：只在守卫成立的一侧，不再看余额，直接扣减。参数依次是类别、预算、
    /// 燃料、守卫（所在分支的条件）；结果依次是扣减后的预算、燃料。位点仍是原计费的位点。
    DebitLocal(ChargeClass, ValueId, ValueId, ValueId),

    // —— 位置的根 ——
    /// 进入一个内联帧，分配只属于该帧的局部激活号。
    EnterInline(FrameId),
    /// 从内联帧返回，结束该帧仍存活的局部。
    LeaveInline(FrameId),
    /// 资源根。
    Resource(Id),
    /// 实体上当前安装的某组件的根。
    Component(ValueId, Id),
    /// 本激活新建的局部根，用这些值初始化；布局与权限取结果类型。
    Local(Vec<ValueId>),

    // —— 世界读 ——
    /// 位置是否有效。
    Valid(ValueId),
    /// 位置是否是本激活内仍有效的整个局部。
    CanTakeLocal(ValueId),
    /// 数组或表的长度。
    Len(ValueId),
    /// 和型位置的分支编号。
    Tag(ValueId),
    /// 实体上是否装有该组件。
    Installed(ValueId, Id),
    /// 实体是否存活。
    Alive(ValueId),
    /// 有效表位置上是否存在这个键。
    HasKey(ValueId, ValueId),
    /// 有效数组位置上是否含有与给定值相等的元素。
    ArrayContains(ValueId, Vec<ValueId>),
    /// 读位置上的值（平铺值按叶展开）。
    Load(ValueId),
    /// 记录字段投影。
    ProjField(ValueId, Id),
    /// 和型分支投影。
    ProjCase(ValueId, Id),
    /// 数组下标投影。
    ProjIndex(ValueId, ValueId),
    /// 表键投影。
    ProjKey(ValueId, ValueId),

    // —— 世界写：检查已拆出，本身不失败 ——
    /// 整值写入位置。
    Store(ValueId, Vec<ValueId>),
    /// 数组追加。
    Push(ValueId, Vec<ValueId>),
    /// 数组弹出；结果是末元素的可选值。
    Pop(ValueId),
    /// 数组按下标插入。
    Insert(ValueId, ValueId, Vec<ValueId>),
    /// 数组按下标删除。
    Erase(ValueId, ValueId),
    Sort(ValueId),
    Clear(ValueId),
    /// 表按键写入。
    Put(ValueId, ValueId, Vec<ValueId>),
    /// 表按键删除；可带结果，是被删项的可选值。
    Remove(ValueId, ValueId),
    /// 取走整个局部，结果是它的值。
    TakeLocal(ValueId),
    Destroy(ValueId),
    /// 装上组件（已装则替换）；是否要求实体存活或组件缺失由前序检查决定。
    Attach(ValueId, Id, Vec<ValueId>),
    /// 卸下组件（没有则无动作）；前序检查决定是要求实体存活还是组件已安装。
    Detach(ValueId, Id),

    // —— 带位点的世界写：失败无法在调用前拆出 ——
    /// 新建实体；出生号溢出时失败。
    Spawn,
    /// 排定时任务；到期帧溢出时失败。
    Schedule {
        target: Id,
        args: Names<Vec<ValueId>>,
        delay: ValueId,
    },

    // —— 出箱：彼此有序 ——
    /// 发事件：布局与值。
    Emit(Id, Vec<ValueId>),
    /// 启动任务。
    Start {
        target: Id,
        args: Names<Vec<ValueId>>,
    },
    Print(ValueId),
    /// 层、格下标、颜色。
    FillCell(ValueId, ValueId, Vec<ValueId>),
    /// 面板、文本。
    PanelText(ValueId, ValueId),
    /// 未注册回调的无返回值外部调用：同时写表现出箱和宿主请求出箱。
    HostRequest(Id, Vec<Vec<ValueId>>),

    // —— 外部 ——
    /// 同步外部调用，不可撤销：外部函数名、实参、返回布局。结果是按返回布局展开的返回值。
    ExternCall(Id, Vec<Vec<ValueId>>, Id),

    // —— 快照 ——
    /// 捕获整个世界和定时器出箱；每次得到一个新句柄。
    Snapshot,

    // —— 原样 ——
    /// 只有正常出口的原样操作：原操作写的槽按输出顺序列出，结果依次承载它们（平铺值按叶展开）。
    /// 原地推进的游标既是输入也是输出。
    RawOp {
        raw: Raw,
        outputs: Vec<Id>,
    },
}

/// 终结指令。终结指令自己不定义值：调用的结果是正常后继的前几个参数，原样终结每个出口
/// 写出的值是该出口后继的前几个参数；后继的其余参数取跳转里给的值。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Term {
    /// 条件为真去前者，否则去后者。
    Br(ValueId, Target, Target),
    Jump(Target),
    /// 返回；值依次承载结果。
    Ret(Vec<ValueId>),
    /// 整条任务挂起；恢复后从后继继续，后继的输入全部取自帧状态。
    Yield {
        state: FrameState,
        next: Target,
    },
    /// 未内联的普通调用；可能挂起时带帧状态。结果是正常后继的前几个参数。
    Call {
        callee: Id,
        args: Names<Vec<ValueId>>,
        state: Option<FrameState>,
        next: Target,
    },
    /// 未展开的进入下一层：下层区域与替换后的完整窗口；可能挂起时带帧状态。
    /// 结果是正常后继的前几个参数。
    Next {
        lower: Id,
        window: Names<Vec<ValueId>>,
        state: Option<FrameState>,
        next: Target,
    },
    /// 带第二个出口的原样操作：两个出口各带原操作在该边上实际写的槽。游标推进的正常出口带
    /// 游标和元素；在耗尽边上也推进游标的（如 `AdvanceQuery`、`Row`），耗尽出口带推进后的游标。
    RawTerm {
        raw: Raw,
        normal: Exit,
        exhausted: Exit,
    },
}

/// 一条普通指令。
#[derive(Clone, Debug, PartialEq)]
pub struct Inst {
    /// 本指令定义的值及其类型。
    pub results: Vec<(ValueId, Type)>,
    pub op: Op,
    pub at: Option<At>,
}

/// 块的终结指令。
#[derive(Clone, Debug, PartialEq)]
pub struct Terminator {
    pub term: Term,
    pub at: Option<At>,
}

/// 带参数的基本块。
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub id: BlockId,
    pub params: Vec<(ValueId, Type)>,
    pub body: Vec<Inst>,
    pub end: Terminator,
}

/// 进入一个内联帧的调用。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Caller {
    /// 调用者所在的帧。
    pub frame: FrameId,
    /// 调用的位点。
    pub site: Site,
}

/// 内联帧：函数本体，或内联进来的被调者、展开的下层。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InlineFrame {
    /// 本帧执行的执行形区域；原样指令和帧状态里的槽名按它的槽表解释。
    pub region: Id,
    /// 进入本帧的调用；函数本体没有。
    pub caller: Option<Caller>,
    /// 由 `next` 展开的层帧：不是新激活，返回处不结束局部。
    pub layer: bool,
    /// 静态计量归属：区域头的归属，或从调用者沿袭来的；没有时沿袭入口。
    pub owner: Option<Id>,
}

/// 一个函数，对应一个执行形区域。入口块（第一个块）的参数按签名的参数顺序依次承载各参数。
#[derive(Clone, Debug, PartialEq)]
pub struct Function {
    /// 执行形区域头：签名、槽表、归属、下层。
    pub header: Header,
    /// 内联帧表，按帧号排；`f0` 是函数本体。
    pub frames: Vec<InlineFrame>,
    pub blocks: Vec<Block>,
}

/// 一次会话的优化形：执行形的会话头，加按区域名排列的函数。
#[derive(Clone, Debug, PartialEq)]
pub struct Module {
    pub config: Config,
    pub functions: Names<Function>,
}
