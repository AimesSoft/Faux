mod collections;
mod snapshots;
pub(crate) use snapshots::checks_snapshots;
use crate::core::*;
use crate::instances::{self, Bindings, Proof, Rule};
use std::collections::{BTreeMap, BTreeSet, HashSet};

type Key = (String, String);

enum InstanceEdge {
    Direct(Vec<Ty>),
    Method { rule: usize, receiver: Ty },
}

struct Frame<'a> {
    decl: &'a Decl,
    actuals: Vec<Ty>,
    defaults: Vec<String>,
    edge: Option<InstanceEdge>,
}

fn key(id: &Id) -> Key { (id.pkg.clone(), id.key_name()) }
fn name(id: &Id) -> String { format!("{}.{}", id.pkg, id.name) }

// 旧制品的使用记录只含发射时已知的名字。按组合后的成员反向追踪
// 嵌套类型，含有 unique 的不能复制，含临时快照的不能逃出当前执行段。
#[derive(Default)]
struct ValueTypes<'a> {
    named: BTreeSet<&'a Id>,
    closures: Vec<(&'a Decl, Interface)>,
}

impl<'a> ValueTypes<'a> {
    fn read(artifacts: &'a [Artifact], seed: impl Fn(&Decl) -> bool) -> Self {
        let mut types = Self::default();
        let roots = artifacts.iter().flat_map(|a| &a.decls).filter(|d| seed(d)).map(|d| &d.id).collect();
        types.propagate(artifacts, roots);
        types
    }

    fn propagate(&mut self, artifacts: &'a [Artifact], mut work: Vec<&'a Id>) {
        let mut dependents = BTreeMap::<&Id, Vec<&Id>>::new();
        let mut add = |owner, members: &'a [Member]| {
            for member in members {
                // 记下对具名类型的依赖，闭包则按已确定的捕获环境直接判断。
                if self.references(&member.ty, &mut |id| {
                    dependents.entry(id).or_default().push(owner);
                    false
                }) {
                    work.push(owner);
                }
            }
        };
        for module in artifacts {
            for decl in &module.decls {
                if matches!(decl.kind, Kind::Variant | Kind::Record | Kind::Component | Kind::UniqueRecord) {
                    add(&decl.id, &decl.members);
                }
            }
            for extension in &module.extensions {
                add(&extension.target, &extension.members);
            }
        }
        while let Some(id) = work.pop() {
            if self.named.insert(id) && let Some(users) = dependents.get(id) {
                work.extend(users);
            }
        }
    }

    fn references<'t>(&self, ty: &'t Ty, visit: &mut impl FnMut(&'t Id) -> bool) -> bool {
        match ty {
            Ty::Named { id } => visit(id),
            Ty::App { head, arg } => self.references(head, visit) || self.references(arg, visit),
            Ty::Fn(signature) => self.closures.iter().any(|(decl, api)| signature.accepts_target(decl, api)),
            _ => false,
        }
    }

    fn contains(&self, ty: &Ty) -> bool {
        self.references(ty, &mut |id| self.named.contains(id))
    }
}

struct Loader<'a> {
    unique: ValueTypes<'a>,
    snapshots: ValueTypes<'a>,
    declarations: BTreeMap<Key, &'a Decl>,
    patches: BTreeMap<&'a Id, &'a Patch>,
    suspending: BTreeSet<&'a Id>,
    by_site: BTreeMap<&'a Id, BTreeMap<&'a str, Vec<&'a Patch>>>,
    rules: Vec<Rule>,
    identities: Vec<&'a Id>,
    seen: HashSet<(Key, String, Vec<String>)>,
    calls: BTreeMap<Key, HashSet<Key>>,
    reaches: BTreeMap<Key, HashSet<Key>>,
    proofs: Vec<Proof>,
    active: Vec<Frame<'a>>,
    closures: BTreeMap<(Key, String), (Id, Vec<Ty>)>,
    actions: BTreeMap<(Key, String), (Id, Vec<Ty>)>,
    roots: BTreeMap<Key, (Id, Ty)>,
    dispatch: BTreeMap<(Anchor, String), Dispatch>,
}

pub fn validate_instances(artifacts: &[Artifact]) -> Result<(), String> {
    closure_instances(artifacts).map(|_| ())
}

pub fn closure_instances(artifacts: &[Artifact]) -> Result<Vec<(Id, Vec<Ty>)>, String> {
    Ok(instances(artifacts)?.closures)
}

pub struct Instances {
    pub closures: Vec<(Id, Vec<Ty>)>,
    pub(crate) actions: Vec<(Id, Vec<Ty>)>,
    pub roots: Vec<(Id, Ty)>,
    pub dispatch: Vec<Dispatch>,
    pub(crate) snapshot_functions: HashSet<Key>,
}

pub fn instances(artifacts: &[Artifact]) -> Result<Instances, String> {
    let declarations: BTreeMap<_, _> = artifacts.iter().flat_map(|artifact| &artifact.decls)
        .map(|decl| (key(&decl.id), decl)).collect();
    let (identities, rules): (Vec<_>, Vec<_>) = declarations.values().filter_map(|decl| {
        Some((&decl.id, (decl.generics.clone(), decl.implementation.clone()?)))
    }).unzip();
    let methods: HashSet<_> = rules.iter().flat_map(|rule| rule.1.methods.values().map(key)).collect();
    let patches: Vec<_> = artifacts.iter().flat_map(|artifact| &artifact.patches).collect();
    let roots = patch_roots(patches.iter().copied())?;
    let calls = declarations.iter().map(|(id, decl)| {
        let nodes = decl.default_nodes.iter().chain(decl.body.iter().flat_map(|body| &body.nodes))
            .chain(patches.iter().filter(|patch| roots[&patch.id] == &decl.id)
                .flat_map(|patch| patch.body.iter().flat_map(|body| &body.nodes)));
        let mut targets = HashSet::new();
        for node in nodes {
            if let Op::MakeFn { target } = &node.op { targets.insert(key(target)); }
            if let Op::Apply { plan } | Op::Start { plan } | Op::Schedule { plan } = &node.op {
                match &plan.target {
                    PlanTarget::Decl(id) => { targets.insert(key(id)); }
                    PlanTarget::Method { method } => targets.extend(rules.iter().filter(|rule| rule.1.iface == method.iface)
                        .filter_map(|rule| rule.1.methods.get(&method.name)).map(key)),
                }
            }
        }
        (id.clone(), targets)
    }).collect();
    let mut by_site = BTreeMap::<_, BTreeMap<_, Vec<_>>>::new();
    for &patch in &patches {
        by_site.entry(&patch.target.decl).or_default()
            .entry(patch.target.key.as_str()).or_default().push(patch);
    }
    let mut loader = Loader {
        unique: ValueTypes::read(artifacts, |d| d.kind == Kind::UniqueRecord),
        snapshots: if declarations.values().any(|d| snapshots::handle(d)) {
            ValueTypes::read(artifacts, snapshots::handle)
        } else { ValueTypes::default() },
        patches: patches.into_iter().map(|p| (&p.id, p)).collect(),
        suspending: BTreeSet::new(), by_site, calls, reaches: BTreeMap::new(),
        roots: BTreeMap::new(), dispatch: BTreeMap::new(), actions: BTreeMap::new(),
        declarations, rules, identities,
        seen: HashSet::new(), proofs: vec![], active: vec![], closures: BTreeMap::new(),
    };
    if !loader.snapshots.named.is_empty() {
        loader.collect_suspending_clauses();
    }
    let mut snapshot_functions = loader.check_roots(artifacts, &methods)?;
    if loader.include_snapshot_closures(artifacts)? {
        // 只有发现包含快照的闭包环境才需重查，类型实参及可达目标已经确定。
        loader.seen.clear();
        snapshot_functions = loader.check_roots(artifacts, &methods)?;
    }
    Ok(Instances {
        snapshot_functions,
        closures: loader.closures.into_values().collect(),
        actions: loader.actions.into_values().collect(),
        roots: loader.roots.into_values().collect(),
        dispatch: loader.dispatch.into_values().collect(),
    })
}

fn failure(site: Option<&Source>, message: String) -> String {
    match site {
        Some(site) => format!("{}:{}:{}: 装载失败：{message}", site.file, site.line, site.column),
        None => format!("装载失败：{message}"),
    }
}

fn substitute(ty: &Ty, bindings: &Bindings) -> Ty {
    match ty {
        Ty::Args { slots } => Ty::Args { slots: slots.iter().map(|slot| ArgSlot {
            ty: substitute(&slot.ty, bindings), ..slot.clone()
        }).collect() },
        Ty::Var { name } => bindings.get(name).cloned().unwrap_or_else(|| ty.clone()),
        Ty::Fn(function) => Ty::Fn(function.map_types(|ty| substitute(ty, bindings))),
        Ty::App { head, arg } => Ty::App { head: Box::new(substitute(head, bindings)), arg: Box::new(substitute(arg, bindings)) },
        Ty::Assoc { of, iface, name } => Ty::Assoc { of: Box::new(substitute(of, bindings)), iface: iface.clone(), name: name.clone() },
        _ => ty.clone(),
    }
}

fn bounds(param: &Generic) -> &[Id] {
    match param {
        Generic::Declared { kind: GenericKind::Type { bounds }, .. } => bounds,
        _ => &[],
    }
}

impl<'a> Loader<'a> {
    fn check_roots(&mut self, artifacts: &'a [Artifact], methods: &HashSet<Key>) -> Result<HashSet<Key>, String> {
        let mut snapshot_functions = HashSet::new();
        for (identity, decl) in self.declarations.clone() {
            if !self.snapshots.named.is_empty() && decl.id.derivation().is_none()
                && matches!(decl.kind, Kind::Function | Kind::Action | Kind::Task | Kind::System)
                && (self.snapshots.contains(&decl.api.result)
                    || decl.api.params.iter().any(|s| self.snapshots.contains(&s.ty)))
            {
                snapshot_functions.insert(identity.clone());
            }
            if matches!(decl.kind, Kind::Resource | Kind::Constant | Kind::Registry | Kind::Component)
                && self.snapshots.contains(&decl.api.result)
            {
                return Err(failure(None, format!("不能在 `{}` 中存储临时 WorldSnapshot", name(&decl.id))));
            }
            if decl.generics.is_empty() && decl.body.is_some() && !methods.contains(&identity) {
                self.visit(decl, vec![], vec![], None, None)?;
            }
        }
        for tree in artifacts.iter().flat_map(|artifact| {
            artifact.decls.iter().flat_map(|decl| &decl.members)
                .chain(artifact.extensions.iter().flat_map(|extension| &extension.members))
        })
            .filter_map(|member| member.fallback_tree.as_ref()) {
            self.nodes(&tree.body.nodes, &Bindings::new(), Some(&tree.decl), Some(&tree.body.root))?;
        }
        Ok(snapshot_functions)
    }

    fn select(&mut self, iface: &Id, ty: &Ty, site: Option<&Source>) -> Result<(usize, Bindings), String> {
        let candidates = self.rules.iter().enumerate().filter(|(_, rule)| &rule.1.iface == iface).collect::<Vec<_>>();
        let matched = candidates.iter().filter_map(|&(index, rule)| {
            Some((index, instances::matches(rule, ty, &[], &self.rules)?))
        }).collect::<Vec<_>>();
        let show = |indices: Vec<usize>| if indices.is_empty() { "无".into() } else {
            indices.into_iter().map(|index| name(self.identities[index])).collect::<Vec<_>>().join("、")
        };
        let target = format!("接口 `{}`，具体类型 `{}`", name(iface), serde_json::to_string(ty).unwrap());
        let [(index, bindings)] = matched.as_slice() else {
            return Err(failure(site, if matched.is_empty() {
                format!("不满足接口约束（缺少实现）：{target}；候选实现：{}", show(candidates.iter().map(|(index, _)| *index).collect()))
            } else {
                format!("实现冲突：{target}；匹配实现：{}", show(matched.iter().map(|(index, _)| *index).collect()))
            }));
        };
        let goal = (iface.clone(), ty.clone());
        if !self.proofs.contains(&goal) {
            self.proofs.push(goal);
            let params = self.rules[*index].0.clone();
            for param in &params {
                for bound in bounds(param) { self.select(bound, &bindings[param.name()], site)?; }
            }
            self.proofs.pop();
        }
        Ok((*index, bindings.clone()))
    }

    fn project(&mut self, ty: Ty, site: Option<&Source>, path: &mut Vec<Ty>) -> Result<Ty, String> {
        Ok(match ty {
            Ty::App { head, arg } => Ty::App { head: Box::new(self.project(*head, site, path)?), arg: Box::new(self.project(*arg, site, path)?) },
            Ty::Args { mut slots } => {
                for slot in &mut slots { slot.ty = self.project(slot.ty.clone(), site, path)?; }
                Ty::Args { slots }
            }
            Ty::Fn(mut function) => {
                for param in &mut function.params { param.ty = self.project(param.ty.clone(), site, path)?; }
                function.result = Box::new(self.project(*function.result, site, path)?);
                Ty::Fn(function)
            }
            Ty::Assoc { of, iface, name } => {
                let owner = self.project(*of, site, path)?;
                let (index, bindings) = self.select(&iface, &owner, site)?;
                let goal = Ty::Assoc { of: Box::new(owner), iface, name: name.clone() };
                if path.contains(&goal) { return Err(failure(site, "关联类型投影成环".into())); }
                path.push(goal);
                let item = self.rules[index].1.assoc.get(&name)
                    .ok_or_else(|| failure(site, format!("找不到关联类型 `{name}`")))?;
                let result = self.project(substitute(item, &bindings), site, path)?;
                path.pop();
                result
            }
            _ => ty,
        })
    }

    fn visit(&mut self, decl: &'a Decl, actuals: Vec<Ty>, defaults: Vec<String>, edge: Option<InstanceEdge>, site: Option<&Source>) -> Result<(), String> {
        let mut repeats = false;
        if let Some(edge) = &edge {
            for (start, ancestor) in self.active.iter().enumerate().rev().filter(|(_, frame)| frame.decl.id == decl.id) {
                check_cycle(&self.active[start..], edge, &self.rules)
                    .map_err(|message| failure(site, format!("{message}：`{}`", name(&decl.id))))?;
                repeats |= ancestor.actuals == actuals && ancestor.defaults == defaults;
            }
        }
        if repeats { return Ok(()); }
        let identity = key(&decl.id);
        let reachable = self.reaches.entry(identity.clone()).or_insert_with(|| {
            let mut seen = HashSet::new();
            let mut pending = vec![&identity];
            while let Some(next) = pending.pop() {
                if seen.insert(next.clone()) && let Some(targets) = self.calls.get(next) {
                    pending.extend(targets);
                }
            }
            seen
        });
        if !self.active.iter().any(|frame| reachable.contains(&key(&frame.decl.id))) &&
            !self.seen.insert((identity, serde_json::to_string(&actuals).unwrap(), defaults.clone())) { return Ok(()); }
        let bindings: Bindings = decl.generics.iter().map(|param| param.name().to_owned()).zip(actuals).collect();
        if decl.generics.len() != bindings.len() { return Err(failure(site, "泛型实参数量不符".into())); }
        for param in &decl.generics {
            for bound in bounds(param) { self.select(bound, &bindings[param.name()], site)?; }
        }
        let result = self.project(substitute(&decl.api.result, &bindings), site, &mut vec![])?;
        if decl.body.is_some() && self.unique.contains(&result) {
            return Err(failure(site, format!("函数 `{}` 不能返回 `unique struct` 值", name(&decl.id))));
        }
        for slot in &decl.api.params {
            self.project(substitute(&slot.ty, &bindings), site, &mut vec![])?;
        }
        let actuals = decl.generics.iter().map(|param| bindings[param.name()].clone()).collect();
        self.active.push(Frame { decl, actuals, defaults: defaults.clone(), edge });
        for root in defaults { self.default_tree(decl, &root, &bindings)?; }
        if let Some(body) = &decl.body {
            self.nodes(&body.nodes, &bindings, Some(&decl.id), Some(&body.root))?;
        }
        self.clauses(&decl.id, "$entry", &bindings)?;
        self.active.pop();
        Ok(())
    }

    fn patches_at(&self, owner: &Id, site: &str) -> &[&'a Patch] {
        self.by_site.get(owner).and_then(|sites| sites.get(site)).map_or(&[], Vec::as_slice)
    }

    // 声明和节点上的子句都可以再被织入。子句没有独立调用帧，整条链沿用
    // 宿主的泛型实参，体内的调用点和匿名函数仍归各自的子句所有。
    fn clauses(&mut self, owner: &Id, site: &str, bindings: &Bindings) -> Result<(), String> {
        let mut pending = self.patches_at(owner, site).iter().rev().copied().collect::<Vec<_>>();
        while let Some(patch) = pending.pop() {
            if let Some(body) = &patch.body {
                self.nodes(&body.nodes, bindings, Some(&patch.id), Some(&body.root))?;
                pending.extend(self.patches_at(&patch.id, "$entry").iter().rev());
            }
        }
        Ok(())
    }

    fn nodes(&mut self, nodes: &[Node], bindings: &Bindings, owner: Option<&Id>, result: Option<&str>) -> Result<(), String> {
        let mut collections = collections::Uses::default();
        let mut scope = snapshots::Scope::default();
        for node in nodes {
            let site = Some(&node.site);
            let ty = self.project(substitute(&node.ty, bindings), site, &mut vec![])?;
            let copy = match (&node.op, &ty) {
                (Op::Local { .. }, _) => self.unique.contains(&ty),
                (Op::Load, _) => node.edges.first().is_some_and(|edge| edge.r#use != Use::Consume)
                    && self.unique.contains(&ty),
                (Op::Arguments { .. }, Ty::Args { slots }) => slots.iter()
                    .any(|slot| slot.mode == Mode::Val && self.unique.contains(&slot.ty)),
                _ => false,
            };
            if copy {
                return Err(failure(site, "`unique struct` 值不能复制；请借位置或移交所有权".into()));
            }
            collections.record(node, &ty);
            if !self.snapshots.named.is_empty() {
                scope.record(self, node, &ty, owner, bindings)?;
            }
            if let Op::Resource { id, argument: Some(arg) } = &node.op {
                let actual = self.project(substitute(arg, bindings), site, &mut vec![])?;
                let template = self.declarations.get(&key(id)).ok_or_else(|| failure(site, "找不到状态根".into()))?;
                let [param] = template.generics.as_slice() else { return Err(failure(site, "状态根形参数量不符".into())); };
                for iface in bounds(param) { self.select(iface, &actual, site)?; }
                self.roots.insert(key(&id.specialized(&actual)), (id.clone(), actual));
            }
            if let Op::MakeFn { target } = &node.op {
                let callee = self.declarations.get(&key(target)).copied()
                    .ok_or_else(|| failure(site, format!("函数值目标 `{}` 不存在", name(target))))?;
                // fn(x:T){[x]} 可以保留 x。若 T 被推为 fn()，将它作为 fn(fn())
                // 交给调用方，就会凭空承诺不保留回调。只允许原声明已有此承诺。
                // 位置参数只能接收位置，不能直接接收借用回调。
                if let Ty::Fn(signature) = &ty {
                    let borrowed = |mode: &Mode, ty: &Ty|
                        *mode == Mode::Val && matches!(ty, Ty::Fn(f) if !f.escaping);
                    if signature.params.iter().zip(&callee.api.params)
                        .any(|(input, slot)| borrowed(&input.mode, &input.ty) && !borrowed(&slot.mode, &slot.ty))
                    {
                        return Err(failure(site, "函数值的普通形参不能特化为不逃逸回调，请使用 `escaping`".into()));
                    }
                }
                let types = callee.generics.iter().map(|param| Ty::Var { name: param.name().into() }).collect::<Vec<_>>();
                let actuals = types.iter().map(|ty| {
                    let Ty::Var { name } = ty else { unreachable!() };
                    bindings.get(name).cloned().ok_or_else(|| failure(site, format!("函数值缺少泛型实参 `{name}`")))
                }).collect::<Result<Vec<_>, _>>()?;
                self.closures.insert((key(target), serde_json::to_string(&actuals).unwrap()), (target.clone(), actuals.clone()));
                let edge = self.active.last().map(|_| InstanceEdge::Direct(types));
                self.visit(callee, actuals, vec![], edge, site)?;
            }
            if let Op::Apply { plan } | Op::Start { plan } | Op::Schedule { plan } = &node.op {
                let (id, actuals, edge) = match &plan.target {
                    PlanTarget::Decl(id) => (id.clone(), plan.types.iter().map(|ty| {
                        self.project(substitute(ty, bindings), site, &mut vec![])
                    }).collect::<Result<Vec<_>, _>>()?, self.active.last().map(|_| InstanceEdge::Direct(plan.types.clone()))),
                    PlanTarget::Method { method } => {
                        let ty = self.project(substitute(&method.self_type, bindings), site, &mut vec![])?;
                        let (index, bindings) = self.select(&method.iface, &ty, site)?;
                        let rule = &self.rules[index];
                        let id = rule.1.methods.get(&method.name)
                            .ok_or_else(|| failure(site, format!("找不到接口方法 `{}`", method.name)))?;
                        if let Some(owner) = owner {
                            let site = Anchor { decl: owner.clone(), key: node.key.clone() };
                            self.dispatch.insert((site.clone(), serde_json::to_string(&ty).unwrap()), Dispatch {
                                site, iface: method.iface.clone(), receiver: ty,
                                implementation: self.identities[index].clone(),
                                method: id.clone(), requires_no_exact: !rule.0.is_empty(),
                            });
                        }
                        let edge = self.active.last().map(|_| InstanceEdge::Method { rule: index, receiver: method.self_type.clone() });
                        (id.clone(), rule.0.iter().map(|param| bindings[param.name()].clone()).collect(), edge)
                    }
                };
                if let Some(callee) = self.declarations.get(&key(&id)).copied() {
                    if matches!(node.op, Op::Schedule { .. }) && !actuals.is_empty() {
                        self.actions.entry((key(&id), serde_json::to_string(&actuals).unwrap()))
                            .or_insert_with(|| (id.clone(), actuals.clone()));
                    }
                    if !self.snapshots.named.is_empty() && matches!(node.op, Op::Start { .. } | Op::Schedule { .. }) {
                        let args = callee.generics.iter().map(|p| p.name().to_owned()).zip(actuals.iter().cloned()).collect();
                        let output = self.project(substitute(&callee.api.result, &args), site, &mut vec![])?;
                        if self.snapshots.contains(&output) {
                            return Err(failure(site, "排队的任务和动作不能返回临时 WorldSnapshot".into()));
                        }
                    }
                    let defaults = plan.slots.iter().filter(|(_, origin)| *origin == Origin::DefaultValue)
                        .filter_map(|(key, _)| callee.api.params.iter().find(|slot| &slot.key == key)?.default_root.clone()).collect();
                    self.visit(callee, actuals, defaults, edge, site)?;
                }
            }
            if let Some(owner) = owner {
                self.clauses(owner, &node.key, bindings)?;
            }
        }
        scope.check(nodes, result)?;
        let lookup = |id: &Id| self.declarations.get(&key(id)).copied();
        collections.check(nodes, result, |id| lookup(id).is_some_and(|d| crate::standard::provides(d, lookup)))
    }

    fn default_tree(&mut self, decl: &Decl, root: &str, bindings: &Bindings) -> Result<(), String> {
        let mut pending = vec![root];
        let mut nodes = vec![];
        let mut seen = HashSet::new();
        while let Some(child) = pending.pop() {
            if !seen.insert(child) { continue; }
            let node = decl.default_nodes.iter().find(|node| node.key == child).ok_or("缺默认值节点")?;
            pending.extend(node.edges.iter().map(|edge| edge.child.as_str()));
            nodes.push(node.clone());
        }
        self.nodes(&nodes, bindings, Some(&decl.id), None)
    }
}

fn contains_projection(ty: &Ty) -> bool {
    match ty {
        Ty::Assoc { .. } => true,
        Ty::App { head, arg } => contains_projection(head) || contains_projection(arg),
        Ty::Args { slots } => slots.iter().any(|slot| contains_projection(&slot.ty)),
        Ty::Fn(function) => function.params.iter().any(|param| contains_projection(&param.ty)) || contains_projection(&function.result),
        _ => false,
    }
}

fn symbolic(ty: &Ty) -> bool {
    match ty {
        Ty::Var { .. } => true,
        Ty::App { head, arg } => symbolic(head) || symbolic(arg),
        Ty::Fn(function) => function.params.iter().any(|param| symbolic(&param.ty)) || symbolic(&function.result),
        _ => false,
    }
}

fn might_match(pattern: &Ty, receiver: &Ty) -> bool {
    match (pattern, receiver) {
        (Ty::Var { .. }, _) | (_, Ty::Var { .. }) => true,
        (Ty::App { head, arg }, Ty::App { head: other_head, arg: other_arg }) => {
            might_match(head, other_head) && might_match(arg, other_arg)
        }
        (Ty::Fn(pattern), Ty::Fn(receiver)) => instances::match_function(pattern, receiver, might_match),
        _ => pattern == receiver,
    }
}

fn check_cycle(path: &[Frame<'_>], closing: &InstanceEdge, rules: &[Rule]) -> Result<(), &'static str> {
    let edges: Vec<_> = path.iter().skip(1).map(|frame| (frame.decl, frame.edge.as_ref().unwrap()))
        .chain([(path[0].decl, closing)]).collect();
    if edges.iter().any(|(_, edge)| match edge {
        InstanceEdge::Direct(types) => types.iter().any(contains_projection),
        InstanceEdge::Method { receiver, .. } => contains_projection(receiver),
    }) { return Err("无法证明实例有限：环上有关联类型投影"); }
    for (start, frame) in path.iter().enumerate() {
        let edges = edges[start..].iter().chain(&edges[..start]).copied();
        let Some(mapping) = cycle_mapping(frame.decl, edges, rules) else { continue; };
        let actuals: Bindings = frame.decl.generics.iter().map(|param| param.name().to_owned()).zip(frame.actuals.iter().cloned()).collect();
        let unchanged = frame.decl.generics.iter().zip(&frame.actuals).all(|(param, original)| {
            mapping.get(param.name()).is_some_and(|ty| substitute(ty, &actuals) == *original)
        });
        let mut names = HashSet::new();
        if unchanged || mapping.len() == frame.decl.generics.len() && mapping.values().all(|ty| {
            matches!(ty, Ty::Var { name } if mapping.contains_key(name) && names.insert(name))
        }) { return Ok(()); }
        return Err("多态递归的类型实参不同构");
    }
    Err("无法证明实例有限：环上派发目标不定")
}

fn cycle_mapping<'a>(first: &Decl, edges: impl Iterator<Item = (&'a Decl, &'a InstanceEdge)>, rules: &[Rule]) -> Option<Bindings> {
    let mut mapping: Bindings = first.generics.iter().map(|param| {
        (param.name().to_owned(), Ty::Var { name: param.name().to_owned() })
    }).collect();
    let assumptions: Vec<_> = first.generics.iter().flat_map(|param| {
        bounds(param).iter().map(|iface| (iface.clone(), Ty::Var { name: param.name().to_owned() }))
    }).collect();
    for (decl, edge) in edges {
        mapping = match edge {
            InstanceEdge::Direct(types) => decl.generics.iter().zip(types).map(|(param, ty)| {
                (param.name().to_owned(), substitute(ty, &mapping))
            }).collect(),
            InstanceEdge::Method { rule, receiver } => {
                let implementation = &rules[*rule];
                let receiver = substitute(receiver, &mapping);
                if symbolic(&receiver) && rules.iter().enumerate().any(|(index, candidate)| {
                    index != *rule && candidate.1.iface == implementation.1.iface && might_match(&candidate.1.for_type, &receiver)
                }) {
                    return None;
                }
                instances::matches(implementation, &receiver, &assumptions, rules)?
            }
        };
    }
    Some(mapping)
}
