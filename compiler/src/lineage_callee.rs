//! 间接调用的第一条边给出被调者。若这条边读局部，还要比对绑定的初值。
//! 只核对 Local 的槽号会在重新编号时误拒，忽略槽号又会放过同名改绑。
use super::{bindings, name_of_slot};
use crate::core::{
    Access, Advice, Artifact, Condition, CursorSource, Edge, Id, Mode, Node, Op, Origin, Patch,
    Pattern, Slot, Ty,
};
use serde::Serialize;
use serde_json::Value;
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

/// 一次声明体中的间接调用共用同一份局部来源。
pub struct Calls<'a> {
    nodes: BTreeMap<&'a str, &'a Node>,
    bindings: BTreeMap<&'a str, (&'a Node, &'a Slot)>,
    patterns: BTreeMap<&'a str, PatternInput<'a>>,
    captures: BTreeMap<&'a str, &'a Edge>,
    parent: Option<&'a Id>,
    outer: Option<Box<Calls<'a>>>,
    shadowed: BTreeSet<&'a str>,
    params: &'a [Slot],
    // 自己的默认值，依次为形参名和根。
    defaults: Vec<(&'a str, &'a str)>,
    reach: BTreeMap<&'a str, Reach<'a>>,
    // 补丁条件的根。
    guard: Option<&'a str>,
    // 从选中的调用直接进入，形参可能取默认值。
    direct: bool,
    writable_uses: BTreeSet<&'a str>,
    // 有两个节点的键相同。
    repeated: bool,
    order: OnceCell<BTreeMap<&'a str, Step<'a>>>,
    known: OnceCell<Rc<Vec<&'a Node>>>,
}

/// 链接之后会不会读写状态，会不会用到外部状态。让出也算写入。
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Effect {
    pub read: bool,
    pub write: bool,
    pub external: bool,
}

impl Effect {
    pub const UNKNOWN: Self = Self {
        read: true,
        write: true,
        external: true,
    };

    pub fn join(&mut self, other: Self) {
        self.read |= other.read;
        self.write |= other.write;
        self.external |= other.external;
    }

    fn reads<'a>(self) -> impl Iterator<Item = Place<'a>> {
        let host = self.external.then_some(Place::Host);
        self.read.then_some(Place::World).into_iter().chain(host)
    }

    fn writes<'a>(self) -> impl Iterator<Item = Place<'a>> {
        let host = self.external.then_some(Place::Host);
        self.write.then_some(Place::World).into_iter().chain(host)
    }
}

/// 链接之后执行一个节点时的效果，以及写在别处却在这里执行的代码。
#[derive(Default)]
pub struct Reach<'a> {
    /// 节点自己的调用和省略的实参。
    pub own: Effect,
    /// 省略的实参。
    pub defaults: Vec<Outside<'a>>,
    /// 按执行次序排列的补丁。
    pub patches: Vec<Installed<'a>>,
}

/// 一条声明的形参、自己的默认值、补丁条件的根，以及在各个节点执行的其他代码。
pub struct Context<'a> {
    pub params: &'a [Slot],
    /// 见 `Scope::defaults`。补丁沿用目标的签名，不能从形参里取默认值。
    pub defaults: Vec<(&'a str, &'a str)>,
    pub guard: Option<&'a str>,
    pub reach: BTreeMap<&'a str, Reach<'a>>,
}

/// 安装在节点上的一条补丁。
pub struct Installed<'a> {
    pub patch: &'a Patch,
    /// 通知的种类和补丁体以外的内容，不含内部编号。
    pub advice: Value,
    /// 条件和通知体合在一起的效果，包括装在它们上面的补丁。
    pub effect: Effect,
    /// 条件会调用外部函数。条件不能改写状态。
    pub asks: bool,
    /// 可能不止一次进入下游。
    pub repeats: bool,
    /// 会调用函数，选中的值和宿主变量里的匿名函数可能在补丁里执行。
    pub executes: bool,
}

/// 补丁自己是否可能不止一次进入下游。补丁体上还装有补丁时，条件和循环都可能改变，只按写出的
/// next 计算。
pub fn repeats(patch: &Patch, altered: bool) -> bool {
    let Some(body) = &patch.body else {
        return false;
    };
    let written = |test: fn(&Op) -> bool| body.nodes.iter().filter(|node| test(&node.op)).count();
    matches!(patch.advice, Advice::Around)
        && if altered {
            let next = written(|op| matches!(op, Op::Next { .. }));
            next > 1 || next > 0 && written(|op| *op == Op::Loop) > 0
        } else {
            let counts = crate::downstream::counts(body);
            counts.max.is_none_or(|max| max > 1)
        }
}

// 补丁体内部不分先后。只按通知的种类区分时点，拿不准时整组比较，宁可多请作者确认。
impl<'a> Installed<'a> {
    // 在选中的语句之前执行完，读不到语句里面的改动。
    fn first(&self) -> bool {
        matches!(self.patch.advice, Advice::Before)
    }

    // 执行到选中的语句里面时，补丁可能已经产生影响。其余几种要等语句执行完，或代替了这条
    // 语句，只有会调用外部函数的条件例外。
    fn early(&self) -> bool {
        self.asks || matches!(self.patch.advice, Advice::Before | Advice::Around)
    }

    // 给匹配新增一个分支。
    fn adds_arm(&self) -> bool {
        matches!(self.patch.advice, Advice::ExtraCase { .. })
    }

    // 只执行语句，不改变选中的值。
    fn keeps(&self) -> bool {
        matches!(self.patch.advice, Advice::Before | Advice::After)
    }

    // 条件和补丁体的根。
    fn outside(&self) -> Option<Outside<'a>> {
        let body = self.patch.body.as_ref()?;
        let when = self.patch.when.as_deref();
        let roots = when.into_iter().chain([body.root.as_str()]);
        Some(Outside::Patch(&self.patch.id, roots.collect()))
    }
}

#[derive(Serialize)]
pub struct PatternInput<'a> {
    key: &'a str,
    kind: &'static str,
    // match 的分支号或条件列表中的下标。遍历只用一个模式。
    index: usize,
    // 依次进入元组分量或指定变体的负载。
    path: Vec<(usize, Option<String>)>,
    input: &'a Edge,
}

// 使用一个节点的节点和它在其中的次序，以及执行这个节点会写到哪些地方。
#[derive(Default)]
struct Step<'a> {
    parent: Option<(&'a Node, usize)>,
    writes: Vec<Place<'a>>,
}

// 可以改写的地方。局部变量和状态按整个变量计算，组件按类型计算，不区分其中的字段、下标和
// 属于哪个实体。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place<'a> {
    Local(&'a str),
    // 调用者借出的位置，可能就在状态、组件或另一个形参里。一次调用的各个 inout 实参互不重叠。
    Borrowed { slot: &'a str, exclusive: bool },
    // 泛型状态的每种类型实参各有一份。
    State(&'a Id, Option<&'a Ty>),
    Component(&'a Id),
    // 任何实体、组件或事件。
    Entities,
    // 上面几种和状态中的任何一处。
    World,
    // 外部函数自己的状态。
    Host,
    // 看不出是哪里。
    Unknown,
    // 提前返回。
    Exit,
    // 离开或重新开始所在的循环。
    Jump,
}

impl Place<'_> {
    // 写到 self 时，other 的内容是否可能改变。
    fn reaches(self, other: Place<'_>) -> bool {
        match (self, other) {
            (Place::Exit | Place::Jump, _) | (_, Place::Exit | Place::Jump) => false,
            (Place::Unknown, _) | (_, Place::Unknown) => true,
            (Place::Local(x), Place::Local(y)) => x == y,
            (Place::Local(_), _) | (_, Place::Local(_)) => false,
            (Place::Host, _) | (_, Place::Host) => self == other,
            (
                Place::Borrowed { slot, exclusive },
                Place::Borrowed {
                    slot: next,
                    exclusive: apart,
                },
            ) => slot == next || !(exclusive && apart),
            (Place::Borrowed { .. }, _) | (_, Place::Borrowed { .. }) => true,
            (Place::World, _) | (_, Place::World) => true,
            (Place::Entities, Place::State(..)) | (Place::State(..), Place::Entities) => false,
            (Place::Entities, _) | (_, Place::Entities) => true,
            (Place::State(x, a), Place::State(y, b)) => {
                let settled = |ty: Option<&Ty>| ty.is_none_or(|ty| !open(ty));
                x == y && (a == b || !settled(a) || !settled(b))
            }
            (x, y) => x == y,
        }
    }
}

// 还含有类型变量，可能与别的类型相同。
fn open(ty: &Ty) -> bool {
    match ty {
        Ty::Var { .. } | Ty::Assoc { .. } => true,
        Ty::App { head, arg } => open(head) || open(arg),
        Ty::Fn(function) => {
            open(&function.result) || function.params.iter().any(|param| open(&param.ty))
        }
        _ => false,
    }
}

// 从一个值里取出的一部分。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Part<'a> {
    Item(usize, Option<String>),
    Field(&'a str),
    Inside,
    // 只看是哪个变体、有没有值，不看里面的内容。只出现在末尾。
    Shape,
    // 不是取值，而是整条语句。单独出现。
    Whole,
    // 整条语句中赋值的左侧，只看写到哪里，不看那里原来的值。单独出现。
    Target,
    // 条件列表中到这一项为止的各项条件，包括前面各项的模式。单独出现。
    Checks(usize),
    // 决定选中哪个分支的条件和模式，不含各个分支。单独出现。
    Head,
    // 安装在节点上的整组补丁。只出现在开头，后面是取用的分量。
    Patches,
    // 装在所在声明入口上的整组补丁。用法同上，附在声明的根上。
    Entry,
}

// 编译器自己引入的局部，例如循环的下标。源码不能写出这种名字，它取自哪里由引入处比较。
fn internal(slot: &str) -> bool {
    slot.contains('$') && !slot.contains('@')
}

// 选中哪个分支取决于各项条件的哪些部分，绑定的名字和 `_` 不参与。
fn tested<'a>(op: &Op) -> BTreeSet<(usize, Vec<Part<'a>>)> {
    let mut result = BTreeSet::new();
    match op {
        Op::MatchOn { patterns } => {
            for pattern in patterns {
                checked(pattern, vec![], 0, &mut result);
            }
        }
        Op::Conditions { checks } => {
            for (index, check) in checks.iter().enumerate() {
                match check {
                    Condition::Test => {
                        result.insert((index, vec![]));
                    }
                    Condition::Probe { .. } => {
                        result.insert((index, vec![Part::Shape]));
                    }
                    Condition::Present { pattern } => {
                        result.insert((index, vec![Part::Shape]));
                        checked(pattern, vec![Part::Inside], index, &mut result);
                    }
                }
            }
        }
        _ => {
            result.insert((0, vec![]));
        }
    }
    result
}

// 选择分支的节点里，排在各个分支之前的条件有几项。
fn tests(op: &Op) -> usize {
    match op {
        Op::Conditions { checks } => checks.len(),
        Op::Branch | Op::MatchOn { .. } => 1,
        _ => 0,
    }
}

// 这些节点引入名字或选择分支，自己不读写输入给出的位置。
fn scoped(op: &Op) -> bool {
    matches!(
        op,
        Op::Bind { .. }
            | Op::Alias { .. }
            | Op::Conditions { .. }
            | Op::Branch
            | Op::MatchOn { .. }
            | Op::AdvanceRow { .. }
            | Op::Block
            | Op::Loop
            | Op::WithScope { .. }
            | Op::DeferScope { .. }
    )
}

/// 被调值的一处来源。值写在别的声明里时，由调用方取来那条声明的节点，用 enter 继续。
#[derive(Clone)]
pub struct Source<'a> {
    pub node: &'a Node,
    pub outside: Option<Outside<'a>>,
    path: Vec<Part<'a>>,
    // 取到的函数会执行，不只是作为值传递。
    run: bool,
    // node 所在声明的全部节点。
    known: Rc<Vec<&'a Node>>,
}

// 模式逐项检查了被匹配值的哪些部分。
fn checked<'a>(
    pattern: &Pattern,
    at: Vec<Part<'a>>,
    input: usize,
    out: &mut BTreeSet<(usize, Vec<Part<'a>>)>,
) {
    let within = |part| [at.clone(), vec![part]].concat();
    match pattern {
        Pattern::Any | Pattern::Bind { .. } => (),
        // 可选值与空比较，只看有没有值。
        Pattern::Literal { value } if value.is_null() => {
            out.insert((input, within(Part::Shape)));
        }
        Pattern::Literal { .. } => {
            out.insert((input, at));
        }
        Pattern::Tag { name, payload } => {
            out.insert((input, within(Part::Shape)));
            for (index, item) in payload.iter().enumerate() {
                checked(
                    item,
                    within(Part::Item(index, Some(name.clone()))),
                    input,
                    out,
                );
            }
        }
        Pattern::Tuple { items } => {
            for (index, item) in items.iter().enumerate() {
                checked(item, within(Part::Item(index, None)), input, out);
            }
        }
    }
}

impl<'a> Source<'a> {
    // 取默认值的字段本身已由 outside 指明，不再算在路径里。
    fn new(node: &'a Node, outside: Option<Outside<'a>>, path: &[Part<'a>], run: bool) -> Self {
        let path = match path {
            [_, rest @ ..] if matches!(outside, Some(Outside::Default(..))) => rest.to_vec(),
            [Part::Whole | Part::Target | Part::Checks(_) | Part::Head] => vec![],
            [Part::Patches | Part::Entry, rest @ ..] => rest.to_vec(),
            _ if matches!(outside, Some(Outside::Argument(..) | Outside::Function(_))) => vec![],
            path => path.to_vec(),
        };
        Self {
            node,
            outside,
            path,
            run,
            known: Rc::default(),
        }
    }

    /// node 所在声明的全部节点，用来查找它的输入。
    pub fn known(&self) -> &[&'a Node] {
        &self.known
    }

    /// 结果是记录时，有没有取用这个字段。
    pub fn takes(&self, name: &str) -> bool {
        !matches!(self.path.first(), Some(Part::Field(field)) if *field != name)
    }

    /// 同一条声明的同一个分量只需进入一次。
    pub fn key(&self) -> impl Ord + use<'a> {
        (self.outside.clone(), self.path.clone(), self.run)
    }

    /// 取用的是节点结果中元组的哪一项，由外到内。走到字段、变体或容器为止。默认值的路径从
    /// 那个字段的值算起，与节点的结果无关。
    pub fn items(&self) -> impl Iterator<Item = usize> {
        let whole = matches!(self.outside, Some(Outside::Default(..)));
        let path = self.path.iter().filter(move |_| !whole);
        path.map_while(|part| match part {
            Part::Item(index, None) => Some(*index),
            _ => None,
        })
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outside<'a> {
    /// 常量的值或状态的初值。
    Value(&'a Id),
    /// 没有写出的字段取默认值。
    Default(&'a Id, &'a str),
    /// 用到整条记录，除已写出的以外，各个字段都取默认值。
    Defaults(&'a Id, &'a [String]),
    /// 安装在节点上的补丁，从条件和补丁体开始。
    Patch(&'a Id, Vec<&'a str>),
    /// 省略的实参，依次为被调函数、形参和表达式。
    Argument(&'a Id, &'a str, &'a str),
    /// 当场调用或交给被调函数的匿名函数。
    Function(&'a Id),
}

impl<'a> Outside<'a> {
    // 是否为同一处。表达式的编号由两份语法各自分配，不参与比较。
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Patch(x, a), Self::Patch(y, b)) => x == y && a.len() == b.len(),
            (Self::Argument(x, a, _), Self::Argument(y, b, _)) => x == y && a == b,
            (Self::Function(_), Self::Function(_)) => true,
            _ => self == other,
        }
    }

    // 是否在宿主里执行，不只是取它的值。
    fn runs(&self) -> bool {
        matches!(
            self,
            Self::Patch(..) | Self::Argument(..) | Self::Function(_)
        )
    }
}

// 进入另一条声明时的各个根和取用的分量，以及其中有没有写入或提前离开。
struct Begin<'a> {
    roots: Vec<(&'a str, Vec<Part<'a>>)>,
    acts: bool,
}

fn same_patches(x: &[&Installed<'_>], y: &[&Installed<'_>]) -> bool {
    let advice = |patches: &[&Installed<'_>]| {
        let advice = patches.iter().map(|patch| patch.advice.clone());
        advice.collect::<Vec<_>>()
    };
    advice(x) == advice(y)
}

// 由哪个节点读取，以及它的前几个输入在读取之前算完。done 表示整个节点已执行完或提前离开。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Moment<'a> {
    at: &'a str,
    inputs: usize,
    done: bool,
}

// 从一个节点往回走的一步。
struct Next<'a> {
    edge: Option<&'a Edge>,
    child: &'a str,
    // 在外面第几层声明里。
    outer: usize,
    // 所在的各层分支。
    arms: Vec<usize>,
    // 写在哪个形参的默认值里。只有省略这个实参时才会执行。
    param: Option<&'a str>,
    path: Vec<Part<'a>>,
    // 位置在这个节点执行时才读取，不是在算出位置时。
    moment: Option<Moment<'a>>,
    // 取到的函数会在这里执行，不只是作为值传递。
    run: bool,
}

// 调用上的补丁包住算完输入之后的调用。next 上的补丁包住整个表达式，不在此列。
fn calls(node: &Node) -> bool {
    matches!(
        node.op,
        Op::Apply { .. } | Op::CallFn | Op::Start { .. } | Op::Schedule { .. }
    )
}

// 不沿着值追踪，而是比较节点的 part。
fn whole<'a>(child: &'a str, part: Part<'a>) -> Next<'a> {
    Next {
        edge: None,
        child,
        outer: 0,
        arms: vec![],
        param: None,
        path: vec![part],
        moment: None,
        run: false,
    }
}

impl<'a> Calls<'a> {
    pub fn new(nodes: impl IntoIterator<Item = &'a Node>) -> Self {
        let mut result = Self {
            nodes: BTreeMap::new(),
            bindings: BTreeMap::new(),
            patterns: BTreeMap::new(),
            captures: BTreeMap::new(),
            parent: None,
            outer: None,
            shadowed: BTreeSet::new(),
            params: &[],
            defaults: vec![],
            reach: BTreeMap::new(),
            guard: None,
            direct: false,
            writable_uses: BTreeSet::new(),
            repeated: false,
            order: OnceCell::new(),
            known: OnceCell::new(),
        };
        let mut names = BTreeSet::new();
        let mut register = |slot: &'a str| {
            let name = name_of_slot(slot);
            if !names.insert(name) {
                result.shadowed.insert(name);
            }
        };
        for node in nodes {
            let earlier = result.nodes.insert(node.key.as_str(), node);
            result.repeated |= earlier.is_some();
            if let Op::LocalPos { slot } = &node.op
                && node.access == Access::Write
            {
                result.writable_uses.insert(slot);
            }
            if let Op::Bind { slot } | Op::Alias { slot } = &node.op {
                register(&slot.key);
                result.bindings.insert(&slot.key, (node, slot));
                continue;
            }
            let (kind, paths) = match &node.op {
                Op::MatchOn { .. } => ("match", bindings::pattern_keys(node)),
                Op::Conditions { .. } => {
                    for (index, slot) in bindings::slots(node) {
                        if let Some(input) = node.edges.get(index) {
                            register(&slot.key);
                            result.patterns.insert(
                                &slot.key,
                                PatternInput {
                                    key: &node.key,
                                    kind: "probe",
                                    index,
                                    path: vec![],
                                    input,
                                },
                            );
                        }
                    }
                    ("present", bindings::pattern_keys(node))
                }
                Op::AdvanceRow { pattern, .. } => (
                    "row",
                    bindings::pattern_paths(std::iter::once((0, pattern))),
                ),
                _ => continue,
            };
            for (mut path, slot) in paths {
                let index = path.remove(0).0;
                let edge = if matches!(node.op, Op::Conditions { .. }) {
                    index
                } else {
                    0
                };
                if let Some(input) = node.edges.get(edge) {
                    register(slot);
                    result.patterns.insert(
                        slot,
                        PatternInput {
                            key: &node.key,
                            kind,
                            index,
                            path,
                            input,
                        },
                    );
                }
            }
        }
        result
    }

    // capture0 等只是闭包内部的参数位置。逐层回到 MakeFn 传给该位置
    // 的词法绑定。外层可有同名的节点或槽，每层各自建立索引。nodes 给出外层的节点。
    pub fn with_captures(
        mut self,
        module: &'a Artifact,
        owner: &Id,
        nodes: impl Fn(&Id) -> Vec<&'a Node>,
    ) -> Option<Self> {
        let (mut inner, mut owner) = (&mut self, owner);
        while let Some(parent) = owner.derivation() {
            let decl = module.decls.iter().find(|d| &d.id == owner)?;
            let named = || {
                let mut scopes = super::all_nodes(module).map(|(id, _)| id);
                scopes.find(|id| **id == *parent.owner)
            };
            let holder = super::enclosing(module, owner).or_else(named);
            // 没有捕获也要连到外层，那里的语句可以在调用之前改写状态。
            if decl.api.captures.is_empty() && holder.is_none() {
                break;
            }
            let holder = holder?;
            inner.parent = Some(holder);
            let outer = Self::new(nodes(holder));
            let maker = outer
                .nodes
                .values()
                .find(|n| matches!(&n.op,Op::MakeFn{target} if target==owner));
            if !decl.api.captures.is_empty() {
                let maker = maker?;
                if maker.edges.len() != decl.api.captures.len() {
                    return None;
                }
                for (slot, input) in decl.api.captures.iter().zip(&maker.edges) {
                    inner.captures.insert(&slot.key, input);
                }
            }
            inner = inner.outer.insert(Box::new(outer));
            owner = holder;
        }
        Some(self)
    }

    /// 链接器保证参与链接的键各不相同。没有链接的代码里，作者的标签可以和自动编的键相同，这时
    /// 分不清引用的是哪一个，节点之间还可能连成环，不能追踪。
    pub fn ambiguous(&self) -> bool {
        self.repeated || self.outer.as_ref().is_some_and(|outer| outer.ambiguous())
    }

    /// 选中的调用就在这条声明里，不是从别处进入。省略的形参取写在这里的默认值。
    pub fn directly(mut self) -> Self {
        let mut level = Some(&mut self);
        while let Some(calls) = level {
            calls.direct = true;
            level = calls.outer.as_deref_mut();
        }
        self
    }

    /// 逐层给出声明的形参和各节点链接后的效果。没有给出的形参按借入的位置处理。
    pub fn with_context(mut self, owner: &Id, find: impl Fn(&Id) -> Context<'a>) -> Self {
        let mut level = Some((&mut self, owner));
        while let Some((calls, owner)) = level {
            let context = find(owner);
            (calls.params, calls.reach) = (context.params, context.reach);
            (calls.defaults, calls.guard) = (context.defaults, context.guard);
            level = calls.outer.as_deref_mut().zip(calls.parent);
        }
        self
    }

    pub fn same_source(&self, after: &Calls<'_>, a: &Node, b: &Node) -> bool {
        self.same(after, a, b, |x, y| x.op == y.op)
    }

    pub(super) fn same(
        &self,
        after: &Calls<'_>,
        a: &Node,
        b: &Node,
        aligned: impl Fn(&Node, &Node) -> bool,
    ) -> bool {
        let (Some(left), Some(right)) = (a.edges.first(), b.edges.first()) else {
            return false;
        };
        let mut pending = vec![(self, after, left, right, 0)];
        let mut seen = BTreeSet::new();
        while let Some((before, after, left, right, depth)) = pending.pop() {
            if left.r#use != right.r#use {
                return false;
            }
            if !seen.insert((depth, &left.child, &right.child)) {
                continue;
            }
            let (Some(a), Some(b)) = (
                before.nodes.get(left.child.as_str()),
                after.nodes.get(right.child.as_str()),
            ) else {
                return false;
            };
            if a.ty != b.ty
                || a.access != b.access
                || a.tick != b.tick
                || a.edges.len() != b.edges.len()
            {
                return false;
            }
            let mut pair = |x, y| pending.push((before, after, x, y, depth));
            for (x, y) in a.edges.iter().zip(&b.edges) {
                pair(x, y);
            }
            let matches = || {
                if depth == 0 {
                    aligned(a, b)
                } else {
                    a.op == b.op
                }
            };
            let (l, r) = match (&a.op, &b.op) {
                (Op::Local { slot: l }, Op::Local { slot: r })
                | (Op::LocalPos { slot: l }, Op::LocalPos { slot: r }) => (l, r),
                _ if matches() => continue,
                _ => return false,
            };
            match (
                before.captures.get(l.as_str()),
                after.captures.get(r.as_str()),
            ) {
                (Some(&x), Some(&y)) => {
                    let (Some(old), Some(new)) = (before.outer.as_deref(), after.outer.as_deref())
                    else {
                        return false;
                    };
                    pending.push((old, new, x, y, depth + 1));
                    continue;
                }
                (None, None) => (),
                _ => return false,
            }
            let name = name_of_slot(l);
            if name != name_of_slot(r)
                || (l != r && (before.shadowed.contains(name) || after.shadowed.contains(name)))
            {
                return false;
            }
            match (
                before.bindings.get(l.as_str()),
                after.bindings.get(r.as_str()),
            ) {
                (Some((old, x)), Some((new, y))) => {
                    if x.ty != y.ty
                        || x.mode != y.mode
                        || std::mem::discriminant(&old.op) != std::mem::discriminant(&new.op)
                        || old.edges.len() != 2
                        || new.edges.len() != 2
                    {
                        return false;
                    }
                    pair(&old.edges[0], &new.edges[0]);
                    // 可写局部在调用前还可能重新赋值。不能仅凭相同初值自动对应。
                    if x.mode == Mode::Inout
                        && (before.writable_uses.contains(l.as_str())
                            || after.writable_uses.contains(r.as_str()))
                    {
                        pair(&old.edges[1], &new.edges[1]);
                    }
                }
                (None, None) => match (
                    before.patterns.get(l.as_str()),
                    after.patterns.get(r.as_str()),
                ) {
                    (Some(x), Some(y))
                        if x.kind == y.kind && x.index == y.index && x.path == y.path =>
                    {
                        pair(x.input, y.input);
                    }
                    (None, None) if matches() => (),
                    _ => return false,
                },
                _ => return false,
            }
        }
        true
    }

    /// 两份语法各自编号时，间接调用的被调值是否取自同一处。只比较实际取用的分量和读取之前
    /// 的写入。由调用方按原文判断两个节点和两个局部变量槽是否为同一处。值写在别的声明里时
    /// 成对返回，由调用方取来那条声明的节点，用 same_inside 继续比较。
    pub fn same_source_with(
        &self,
        after: &Calls<'a>,
        a: &'a Node,
        b: &'a Node,
        aligned: impl Fn(&Node, &Node) -> bool,
        slots: impl Fn(&str, &str) -> bool,
    ) -> Option<Vec<[Source<'a>; 2]>> {
        let (left, right) = (a.edges.first()?, b.edges.first()?);
        let start = (left.child.as_str(), right.child.as_str(), vec![]);
        if left.r#use != right.r#use {
            return None;
        }
        self.same_from(after, vec![start], false, aligned, slots)
    }

    /// 比较另一条声明中两侧来源取用的分量。
    pub fn same_inside(
        &self,
        after: &Calls<'a>,
        [source, other]: [&Source<'a>; 2],
        aligned: impl Fn(&Node, &Node) -> bool,
        slots: impl Fn(&str, &str) -> bool,
    ) -> Option<Vec<[Source<'a>; 2]>> {
        let (left, right) = (self.begin(source), after.begin(other));
        let (entry, next) = (self.entry(source), after.entry(other));
        if left.roots.len() != right.roots.len() || !same_patches(&entry, &next) {
            return None;
        }
        let acts = left.acts || right.acts;
        let pairs = left.roots.into_iter().zip(right.roots);
        let start = pairs.map(|((left, path), (right, _))| {
            let path = if acts { vec![Part::Whole] } else { path };
            (left, right, path)
        });
        let executes = |entry: &[&Installed<'_>]| entry.iter().any(|patch| patch.executes);
        let run = source.run || other.run || executes(&entry) || executes(&next);
        let mut outside = self.same_from(after, start.collect(), run, aligned, slots)?;
        let (path, to) = (
            self.layered("$entry", &source.path),
            after.layered("$entry", &other.path),
        );
        for (x, y) in entry.into_iter().zip(next) {
            if let (Some(x), Some(y)) = (x.outside(), y.outside()) {
                outside.push([
                    Source::new(source.node, Some(x), &path, run),
                    Source::new(other.node, Some(y), &to, run),
                ]);
            }
        }
        Some(outside)
    }

    // 从哪些根开始，各取用哪个分量。在宿主里执行的代码若会写入或提前离开，要看全部语句。
    fn begin(&self, source: &Source<'a>) -> Begin<'a> {
        let value = self.widened("$entry", &source.path);
        let roots = match &source.outside {
            // 条件要看整个值，补丁体的值代替选中的值。
            Some(Outside::Patch(_, roots)) => {
                let path = |root| match self.guard == Some(root) {
                    true => vec![],
                    false => value.clone(),
                };
                roots.iter().map(|root| (*root, path(*root))).collect()
            }
            Some(Outside::Argument(.., root)) => vec![(*root, vec![])],
            _ => {
                let roots = self.roots().into_iter();
                roots.map(|root| (root, value.clone())).collect::<Vec<_>>()
            }
        };
        let runs = source.outside.as_ref().is_some_and(Outside::runs);
        let acts = runs && roots.iter().any(|(root, _)| self.acts(root));
        Begin { roots, acts }
    }

    // 节点里面有没有写入、提前返回或跳转。
    fn acts(&self, name: &str) -> bool {
        let step = self.order().get(name);
        step.is_some_and(|step| !step.writes.is_empty())
    }

    // 装在声明入口上的补丁。省略的实参写在函数的声明里，但不经过函数的入口。
    fn entry(&self, source: &Source<'a>) -> Vec<&Installed<'a>> {
        match &source.outside {
            Some(Outside::Argument(..)) => vec![],
            _ => self.installed("$entry", &[]),
        }
    }

    // 补丁可以改变节点的值，改变之后的分量与原来的不再对应，要看整个值。
    fn widened(&self, name: &str, path: &[Part<'a>]) -> Vec<Part<'a>> {
        let value = !matches!(
            path,
            [Part::Whole | Part::Target | Part::Checks(_) | Part::Head]
                | [Part::Patches | Part::Entry, ..]
        );
        if value && !self.installed(name, &[]).iter().all(|patch| patch.keeps()) {
            return vec![];
        }
        path.to_vec()
    }

    // 各个补丁体的值取用哪个分量。几层补丁都改变值时，外层可以取里层的任何分量。
    fn layered(&self, name: &str, path: &[Part<'a>]) -> Vec<Part<'a>> {
        let installed = self.installed(name, &[]).into_iter();
        if installed.filter(|patch| !patch.keeps()).count() > 1 {
            return vec![];
        }
        path.to_vec()
    }

    fn same_from(
        &self,
        after: &Calls<'a>,
        start: Vec<(&'a str, &'a str, Vec<Part<'a>>)>,
        run: bool,
        aligned: impl Fn(&Node, &Node) -> bool,
        slots: impl Fn(&str, &str) -> bool,
    ) -> Option<Vec<[Source<'a>; 2]>> {
        let mut outside = vec![];
        let mut pending = start
            .into_iter()
            .map(|(left, right, path)| (self, after, left, right, 0, path, None, None, run))
            .collect::<Vec<_>>();
        let mut seen = BTreeSet::new();
        while let Some((before, after, left, right, depth, path, at, to, run)) = pending.pop() {
            if !seen.insert((depth, left, right, path.clone(), at, to, run)) {
                continue;
            }
            let (Some(&a), Some(&b)) = (before.nodes.get(left), after.nodes.get(right)) else {
                return None;
            };
            if !same_patches(
                &before.installed(left, &path),
                &after.installed(right, &path),
            ) {
                return None;
            }
            // 只要有一侧的补丁会调用函数，两侧都按会执行比较。
            let run = run || before.executes(left, &path) || after.executes(right, &path);
            let (x, from) = before.back(a, &path, at, run);
            let (y, origin) = after.back(b, &path, to, run);
            let path = before.widened(left, &path);
            // 只看补丁时，节点自己的类型可以不同。
            let patches = matches!(path[..], [Part::Patches | Part::Entry, ..]);
            if !patches && (a.ty != b.ty || a.access != b.access || a.tick != b.tick) {
                return None;
            }
            let same = match (&a.op, &b.op) {
                _ if patches => true,
                (Op::Local { slot: l }, Op::Local { slot: r })
                | (Op::LocalPos { slot: l }, Op::LocalPos { slot: r }) => {
                    let (l, r) = (l.as_str(), r.as_str());
                    if before.captures.contains_key(l) || after.captures.contains_key(r) {
                        before.captures.contains_key(l) && after.captures.contains_key(r)
                    } else {
                        let name = name_of_slot(l);
                        name == name_of_slot(r)
                            && (slots(l, r)
                                || internal(l) && internal(r)
                                || !before.shadowed.contains(name)
                                    && !after.shadowed.contains(name))
                            && match (before.bindings.get(l), after.bindings.get(r)) {
                                (Some((old, x)), Some((new, y))) => {
                                    x.ty == y.ty
                                        && x.mode == y.mode
                                        && std::mem::discriminant(&old.op)
                                            == std::mem::discriminant(&new.op)
                                }
                                (None, None) => {
                                    match (before.patterns.get(l), after.patterns.get(r)) {
                                        (Some(x), Some(y)) => {
                                            x.kind == y.kind
                                                && x.index == y.index
                                                && x.path == y.path
                                        }
                                        (None, None) => aligned(a, b),
                                        _ => false,
                                    }
                                }
                                _ => false,
                            }
                    }
                }
                (Op::Conditions { .. }, Op::Conditions { .. })
                    if let [Part::Checks(last)] = path[..] =>
                {
                    let gates = |node: &Node| {
                        let mut node = node.clone();
                        if let Op::Conditions { checks } = &mut node.op {
                            checks.truncate(last);
                        }
                        node
                    };
                    aligned(&gates(a), &gates(b))
                }
                // 其余分量和前面的语句与取到的值无关。
                (Op::Construct { form: x, names: m }, Op::Construct { form: y, names: n })
                    if !matches!(path[..], [] | [Part::Whole]) =>
                {
                    x == y && (x == "record" || m == n)
                }
                (Op::Block, Op::Block) | (Op::Mark { .. }, Op::Mark { .. }) => true,
                (Op::Bind { .. }, Op::Bind { .. }) | (Op::Alias { .. }, Op::Alias { .. })
                    if path != [Part::Whole] =>
                {
                    true
                }
                _ => aligned(a, b),
            };
            if !same || x.len() != y.len() || from.len() != origin.len() {
                return None;
            }
            for (x, y) in from.into_iter().zip(origin) {
                let same = |x: &Outside, y: &Outside| x.same(y);
                if x.path != y.path
                    || x.run != y.run
                    || !x
                        .outside
                        .as_ref()
                        .zip(y.outside.as_ref())
                        .is_some_and(|(x, y)| same(x, y))
                {
                    return None;
                }
                outside.push([x, y]);
            }
            for (x, y) in x.into_iter().zip(y) {
                if x.outer != y.outer
                    || x.path != y.path
                    || x.arms != y.arms
                    || x.param != y.param
                    || x.run != y.run
                    || x.edge.map(|e| &e.r#use) != y.edge.map(|e| &e.r#use)
                {
                    return None;
                }
                let (old, new) = (before.level(x.outer)?, after.level(y.outer)?);
                let depth = depth + x.outer;
                // 两侧的分量名相同，留用左侧的一份。
                pending.push((
                    old, new, x.child, y.child, depth, x.path, x.moment, y.moment, x.run,
                ));
            }
        }
        Some(outside)
    }

    /// 间接调用的被调值取自哪些计算。沿局部变量、模式和捕获回到引入处，只跟随实际取用的
    /// 分量。看不出取自哪里时，把该处的全部输入都算上。可写的位置还算上引入之后、读取之前
    /// 可能写到那里的语句，宁可多请作者确认一次。
    pub fn sources(&self, call: &'a Node) -> Vec<Source<'a>> {
        let callee = call.edges.first().map(|edge| (edge.child.as_str(), vec![]));
        self.trace(callee.into_iter().collect(), false)
    }

    /// 从另一条声明的值继续追踪 source 取用的分量。
    pub fn enter(&self, source: &Source<'a>) -> Vec<Source<'a>> {
        let begin = self.begin(source);
        let path = |path| {
            if begin.acts { vec![Part::Whole] } else { path }
        };
        let roots = begin.roots.into_iter();
        let roots = roots.map(|(name, value)| (name, path(value)));
        let entry = self.entry(source);
        let run = source.run || entry.iter().any(|patch| patch.executes);
        let mut result = self.trace(roots.collect(), run);
        let entry = entry.into_iter().filter_map(Installed::outside);
        let path = self.layered("$entry", &source.path);
        result.extend(entry.map(|patch| Source::new(source.node, Some(patch), &path, run)));
        result
    }

    // 外面第几层声明，0 为自己。
    fn level(&self, count: usize) -> Option<&Self> {
        (0..count).try_fold(self, |calls, _| calls.outer.as_deref())
    }

    fn roots(&self) -> Vec<&'a str> {
        let steps = self.order().iter();
        let roots = steps.filter(|(_, step)| step.parent.is_none());
        roots.map(|(name, _)| *name).collect()
    }

    fn trace(&self, start: Vec<(&'a str, Vec<Part<'a>>)>, run: bool) -> Vec<Source<'a>> {
        let mut result = vec![];
        let mut pending = start
            .into_iter()
            .map(|(name, path)| (self, name, 0, path, None, run))
            .collect::<Vec<_>>();
        let mut seen = BTreeSet::new();
        while let Some((calls, name, depth, path, moment, run)) = pending.pop() {
            if !seen.insert((depth, name, path.clone(), moment, run)) {
                continue;
            }
            let Some(&node) = calls.nodes.get(name) else {
                continue;
            };
            let (next, outside) = calls.back(node, &path, moment, run);
            let from = result.len();
            if outside.is_empty() {
                result.push(Source::new(node, None, &path, run));
            }
            result.extend(outside);
            let known = calls.known.get_or_init(|| Rc::new(calls.nodes.values().copied().collect()));
            result[from..].iter_mut().for_each(|source| source.known = known.clone());
            for next in next {
                if let Some(outer) = calls.level(next.outer) {
                    let (path, run) = (next.path, next.run);
                    pending.push((
                        outer,
                        next.child,
                        depth + next.outer,
                        path,
                        next.moment,
                        run,
                    ));
                }
            }
        }
        result
    }

    // node 的 path 分量取自哪些节点，以及是否取自别的声明。
    fn back(
        &self,
        node: &'a Node,
        path: &[Part<'a>],
        moment: Option<Moment<'a>>,
        run: bool,
    ) -> (Vec<Next<'a>>, Vec<Source<'a>>) {
        // 交给被调函数或补丁的值，以及当场调用的函数，取到匿名函数时要看它的函数体。
        let run = run || self.executes(&node.key, path);
        let (mut result, code) = self.step(node, path, moment, run);
        let run = run || calls(node) || matches!(node.op, Op::Arguments { .. } | Op::Next { .. });
        result.iter_mut().for_each(|next| next.run = run);
        (result, code)
    }

    fn step(
        &self,
        node: &'a Node,
        path: &[Part<'a>],
        moment: Option<Moment<'a>>,
        run: bool,
    ) -> (Vec<Next<'a>>, Vec<Source<'a>>) {
        let selected = &self.layered(&node.key, path)[..];
        let path = &self.widened(&node.key, path)[..];
        let whole = path == [Part::Whole];
        let own = Moment {
            at: &node.key,
            inputs: usize::MAX,
            done: false,
        };
        let at = moment.unwrap_or(own);
        // 整条语句中读到的局部仍按它的值比较。
        let value = if whole { &[] } else { path };
        let mut result = vec![];
        let patches = matches!(path, [Part::Patches | Part::Entry, ..]);
        if !patches && !matches!(path, [Part::Target | Part::Checks(_) | Part::Head]) {
            let own = self.reach.get(node.key.as_str()).map(|reach| reach.own);
            let calls = own.into_iter().flat_map(Effect::reads);
            for place in self.reads(node).into_iter().chain(calls) {
                result.extend(self.changes(place, None, at));
            }
        }
        let mut code = vec![];
        let entry = matches!(path, [Part::Entry, ..]);
        let binds = matches!(node.op, Op::Bind { .. } | Op::Alias { .. }) && !entry;
        let installed = self.installed(&node.key, path);
        for installed in &installed {
            // before 包住整条语句时先于语句执行，调用上的在算完实参之后执行。其余的把语句里面的
            // 写入都算上。引入语句上的补丁只包住初值，入口上的在整个声明体之后。
            let inputs = match installed.first() && !calls(node) {
                true => 0,
                false if binds => 1,
                false => usize::MAX,
            };
            let at = Moment {
                inputs,
                done: entry && inputs > 0,
                ..own
            };
            for place in installed.effect.reads() {
                result.extend(self.changes(place, None, at));
            }
            for capture in &installed.patch.api.captures {
                result.extend(self.local(&capture.key, &[], at));
            }
            let outside = installed.outside();
            code.extend(outside.map(|outside| Source::new(node, Some(outside), selected, run)));
        }
        // 单独比较一组补丁时，补丁可能用到选中的值。引入语句没有值。
        if patches && !binds && !installed.iter().all(|patch| patch.first()) {
            let step = &self.order()[node.key.as_str()];
            let exits = step.writes.contains(&Place::Exit);
            result.push(Next {
                path: if exits { vec![Part::Whole] } else { vec![] },
                ..self::whole(&node.key, Part::Whole)
            });
        }
        if patches {
            return (result, code);
        }
        if let Some(reach) = self.reach.get(node.key.as_str()) {
            let defaults = reach.defaults.iter().cloned();
            code.extend(defaults.map(|outside| Source::new(node, Some(outside), path, true)));
        }
        let mut outside = None;
        let mut follow = |edge: Option<&'a Edge>, path, moment| {
            result.extend(edge.map(|edge| Next {
                edge: Some(edge),
                child: &edge.child,
                outer: 0,
                arms: vec![],
                param: None,
                path,
                moment,
                run: false,
            }));
        };
        let first = node.edges.first();
        let within = |part| {
            std::iter::once(part)
                .chain(path.iter().cloned())
                .collect::<Vec<_>>()
        };
        let rest = || path[1..].to_vec();
        // 输入给出的位置由这个节点读取，引入名字和选择分支的节点除外。
        let reads = !scoped(&node.op);
        let when = |edge: &'a Edge| (reads && self.position(edge)).then_some(at);
        let mut every = |path: &[Part<'a>]| {
            node.edges
                .iter()
                .for_each(|edge| follow(Some(edge), path.to_vec(), when(edge)))
        };
        match &node.op {
            _ if let [Part::Checks(last)] = path => {
                for edge in node.edges.iter().take(last + 1) {
                    follow(Some(edge), vec![Part::Whole], None);
                }
            }
            _ if path == [Part::Head] => {
                let mut installed = self.installed(&node.key, &[]).into_iter();
                let whole_input = installed.any(|patch| patch.adds_arm());
                let input = whole_input.then_some((0, vec![]));
                let parts = input.into_iter().chain(tested(&node.op));
                // 条件自己会写入或提前返回时要看整个条件，写在第几项也要相同。
                let edges = node.edges.iter().enumerate().take(tests(&node.op));
                let edges = edges.filter(|(_, edge)| self.acts(&edge.child));
                let parts = parts.chain(edges.map(|(index, _)| (index, vec![Part::Whole])));
                result.extend(parts.filter_map(|(index, path)| {
                    let edge = node.edges.get(index)?;
                    Some(Next {
                        edge: Some(edge),
                        arms: vec![index],
                        path,
                        ..self::whole(&edge.child, Part::Whole)
                    })
                }));
            }
            // 别名要看它指向哪里，其余的局部变量和状态由名字确定。
            Op::Local { slot } | Op::LocalPos { slot } if path == [Part::Target] => {
                follow(self.referent(slot), path.to_vec(), None);
            }
            Op::Resource { .. } if path == [Part::Target] => (),
            _ if path == [Part::Target] => {
                for edge in &node.edges {
                    let part = if self.position(edge) {
                        Part::Target
                    } else {
                        Part::Whole
                    };
                    follow(Some(edge), vec![part], None);
                }
            }
            Op::Store if whole => {
                follow(first, vec![Part::Target], None);
                follow(node.edges.get(1), vec![Part::Whole], None);
            }
            Op::Local { slot } | Op::LocalPos { slot } => {
                result.extend(self.local(slot, value, at));
            }
            Op::MakeFn { target } if run && target.derivation().is_some() => {
                every(&[]);
                outside = Some(Outside::Function(target));
            }
            Op::Constant { id } => outside = Some(Outside::Value(id)),
            Op::Resource { id, .. } => {
                every(&[]);
                outside = Some(Outside::Value(id));
            }
            Op::Construct { form, names } if form == "record" && value.is_empty() => {
                every(path);
                if let Ty::Named { id } = &node.ty {
                    outside = Some(Outside::Defaults(id, names));
                }
            }
            _ if whole => every(path),
            Op::Field { name } => follow(first, within(Part::Field(name)), first.and_then(when)),
            Op::Inside => follow(first, within(Part::Inside), first.and_then(when)),
            Op::Load | Op::Mark { .. } if node.edges.len() == 1 => {
                follow(first, path.to_vec(), first.and_then(when))
            }
            // 语句的值是最后一项。前面引入的局部用到时再回来找。
            Op::Block | Op::Bind { .. } | Op::Alias { .. } => {
                follow(node.edges.last(), path.to_vec(), None)
            }
            // 选中哪个分支只取决于条件和模式检查到的部分，绑定的名字和 `_` 不参与。
            Op::Branch | Op::MatchOn { .. } | Op::Conditions { .. } => {
                let count = tests(&node.op);
                // 新增的分支还可以检查和使用匹配输入的任何部分。
                let mut installed = self.installed(&node.key, &[]).into_iter();
                if installed.any(|patch| patch.adds_arm()) {
                    follow(first, vec![], None);
                }
                for (index, path) in tested(&node.op) {
                    follow(node.edges.get(index), path, None);
                }
                for edge in node.edges.iter().skip(count) {
                    follow(Some(edge), path.to_vec(), None);
                }
            }
            Op::Lift => match path.first() {
                Some(Part::Shape) => (),
                Some(Part::Inside) => follow(first, rest(), None),
                Some(Part::Item(0, Some(tag))) if tag == "some" => follow(first, rest(), None),
                _ => every(&[]),
            },
            Op::Construct { form, names } => match (form.as_str(), path.first()) {
                (_, Some(Part::Shape)) => (),
                ("tuple", Some(Part::Item(index, None))) if *index < node.edges.len() => {
                    follow(node.edges.get(*index), rest(), None);
                }
                // 别的变体到不了这个分支。
                ("variant", Some(Part::Item(index, Some(tag)))) => {
                    if names.first().is_some_and(|name| name == tag) {
                        follow(node.edges.get(*index), rest(), None);
                    }
                }
                ("record", Some(Part::Field(field))) => {
                    match (names.iter().position(|name| name == field), &node.ty) {
                        (Some(index), _) => follow(node.edges.get(index), rest(), None),
                        (None, Ty::Named { id }) => outside = Some(Outside::Default(id, *field)),
                        _ => every(&[]),
                    }
                }
                _ => every(&[]),
            },
            _ => every(&[]),
        }
        code.extend(outside.map(|outside| Source::new(node, Some(outside), path, run)));
        (result, code)
    }

    // 局部变量 slot 的 value 分量在 at 处取自哪些节点。
    fn local(&self, slot: &'a str, value: &[Part<'a>], at: Moment<'a>) -> Vec<Next<'a>> {
        let next = |edge: &'a Edge, path, moment| Next {
            edge: Some(edge),
            child: &edge.child,
            outer: 0,
            arms: vec![],
            param: None,
            path,
            moment,
            run: false,
        };
        // 引入语句上的补丁可以改变初值。
        let patches = |bind: &'a str| Next {
            path: [&[Part::Patches], value].concat(),
            ..whole(bind, Part::Patches)
        };
        if let Some(edge) = self.referent(slot) {
            // 读到的是读取时的值，不是引入别名时的值。
            let row = self.patterns.get(slot).is_some_and(|x| x.kind == "row");
            let bind = self.bindings.get(slot).map(|(bind, _)| bind.key.as_str());
            let mut result = Vec::from_iter(bind.map(patches));
            let value = match bind {
                _ if row => vec![],
                Some(bind) => self.widened(bind, value),
                None => value.to_vec(),
            };
            result.push(next(edge, value, Some(at)));
            return result;
        }
        if let Some(&input) = self.captures.get(slot) {
            let mut captured = next(input, value.to_vec(), None);
            captured.outer = 1;
            return vec![captured];
        }
        let place = self.variable(slot);
        if let Some((bind, _)) = self.bindings.get(slot) {
            let mut result = self.changes(place, Some(&bind.key), at);
            result.push(patches(&bind.key));
            let init = bind.edges.first();
            let value = self.widened(&bind.key, value);
            result.extend(init.map(|edge| next(edge, value, None)));
            return result;
        }
        let Some(pattern) = self.patterns.get(slot) else {
            let mut result = self.changes(place, None, at);
            // 调用处省略这个实参时取默认值。
            let default = self.default(slot).into_iter();
            result.extend(default.map(|root| Next {
                path: value.to_vec(),
                ..whole(root, Part::Whole)
            }));
            return result;
        };
        let mut steps = vec![];
        if pattern.kind == "present" {
            steps.push(Part::Inside);
        }
        let path = pattern.path.iter();
        steps.extend(path.map(|(index, tag)| Part::Item(*index, tag.clone())));
        steps.extend_from_slice(value);
        let mut result = self.changes(place, Some(pattern.key), at);
        result.push(next(pattern.input, steps, None));
        result
    }

    // place 从引入到读取之间，可能写到那里的各条语句，按执行次序排列。写入可以经由别名、
    // 可写参数和各种分支，这里不分析写入的内容和是否执行，只要求这些语句都相同。读取和写入
    // 在同一个循环里时是整个循环。
    fn changes(
        &self,
        place: Place<'a>,
        binder: Option<&'a str>,
        Moment { at, inputs, done }: Moment<'a>,
    ) -> Vec<Next<'a>> {
        let order = self.order();
        let written = |name: &str| {
            let step = order.get(name);
            step.is_some_and(|step| step.writes.iter().any(|write| write.reaches(place)))
        };
        let statements = |edges: &mut dyn Iterator<Item = &'a Edge>| {
            edges
                .filter(|edge| written(&edge.child))
                .map(|edge| whole(&edge.child, self.extent(&edge.child, place)))
                .collect::<Vec<_>>()
        };
        // 算出位置之后，读取它的操作还要先算完其余输入。装有补丁时，补丁可能在输入算到一半时读取，
        // 其中有写入就比较整条语句，并单独标出，不与语句之前的写入相混。
        let patched = !self.installed(at, &[]).is_empty();
        let mut result = match self.nodes.get(at) {
            _ if done => self.writers(at, place, &[]),
            Some(reader) => {
                let inner = statements(&mut reader.edges.iter().take(inputs));
                match patched && inputs == usize::MAX && !inner.is_empty() {
                    true => vec![whole(at, Part::Whole)],
                    false => inner,
                }
            }
            None => vec![],
        };
        if done || patched {
            for next in &mut result {
                next.arms.insert(0, usize::MAX);
            }
        }
        let mut name = at;
        while let Some((parent, index)) = order.get(name).and_then(|step| step.parent) {
            name = &parent.key;
            // 引入语句上的补丁只包住初值，读取在后面时已经执行完。
            let after = matches!(parent.op, Op::Bind { .. } | Op::Alias { .. }) && index > 0;
            // 调用上的补丁在算完输入之后才执行。
            let installed = if calls(parent) {
                vec![]
            } else {
                self.installed(name, &[])
            };
            // 补丁可能多次进入下游，前一次的写入会影响后一次的读取。
            let again = !after && installed.iter().any(|installed| installed.repeats);
            if parent.op == Op::Loop || again {
                if written(name) {
                    result = vec![whole(name, Part::Whole)];
                }
                continue;
            }
            // 引入处的初值另行追踪。
            let bound = binder == Some(name);
            let edges = &parent.edges;
            let mut earlier = match &parent.op {
                Op::Bind { .. } | Op::Alias { .. } if bound => vec![],
                // 读取在一个分支里时，只有条件在它之前执行。
                Op::Branch | Op::MatchOn { .. } | Op::AdvanceRow { .. } => {
                    statements(&mut edges.iter().take(index.min(1)))
                }
                // 前面的条件决定后面的条件是否执行，写入之前的各项条件都要相同。
                Op::Conditions { checks } => {
                    let last = edges
                        .iter()
                        .take(index.min(checks.len()))
                        .rposition(|edge| written(&edge.child));
                    Vec::from_iter(last.map(|last| whole(name, Part::Checks(last))))
                }
                // 清理代码在函数体之后执行，不论函数体从哪里离开。
                Op::DeferScope { .. } => {
                    let body = edges.iter().take(index);
                    body.flat_map(|edge| self.writers(&edge.child, place, &[]))
                        .collect()
                }
                // 先算实参，后算延迟。
                Op::Schedule { .. } if index == 0 => statements(&mut edges.iter().skip(1)),
                Op::Schedule { .. } => vec![],
                _ => statements(&mut edges.iter().take(index)),
            };
            // 引入语句上的补丁按种类排在初值之前和之后，读取在里面时只有先执行的才有影响。
            let [before, later] = self.sides(&installed, place);
            if before {
                earlier.insert(0, whole(name, Part::Patches));
                // 匹配输入决定新增分支的条件有没有算过。
                if installed.iter().any(|patch| patch.adds_arm()) {
                    earlier.insert(0, whole(name, Part::Head));
                }
            }
            if after && later {
                earlier.push(whole(name, Part::Patches));
            }
            earlier.append(&mut result);
            result = earlier;
            if bound {
                return result;
            }
        }
        if !self.outside(name) {
            let entry = self.installed("$entry", &[]).into_iter();
            let writes = |patch: &&Installed<'a>| self.patched(patch).any(|x| x.reaches(place));
            let [repeats, writes, early] = entry.fold([false; 3], |[a, b, c], patch| {
                let writes = writes(&patch);
                [
                    a || patch.repeats,
                    b || writes,
                    c || patch.early() && writes,
                ]
            });
            if repeats && (writes || written(name)) {
                // 多次进入时，前一次后面的写入和后执行的补丁都影响后一次。
                result = vec![whole(name, Part::Entry), whole(name, Part::Whole)];
            } else if early {
                result.insert(0, whole(name, Part::Entry));
            }
            // 补丁自己的条件最先算出。
            if let Some(guard) = self.guard.filter(|guard| written(guard)) {
                result.insert(0, whole(guard, Part::Whole));
            }
        }
        // 匿名函数何时被调用看不出来，各层外层声明里可能写到状态的语句都要相同。
        if !matches!(place, Place::Local(_) | Place::Borrowed { .. }) {
            let mut levels = 1;
            let mut level = self.outer.as_deref();
            while let Some(outer) = level {
                // 外层若是补丁，它的入口上还可以装补丁。匿名函数可以在它们之后才被调用。
                let mut entry = outer.installed("$entry", &[]).into_iter();
                let entry = entry.any(|x| outer.patched(x).any(|x| x.reaches(place)));
                let entry = outer.body().filter(|_| entry);
                let entry = entry.map(|root| whole(root, Part::Entry));
                let writes = outer.sequence().into_iter().flat_map(|(param, root)| {
                    let writes = outer.writers(root, place, &[]).into_iter();
                    writes.map(move |next| Next { param, ..next })
                });
                let writes = entry.into_iter().chain(writes);
                result.extend(writes.map(|next| Next {
                    outer: levels,
                    ..next
                }));
                levels += 1;
                level = outer.outer.as_deref();
            }
        }
        // 同一声明里排在前面的默认值先算出，函数体在全部默认值之后执行。
        let defaults = self.defaults.iter().filter(|_| self.direct);
        let defaults = defaults.take_while(|(_, root)| *root != name);
        let defaults = defaults.filter(|(_, root)| written(root));
        let mut earlier = Vec::from_iter(defaults.map(|&(slot, root)| Next {
            param: Some(slot),
            ..whole(root, Part::Whole)
        }));
        earlier.append(&mut result);
        earlier
    }

    // 一组补丁在选中的语句之前和之后会不会写到 place。
    fn sides(&self, installed: &[&Installed<'a>], place: Place<'a>) -> [bool; 2] {
        let writes = installed.iter().copied().filter(|patch| {
            let mut writes = self.patched(patch);
            writes.any(|write| write.reaches(place))
        });
        writes.fold([false; 2], |[before, after], patch| {
            [before || patch.early(), after || !patch.first()]
        })
    }

    // 默认值和补丁的条件在进入之前算出，不经过入口上的补丁。
    fn outside(&self, root: &str) -> bool {
        let defaults = self.defaults.iter().map(|(_, root)| *root);
        defaults.chain(self.guard).any(|name| name == root)
    }

    // 各个根按执行次序排列，依次为形参的默认值、补丁的条件和声明体，默认值带上形参名。
    fn sequence(&self) -> Vec<(Option<&'a str>, &'a str)> {
        let defaults = self.defaults.iter();
        let mut result = Vec::from_iter(defaults.map(|&(slot, root)| (Some(slot), root)));
        result.extend(self.guard.map(|root| (None, root)));
        let rest = self.roots().into_iter().filter(|root| !self.outside(root));
        result.extend(rest.map(|root| (None, root)));
        result
    }

    // 声明体的根。
    fn body(&self) -> Option<&'a str> {
        self.roots().into_iter().find(|root| !self.outside(root))
    }

    // 一条写到 place 的语句要比较哪些内容。装在整条语句上的 before 在语句之前执行完，语句里面
    // 若不写到这里，就只比较补丁。调用上的 before 在算完实参之后执行，不属于这种情况。
    fn extent(&self, name: &str, place: Place<'a>) -> Part<'a> {
        let node = self.nodes[name];
        let edges = node.edges.iter();
        let inner = edges.flat_map(|edge| &self.order()[edge.child.as_str()].writes);
        let mut writes = inner.copied().chain(self.direct(node));
        let before = self.installed(name, &[]).into_iter();
        let mut before = before.map(Installed::first);
        if !calls(node) && before.all(|x| x) && !writes.any(|write| write.reaches(place)) {
            return Part::Patches;
        }
        Part::Whole
    }

    // 执行完 name 之后，决定 place 内容的各条语句。
    fn writers(&self, name: &'a str, place: Place<'a>, arms: &[usize]) -> Vec<Next<'a>> {
        let written = |name: &str| {
            let mut writes = self.order()[name].writes.iter();
            writes.any(|write| write.reaches(place))
        };
        let part = |name, part| Next {
            arms: arms.to_vec(),
            ..whole(name, part)
        };
        if !written(name) {
            return vec![];
        }
        let node = self.nodes[name];
        let installed = self.installed(name, &[]);
        let [before, late] = self.sides(&installed, place);
        let writes = before || late;
        // 补丁可以决定里面的语句是否执行、执行几次。引入语句的初值总是恰好执行一次。
        let skips = installed
            .iter()
            .any(|x| matches!(x.patch.advice, Advice::Around | Advice::Replace) || x.adds_arm());
        let mut result = vec![];
        match &node.op {
            Op::Bind { .. } | Op::Alias { .. } => {
                result.extend(before.then(|| part(name, Part::Patches)));
            }
            _ if writes || skips => return vec![part(name, self.extent(name, place))],
            Op::Block => (),
            // 清理代码总会执行，不受前面提前返回的影响。
            Op::WithScope { .. } | Op::DeferScope { .. } => {
                let inner = node.edges.iter();
                let inner = inner.flat_map(|edge| self.writers(&edge.child, place, arms));
                return inner.collect();
            }
            Op::Branch | Op::MatchOn { .. } | Op::Conditions { .. } => {
                result.push(part(name, Part::Head));
                let count = tests(&node.op);
                for (index, edge) in node.edges.iter().enumerate().skip(count) {
                    let arms = [arms, &[index]].concat();
                    result.extend(self.writers(&edge.child, place, &arms));
                }
                return result;
            }
            _ => return vec![part(name, Part::Whole)],
        }
        // 依次执行的各条语句。后面还有写入时，前面的提前返回决定它是否执行。引入语句上后执行的
        // 补丁排在初值之后。
        let last = node.edges.iter().rposition(|edge| written(&edge.child));
        let last = last.max(late.then_some(1));
        for (index, edge) in node.edges.iter().enumerate() {
            let later = last.is_some_and(|last| index < last);
            let step = &self.order()[edge.child.as_str()];
            if later && step.writes.contains(&Place::Exit) {
                result.push(part(&edge.child, Part::Whole));
            } else {
                result.extend(self.writers(&edge.child, place, arms));
            }
            // 只有引入语句会带着自己的补丁走到这里。
            if index == 0 && late {
                result.push(part(name, Part::Patches));
            }
        }
        result
    }

    // 形参默认值的表达式。
    fn default(&self, slot: &str) -> Option<&'a str> {
        // 从别处进入时，省略的各个实参已由那次调用逐个列出。
        let mut defaults = self.defaults.iter().filter(|_| self.direct);
        defaults
            .find(|(name, _)| *name == slot)
            .map(|(_, root)| *root)
    }

    // 节点上有没有会调用函数的补丁。
    fn executes(&self, name: &str, path: &[Part<'_>]) -> bool {
        let mut installed = self.installed(name, path).into_iter();
        installed.any(|patch| patch.executes)
    }

    // 安装在节点上的补丁。
    fn installed(&self, name: &str, path: &[Part<'_>]) -> Vec<&Installed<'a>> {
        let name = match path {
            [Part::Checks(_)] => return vec![],
            [Part::Entry, ..] => "$entry",
            _ => name,
        };
        let reach = self.reach.get(name).into_iter();
        reach.flat_map(|reach| &reach.patches).collect()
    }

    // 别名、条件别名、游标和逐项遍历的变量自己没有内容，读写的都是它们指向的位置。
    fn referent(&self, slot: &str) -> Option<&'a Edge> {
        if let Some((bind, slot)) = self.bindings.get(slot) {
            let cursor = matches!(&slot.ty, Ty::Prim { name } if name == "cursor");
            return bind
                .edges
                .first()
                .filter(|_| cursor || matches!(bind.op, Op::Alias { .. }));
        }
        let pattern = self.patterns.get(slot)?;
        matches!(pattern.kind, "probe" | "row").then_some(pattern.input)
    }

    // 输入是一个位置，不是已经算好的值。
    fn position(&self, edge: &Edge) -> bool {
        let node = self.nodes.get(edge.child.as_str());
        node.is_some_and(|node| node.access != Access::Value)
    }

    // 局部变量读写的是哪里。
    fn slot_place(&self, slot: &'a str) -> Place<'a> {
        match self.referent(slot) {
            Some(edge) => self.place(edge),
            None => self.variable(slot),
        }
    }

    // 位置属于哪个变量、状态或组件。
    fn place(&self, mut edge: &'a Edge) -> Place<'a> {
        for _ in 0..=self.nodes.len() {
            let Some(&node) = self.nodes.get(edge.child.as_str()) else {
                break;
            };
            let next = match &node.op {
                Op::Local { slot } | Op::LocalPos { slot } => match self.referent(slot) {
                    Some(edge) => Some(edge),
                    None => return self.variable(slot),
                },
                Op::Resource { id, argument } => return Place::State(id, argument.as_ref()),
                Op::Component { id } => return Place::Component(id),
                Op::Query { .. }
                | Op::OpenCursor {
                    source: CursorSource::Rows { .. },
                } => return Place::Entities,
                Op::Field { .. } | Op::Index | Op::Inside | Op::OpenCursor { .. } => {
                    node.edges.first()
                }
                _ => None,
            };
            let Some(next) = next else { break };
            edge = next;
        }
        Place::Unknown
    }

    // 局部变量自己的位置。补丁里的宿主变量和不认识的名字按借入的位置处理。
    fn variable(&self, slot: &'a str) -> Place<'a> {
        if self.bindings.contains_key(slot)
            || self.patterns.contains_key(slot)
            || self.captures.contains_key(slot)
        {
            return Place::Local(slot);
        }
        let param = self.params.iter().find(|param| param.key == slot);
        match param.map(|param| &param.mode) {
            Some(Mode::Val | Mode::Own) => Place::Local(slot),
            mode => Place::Borrowed {
                slot,
                exclusive: mode == Some(&Mode::Inout),
            },
        }
    }

    // 除局部变量以外，一个操作自己读到哪里，不含它调用的函数。
    fn reads(&self, node: &'a Node) -> Option<Place<'a>> {
        match &node.op {
            Op::Resource { id, argument } => Some(Place::State(id, argument.as_ref())),
            Op::Component { id } => Some(Place::Component(id)),
            Op::Query { .. }
            | Op::Events { .. }
            | Op::OpenCursor {
                source: CursorSource::Rows { .. },
            } => Some(Place::Entities),
            Op::Snapshot => Some(Place::World),
            _ => None,
        }
    }

    // 执行一个操作本身会写到哪些地方，不含它的输入和装在上面的补丁。算出位置和从中读取都不算
    // 写入。
    fn direct(&self, node: &'a Node) -> Vec<Place<'a>> {
        let mut result = vec![];
        if !scoped(&node.op)
            && !matches!(
                node.op,
                Op::Field { .. } | Op::Index | Op::Inside | Op::Load | Op::OpenCursor { .. }
            )
        {
            for (index, edge) in node.edges.iter().enumerate() {
                let input = self.nodes.get(edge.child.as_str());
                if input.is_some_and(|input| input.access == Access::Write)
                    && !matches!(self.passing(node, index), Some(Mode::Val | Mode::Ref))
                {
                    result.push(self.place(edge));
                }
            }
        }
        match &node.op {
            Op::Install { id } | Op::Remove { id } => result.push(Place::Component(id)),
            Op::Spawn | Op::Destroy | Op::Emit => result.push(Place::Entities),
            Op::Ret => result.push(Place::Exit),
            Op::Brk { .. } | Op::Cont { .. } => result.push(Place::Jump),
            // 让出期间，启动的任务和其他任务可以改写状态。
            Op::Start { .. } | Op::Schedule { .. } | Op::Yield => result.push(Place::World),
            _ => (),
        }
        let own = self.reach.get(node.key.as_str()).map(|reach| reach.own);
        result.extend(own.into_iter().flat_map(Effect::writes));
        result
    }

    // 一个操作和装在上面的补丁会写到哪些地方，不含它的输入。
    fn writes(&self, node: &'a Node) -> Vec<Place<'a>> {
        let mut result = self.direct(node);
        let installed = self.installed(&node.key, &[]).into_iter();
        result.extend(installed.flat_map(|installed| self.patched(installed)));
        result
    }

    // 补丁会写到哪些地方。
    fn patched(&self, installed: &Installed<'a>) -> impl Iterator<Item = Place<'a>> {
        let slots = installed.patch.api.captures.iter();
        let slots = slots.filter(|slot| slot.mode == Mode::Inout);
        let slots = slots.map(|slot| self.slot_place(&slot.key));
        installed.effect.writes().chain(slots)
    }

    // 调用的一个输入按哪种方式传给形参。
    fn passing(&self, node: &'a Node, index: usize) -> Option<&'a Mode> {
        match (&node.op, &node.ty) {
            (Op::Arguments { plan }, Ty::Args { slots }) => {
                let receiver = usize::from(plan.receiver);
                let (name, _) = plan.slots.iter().find(|(_, origin)| match origin {
                    Origin::Receiver => index < receiver,
                    Origin::Arg { index: at } => *at as usize + receiver == index,
                    Origin::DefaultValue => false,
                })?;
                let slot = slots.iter().find(|slot| slot.key == *name)?;
                Some(&slot.mode)
            }
            (Op::CallFn, _) => match &self.nodes.get(node.edges.first()?.child.as_str())?.ty {
                Ty::Fn(function) => Some(&function.params.get(index.checked_sub(1)?)?.mode),
                _ => None,
            },
            _ => None,
        }
    }

    fn order(&self) -> &BTreeMap<&'a str, Step<'a>> {
        self.order.get_or_init(|| {
            let mut result = BTreeMap::<&str, Step>::new();
            for node in self.nodes.values() {
                result.entry(node.key.as_str()).or_default();
                for (index, edge) in node.edges.iter().enumerate() {
                    let step = result.entry(edge.child.as_str()).or_default();
                    step.parent = Some((*node, index));
                }
            }
            for node in self.nodes.values() {
                for write in self.writes(node) {
                    let mut name = node.key.as_str();
                    while let Some(step) = result.get_mut(name)
                        && !step.writes.contains(&write)
                    {
                        step.writes.push(write);
                        let Some((parent, _)) = step.parent else {
                            break;
                        };
                        // 循环以外看不到循环里的跳转。
                        if write == Place::Jump && parent.op == Op::Loop {
                            break;
                        }
                        name = &parent.key;
                    }
                }
            }
            result
        })
    }

    pub fn pattern(&self, local: &Node) -> Option<(&PatternInput<'a>, &'a Node)> {
        let (Op::Local { slot } | Op::LocalPos { slot }) = &local.op else {
            return None;
        };
        let pattern = self.patterns.get(slot.as_str())?;
        Some((pattern, *self.nodes.get(pattern.input.child.as_str())?))
    }

    /// 模式直接解构刚构造的值时，可进一步指出该分量的计算。
    /// 对可写位置、游标和动态返回的值，只报告模式及其输入。
    pub fn selected(&self, input: &PatternInput<'a>) -> Option<&'a Node> {
        let mut edge = input.input;
        let mut seen = BTreeSet::new();
        let mut value = |mut edge: &'a Edge| loop {
            let node = *self.nodes.get(edge.child.as_str())?;
            let Op::Local { slot } = &node.op else {
                return Some(node);
            };
            let Some((binding, slot)) = self.bindings.get(slot.as_str()) else {
                return Some(node);
            };
            if slot.mode != Mode::Val
                || !matches!(binding.op, Op::Bind { .. })
                || !seen.insert(&binding.key)
            {
                return None;
            }
            edge = binding.edges.first()?;
        };
        match input.kind {
            "match" => (),
            "present" => {
                let lifted = value(edge)?;
                if lifted.op != Op::Lift {
                    return None;
                }
                edge = lifted.edges.first()?;
            }
            _ => return None,
        }
        for (index, tag) in &input.path {
            let node = value(edge)?;
            let Op::Construct { form, names } = &node.op else {
                return None;
            };
            match tag {
                Some(name) if form == "variant" && names.first() == Some(name) => (),
                None if form == "tuple" => (),
                _ => return None,
            }
            edge = node.edges.get(*index)?;
        }
        value(edge)
    }
}

/// 同一发布物修订前后保留已绑定的声明身份，只有局部编号允许变化。
pub fn same_callee<'a, 'b>(
    old: impl IntoIterator<Item = &'a Node>,
    new: impl IntoIterator<Item = &'b Node>,
    a: &Node,
    b: &Node,
) -> bool {
    Calls::new(old).same_source(&Calls::new(new), a, b)
}

/// 返回函数值的计算节点及沿途的局部绑定。借用或可写位置的值可能已变化，
/// 到该处即止，不能把它的初值当成本次调用的函数。
pub fn callee_source<'a>(
    nodes: impl IntoIterator<Item = &'a Node>,
    call: &Node,
) -> Option<(&'a Node, Vec<&'a Node>)> {
    if call.op != Op::CallFn {
        return None;
    }
    Calls::new(nodes).source(call)
}

impl<'a> Calls<'a> {
    pub fn source(&self, call: &Node) -> Option<(&'a Node, Vec<&'a Node>)> {
        if call.op != Op::CallFn {
            return None;
        }
        self.follow(call.edges.first()?)
    }

    pub fn captured(&self, local: &Node) -> Option<(&'a Id, &Self, &'a Node, Vec<&'a Node>)> {
        let (Op::Local { slot } | Op::LocalPos { slot }) = &local.op else {
            return None;
        };
        let outer = self.outer.as_deref()?;
        let (source, path) = outer.follow(self.captures.get(slot.as_str())?)?;
        Some((self.parent?, outer, source, path))
    }

    fn follow(&self, input: &Edge) -> Option<(&'a Node, Vec<&'a Node>)> {
        let mut node = *self.nodes.get(input.child.as_str())?;
        let mut path = vec![];
        let mut seen = BTreeSet::new();
        while let Op::Local { slot } | Op::LocalPos { slot } = &node.op {
            let Some(&(binding, slot)) = self.bindings.get(slot.as_str()) else {
                break;
            };
            if !seen.insert(&binding.key) {
                return None;
            }
            path.push(binding);
            if !matches!(binding.op, Op::Bind { .. }) || slot.mode != Mode::Val {
                break;
            }
            node = *self.nodes.get(binding.edges.first()?.child.as_str())?;
        }
        Some((node, path))
    }
}
