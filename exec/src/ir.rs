use crate::abi::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Site {
    pub node: Id,
    pub ordinal: u32,
}
impl std::fmt::Display for Site {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "{}:{}", self.node, self.ordinal)
    }
}
impl std::str::FromStr for Site {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        let (node, num) = text.rsplit_once(':').ok_or("操作缺节点内序号")?;
        if node.is_empty() {
            return Err("缺源节点身份".into());
        }
        Ok(Self {
            node: node.into(),
            ordinal: num.parse().map_err(|_| "节点内序号不合法")?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Op {
    Int(Id, i32),
    /// 常量值：类型取目标槽的布局，值须满足该布局。不失败、无副作用。
    Const(Id, Value),
    Adjust {
        dst: Id,
        src: Id,
        delta: String,
        scale: String,
        floor: Option<String>,
        cap: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        conditional: Vec<(Id, crate::number::Adjustment<String>)>,
    },
    Add(Id, Id, Id),
    Add64(Id, Id, Id),
    Arithmetic32(Id, IntArithmetic, Id, Id),
    Numeric(Id, crate::number::NumericOp, Id, Id),
    Convert(Id, Id),
    Builtin(Id, Builtin, Vec<Id>, bool),
    ExternCall(Id, String, Vec<Id>, bool),
    Equal(Id, Id, Id, bool),
    Mark,
    Charge(Site),
    ChargeNext,
    GuardInout(Vec<Id>, bool),
    Snapshot(Id),
    Start(Id, Names<Id>),
    Schedule(Id, Names<Id>, Id),
    Emit(Id, Id),
    Events(Id, Id),
    ProbeIndex(Id, Id, Id),
    ProbeComponent(Id, Id, Id),
    ProbeComponentPlace(Id, Id, Id, bool, Id),
    ProbePlace(Id, Id, PlaceProjection, Id),
    Spawn(Id),
    Destroy(Id),
    Attach(Id, Id, Id),
    DetachEntity(Id, Id),
    EntityComponent(Id, Id, Id, bool),
    OpenEntities(Id, Vec<Id>),
    AdvanceEntity(Id, Id),
    OpenQuery(Id, Vec<(Id, QueryAccess)>, bool),
    AdvanceQuery(Id, Vec<Option<Id>>, Id),
    OpenInputs(Id, Id),
    AdvanceInput(Id, Option<Id>, Id),
    OpenFrozen(Id, Id, Vec<Value>),
    AdvanceFrozen(Id, Option<Id>, Id),
    OpenArray(Id, Id, bool),
    AdvanceArray(Id, Id, Id),
    RegistryLookup(Id, Id, Names<Value>),
    Less(Id, Id, Id),
    Copy(Id, Id),
    PackRecord(Id, Names<Id>),
    PackSum(Id, Id, Id),
    IsCase(Id, Id, Id),
    Local(Id, Id),
    ReadOnlyLocal(Id, Id),
    BorrowRead(Id, Id),
    IntegerRepr(Id, Id),
    TakeLocal(Id, Id),
    Resource(Id, Id),
    Component(Id, u64, Id),
    Field(Id, Id, Id),
    Case(Id, Id, Id),
    Index(Id, Id, Id),
    Key(Id, Id, Id),
    /// 遍历的一行：表里这个键的位置。键已经不在时得到一个失效的位置，读写它才出故障。
    KeyPlace(Id, Id, Id),
    Read(Id, Id),
    TryRead(Id, Id),
    Write(Id, Id),
    Put(Id, Id, Id),
    Remove(Id, Id),
    Insert(Id, Id, Id),
    Erase(Id, Id),
    Sort(Id),
    Clear(Id),
    Install(u64, Id, Id),
    Detach(u64, Id),
    Open(Id, Id),
    Row(Id, Id, Id),
    Call(Id, Id, Names<Id>),
    Next(Id, Names<Id>),
    Yield,
    Return(Id),
    Jump(Id),
    Back(Id),
    Branch(Id, Id, Id),
    Todo,
}
impl Op {
    /// 除了接着执行下一条之外，可能跳到的位点。
    pub fn targets(&self) -> Vec<&Id> {
        match self {
            Self::AdvanceQuery(.., end) | Self::AdvanceInput(.., end) | Self::AdvanceFrozen(.., end) | Self::AdvanceArray(.., end)
                | Self::Row(.., end) | Self::ProbePlace(.., end) | Self::ProbeComponentPlace(.., end) => vec![end],
            Self::Jump(target) | Self::Back(target) => vec![target],
            Self::Branch(_, yes, no) => vec![yes, no],
            _ => vec![],
        }
    }

    /// 执行完可能接着执行下一条。
    pub fn falls(&self) -> bool {
        !matches!(self, Self::Return(_) | Self::Jump(_) | Self::Back(_) | Self::Branch(..) | Self::Todo)
    }

    /// 执行它之后，原来在的位置一定都还在。拿不准的都算会动。
    pub fn keeps_places(&self) -> bool {
        match self {
            Self::Builtin(_, builtin, ..) => !matches!(
                builtin,
                Builtin::ArrayPush | Builtin::ArrayPop | Builtin::ArrayClear | Builtin::MapRemove
            ),
            Self::Int(..) | Self::Const(..) | Self::Adjust { .. } | Self::Add(..) | Self::Add64(..)
                | Self::Arithmetic32(..) | Self::Numeric(..) | Self::Convert(..) | Self::Equal(..) | Self::Less(..)
                | Self::Mark | Self::Charge(..) | Self::ChargeNext | Self::Snapshot(..) | Self::Emit(..) | Self::Events(..)
                | Self::Start(..) | Self::Schedule(..) | Self::ProbeIndex(..) | Self::ProbeComponent(..)
                | Self::ProbeComponentPlace(..) | Self::ProbePlace(..) | Self::RegistryLookup(..) | Self::Copy(..)
                | Self::PackRecord(..) | Self::PackSum(..) | Self::IsCase(..) | Self::Local(..) | Self::ReadOnlyLocal(..)
                | Self::BorrowRead(..) | Self::IntegerRepr(..) | Self::Resource(..) | Self::Component(..) | Self::Field(..)
                | Self::Case(..) | Self::Index(..) | Self::Key(..) | Self::KeyPlace(..) | Self::Read(..) | Self::TryRead(..)
                | Self::Jump(..) | Self::Branch(..) => true,
            _ => false,
        }
    }
    pub fn can_fail(&self) -> bool {
        !matches!(
            self,
            Self::Int(..)
                | Self::Const(..)
                | Self::Less(..)
                | Self::Equal(..)
                | Self::Mark
                | Self::Emit(..)
                | Self::Events(..)
                | Self::ProbeIndex(..)
                | Self::ProbeComponent(..)
                | Self::ProbeComponentPlace(..)
                | Self::ProbePlace(..)
                | Self::Destroy(..)
                | Self::OpenEntities(..)
                | Self::AdvanceEntity(..)
                | Self::OpenQuery(..)
                | Self::AdvanceQuery(..)
                | Self::OpenInputs(..)
                | Self::AdvanceInput(..)
                | Self::OpenFrozen(..)
                | Self::AdvanceFrozen(..)
                | Self::BorrowRead(..)
                | Self::IntegerRepr(..)
                | Self::RegistryLookup(..)
                | Self::Copy(..)
                | Self::PackRecord(..)
                | Self::PackSum(..)
                | Self::IsCase(..)
                | Self::Local(..)
                | Self::ReadOnlyLocal(..)
                | Self::Resource(..)
                | Self::Open(..)
                | Self::Row(..)
                | Self::Return(..)
                | Self::Jump(..)
                | Self::Branch(..)
                | Self::Yield
                | Self::TryRead(..)
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlaceProjection {
    Identity,
    Field(Id),
    Case(Id),
    Index(Id),
    Key(Id),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntArithmetic {
    Sub,
    Mul,
    Div,
    Rem,
}

/// 旧执行形的两种表现输出。新宿主可直接声明自己的外部函数。
pub const OVERLAY_FILL_CELL: &str = "overlay.fill_cell";
pub const OVERLAY_PANEL_TEXT: &str = "overlay.panel_text";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Builtin {
    ArrayPush,
    ArrayPop,
    MapRemove,
    MapLength,
    /// 表里的键按键序列成数组。
    MapKeys,
    Abs,
    Floor,
    Print,
    SaveSlot,
    IssueTicket,
    WriteSave,
    Min,
    Max,
    Clamp,
    SinTurns,
    CosTurns,
    Format,
    TextConcat,
    ArrayLength,
    ArrayFirst,
    ArrayContains,
    ArrayClear,
    ColorRgb,
    ColorMix,
    FillCell,
    PanelText,
    EntryName,
    /// 整数按二进制补码逐位求与、或、异或。
    BitAnd,
    BitOr,
    BitXor,
    /// 定点数和它底下的 64 位整数互换，值的位不变。
    FixBits,
    FixFromBits,
    /// 文本和 Unicode 码点数组互换。
    TextCodes,
    TextFromCodes,
    TextLength,
    TextTake,
    TextDrop,
    TextContains,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub site: Site,
    pub failure: bool,
    pub op: Op,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Header {
    pub signature: Signature,
    pub slots: Names<Ty>,
    pub owner: Option<Id>,
    pub lower: Option<Id>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Region {
    pub header: Header,
    pub steps: Vec<Step>,
}

/// v1 存档使用的可移植身份。执行形目标键中没有泛型形参名，不能只按实参反推。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedClosureTargets {
    pub origin: String,
    pub targets: Names<(Value, Vec<(String, Value)>)>,
    /// 仅用于 v1 存档。高阶签名的旧枚举名不区分内部回调能否逃逸。
    #[serde(default, skip_serializing_if = "Names::is_empty")]
    pub v1_layouts: Names<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub session: Id,
    pub entry: Id,
    pub layouts: Names<Layout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closure_targets: Option<SavedClosureTargets>,
    /// 声明次序不同于名字序的和型：按声明次序列出分支。键序取声明次序。
    #[serde(default, skip_serializing_if = "Names::is_empty")]
    pub order: Names<Vec<Id>>,
    pub resources: Names<(Id, Value)>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub transient: std::collections::BTreeSet<Id>,
    pub components: Names<Id>,
    pub installed: Vec<(u64, Id, Value)>,
    pub before_resume: Option<Id>,
    pub budget: u64,
    pub fuel: u64,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Program {
    pub config: Config,
    pub regions: Names<Region>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Disjoint,
    Charge,
    Perform,
}

impl Op {
    pub fn phases(&self) -> &'static [Phase] {
        use Phase::*;
        match self {
            Self::Charge(_) => &[Charge],
            Self::Call(..) | Self::Next(..) | Self::ChargeNext | Self::GuardInout(_, true)
            | Self::Builtin(_, _, _, true) | Self::ExternCall(_, _, _, true) => {
                &[Disjoint, Charge, Perform]
            }
            Self::GuardInout(_, false) => &[Disjoint],
            Self::Back(..) | Self::Start(..) | Self::Spawn(..) => &[Charge, Perform],
            _ => &[Perform],
        }
    }
}
impl Step {
    pub fn micro_ops(&self) -> impl Iterator<Item = Result<(Site, Phase), String>> {
        self.op.phases().iter().enumerate().map(|(index, phase)| {
            Ok((
                Site {
                    node: self.site.node.clone(),
                    ordinal: self
                        .site
                        .ordinal
                        .checked_add(index as u32)
                        .ok_or("节点内序号溢出")?,
                },
                *phase,
            ))
        })
    }
}
