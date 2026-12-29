//! 格式 1 的线协议。可空字段必须出现，显式的 null 不等于字段缺失。
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

fn present_bool<'de, D: Deserializer<'de>>(input: D) -> Result<Option<bool>, D::Error> {
    bool::deserialize(input).map(Some)
}

fn nullable<'de, T: Deserialize<'de>, D: Deserializer<'de>>(input: D) -> Result<Option<T>, D::Error> {
    Option::deserialize(input)
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(from = "WireId", into = "WireId")]
pub struct Id {
    pub pkg: String,
    pub name: String,
    derived: Option<DerivedId>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DerivedId {
    pub owner: Box<Id>,
    pub node: String,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum WireId {
    Named { pkg: String, name: String },
    Derived { derived: DerivedId },
}

impl Id {
    pub fn specialized(&self, arg: &Ty) -> Self {
        fn label(ty: &Ty) -> String {
            match ty {
                Ty::Prim { name } => name.clone(),
                Ty::Named { id } => format!("{}.{}", id.pkg, id.name),
                Ty::App { head, arg } => format!("{}<{}>", label(head), label(arg)),
                _ => serde_json::to_string(ty).unwrap(),
            }
        }
        Self::named(self.pkg.clone(), format!("{}<{}>", self.name, label(arg)))
    }
    pub fn named(pkg: String, name: String) -> Self { Self { pkg, name, derived: None } }

    pub fn derived(owner: Id, node: String) -> Self {
        Self { pkg: owner.pkg.clone(), name: owner.name.clone(), derived: Some(DerivedId { owner: Box::new(owner), node }) }
    }

    pub fn derivation(&self) -> Option<&DerivedId> { self.derived.as_ref() }

    pub fn function_target(&self, types: &[Ty]) -> Value {
        let mut target = serde_json::to_value(self).unwrap();
        if !types.is_empty() { target["path"] = serde_json::json!([{"types":types}]); }
        target
    }

    pub fn key_name(&self) -> String {
        match &self.derived {
            Some(derived) => format!("#derived{}", serde_json::to_string(derived).unwrap()),
            None if self.name.starts_with('#') => format!("#named{}", self.name),
            None => self.name.clone(),
        }
    }
}

impl From<WireId> for Id {
    fn from(wire: WireId) -> Self {
        match wire {
            WireId::Named { pkg, name } => Self::named(pkg, name),
            WireId::Derived { derived } => Self::derived(*derived.owner, derived.node),
        }
    }
}

impl From<Id> for WireId {
    fn from(id: Id) -> Self {
        match id.derived {
            Some(derived) => Self::Derived { derived },
            None => Self::Named { pkg: id.pkg, name: id.name },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Anchor {
    pub decl: Id,
    pub key: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Ty {
    Prim { name: String },
    Var { name: String },
    Const { ty: Box<Ty>, v: Value },
    Assoc { of: Box<Ty>, iface: Id, name: String },
    Named { id: Id },
    App { head: Box<Ty>, arg: Box<Ty> },
    Args { slots: Vec<ArgSlot> },
    Fn(FunctionType),
}

impl Serialize for Ty {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Ty::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for Ty {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        let mut ty = Ty::deserialize(input)?;
        if let Ty::App { head, arg } = &mut ty
            && matches!(&**head, Ty::App { head, .. } if matches!(&**head, Ty::Prim { name } if name == "fixedArray"))
            && let Ty::Prim { name } = &**arg
            && let Ok(size) = name.parse::<u64>()
        {
            **arg = Ty::array_length(size);
        }
        Ok(ty)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArgSlot { pub key: String, pub ty: Ty, pub mode: Mode }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FunctionParam { pub ty: Ty, pub mode: Mode }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FunctionType {
    pub params: Vec<FunctionParam>,
    pub result: Box<Ty>,
    pub effects: Effects,
    pub escaping: bool,
}

impl FunctionType {
    /// 函数值没有形参名。调用位点按位置命名，实际目标的形参名只在分派时可见。
    pub fn argument(index: usize) -> String { format!("arg{index}") }

    pub fn call_slots(&self) -> Vec<Slot> {
        self.params.iter().enumerate().map(|(index, param)| Slot {
            key: Self::argument(index), ty: param.ty.clone(), mode: param.mode.clone(), default_root: None,
        }).collect()
    }

    /// 格式 1 的函数类型只有普通和 sim 两种效果上限。省略外调位时沿用该上限。
    pub fn permits_external(&self) -> bool {
        self.effects.external.unwrap_or(self.effects.read && self.effects.write)
    }

    /// 具体签名能否进入此函数类型的分派表。快照检查和执行布局共享同一组候选环境。
    pub fn accepts_target(&self, decl: &Decl, api: &Interface) -> bool {
        decl.kind == Kind::Function && decl.body.is_some()
            && api.result == *self.result && !decl.effects.suspend
            && (!decl.effects.read || self.effects.read) && (!decl.effects.write || self.effects.write)
            && (!decl.external_effect() || self.permits_external())
            && api.params.iter().map(|slot| (&slot.ty, &slot.mode))
                .eq(self.params.iter().map(|param| (&param.ty, &param.mode)))
    }

    pub(crate) fn map_types(&self, mut map: impl FnMut(&Ty) -> Ty) -> Self {
        Self {
            params: self.params.iter().map(|param| FunctionParam { ty: map(&param.ty), mode: param.mode.clone() }).collect(),
            result: Box::new(map(&self.result)),
            effects: self.effects.clone(),
            escaping: self.escaping,
        }
    }
}

impl Ty {
    pub(crate) fn array_length(size: u64) -> Ty {
        Ty::Const {
            ty: Box::new(Ty::Prim { name: if size <= i32::MAX as u64 { "i32" } else { "u64" }.into() }),
            v: Value::from(size),
        }
    }

    pub(crate) fn instance(&self, types: &[(String, Ty)]) -> Ty {
        match self {
            Ty::Var { name } => types.iter().find(|(key, _)| key == name).unwrap().1.clone(),
            Ty::App { head, arg } => Ty::App { head: Box::new(head.instance(types)), arg: Box::new(arg.instance(types)) },
            Ty::Assoc { of, iface, name } => Ty::Assoc { of: Box::new(of.instance(types)), iface: iface.clone(), name: name.clone() },
            Ty::Args { slots } => Ty::Args { slots: slots.iter().map(|slot| ArgSlot { ty: slot.ty.instance(types), ..slot.clone() }).collect() },
            Ty::Fn(function) => Ty::Fn(function.map_types(|ty| ty.instance(types))),
            _ => self.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Mode {
    Val,
    Ref,
    Inout,
    Own,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Access {
    Value,
    Read,
    Write,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Use {
    Read,
    Forward,
    Probe,
    Consume,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Slot {
    pub key: String,
    pub ty: Ty,
    pub mode: Mode,
    #[serde(deserialize_with = "nullable")]
    pub default_root: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Interface {
    pub params: Vec<Slot>,
    pub result: Ty,
    pub captures: Vec<Slot>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Effects {
    pub read: bool,
    pub write: bool,
    pub suspend: bool,
    /// 外部可观察的操作。旧制品不含这一位，按它所在的声明、函数类型或引入位置解释。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external: Option<bool>,
}

impl Effects {
    pub fn permits(&self, actual: &Self) -> bool {
        (!actual.read || self.read) && (!actual.write || self.write)
            && (!actual.suspend || self.suspend)
            && (actual.external != Some(true) || self.external != Some(false))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Domain {
    Sim,
    View,
    Gpu,
    Any,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Kind {
    Record,
    UniqueRecord,
    Variant,
    Component,
    Resource,
    Function,
    Task,
    Action,
    Constant,
    Registry,
    Stage,
    System,
    Entry,
    Generator,
    Interface,
    Impl,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Origin {
    Receiver,
    Arg { index: u64 },
    DefaultValue,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub target: PlanTarget,
    pub types: Vec<Ty>,
    pub receiver: bool,
    pub slots: Vec<(String, Origin)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PlanTarget {
    Decl(Id),
    Method { method: MethodTarget },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MethodTarget {
    pub iface: Id,
    pub name: String,
    #[serde(rename = "self")]
    pub self_type: Ty,
}

/// 已实例化方法的选择及其否定前提。对同一锚点，接收者不同可以有不同选择。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dispatch {
    pub site: Anchor,
    pub iface: Id,
    pub receiver: Ty,
    pub implementation: Id,
    pub method: Id,
    pub requires_no_exact: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Exit {
    Normal,
    Returned,
    Broken,
    Continued,
    Fault,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Tick {
    Call,
    Next,
    Back,
    Spawn,
    Start,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Pattern {
    Any,
    Bind { slot: String },
    Tag { name: String, payload: Vec<Pattern> },
    Tuple { items: Vec<Pattern> },
    Literal { value: Value },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CursorSource {
    Registry { id: Id }, Sequence, Inputs { id: Id },
    Rows { terms: Vec<(Id, QueryTerm)>, pairs: bool },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QueryTerm { Read, Write, Optional, Without }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Condition { Test, Present { pattern: Pattern }, Probe { slot: Slot } }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Op {
    Lit { v: Value },
    ConstParam { name: String },
    Local { slot: String },
    LocalPos { slot: String },
    Field { name: String },
    Index,
    Component { id: Id },
    Resource { id: Id, #[serde(default, skip_serializing_if = "Option::is_none")] argument: Option<Ty> },
    Inside,
    Load,
    Store,
    Insert,
    InsertKey,
    Construct { form: String, names: Vec<String> },
    Binary { name: String },
    Convert,
    Lift,
    Arguments { plan: Plan },
    Apply { plan: Plan },
    MakeFn { target: Id },
    #[serde(skip)]
    MakeFnInstance { target: Id, types: Vec<Ty> },
    CallFn,
    Branch,
    MatchOn { patterns: Vec<Pattern> },
    Miss,
    Loop,
    Block,
    Bind { slot: Slot },
    Alias { slot: Slot },
    Ret,
    Brk { depth: u64 },
    Cont { depth: u64 },
    Yield,
    Emit,
    Events { event_type: Id },
    Inputs,
    Constant { id: Id },
    RegistryGet { id: Id },
    EntryId { registry: Id, key: String },
    EntryName,
    RegisterValue { registry: Id },
    Snapshot,
    Start { plan: Plan },
    Schedule { plan: Plan },
    Spawn,
    Destroy,
    Install { id: Id },
    Remove { id: Id },
    Query { required: Vec<Id> },
    OpenCursor { source: CursorSource },
    AdvanceRow { pattern: Pattern, slots: Vec<Slot> },
    Conditions { checks: Vec<Condition> },
    Advance,
    Register { registry: Id, key: String },
    WithScope { on_exit: Vec<Exit> },
    DeferScope { on_exit: Vec<Exit> },
    Mark { label: String },
    Next { replace: Vec<String> },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub pkg: String,
    pub file: String,
    pub line: u64,
    pub column: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Edge {
    pub child: String,
    pub r#use: Use,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub key: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub named: bool,
    pub op: Op,
    pub ty: Ty,
    pub access: Access,
    pub edges: Vec<Edge>,
    pub site: Source,
    #[serde(deserialize_with = "nullable")]
    pub tick: Option<Tick>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Body {
    pub nodes: Vec<Node>,
    pub root: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Initial {
    pub value: Value,
    /// 写成表达式的字段默认值：值由这个常量在装载时算出，算好之前 `value` 是空的。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Id>,
}
impl Initial {
    pub fn known(value: Value) -> Self { Self { value, from: None } }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "WireMember", into = "WireMember")]
pub struct Member {
    pub name: String,
    pub was: Option<Vec<String>>,
    pub ty: Ty,
    pub initial: Option<Initial>,
    pub fallback: Option<String>,
    pub fallback_tree: Option<VariantFallback>,
    pub api: Option<Interface>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
enum WireMember {
    Method { name: String, api: Interface },
    Data {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        was: Option<Vec<String>>,
        ty: Ty,
        #[serde(deserialize_with = "nullable")]
        initial: Option<Initial>,
        #[serde(deserialize_with = "nullable")]
        fallback: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback_tree: Option<VariantFallback>,
    },
}

impl From<WireMember> for Member {
    fn from(wire: WireMember) -> Self {
        match wire {
            WireMember::Method { name, api } => Self {
                name, was: None, ty: Ty::Prim { name: "unit".into() }, initial: None, fallback: None, fallback_tree: None, api: Some(api),
            },
            WireMember::Data { name, was, ty, initial, fallback, fallback_tree } => Self { name, was, ty, initial, fallback, fallback_tree, api: None },
        }
    }
}

impl From<Member> for WireMember {
    fn from(member: Member) -> Self {
        let Member { name, was, ty, initial, fallback, fallback_tree, api } = member;
        match api {
            Some(api) => Self::Method { name, api },
            None => Self::Data { name, was, ty, initial, fallback, fallback_tree },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VariantFallback {
    pub decl: Id,
    pub payload: Vec<Option<Slot>>,
    pub body: Body,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Decl {
    /// 无成员记录可以是普通空值，也可以是宿主提供的句柄。旧制品未作区分。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extern_record: Option<bool>,
    /// 标准库同名外调的原始效果声明是否符合运行时协议。独立于通知合并后的摘要。
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present_bool")]
    pub standard_effects: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub private: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub transient: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_nodes: Vec<Node>,
    pub id: Id,
    pub kind: Kind,
    pub generics: Vec<Generic>,
    pub api: Interface,
    pub members: Vec<Member>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assoc: Option<Vec<String>>,
    #[serde(rename = "impl", default, skip_serializing_if = "Option::is_none")]
    pub implementation: Option<Implementation>,
    #[serde(deserialize_with = "nullable")]
    pub initial: Option<Initial>,
    #[serde(deserialize_with = "nullable")]
    pub body: Option<Body>,
    pub effects: Effects,
    #[serde(deserialize_with = "nullable")]
    pub stage: Option<Id>,
    pub after: Vec<Id>,
    pub nosuspend: bool,
}

impl Decl {
    /// 没有契约的外部声明不能承诺纯计算。普通函数的实际效果仍由装载器沿调用图闭合。
    pub fn external_effect(&self) -> bool {
        self.effects.external.unwrap_or(self.kind == Kind::Function && self.body.is_none())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Implementation {
    pub iface: Id,
    #[serde(rename = "for")]
    pub for_type: Ty,
    pub assoc: std::collections::BTreeMap<String, Ty>,
    pub methods: std::collections::BTreeMap<String, Id>,
}

impl Implementation {
    pub fn apply(&self, ty: &Ty) -> Option<Ty> {
        Some(match ty {
            Ty::Var { name } if name == "Self" => self.for_type.clone(),
            Ty::Assoc { of, iface, name } if iface == &self.iface && matches!(&**of, Ty::Var { name } if name == "Self") => self.assoc.get(name)?.clone(),
            Ty::App { head, arg } => Ty::App { head: Box::new(self.apply(head)?), arg: Box::new(self.apply(arg)?) },
            Ty::Fn(function) => Ty::Fn(FunctionType {
                params: function.params.iter().map(|param| Some(FunctionParam { ty: self.apply(&param.ty)?, mode: param.mode.clone() })).collect::<Option<_>>()?,
                result: Box::new(self.apply(&function.result)?),
                ..function.clone()
            }),
            _ => ty.clone(),
        })
    }

    pub fn matches(&self, api: &Interface, implementation: &Interface) -> bool {
        self.apply(&api.result).as_ref() == Some(&implementation.result)
            && api.params.len() == implementation.params.len()
            && api.params.iter().zip(&implementation.params).all(|(expected, actual)| {
                expected.key == actual.key && expected.mode == actual.mode && self.apply(&expected.ty).as_ref() == Some(&actual.ty)
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Generic {
    Plain(String),
    Declared { name: String, #[serde(flatten)] kind: GenericKind },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum GenericKind {
    Type { bounds: Vec<Id> },
    Const { ty: Ty },
}

impl Generic {
    pub fn name(&self) -> &str {
        match self { Self::Plain(name) | Self::Declared { name, .. } => name }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Usage {
    Call,
    Wrap { #[serde(deserialize_with = "downstream_counts")] downstream_counts: DownstreamCounts },
    Fields,
    Construct,
    Copy,
    Compare,
    Cases,
    Wildcard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownstreamCounts {
    pub min: u64,
    #[serde(deserialize_with = "nullable")]
    pub max: Option<u64>,
}

impl DownstreamCounts {
    pub(crate) fn exact(count: u64) -> Self { Self { min: count, max: Some(count) } }
}

fn downstream_counts<'de, D: Deserializer<'de>>(input: D) -> Result<DownstreamCounts, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Wire { Interval(DownstreamCounts), Legacy(Vec<u64>) }
    Ok(match Wire::deserialize(input)? {
        Wire::Interval(counts) => counts,
        Wire::Legacy(counts) => {
            drop(counts);
            DownstreamCounts { min: 0, max: None }
        }
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Import {
    pub target: Id,
    pub kind: Kind,
    #[serde(deserialize_with = "nullable")]
    pub anchor: Option<String>,
    pub api: Interface,
    pub members: Vec<Member>,
    pub uses: Vec<Usage>,
    pub domain: Domain,
    pub allowed: Effects,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Adjustment {
    Add,
    Scale,
    AtLeast,
    AtMost,
}

impl Adjustment {
    pub fn literal(self, n: Value) -> Advice {
        match self {
            Self::Add => Advice::Add { n },
            Self::Scale => Advice::Scale { n },
            Self::AtLeast => Advice::AtLeast { n },
            Self::AtMost => Advice::AtMost { n },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Advice {
    Around,
    Before,
    After,
    Replace,
    Map,
    Add { n: Value },
    Scale { n: Value },
    AtLeast { n: Value },
    AtMost { n: Value },
    /// body 是装载时求值的常量表达式，求得后与字面量调整一起归并。
    Computed { op: Adjustment },
    ExtraCase { pattern: Pattern },
}

impl Advice {
    pub fn is_adjustment(&self) -> bool {
        matches!(self, Self::Add { .. } | Self::Scale { .. } | Self::AtLeast { .. }
            | Self::AtMost { .. } | Self::Computed { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Patch {
    pub id: Id,
    pub target: Anchor,
    pub api: Interface,
    pub advice: Advice,
    /// 作者声明的下游调用次数约束。独立装载时也要在组合后复核。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub linear: bool,
    /// 需要在通知体以外判定的条件，在 body.nodes 内寻址。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub body: Option<Body>,
    pub after: Vec<Id>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Extension {
    pub target: Id,
    pub members: Vec<Member>,
}

/// 声明级先后约束。模组可以独立装载，before 必须随写下它的模块分发。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchOrder {
    pub after: bool,
    pub optional: bool,
    pub target: Id,
}

/// 补丁按源声明排列，每个声明占用 patches 中接下来的 count 条通知。
/// 静态关闭的声明没有执行体，仍能作为其他声明的排序目标。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchGroup {
    pub id: Id,
    pub count: usize,
    pub order: Vec<PatchOrder>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Artifact {
    pub format: u64,
    pub base: String,
    pub pkg: String,
    pub domain: Domain,
    pub imports: Vec<Import>,
    pub decls: Vec<Decl>,
    pub extensions: Vec<Extension>,
    pub patches: Vec<Patch>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patch_groups: Vec<PatchGroup>,
}

/// 每个子句在织入时最终附着的声明。不可把子句自身当作独立函数入口。
pub fn patch_roots<'a>(patches: impl IntoIterator<Item = &'a Patch>) -> Result<std::collections::BTreeMap<&'a Id, &'a Id>, String> {
    use std::collections::{BTreeMap, BTreeSet};
    let mut owners = BTreeMap::new();
    for patch in patches {
        if owners.insert(&patch.id, &patch.target.decl).is_some() {
            return Err(format!("重复的补丁身份：{}.{}", patch.id.pkg, patch.id.name));
        }
    }
    let mut roots = BTreeMap::new();
    for &id in owners.keys() {
        let mut path = BTreeSet::new();
        let mut at = id;
        while let Some(&parent) = owners.get(at) {
            if let Some(&known) = roots.get(at) { at = known; break; }
            if !path.insert(at) { return Err(format!("补丁目标成环：{}.{}", at.pkg, at.name)); }
            at = parent;
        }
        for item in path { roots.insert(item, at); }
    }
    Ok(roots)
}

pub fn encode(artifact: &Artifact) -> Result<String, String> {
    serde_json::to_string(artifact).map_err(|error| format!("制品编码失败：{error}"))
}

pub fn decode(text: &str) -> Result<Artifact, String> {
    serde_json::from_str(text).map_err(|error| format!("制品解码失败：{error}"))
}
