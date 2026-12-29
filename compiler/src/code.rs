//! 可以执行的程序：每个函数是一段线性的指令，操作数是函数自己的槽。
//!
//! 织入在生成指令时就做完了：补丁体直接排在被包节点所在的函数里，用宿主函数的槽，
//! `next` 是函数内部的一次跳转。所以装了补丁的函数仍然是一个普通的函数，
//! 解释器不知道补丁的存在。

use crate::ast::{Adjust, BinOp};
use crate::lexer::Pos;
use crate::resolve::SymId;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub type Slot = u32;

/// 数值类型在运算时的行为。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Num {
    Int { bits: u8, signed: bool, over: Over },
    Fix,
    F32,
    F64,
}

/// 整数越界时怎么办。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Over {
    Fault,
    Wrap,
    Saturate,
}

#[derive(Clone, Debug)]
pub enum Instr {
    Const(Slot, Value),
    ConstParam(Slot, crate::core::Ty),
    /// 取槽里的值；槽里放的是位置就读那个位置。
    Copy(Slot, Slot),
    /// 原样搬过去，位置仍是位置。
    Bind(Slot, Slot),
    /// 常量的值。
    Global(Slot, SymId),

    // 位置。它们只是记下一条路径，读写时才去找。
    Local(Slot, Slot),
    Field(Slot, Slot, u32),
    Index(Slot, Slot, Slot),
    Component(Slot, Slot, SymId),
    Resource(Slot, SymId),
    StateInstance(Slot, SymId, crate::core::Ty),
    /// 可选值里面的那个值。
    Inner(Slot, Slot),
    Load(Slot, Slot),
    /// 读一个位置下面的某个字段：沿着这些字段序号走下去再读。
    LoadField(Slot, Slot, Vec<u32>),
    Store(Slot, Slot),
    /// `表[键] = 值`：键不在就插入。只有直接写出来的下标赋值是这个；经别名写的不是。
    Put(Slot, Slot, Slot),
    InsertKey(Slot, Slot, Slot, Slot),
    /// 位置不存在时得到 `none`。
    TryLoad(Slot, Slot),
    Require(Slot),
    Exists(Slot, Slot),

    Record(Slot, SymId, Vec<Slot>),
    Variant(Slot, SymId, u32, Vec<Slot>),
    Tuple(Slot, Vec<Slot>),
    Array(Slot, Vec<Slot>),
    Some(Slot, Slot),
    /// 是不是第几个变体。
    Is(Slot, Slot, u32),
    /// 变体或元组的第几项。
    Part(Slot, Slot, u32),
    IsSome(Slot, Slot),
    Unwrap(Slot, Slot),

    Bin(BinOp, Option<Num>, Slot, Slot, Slot),
    Neg(Num, Slot, Slot),
    Not(Slot, Slot),
    Convert(Slot, Slot, Num),
    AdjustInt(Adjust, Slot, Slot, Slot),
    FinishInt(Slot, Slot, Num),
    AdjustExact(Adjust, Slot, Slot, Slot, Num, Option<crate::exact::Exact>),
    FinishExact(Slot, Slot, Num),
    Range(Slot, Slot, Slot),

    Jump(usize),
    ChargeBack,
    ChargeAdjustment,
    JumpIf(Slot, usize),
    JumpUnless(Slot, usize),
    Call { func: usize, args: Vec<Slot>, types: Vec<(String, crate::core::Ty)>, dst: Slot },
    MakeFn { target: crate::core::Id, types: Vec<(String, crate::core::Ty)>, captures: Vec<Slot>, dst: Slot },
    CallFn { callee: Slot, args: Vec<Slot>, dst: Slot },
    CallMethod { receiver: crate::core::Ty, iface: crate::core::Id, method: String, args: Vec<Slot>, dst: Slot },
    /// 外部函数。`unit` 表示声明里没有返回值：外壳没有实现它时，这次调用记成一条给外壳的请求。
    Extern { name: String, standard: bool, args: Vec<Slot>, dst: Slot, result: Option<Num>, unit: bool },
    Ret(Slot),
    /// 函数内部的跳转，`Back` 回到跳出的地方。织入后的 `next` 就是它。
    Sub(usize),
    Cleanup(usize),
    Back,
    /// 丢掉还没回去的内部跳转，只留最外面的几层。
    Unwind(u32),
    /// 这些槽里的位置两两不能重叠。同一次调用的可写实参要过这一关。
    Disjoint(Vec<Slot>),

    Iter(Slot, Source),
    /// 取下一项放进各个槽；没有了就跳走。
    Next(Slot, Vec<Slot>, usize),

    Spawn(Slot, Vec<Slot>),
    Destroy(Slot),
    Attach(Slot, Slot),
    Detach(Slot, SymId),
    Has(Slot, Slot, SymId),
    Emit(Slot),
    Start(usize, Vec<Slot>, Vec<(String, crate::core::Ty)>),
    Schedule(usize, Vec<Slot>, Slot, Vec<(String, crate::core::Ty)>),
    Yield,
    /// 往注册表里登记一项：注册表，名字，值。
    Define(Slot, SymId, Slot, Slot),
    Entry(Slot, SymId, Slot),
    /// 按名字找注册表里的一项。
    EntryId(Slot, SymId, String),
    IdName(Slot, Slot),
    Snapshot(Slot),
    Todo,
}

/// `for` 遍历的东西。
#[derive(Clone, Debug)]
pub enum Source {
    Range(Slot),
    /// 一个位置上的数组、集合或有序表。
    Sequence(Slot),
    Registry(SymId),
    Query(Vec<(SymId, Term)>),
    /// 查询结果里两两不同的组合。
    Pairs(Vec<(SymId, Term)>),
    Inputs(SymId),
    Events(SymId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Term {
    Read,
    Write,
    Optional,
    Without,
}

pub struct InstructionSite {
    pub key: String,
    pub path: Vec<serde_json::Value>,
    pub default: Option<DefaultSite>,
}

#[derive(Clone)]
pub struct DefaultSite {
    pub owner: crate::core::Id,
    pub types: Vec<crate::core::Ty>,
}

pub struct Func {
    pub name: String,
    /// 这段函数属于哪个模块。
    pub module: String,
    pub slots: u32,
    pub code: Vec<Instr>,
    /// 每条指令出自哪里：（文件，位置）。织进来的补丁体出自模组的文件。
    pub origin: Vec<(usize, Pos)>,
    pub sites: Vec<InstructionSite>,
}

pub struct System {
    pub func: usize,
    pub name: String,
    pub module: String,
    pub view: bool,
}

pub struct RecordInfo {
    pub name: String,
    pub fields: Vec<String>,
    pub component: bool,
    pub opaque: bool,
}

/// 只有源码中有独立声明、可按值传参的例程才能供外壳直接调用。
pub(crate) struct Entry {
    pub func: usize,
    pub params: Vec<crate::types::Ty>,
    pub synchronous_function: bool,
}

pub(crate) struct TimerSignature {
    pub types: Vec<(String, crate::core::Ty)>,
    pub params: Vec<crate::types::Ty>,
}

#[derive(PartialEq)]
pub(crate) struct ClosureSignature {
    pub layout: String,
    pub types: Vec<(String, crate::core::Ty)>,
    pub ty: crate::types::Ty,
    pub captures: Vec<crate::types::Ty>,
}

#[derive(Default)]
pub struct Program {
    pub funcs: Vec<Func>,
    pub(crate) entries: HashMap<String, HashMap<String, Entry>>,
    /// 能从定时器恢复的动作，含模块私有动作。实参在入队前已补全。
    pub(crate) timer_signatures: HashMap<usize, Vec<TimerSignature>>,
    pub implementations: Vec<crate::instances::Rule>,
    pub methods: HashMap<(String, String), usize>,
    pub by_sym: HashMap<SymId, usize>,
    pub closures: BTreeMap<crate::core::Id, usize>,
    pub(crate) closure_origin: std::sync::Arc<str>,
    pub(crate) closure_signatures: BTreeMap<crate::core::Id, Vec<ClosureSignature>>,
    /// 源文件的路径和所属模块，供故障记录用。
    pub files: Vec<(String, String)>,
    /// 记录、枚举、注册表和资源的模块全限定名（`模块.符号名`），供存档双向稳定映射。
    pub qualified_names: HashMap<SymId, String>,
    pub records: HashMap<SymId, RecordInfo>,
    /// 枚举的名字和各变体的名字。
    pub enums: HashMap<SymId, (String, Vec<String>)>,
    pub registries: Vec<(SymId, String)>,
    pub entry_keys: HashMap<SymId, Vec<String>>,
    /// 资源：名字，初始值。
    pub resources: Vec<(SymId, String, Value)>,
    /// 参与事务，磁盘读档时按初始化结果重建。
    pub transient: std::collections::HashSet<SymId>,
    pub state_types: HashMap<SymId, crate::types::Ty>,
    pub state_instances: Vec<(SymId, crate::core::Ty, SymId)>,
    pub resource_initializers: Vec<(SymId, usize)>,
    /// 常量和算它的函数。
    pub consts: Vec<(SymId, usize)>,
    /// 数据阶段要依次执行的函数。
    pub stages: Vec<(usize, Vec<usize>)>,
    /// 每帧依次执行的系统，已按阶段和先后排好。
    pub systems: Vec<System>,
    /// 结构各字段、枚举各变体所带数据的类型。外壳按它把输入变成值。
    pub field_types: HashMap<SymId, Vec<crate::types::Ty>>,
    pub payload_types: HashMap<SymId, Vec<Vec<crate::types::Ty>>>,
    /// 装了哪些模组（除本体和标准库以外的模块）。
    pub mods: Vec<String>,
}

impl Program {
    pub(crate) fn project(&self, ty: crate::core::Ty) -> crate::core::Ty {
        use crate::core::Ty;
        match ty {
            Ty::App { head, arg } => Ty::App { head: Box::new(self.project(*head)), arg: Box::new(self.project(*arg)) },
            Ty::Assoc { of, iface, name } => {
                let owner = self.project(*of);
                let (rule, bindings) = self.implementations.iter().filter(|rule| rule.1.iface == iface)
                    .find_map(|rule| Some((rule, crate::instances::matches(rule, &owner, &[], &self.implementations)?)))
                    .expect("关联类型的实现已经检查");
                self.project(crate::instances::instantiate(&rule.1.assoc[&name], &bindings))
            }
            other => other,
        }
    }
}

/// 浮点数。排序用全序，好让值能作键；`==` 和 `<` 运算另按 IEEE 做。
#[derive(Clone, Copy, Debug)]
pub struct Float(pub f64);

impl PartialEq for Float {
    fn eq(&self, other: &Self) -> bool {
        self.0.total_cmp(&other.0) == Ordering::Equal
    }
}
impl Eq for Float {}
impl PartialOrd for Float {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Float {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Value {
    Unit,
    Bool(bool),
    Int(i128),
    /// 定点数，小数部分 32 位。
    Fix(i64),
    Float(Float),
    Text(String),
    /// 实体的身份是它出生的序号，不会重用。
    Entity(u64),
    Id(SymId, u32),
    Record(SymId, Vec<Value>),
    Variant(SymId, u32, Vec<Value>),
    Tuple(Vec<Value>),
    Array(Tag, Vec<(Tag, Value)>),
    Optional(Tag, Option<Box<Value>>),
    Map(Tag, BTreeMap<Value, (Tag, Value)>),
    Set(BTreeSet<Value>),
    Range(i128, i128),
    Function { origin: std::sync::Arc<str>, target: crate::core::Id, types: FunctionTypes, captures: Vec<Value> },
    /// `world.snapshot()` 在调用时刻捕获的完整世界快照。
    Snapshot(Box<crate::save::SaveData>),
    // 下面这些只在槽里出现，不是语言里的值。
    Place(Place),
    Iter(Box<Iter>),
    Wide(Box<num_bigint::BigInt>),
    Exact(Box<crate::exact::Exact>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionTypes(pub Vec<(String, crate::core::Ty)>);

impl PartialOrd for FunctionTypes {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> { Some(self.cmp(other)) }
}

impl Ord for FunctionTypes {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        if self == other { return std::cmp::Ordering::Equal; }
        serde_json::to_string(&self.0).unwrap().cmp(&serde_json::to_string(&other.0).unwrap())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub root: Root,
    pub path: Vec<Step>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Root {
    /// 同一个任务里第几层调用的第几个槽。
    Slot(usize, Slot),
    Resource(SymId),
    /// 实体，组件，以及这个组件是第几次安装上去的。摘掉重装之后，旧的位置不再有效。
    Component(u64, SymId, u64),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    Field(u32),
    /// 下标，以及形成位置时那个容器的标记。
    Index(Value, Tag, Option<Tag>),
    Key(Value, Tag, Option<Tag>),
    Inner(Tag),
}

impl Step {
    pub fn agrees(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Field(left), Self::Field(right)) => left == right,
            (Self::Index(left, era, entry), Self::Index(right, other, install)) |
            (Self::Key(left, era, entry), Self::Key(right, other, install)) => {
                left == right && era.0 == other.0 && entry.map(|tag| tag.0) == install.map(|tag| tag.0)
            }
            (Self::Inner(left), Self::Inner(right)) => left.0 == right.0,
            _ => false,
        }
    }
}

/// 容器这一次存进去时得到的标记。整个换掉之后标记就变了，指向旧成员的位置随之失效。
/// 它不是值的一部分：比较两个值时不看它。
#[derive(Clone, Copy, Debug, Default)]
pub struct Tag(pub u64);

impl PartialEq for Tag {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Eq for Tag {}
impl PartialOrd for Tag {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Tag {
    fn cmp(&self, _: &Self) -> Ordering {
        Ordering::Equal
    }
}

/// 查询打开时的一个候选：实体，以及它各个必需组件当时的安装序号。
pub type Candidate = (u64, Vec<u64>);

/// 一次遍历进行到哪里。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Iter {
    Range(i128, i128),
    /// 位置，下一个下标，有序表的键（打开时定下）。
    Sequence(Place, usize, Option<Vec<Value>>),
    Registry(SymId, u32),
    /// 打开时定下的候选实体，走到第几个。
    Query(Vec<(SymId, Term)>, Vec<Candidate>, usize),
    Pairs(Vec<(SymId, Term)>, Vec<Candidate>, usize, usize),
    Inputs(Vec<Value>, usize),
}

impl PartialOrd for SymId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for SymId {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.cmp(&other.0)
    }
}
