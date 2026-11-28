//! 格式 1 的线协议。可空字段必须出现，显式的 null 不等于字段缺失。
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

fn nullable<'de, T: Deserialize<'de>, D: Deserializer<'de>>(input: D) -> Result<Option<T>, D::Error> {
    Option::deserialize(input)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Id {
    pub pkg: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Anchor {
    pub decl: Id,
    pub key: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Ty {
    Prim { name: String },
    Var { name: String },
    Named { id: Id },
    App { head: Box<Ty>, arg: Box<Ty> },
    Args { slots: Vec<ArgSlot> },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArgSlot { pub key: String, pub ty: Ty, pub mode: Mode }

impl Ty {
    pub(crate) fn instance(&self, types: &[(String, Ty)]) -> Ty {
        match self {
            Ty::Var { name } => types.iter().find(|(key, _)| key == name).unwrap().1.clone(),
            Ty::App { head, arg } => Ty::App { head: Box::new(head.instance(types)), arg: Box::new(arg.instance(types)) },
            Ty::Args { slots } => Ty::Args { slots: slots.iter().map(|slot| ArgSlot { ty: slot.ty.instance(types), ..slot.clone() }).collect() },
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
    pub target: Id,
    pub types: Vec<Ty>,
    pub receiver: bool,
    pub slots: Vec<(String, Origin)>,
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
    Local { slot: String },
    LocalPos { slot: String },
    Field { name: String },
    Index,
    Component { id: Id },
    Resource { id: Id },
    Inside,
    Load,
    Store,
    Insert,
    Construct { form: String, names: Vec<String> },
    Binary { name: String },
    Convert,
    Lift,
    Arguments { plan: Plan },
    Apply { plan: Plan },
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub name: String,
    pub ty: Ty,
    #[serde(deserialize_with = "nullable")]
    pub initial: Option<Initial>,
    #[serde(deserialize_with = "nullable")]
    pub fallback: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_tree: Option<VariantFallback>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_nodes: Vec<Node>,
    pub id: Id,
    pub kind: Kind,
    pub generics: Vec<String>,
    pub api: Interface,
    pub members: Vec<Member>,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Usage {
    Call,
    Wrap { downstream_counts: Vec<u64> },
    Fields,
    Construct,
    Copy,
    Compare,
    Cases,
    Wildcard,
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
    ExtraCase { pattern: Pattern },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Patch {
    pub id: Id,
    pub target: Anchor,
    pub api: Interface,
    pub advice: Advice,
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
}

pub fn encode(artifact: &Artifact) -> Result<String, String> {
    serde_json::to_string(artifact).map_err(|error| format!("制品编码失败：{error}"))
}

pub fn decode(text: &str) -> Result<Artifact, String> {
    serde_json::from_str(text).map_err(|error| format!("制品解码失败：{error}"))
}
