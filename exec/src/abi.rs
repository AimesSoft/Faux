use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type Id = String;
pub type Names<T> = BTreeMap<Id, T>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "wire::Layout")]
pub enum Layout {
    I32,
    I64,
    Entity,
    Bool,
    Record(Fields),
    Array(Id),
    /// 键的布局和值的布局。集合是值为 `unit` 的表。
    Map(Id, Id),
    Sum(Names<Id>),
    Number(crate::number::Number),
    FixedArray(Id, usize),
    Text,
    SaveTicket,
    Snapshot,
    RegistryId(Vec<Id>),
}

/// 早先的执行形把整数键的表写成 `{"Map":值}`，注册表键的写成 `{"RegistryMap":[键,值]}`。
mod wire {
    use super::{Fields, Id, Names};
    use serde::Deserialize;

    #[derive(Deserialize)]
    pub enum Layout {
        I32, I64, Entity, Bool, Record(Fields), Array(Id), Map(Table), Sum(Names<Id>),
        Number(crate::number::Number), FixedArray(Id, usize), Text, SaveTicket, Snapshot,
        RegistryId(Vec<Id>), RegistryMap(Id, Id),
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    pub enum Table { Keyed(Id, Id), Int(Id) }

    impl From<Layout> for super::Layout {
        fn from(layout: Layout) -> Self {
            match layout {
                Layout::I32 => Self::I32,
                Layout::I64 => Self::I64,
                Layout::Entity => Self::Entity,
                Layout::Bool => Self::Bool,
                Layout::Record(fields) => Self::Record(fields),
                Layout::Array(item) => Self::Array(item),
                Layout::Map(Table::Int(item)) => Self::Map("i32".into(), item),
                Layout::Map(Table::Keyed(key, item)) | Layout::RegistryMap(key, item) => Self::Map(key, item),
                Layout::Sum(arms) => Self::Sum(arms),
                Layout::Number(number) => Self::Number(number),
                Layout::FixedArray(item, size) => Self::FixedArray(item, size),
                Layout::Text => Self::Text,
                Layout::SaveTicket => Self::SaveTicket,
                Layout::Snapshot => Self::Snapshot,
                Layout::RegistryId(entries) => Self::RegistryId(entries),
            }
        }
    }
}

impl Layout {
    /// 记录或和型的成员布局：记录按声明序，和型按分支名；其余为空。
    pub fn member_types(&self) -> Vec<&Id> {
        match self {
            Layout::Record(fields) => fields.values().collect(),
            Layout::Sum(arms) => arms.values().collect(),
            _ => vec![],
        }
    }
}

/// 编译器生成的只读环境，元素按整个记录存取。记录里的函数值可以再次
/// 捕获该环境，因此编译物理布局时在这里停止，值校验仍按完整布局进行。
pub fn closure_environment<'a>(layouts: &'a Names<Layout>, id: &str) -> Option<&'a Fields> {
    let target = id.strip_prefix("$environment:")?;
    let Layout::Array(item) = layouts.get(id)? else { return None };
    if item.strip_prefix("$captures:")? != target { return None; }
    let Layout::Record(fields) = layouts.get(item)? else { return None };
    Some(fields)
}

/// 记录的成员表：按声明序排列（本体声明序在前，模组扩展字段按装载序接在后）。
/// 平铺成字、字段偏移、逐字段比较都按这个顺序；按名查找与 `Names` 相同。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fields(Vec<(Id, Id)>, Option<Box<[Id]>>);

impl Fields {
    pub fn new() -> Self {
        Self::default()
    }

    /// 无负载枚举仍按只有一个 i32 字的记录传递。分支名和声明序属于值契约。
    pub fn unit_enum(variants: impl IntoIterator<Item = Id>) -> Self {
        Self(
            vec![("$tag".into(), "i32".into())],
            Some(variants.into_iter().collect()),
        )
    }

    pub fn variants(&self) -> Option<&[Id]> {
        self.1.as_deref()
    }

    pub fn get(&self, name: &str) -> Option<&Id> {
        self.0.iter().find(|(key, _)| key == name).map(|(_, ty)| ty)
    }

    pub fn contains_key(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    /// 已有同名成员时就地替换类型，否则接在末尾。
    pub fn insert(&mut self, name: Id, ty: Id) -> Option<Id> {
        self.1 = None;
        if let Some((_, slot)) = self.0.iter_mut().find(|(key, _)| *key == name) {
            return Some(std::mem::replace(slot, ty));
        }
        self.0.push((name, ty));
        None
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (&Id, &Id)> + ExactSizeIterator {
        self.0.iter().map(|(name, ty)| (name, ty))
    }

    pub fn keys(&self) -> impl DoubleEndedIterator<Item = &Id> + ExactSizeIterator {
        self.0.iter().map(|(name, _)| name)
    }

    pub fn values(&self) -> impl DoubleEndedIterator<Item = &Id> + ExactSizeIterator {
        self.0.iter().map(|(_, ty)| ty)
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut Id> {
        self.0.iter_mut().map(|(_, ty)| ty)
    }

    /// 平铺时排在 `name` 前面的成员。
    pub fn before(&self, name: &str) -> impl Iterator<Item = (&Id, &Id)> {
        self.iter().take_while(move |(key, _)| *key != name)
    }
}

impl std::ops::Index<&str> for Fields {
    type Output = Id;
    fn index(&self, name: &str) -> &Id {
        self.get(name).unwrap_or_else(|| panic!("记录没有成员 {name}"))
    }
}

impl std::ops::Index<&String> for Fields {
    type Output = Id;
    fn index(&self, name: &String) -> &Id {
        &self[name.as_str()]
    }
}

impl FromIterator<(Id, Id)> for Fields {
    fn from_iter<T: IntoIterator<Item = (Id, Id)>>(iter: T) -> Self {
        let mut fields = Self::new();
        for (name, ty) in iter {
            fields.insert(name, ty);
        }
        fields
    }
}

impl<const N: usize> From<[(Id, Id); N]> for Fields {
    fn from(items: [(Id, Id); N]) -> Self {
        items.into_iter().collect()
    }
}

impl From<Names<Id>> for Fields {
    fn from(items: Names<Id>) -> Self {
        items.into_iter().collect()
    }
}

impl<'a> IntoIterator for &'a Fields {
    type Item = (&'a Id, &'a Id);
    type IntoIter = std::iter::Map<std::slice::Iter<'a, (Id, Id)>, fn(&'a (Id, Id)) -> (&'a Id, &'a Id)>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter().map(|(name, ty)| (name, ty))
    }
}

impl IntoIterator for Fields {
    type Item = (Id, Id);
    type IntoIter = std::vec::IntoIter<(Id, Id)>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

/// 普通成员按声明序写布局名。无负载枚举的 `$tag` 写分支列表，读回恢复物理字段。
impl Serialize for Fields {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        if let Some(variants) = self.variants() {
            map.serialize_entry("$tag", variants)?;
        } else {
            for (name, ty) in &self.0 {
                map.serialize_entry(name, ty)?;
            }
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for Fields {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Fields;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("记录成员表")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Fields, A::Error> {
                let mut fields = Fields::new();
                while let Some(name) = map.next_key::<Id>()? {
                    let ty = if name == "$tag" {
                        #[derive(Deserialize)]
                        #[serde(untagged)]
                        enum Tag { Layout(Id), Variants(Vec<Id>) }
                        match map.next_value()? {
                            Tag::Layout(ty) => ty,
                            Tag::Variants(tags) => {
                                if !fields.is_empty() || map.next_key::<Id>()?.is_some() {
                                    return Err(serde::de::Error::custom("枚举布局只能有一个字段"));
                                }
                                return Ok(Fields::unit_enum(tags));
                            }
                        }
                    } else {
                        map.next_value()?
                    };
                    if fields.insert(name, ty).is_some() {
                        return Err(serde::de::Error::custom("记录成员重名"));
                    }
                }
                Ok(fields)
            }
        }
        deserializer.deserialize_map(Visitor)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FieldAccess {
    Inline { layout: Id, offset_bytes: u64 },
    SideColumn { owner: Id, field: Id },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbiShape {
    pub merged_layout: Id,
    pub target_layout: Id,
    pub size_bytes: u64,
    pub alignment_bytes: u32,
    pub fields: Names<FieldAccess>,
    pub copy_plan: Id,
    pub drop_plan: Id,
    pub compare_plan: Id,
    pub hash_plan: Id,
    pub save_plan: Id,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ty {
    Value(Id),
    Maybe(Id),
    Inout(Id),
    ReadOnly(Id),
    Cursor(Id),
    EntityCursor(Vec<Id>),
    QueryCursor(Vec<(Id, QueryAccess)>, bool),
    InputCursor(Id),
    FrozenCursor(Id),
    ArrayCursor(Id, bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum QueryAccess {
    Read,
    Write,
    Optional,
    Without,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    pub params: Vec<(Id, Ty)>,
    pub result: Id,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Domain {
    Sim,
    View,
    Gpu,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Meter {
    Base,
    Inherited,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum EntryKind {
    Root,
    Call,
    FunctionValue,
    QueuedAction,
    Resume { point: Id, schema: Id },
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EntryKey {
    pub region: Id,
    pub instance: Vec<Id>,
    pub domain: Domain,
    pub meter: Meter,
    pub kind: EntryKind,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Fact {
    Body(Id),
    Layers(Id),
    Constant(Id),
    Registry(Id),
    Variants(Id),
    Field(Id, Id),
    Layout(Id),
    Region(Id),
    Shape(Id),
    Offset(Id, Id),
    Whole(Id),
    Closed(Id),
    Callee(EntryKey),
    Effects(Id),
    Abi(Id),
    Handler(Id),
    Direct(EntryKey),
    /// 区域本身是否位于 Call / Next 的同步调用环中，值为 "true" 或 "false"。
    Recursive(Id),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Premise {
    pub key: Fact,
    pub expected: Id,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub because: Vec<Fact>,
}

impl Premise {
    pub fn new(key: Fact, expected: Id) -> Self {
        Self {
            key,
            expected,
            because: vec![],
        }
    }

    pub fn with_causes(key: Fact, expected: Id, because: Vec<Fact>) -> Self {
        Self {
            key,
            expected,
            because,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Change {
    pub key: Fact,
    pub before: Id,
    pub after: Id,
    pub patch: Id,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Version {
    pub symbol: Id,
    pub entry: EntryKey,
    pub requires: Vec<Premise>,
    pub direct_edges: Vec<(EntryKey, Id)>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Binding {
    Signed(Id),
    Bridge(Id),
    CheckedCode(Id),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionPlan {
    pub session: Id,
    pub entries: Vec<(EntryKey, Binding)>,
}

#[derive(Default)]
pub struct BackendFacts {
    values: BTreeMap<Fact, Id>,
}

impl BackendFacts {
    pub fn values(&self) -> &BTreeMap<Fact, Id> {
        &self.values
    }

    pub fn extend(&mut self, values: BTreeMap<Fact, Id>) {
        self.values.extend(values);
    }

    pub fn freeze(
        shapes: &Names<AbiShape>,
        handlers: &Names<Id>,
        plan: &SessionPlan,
    ) -> Result<Self, String> {
        let mut values = BTreeMap::new();
        for (name, shape) in shapes {
            let value =
                serde_json::to_string(shape).map_err(|error| format!("布局不能序列化：{error}"))?;
            values.insert(Fact::Abi(name.clone()), value);
        }
        for (name, handler) in handlers {
            values.insert(Fact::Handler(name.clone()), handler.clone());
        }
        let mut entries = std::collections::BTreeSet::new();
        for (key, binding) in &plan.entries {
            if !entries.insert(key) {
                return Err("会话入口键重复".into());
            }
            if let Binding::Signed(symbol) | Binding::Bridge(symbol) = binding {
                values.insert(Fact::Direct(key.clone()), symbol.clone());
            }
        }
        Ok(Self { values })
    }

    pub fn changes_from(&self, previous: &Self, cause: &str) -> Vec<Change> {
        previous
            .values
            .keys()
            .chain(self.values.keys())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .filter_map(|key| {
                let before = previous.values.get(key);
                let after = self.values.get(key);
                (before != after).then(|| Change {
                    key: key.clone(),
                    before: serde_json::json!(before).to_string(),
                    after: serde_json::json!(after).to_string(),
                    patch: cause.to_owned(),
                })
            })
            .collect()
    }
}

impl SessionPlan {
    pub fn check(
        &self,
        facts: &BTreeMap<Fact, Id>,
        versions: &Names<Version>,
    ) -> Result<(), String> {
        let entries: BTreeMap<_, _> = self
            .entries
            .iter()
            .map(|(key, binding)| (key, binding))
            .collect();
        if entries.len() != self.entries.len() {
            return Err("会话入口键重复".into());
        }
        for (key, binding) in &self.entries {
            let symbol = match binding {
                Binding::Signed(symbol) | Binding::Bridge(symbol) => symbol,
                Binding::CheckedCode(_) => continue,
            };
            let version = versions
                .get(symbol)
                .ok_or_else(|| format!("未声明的原生版本：{symbol}"))?;
            if &version.entry != key || version.symbol != *symbol {
                return Err(format!("原生入口和签版不符：{symbol}"));
            }
            for premise in &version.requires {
                if facts.get(&premise.key) != Some(&premise.expected) {
                    return Err(format!("版本 {symbol} 缺事实：{:?}", premise.key));
                }
            }
            for (callee, expected) in &version.direct_edges {
                if !matches!(entries.get(callee),Some(Binding::Signed(actual)|Binding::Bridge(actual)) if actual==expected)
                {
                    return Err(format!("版本 {symbol} 的直接目标不是 {expected}"));
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResumeSchema {
    pub session: Id,
    pub region: Id,
    pub point: Id,
    pub schema: Id,
    pub slots: Names<Ty>,
    pub parameters: Signature,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Exit {
    Done,
    LayerReturn,
    Return(Id),
    Break(Id),
    Continue(Id),
    Fault,
    Abandoned,
    Suspend(Id),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Mode {
    Snapshot,
    Borrow,
    Exclusive,
    Consume,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Port {
    pub identity: Id,
    pub layout: Id,
    pub mode: Mode,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegionAbi {
    pub region: Id,
    pub domain: Domain,
    pub parameters: Vec<Port>,
    pub result: Port,
    pub host_slots: Vec<Port>,
    pub exits: Vec<Exit>,
    pub resumes: Vec<ResumeSchema>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ChargeEvent {
    Call,
    Next,
    BackEdge,
    SpawnEntity,
    StartTask,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LayerReturn {
    pub node: Id,
    pub lower: Id,
    pub successor: Id,
    pub destination: Id,
    pub previous_owner: Option<Id>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Cleanup {
    pub block: Id,
    pub entry: Id,
    pub captures: Vec<Id>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LogicalFrame<T> {
    pub activation: u64,
    pub schema: ResumeSchema,
    pub successor: Id,
    pub result_slot: Option<Id>,
    pub live: Names<T>,
    pub owned: Vec<Id>,
    pub operands: Names<T>,
    pub parameter_window: Names<T>,
    pub layers: Vec<LayerReturn>,
    pub cleanup: Vec<Cleanup>,
    pub meter_owner: Option<Id>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Evidence {
    Counterexample { entry: EntryKey, trace: Id },
    ProofInvalid { premise: Fact },
    MissingVersion { entry: EntryKey },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BuildWitness {
    pub version: Id,
    pub target: Id,
    pub lowering: Id,
    pub grants: Vec<Premise>,
    pub imports: Vec<Id>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionWitness {
    pub session: Id,
    pub version: Id,
    pub checked: Vec<EntryKey>,
    pub evidence: Vec<Evidence>,
}
