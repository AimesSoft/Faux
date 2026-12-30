//! WorldSnapshot 是当前执行段内拍下的值。类型实参和关联类型投影
//! 确定后才知道哪些值、实参包及局部槽需要检查。

use super::{Loader, failure, key, substitute};
use crate::core::*;
use crate::instances::Bindings;
use crate::save::protocol::Handle;
use std::collections::{BTreeMap, HashMap, HashSet};

pub(crate) fn checks_snapshots(program: &crate::resolve::Program) -> bool {
    use crate::ast::{DeclKind, Record};
    program.files.iter().any(|(_, file)| {
        file.module == ["std", "shell"]
            && file.decls.iter().any(|d| {
                d.external
                    && matches!(&d.kind, DeclKind::Record { name, flavor: Record::Struct, fields }
                    if name == Handle::Snapshot.name() && fields.is_empty())
            })
    })
}

pub(super) fn handle(decl: &Decl) -> bool {
    Handle::from_decl(decl) == Some(Handle::Snapshot)
}

impl<'a> Loader<'a> {
    // 子句里的节点和子句入口都能继续织入。把挂起沿实际目标逐层传回，
    // 仍由挂接处判断挂起发生在原表达式之前还是之后。
    pub(super) fn collect_suspending_clauses(&mut self) {
        let mut users = BTreeMap::<_, Vec<_>>::new();
        let mut pending = vec![];
        for &patch in self.patches.values() {
            if self.patches.contains_key(&patch.target.decl) {
                users.entry(&patch.id).or_default().push(&patch.target.decl);
            }
            // 省略实参时，默认值上的子句也在当前执行段内执行。只传递实际使用的依赖。
            let Some(body) = &patch.body else { continue };
            for node in &body.nodes {
                if operation_suspends(self, &node.op, |child| {
                    users.entry(&child.id).or_default().push(&patch.id);
                    false
                }) {
                    pending.push(&patch.id);
                    break;
                }
            }
        }
        while let Some(id) = pending.pop() {
            if self.suspending.insert(id)
                && let Some(parents) = users.remove(id)
            {
                pending.extend(parents);
            }
        }
    }

    // 函数值是各可达环境的和型。参数或结果中出现 WorldSnapshot 不表示捕获；
    // 反过来，一个无参且无结果的函数也可能间接捕获旧快照。
    pub(super) fn include_snapshot_closures(
        &mut self,
        artifacts: &'a [Artifact],
    ) -> Result<bool, String> {
        if self.snapshots.named.is_empty() {
            return Ok(false);
        }
        let mut pending = Vec::new();
        for (target, types) in self.closures.values().cloned().collect::<Vec<_>>() {
            let decl = self.declarations[&key(&target)];
            if decl.api.captures.is_empty() {
                continue;
            }
            let bindings: Bindings = decl
                .generics
                .iter()
                .map(|p| p.name().to_owned())
                .zip(types)
                .collect();
            let mut api = decl.api.clone();
            for ty in std::iter::once(&mut api.result).chain(
                api.params
                    .iter_mut()
                    .chain(&mut api.captures)
                    .map(|slot| &mut slot.ty),
            ) {
                *ty = self.project(substitute(ty, &bindings), None, &mut vec![])?;
            }
            pending.push((decl, api));
        }
        // 记录和闭包可以递归地互相包含。只在新增会携带快照的布局后继续。
        loop {
            let found: Vec<_> = pending
                .extract_if(.., |(_, api)| {
                    api.captures
                        .iter()
                        .any(|slot| self.snapshots.contains(&slot.ty))
                })
                .collect();
            if found.is_empty() {
                return Ok(!self.snapshots.closures.is_empty());
            }
            self.snapshots.closures.extend(found);
            self.snapshots.propagate(artifacts, vec![]);
        }
    }
}

fn call_suspends(loader: &Loader, plan: &Plan) -> bool {
    let suspends = |target: &Id| {
        loader
            .declarations
            .get(&key(target))
            .is_some_and(|d| d.effects.suspend)
    };
    match &plan.target {
        PlanTarget::Decl(target) => suspends(target),
        PlanTarget::Method { method } => loader
            .rules
            .iter()
            .filter(|(_, rule)| rule.iface == method.iface)
            .filter_map(|(_, rule)| rule.methods.get(&method.name))
            .any(suspends),
    }
}

fn suspends(loader: &Loader, op: &Op) -> bool {
    match op {
        Op::Yield => true,
        Op::Apply { plan } => call_suspends(loader, plan),
        _ => false,
    }
}

fn operation_suspends<'a>(
    loader: &Loader<'a>,
    op: &Op,
    mut clause: impl FnMut(&'a Patch) -> bool,
) -> bool {
    if let Op::Arguments { plan } = op {
        return plan.slots.iter().any(|(name, origin)| {
            *origin == Origin::DefaultValue && default_suspends(loader, plan, name, &mut clause)
        });
    }
    suspends(loader, op)
}

// 省略实参在所有显式实参之后依次求值。沿它自己的子树查看挂起，
// 别把没有用到的其他默认值归到这次调用上。
fn default_suspends<'a>(
    loader: &Loader<'a>,
    plan: &Plan,
    param: &str,
    mut clause: impl FnMut(&'a Patch) -> bool,
) -> bool {
    let PlanTarget::Decl(id) = &plan.target else {
        return false;
    };
    let Some(decl) = loader.declarations.get(&key(id)) else {
        return false;
    };
    let Some(root) = decl
        .api
        .params
        .iter()
        .find(|p| p.key == param)
        .and_then(|s| s.default_root.as_deref())
    else {
        return false;
    };
    let mut pending = vec![(*decl, root)];
    let mut seen = HashSet::new();
    while let Some((decl, current)) = pending.pop() {
        if !seen.insert((key(&decl.id), current)) {
            continue;
        }
        let Some(node) = decl.default_nodes.iter().find(|n| n.key == current) else {
            continue;
        };
        if suspends(loader, &node.op)
            || loader
                .patches_at(&decl.id, current)
                .iter()
                .copied()
                .any(&mut clause)
        {
            return true;
        }
        pending.extend(node.edges.iter().map(|e| (decl, e.child.as_str())));
        if let Op::Arguments { plan } = &node.op
            && let PlanTarget::Decl(target) = &plan.target
            && let Some(&other) = loader.declarations.get(&key(target))
        {
            for (name, origin) in &plan.slots {
                if *origin == Origin::DefaultValue
                    && let Some(next) = other
                        .api
                        .params
                        .iter()
                        .find(|p| p.key == *name)
                        .and_then(|s| s.default_root.as_deref())
                {
                    pending.push((other, next));
                }
            }
        }
    }
    false
}

fn crossed(node: &Node) -> String {
    failure(
        Some(&node.site),
        "临时 WorldSnapshot 不能跨挂起点使用".into(),
    )
}

#[derive(Default)]
pub(super) struct Scope<'a> {
    values: HashSet<&'a str>,
    pauses: HashSet<&'a str>,
    forwarded: HashSet<&'a str>,
    before: HashSet<&'a str>,
    captures: HashMap<&'a str, Vec<String>>,
    after: HashMap<&'a str, Vec<String>>,
    tail: bool,
}

// 从目标体而非最终声明的总效果判断一次 next 自身会不会挂起。
// 后者还包含外层子句在最后一次 next 之后才执行的 yield。
fn downstream_suspends<'a>(loader: &Loader<'a>, mut patch: &'a Patch) -> bool {
    loop {
        let owner = &patch.target.decl;
        let parent = loader.patches.get(owner).copied();
        let decl = loader.declarations.get(&key(owner)).copied();
        let body = parent
            .and_then(|p| p.body.as_ref())
            .or_else(|| decl?.body.as_ref());
        let Some(body) = body else {
            return decl.is_some_and(|d| d.effects.suspend);
        };
        let mut forwards = false;
        let root = match patch.target.key.as_str() {
            "$entry" => body.root.as_str(),
            key => key,
        };
        let mut pending = vec![root];
        let mut seen = HashSet::new();
        let nodes = body
            .nodes
            .iter()
            .chain(decl.into_iter().flat_map(|d| &d.default_nodes))
            .map(|n| (n.key.as_str(), n))
            .collect::<HashMap<_, _>>();
        while let Some(site) = pending.pop() {
            if !seen.insert(site) {
                continue;
            }
            let Some(node) = nodes.get(site) else {
                continue;
            };
            if operation_suspends(loader, &node.op, |p| loader.suspending.contains(&p.id))
                || loader
                    .patches_at(owner, site)
                    .iter()
                    .any(|p| p.id != patch.id && loader.suspending.contains(&p.id))
            {
                return true;
            }
            forwards |= matches!(node.op, Op::Next { .. });
            pending.extend(node.edges.iter().map(|edge| edge.child.as_str()));
        }
        let Some(next) = parent.filter(|_| forwards) else {
            return false;
        };
        patch = next;
    }
}

// 对 around，以 next 为一次对下游原有输入的读取，沿分支、循环和退出路径
// 检查此前是否经过挂起。先用完输入再挂起，不会延长下游输入的寿命。
fn pauses_before_next<'a>(loader: &Loader<'a>, patch: &'a Patch) -> bool {
    let Some(body) = &patch.body else {
        return false;
    };
    let mut scope = Scope::default();
    let repeated = body.nodes.iter().any(|n| matches!(n.op, Op::Loop))
        || body
            .nodes
            .iter()
            .filter(|n| matches!(n.op, Op::Next { .. }))
            .nth(1)
            .is_some();
    let downstream = repeated && downstream_suspends(loader, patch);
    for node in &body.nodes {
        if matches!(node.op, Op::Next { .. }) {
            scope.forwarded.insert(&node.key);
            if downstream {
                scope.pauses.insert(&node.key);
            }
        }
        if operation_suspends(loader, &node.op, |p| loader.suspending.contains(&p.id)) {
            scope.pauses.insert(&node.key);
        }
        for child in loader.patches_at(&patch.id, &node.key) {
            scope.clause_pause(loader, child, node);
        }
        if node.key == body.root {
            for child in loader.patches_at(&patch.id, "$entry") {
                scope.clause_pause(loader, child, node);
            }
        }
    }
    scope.check(&body.nodes, Some(&body.root)).is_err()
}

impl<'a> Scope<'a> {
    fn clause_pause<'p>(&mut self, loader: &Loader<'p>, patch: &'p Patch, node: &'a Node) {
        let suspends = loader.suspending.contains(&patch.id);
        // 在子句入口挂接时，根节点若恰是调用，实参也还未求值。
        let before = (patch.target.key == "$entry"
            || !matches!(
                node.op,
                Op::Apply { .. } | Op::Start { .. } | Op::Schedule { .. } | Op::CallFn
            ))
            && match patch.advice {
                Advice::Before => suspends,
                Advice::Around => pauses_before_next(loader, patch),
                _ => false,
            };
        if before {
            self.before.insert(&node.key);
        }
        if suspends || before {
            self.pauses.insert(&node.key);
        }
    }

    pub(super) fn record(
        &mut self,
        loader: &mut Loader,
        node: &'a Node,
        ty: &Ty,
        owner: Option<&Id>,
        bindings: &Bindings,
    ) -> Result<(), String> {
        let carries = |ty| loader.snapshots.contains(ty);
        if carries(ty) || matches!(ty, Ty::Args { slots } if slots.iter().any(|s| carries(&s.ty))) {
            if matches!(
                node.op,
                Op::Resource { .. } | Op::Events { .. } | Op::Inputs
            ) {
                return Err(failure(
                    Some(&node.site),
                    "不能在共享状态中存储临时 WorldSnapshot".into(),
                ));
            }
            self.values.insert(&node.key);
        }
        if let Op::OpenCursor {
            source: CursorSource::Inputs { id },
        } = &node.op
            && loader.snapshots.named.contains(id)
        {
            return Err(failure(
                Some(&node.site),
                "不能在输入中存储临时 WorldSnapshot".into(),
            ));
        }
        if suspends(loader, &node.op) {
            self.pauses.insert(&node.key);
        }
        if let (Op::Arguments { plan }, Ty::Args { slots }) = (&node.op, ty) {
            let params = || plan.slots.iter().zip(slots);
            let mut held =
                params().any(|((_, from), s)| *from != Origin::DefaultValue && carries(&s.ty));
            for ((name, from), s) in params() {
                if *from != Origin::DefaultValue {
                    continue;
                }
                if default_suspends(loader, plan, name, |p| loader.suspending.contains(&p.id)) {
                    if held {
                        return Err(crossed(node));
                    }
                    self.pauses.insert(&node.key);
                }
                held |= carries(&s.ty);
            }
        }
        let Some(owner) = owner else { return Ok(()) };
        let parent = loader.patches.get(owner).copied();
        let entry = parent.is_some_and(|p| p.body.as_ref().is_some_and(|b| b.root == node.key));
        let layers = if entry {
            loader.patches_at(owner, "$entry")
        } else {
            &[]
        };
        let patches = loader
            .patches_at(owner, &node.key)
            .iter()
            .chain(layers)
            .copied()
            .collect::<Vec<_>>();
        for patch in patches {
            self.clause_pause(loader, patch, node);
            for slot in &patch.api.captures {
                let actual = loader.project(
                    substitute(&slot.ty, bindings),
                    Some(&node.site),
                    &mut vec![],
                )?;
                if loader.snapshots.contains(&actual) {
                    if matches!(patch.advice, Advice::After | Advice::Map | Advice::Around) {
                        self.after
                            .entry(&node.key)
                            .or_default()
                            .push(slot.key.clone());
                    }
                    self.captures
                        .entry(&node.key)
                        .or_default()
                        .push(slot.key.clone());
                }
            }
        }
        if let Some(patch) = parent {
            if entry {
                let implicit = match patch.advice {
                    Advice::Before => patch.api.params.iter().map(|s| &s.ty).collect(),
                    Advice::After => vec![&patch.api.result],
                    _ => vec![],
                };
                for param in implicit {
                    let actual = loader.project(
                        substitute(param, bindings),
                        Some(&node.site),
                        &mut vec![],
                    )?;
                    self.tail |= loader.snapshots.contains(&actual);
                }
            }
            if let Op::Next { replace } = &node.op {
                if loader.active.last().is_some_and(|f| f.decl.effects.suspend) {
                    self.pauses.insert(&node.key);
                }
                for param in &patch.api.params {
                    if !replace.contains(&param.key) {
                        let actual = loader.project(
                            substitute(&param.ty, bindings),
                            Some(&node.site),
                            &mut vec![],
                        )?;
                        if loader.snapshots.contains(&actual) {
                            self.forwarded.insert(&node.key);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn check(mut self, nodes: &'a [Node], result: Option<&str>) -> Result<(), String> {
        if self.values.is_empty()
            && self.forwarded.is_empty()
            && !self.tail
            && self.captures.is_empty()
        {
            return Ok(());
        }
        let mut cursors = HashSet::new();
        let mut borrowed = HashSet::new();
        for node in nodes {
            if !node
                .edges
                .iter()
                .any(|edge| self.values.contains(edge.child.as_str()))
            {
                continue;
            }
            let error = match node.op {
                Op::Start { .. } | Op::Schedule { .. } => {
                    "排队的任务和动作不能传递临时 WorldSnapshot"
                }
                Op::MakeFn { .. } if matches!(&node.ty, Ty::Fn(f) if !f.escaping) => {
                    borrowed.insert(node.key.as_str());
                    continue;
                }
                Op::MakeFn { .. } => "可逃逸的匿名函数不能捕获临时 WorldSnapshot",
                Op::OpenCursor { .. } => {
                    cursors.insert(node.key.as_str());
                    continue;
                }
                Op::Emit | Op::Install { .. } => "不能在事件和组件中存储临时 WorldSnapshot",
                _ => continue,
            };
            return Err(failure(Some(&node.site), error.into()));
        }
        let lookup: HashMap<_, _> = nodes.iter().map(|n| (n.key.as_str(), n)).collect();
        if !borrowed.is_empty() {
            for node in nodes {
                if matches!(
                    node.op,
                    Op::Apply { .. } | Op::Start { .. } | Op::Schedule { .. }
                ) && node
                    .edges
                    .iter()
                    .filter_map(|e| lookup.get(e.child.as_str()))
                    .any(|args| {
                        args.edges
                            .iter()
                            .any(|e| borrowed.contains(e.child.as_str()))
                    })
                    && (!matches!(node.op, Op::Apply { .. })
                        || self.pauses.contains(node.key.as_str()))
                {
                    return Err(failure(
                        Some(&node.site),
                        "排队或挂起的回调不能捕获临时 WorldSnapshot".into(),
                    ));
                }
            }
            self.values.extend(borrowed);
        }
        if self.pauses.is_empty() {
            return Ok(());
        }
        if !cursors.is_empty() {
            let names: HashSet<_> = nodes
                .iter()
                .filter_map(|n| {
                    let Op::Bind { slot } = &n.op else {
                        return None;
                    };
                    cursors
                        .contains(n.edges.first()?.child.as_str())
                        .then_some(&slot.key)
                })
                .collect();
            for node in nodes {
                if matches!(&node.op, Op::Local { slot } if names.contains(slot)) {
                    self.values.insert(&node.key);
                }
            }
        }
        let mut graph = Graph {
            scope: &self,
            nodes: lookup,
            visiting: HashSet::new(),
            loops: vec![],
            exit: Live::new(),
        };
        let mut live = Live::new();
        if self.tail {
            live.insert(String::new());
        }
        if let Some(root) = result.or_else(|| nodes.first().map(|n| n.key.as_str())) {
            graph.before(root, live, false)?;
        }
        Ok(())
    }
}

// 从后续实际读取的快照槽反推挂起时需保活的值。held 表示外层表达式
// 尚有已计算、未消费的操作数，如 f(snapshot(), wait()) 的第一个实参。
type Live = HashSet<String>;

struct Graph<'a, 'b> {
    scope: &'b Scope<'a>,
    nodes: HashMap<&'a str, &'a Node>,
    visiting: HashSet<&'a str>,
    loops: Vec<(Live, Live)>,
    exit: Live,
}

fn unbind(live: &mut Live, pattern: &Pattern) {
    match pattern {
        Pattern::Bind { slot } => {
            live.remove(slot.as_str());
        }
        Pattern::Tag { payload, .. } | Pattern::Tuple { items: payload } => {
            for item in payload {
                unbind(live, item);
            }
        }
        _ => (),
    }
}

impl<'a> Graph<'a, '_> {
    fn before(&mut self, key: &str, mut live: Live, held: bool) -> Result<Live, String> {
        if let Some(captures) = self.scope.after.get(key) {
            live.extend(captures.iter().cloned());
        }
        let node = *self.nodes.get(key).ok_or("快照检查缺少节点")?;
        if !self.visiting.insert(&node.key) {
            return Err("快照检查发现节点成环".into());
        }
        let mut prior = self.flow(node, live, held)?;
        if let Some(captures) = self.scope.captures.get(key) {
            prior.extend(captures.iter().cloned());
        }
        if self.scope.before.contains(key) && (held || !prior.is_empty()) {
            return Err(crossed(node));
        }
        self.visiting.remove(key);
        Ok(prior)
    }

    fn flow(&mut self, node: &'a Node, mut live: Live, held: bool) -> Result<Live, String> {
        let edge = |i: usize| {
            node.edges
                .get(i)
                .map(|e| e.child.as_str())
                .ok_or("快照检查缺少操作数")
        };
        let carries = |key: &str| self.scope.values.contains(key);
        if self.scope.pauses.contains(node.key.as_str()) && (held || !live.is_empty()) {
            return Err(crossed(node));
        }
        match &node.op {
            Op::Local { slot } | Op::LocalPos { slot } if carries(&node.key) => {
                live.insert(slot.clone());
            }
            Op::Next { .. } if self.scope.forwarded.contains(node.key.as_str()) => {
                // next() 的原始参数窗口独立于可写局部。
                live.insert(String::new());
            }
            Op::Bind { slot } | Op::Alias { slot } => {
                live = self.before(edge(1)?, live, held)?;
                live.remove(slot.key.as_str());
                return self.before(edge(0)?, live, held);
            }
            Op::Store
                if let Some(Node {
                    op: Op::LocalPos { slot },
                    ..
                }) = self.nodes.get(edge(0)?) =>
            {
                live.remove(slot.as_str());
                return self.before(edge(1)?, live, held);
            }
            Op::Branch | Op::AdvanceRow { .. } | Op::MatchOn { .. } => {
                let mut branches = Live::new();
                let known = if matches!(node.op, Op::Branch) {
                    match self.nodes.get(edge(0)?) {
                        Some(Node {
                            op: Op::Lit { v }, ..
                        }) => v.as_bool(),
                        _ => None,
                    }
                } else {
                    None
                };
                for (n, branch) in node.edges.iter().skip(1).enumerate() {
                    if known.is_some_and(|choice| choice != (n == 0)) {
                        continue;
                    }
                    let mut arm = self.before(&branch.child, live.clone(), held)?;
                    match &node.op {
                        Op::MatchOn { patterns } if n < patterns.len() => {
                            unbind(&mut arm, &patterns[n])
                        }
                        Op::AdvanceRow { pattern, .. } if n == 0 => unbind(&mut arm, pattern),
                        _ => (),
                    }
                    branches.extend(arm);
                }
                return self.before(edge(0)?, branches, held);
            }
            Op::Conditions { checks } => {
                let fail = self.before(edge(checks.len() + 1)?, live.clone(), held)?;
                live = self.before(edge(checks.len())?, live, held)?;
                for (i, cond) in checks.iter().enumerate().rev() {
                    match cond {
                        Condition::Present { pattern } => unbind(&mut live, pattern),
                        Condition::Probe { slot } => {
                            live.remove(slot.key.as_str());
                        }
                        Condition::Test => (),
                    }
                    live.extend(fail.iter().cloned());
                    live = self.before(edge(i)?, live, held)?;
                }
                return Ok(live);
            }
            Op::Loop => {
                let mut start = Live::new();
                loop {
                    self.loops.push((live.clone(), start.clone()));
                    let before = self.before(edge(0)?, start.clone(), held)?;
                    self.loops.pop();
                    if before.is_subset(&start) {
                        return Ok(start);
                    }
                    start.extend(before);
                }
            }
            Op::Brk { depth } | Op::Cont { depth } => {
                let (brk, cont) = self
                    .loops
                    .iter()
                    .rev()
                    .nth(*depth as usize)
                    .ok_or("快照检查循环出口越界")?;
                return Ok(if matches!(node.op, Op::Brk { .. }) {
                    brk
                } else {
                    cont
                }
                .clone());
            }
            Op::DeferScope { .. } => {
                let cleanup = self.before(edge(1)?, Live::new(), false)?;
                live.extend(cleanup.iter().cloned());
                let old = self.exit.clone();
                self.exit.extend(cleanup.iter().cloned());
                let loops = self.loops.clone();
                for (brk, cont) in &mut self.loops {
                    brk.extend(cleanup.iter().cloned());
                    cont.extend(cleanup.iter().cloned());
                }
                let result = self.before(edge(0)?, live, held);
                self.loops = loops;
                self.exit = old;
                return result;
            }
            Op::Miss => return Ok(Live::new()),
            Op::Ret => live.clone_from(&self.exit),
            _ => (),
        }
        let first = if matches!(node.op, Op::Block | Op::WithScope { .. }) {
            None
        } else {
            node.edges.iter().position(|e| carries(&e.child))
        };
        for (i, e) in node.edges.iter().enumerate().rev() {
            live = self.before(&e.child, live, held || first.is_some_and(|n| n < i))?;
        }
        Ok(live)
    }
}
