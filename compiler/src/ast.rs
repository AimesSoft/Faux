#![allow(dead_code)] // 树上有些字段（断言、数据阶段的名字）后面的阶段还没用到。

//! 语法树。每个表达式和语句都带一个节点号；补丁靠它寻址。

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Pos {
    pub line: u32,
    pub col: u32,
}

pub type Name = String;
pub type Path = Vec<Name>;

/// 文件内唯一的节点号，按出现顺序分配。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NodeId(pub u32);

fn sorted_args<S: serde::Serializer>(map: &std::collections::HashMap<NodeId, Type>, serializer: S) -> Result<S::Ok, S::Error> {
    map.iter().collect::<std::collections::BTreeMap<_, _>>().serialize(serializer)
}

/// 引入一个局部名字的地方。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Binder {
    pub id: NodeId,
    pub name: Name,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct File {
    pub implicit: bool,
    pub module: Path,
    pub domain: Name,
    pub uses: Vec<Use>,
    pub decls: Vec<Decl>,
    pub forms: Vec<Form>,
    pub applications: Vec<(usize, Application)>,
    pub nodes: u32,
    #[serde(serialize_with = "sorted_args")]
    pub state_args: std::collections::HashMap<NodeId, Type>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Form {
    pub pos: Pos,
    pub name: Name,
    pub registry: Path,
    pub fields: Vec<(Name, Name)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Application {
    pub pos: Pos,
    pub form: Name,
    pub routine: Routine,
    pub clauses: Vec<(Name, Vec<(bool, Expr)>)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Use {
    pub pos: Pos,
    pub path: Path,
    pub names: Imported,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Imported {
    /// `use a.b`：引入 b 这一个名字。
    Itself,
    /// `use a.b.*`
    All,
    /// `use a.b.{x, y}`
    Some(Vec<Name>),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Decl {
    pub pos: Pos,
    pub was: Option<Path>,
    /// 仅在声明模块内参与普通名字查找。结构化编辑仍可按身份指向此声明。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub private: bool,
    /// 由外壳提供，这里只有声明。
    pub external: bool,
    pub kind: DeclKind,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum DeclKind {
    Record { flavor: Record, name: Name, fields: Vec<Field> },
    Enum { name: Name, variants: Vec<Variant> },
    Interface { name: Name, assoc: Vec<Name>, methods: Vec<Routine> },
    Impl { name: Name, generics: GenericParams, iface: Path, for_type: Type, assoc: Vec<(Name, Type)>, store: Option<Expr>, methods: Vec<(Name, Name)> },
    Registry { name: Name, entry: Type },
    Stage { name: Name, order: Vec<Order> },
    /// 系统所在的阶段。
    Phase { name: Name, order: Vec<Order> },
    Define(Define),
    Generate { name: Name, stage: Path, order: Vec<Order>, body: Block },
    Const { name: Name, ty: Type, value: Expr },
    State { name: Name, transient: bool, param: Option<(Name, Vec<Path>)>, ty: Type, value: Option<Expr> },
    Routine(Routine),
    Extend { target: Path, fields: Vec<Field>, variants: Vec<Variant> },
    Patch(Patch),
    /// 已删除的声明留下的空位，源码里写不出来。实现、扩展和登记按声明下标取名，
    /// 后面的声明要保持原来的下标。
    Removed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Record {
    Struct,
    /// 不可复制的结构。
    Unique,
    Component,
    Event,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Field {
    pub name: Name,
    pub was: Option<Path>,
    pub ty: Type,
    pub default: Option<Expr>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Variant {
    pub name: Name,
    /// 负载的各项。扩展加的变体给各项起名字，供回退使用。
    pub payload: Vec<(Option<Binder>, Type)>,
    /// `extend` 里新变体的回退。
    pub fallback: Option<Expr>,
}

/// 相对另一个声明的先后。`optional` 的目标不在场时忽略这条约束。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Order {
    pub after: bool,
    pub optional: bool,
    pub target: Path,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Define {
    pub target: Expr,
    pub value: Expr,
}

pub type GenericParams = Vec<(Name, Option<std::sync::Arc<Type>>, Vec<Path>)>;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Routine {
    pub implementation: Option<Name>,
    pub name_pos: Pos,
    pub flavor: RoutineKind,
    /// `f`，或者类型上的函数 `T.f`。
    pub name: Path,
    pub generics: Vec<Name>,
    pub const_generics: Vec<(Name, std::sync::Arc<Type>)>,
    pub bounds: Vec<(Name, Path)>,
    pub params: Vec<Param>,
    pub result: Option<Type>,
    /// 系统所在的阶段。
    pub phase: Option<Name>,
    pub order: Vec<Order>,
    pub claims: Vec<Claim>,
    /// 外部声明没有函数体。
    pub body: Option<Block>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum RoutineKind {
    Fn,
    Task,
    System,
    Action,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Param {
    pub binder: Binder,
    pub mode: Mode,
    pub ty: Type,
    /// 调用时可以省略的参数。
    pub default: Option<Expr>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Mode {
    /// 求值时取值的快照。
    Value,
    /// 只读的位置。
    Ref,
    /// 可写的位置。
    Inout,
    /// 所有权转移。
    Own,
}

/// 作者对这段源码的断言。编译器核验，不写不算错。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Claim {
    Pure,
    NoSuspend,
    Touches(Vec<Path>),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Type {
    Named { id: NodeId, pos: Pos, path: Path, args: Vec<Type> },
    Array(Box<Type>),
    FixedArray(Box<Type>, Box<Expr>),
    Tuple(Vec<Type>),
    Optional(Box<Type>),
    Function { params: Vec<(Mode, Type)>, result: Box<Type>, sim: bool, escaping: bool },
    /// 某个注册表的条目类型。源码里写不出来，由登记展开时生成。
    EntryOf { id: NodeId, registry: Path },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Patch {
    pub name: Name,
    pub when: Option<Expr>,
    pub target: Path,
    pub site: Site,
    pub order: Vec<Order>,
    pub advice: Vec<Advice>,
}

impl Advice {
    pub fn body(&self) -> Option<&Block> {
        match self {
            Self::Around { body, .. } | Self::Replace { body, .. } | Self::Before(body)
            | Self::After { body, .. } | Self::Map { body, .. } | Self::Case { body, .. } => Some(body),
            Self::Adjust { .. } => None,
        }
    }
}

/// 补丁落在目标声明的哪个节点上。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Site {
    /// 整个声明：函数边界，或常量的值。
    Boundary,
    /// 结构化变更精确选取同一声明中第几个通知的入口，从零开始。
    Clause(usize),
    /// 具名节点。`whole` 为真时取整个表达式（`next()` 重新求值），否则取它本身的种类。
    Anchor { name: Name, whole: bool },
    /// 对某个函数的调用，参数已求值。
    Call { callee: Path, nth: Option<u32> },
    /// 对某个枚举的匹配。
    Match { scrutinee: Path },
    /// 局部变量的初值表达式。
    Init { local: Name },
    Structure(Vec<SelectorStep>),
    Position(Pos),
    /// 结构化变更在已固定的程序内选择语法节点。发射后还要核对实际锚点。
    Node { id: NodeId, whole: bool },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SelectorStep {
    pub name: String,
    pub nth: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Advice {
    Around { params: Vec<Binder>, result: Option<Type>, body: Block, linear: Option<Pos> },
    Before(Block),
    After { result: Option<Binder>, body: Block },
    Map { result: Binder, body: Block },
    Replace { params: Vec<Binder>, body: Block },
    Case { pattern: Pattern, body: Block },
    /// 可交换的数值修改。
    Adjust { op: Adjust, amount: Expr },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Adjust {
    Add,
    Scale,
    AtLeast,
    AtMost,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Block {
    pub id: NodeId,
    pub pos: Pos,
    pub stmts: Vec<Stmt>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Stmt {
    pub id: NodeId,
    pub pos: Pos,
    pub label: Option<Name>,
    pub kind: StmtKind,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum StmtKind {
    Let { mutable: bool, pattern: Pattern, ty: Option<Type>, value: Option<Expr> },
    /// 给一个位置起名字。之后读写这个名字就是读写那个位置。
    Alias { binder: Binder, place: Expr },
    Assign { place: Expr, op: Option<BinOp>, value: Expr },
    Guard { conds: Vec<Cond>, otherwise: Block },
    While { conds: Vec<Cond>, body: Block },
    Loop(Block),
    For { pattern: Pattern, iter: Expr, body: Block },
    /// 在块内持有一个有作用域的值，例如票据。
    With { binder: Binder, source: Expr, body: Block },
    Return(Option<Expr>),
    Break,
    Continue,
    Defer(Block),
    Start(Expr),
    Yield { label: Option<Name> },
    Expr(Expr),
}

/// `if` / `guard` / `while` 条件里的一项，依次求值。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Cond {
    Test(Expr),
    Let { pattern: Pattern, value: Expr },
    /// 位置存在时给它起名字，缺失时为假。
    Alias { binder: Binder, place: Expr },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Expr {
    pub id: NodeId,
    pub pos: Pos,
    pub kind: ExprKind,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ExprKind {
    Int(String),
    Decimal(String),
    Str(String),
    Bool(bool),
    None,
    Name(Name),
    Tuple(Vec<Expr>),
    Array(Vec<Expr>),
    Record { ty: Path, fields: Vec<(Name, Expr)> },
    /// `e with { f: v }`：改了几个字段的副本。
    Update { base: Box<Expr>, fields: Vec<(Name, Expr)> },
    Field { base: Box<Expr>, name: Name },
    Index { base: Box<Expr>, index: Box<Expr> },
    Call { callee: Box<Expr>, const_args: Option<Vec<Arg>>, args: Vec<Arg> },
    Unary { op: UnOp, operand: Box<Expr> },
    Binary { op: BinOp, left: Box<Expr>, right: Box<Expr> },
    /// `e?`：可能缺失。
    Try(Box<Expr>),
    /// `e!`：必须存在，否则是故障。
    Force(Box<Expr>),
    /// `#名 e`
    Labeled { label: Name, inner: Box<Expr> },
    If { conds: Vec<Cond>, then: Block, otherwise: Option<Box<Expr>> },
    Match { scrutinee: Box<Expr>, arms: Vec<Arm> },
    Block(Block),
    Lambda { params: Vec<Param>, result: Option<Type>, body: Block },
    /// 数据阶段里登记一项内容；值是它的编号。
    Define(Box<Define>),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Arg {
    pub label: Option<Name>,
    pub value: Expr,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Arm {
    pub pattern: Pattern,
    pub body: Expr,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum UnOp {
    Neg,
    Not,
    /// `&e`：要位置，不要值的副本。
    Place,
    Move,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum BinOp {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    /// `a ?? b`：a 缺失时取 b。
    Else,
    Range,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Shl,
    Shr,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Pattern {
    Wildcard,
    Bind(Binder),
    Literal(Expr),
    Tuple(Vec<Pattern>),
    /// 枚举变体。零个参数的变体与绑定写法相同，由名字解析区分。
    Variant { id: NodeId, name: Path, args: Vec<Pattern> },
}
