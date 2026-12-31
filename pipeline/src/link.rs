use faux::{core::*, lineage::Effect};
use faux_exec::abi::{Change, Fact, Names};
use std::collections::{BTreeMap, BTreeSet};

mod patch_order;

pub type Check<T> = Result<T, String>;
type NamesRef<'a> = std::collections::BTreeMap<&'a str, &'a Node>;
pub fn key(id: &Id) -> String {
    format!("{}::{}", id.pkg, id.key_name())
}
pub trait IdentityLedger {
    fn translate(&self, artifact: Artifact, base: &str) -> Check<Artifact>;
}
/// 编号布局和规范键映到实际的注册表、生成器及执行登记的声明。
pub(crate) type EntrySources = Names<Names<[String; 3]>>;

/// 泛型状态有模板、具体实参和投影后真正存储的类型。后者还可能依赖其他模块的声明。
pub(crate) struct RootTemplate {
    pub declaration: Id,
    pub argument: Ty,
    pub result: Ty,
    pub projections: Vec<RootProjection>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RootProjection {
    pub iface: Id,
    pub receiver: Ty,
    pub item: String,
    pub implementation: Id,
    pub requires_no_exact: bool,
}

/// 织入后各个函数、补丁和默认实参的效果，以及其中各个节点的调用和省略的实参的效果。没有
/// 列出的都没有效果。
#[derive(Default)]
pub(crate) struct Reaches {
    pub parts: Names<Effect>,
    pub nodes: Names<Names<Effect>>,
    /// 同组通知共用条件时，条件上的补丁装在哪条通知上。
    pub guards: BTreeMap<Id, Id>,
}

pub struct Linked {
    pub decls: Names<Decl>,
    /// 有定义层的折叠初值只有在最后一个依赖已求出后才对其他初值可见。
    pub(crate) pending_literals: Names<serde_json::Value>,
    pub(crate) root_templates: Names<RootTemplate>,
    pub(crate) entry_sources: EntrySources,
    /// 在声明所属模块中识别。后加的字段不能把普通记录变为调度器协议。
    pub(crate) scheduled_registries: BTreeSet<String>,
    pub(crate) rules: Vec<faux::instances::Rule>,
    pub(crate) closures: Names<(Id, Vec<Ty>)>,
    pub order: Vec<String>,
    pub patches: Vec<Patch>,
    /// 分组内每次执行条件使用同一组节点通知，条件在首条通知上寻址。
    guard_owners: BTreeMap<Id, Id>,
    pub changes: Vec<Change>,
    pub(crate) reach: Reaches,
    pub dispatch: Vec<Dispatch>,
    pub mods: Vec<String>,
    pub domains: Names<Domain>,
}
pub(crate) fn has_variables(ty: &Ty) -> bool {
    match ty {
        Ty::Var { .. } => true,
        Ty::App { head, arg } => has_variables(head) || has_variables(arg),
        Ty::Assoc { of, .. } => has_variables(of),
        Ty::Fn(function) => function.params.iter().any(|param| has_variables(&param.ty)) || has_variables(&function.result),
        _ => false,
    }
}
impl Linked {
    pub(crate) fn guard_owner<'a>(&'a self, patch: &'a Patch) -> &'a Id {
        self.guard_owners.get(&patch.id).unwrap_or(&patch.id)
    }

    pub(crate) fn project(&self, ty: &mut Ty) -> Check<()> {
        self.project_with(ty, &mut |_, _, _| {})
    }
    fn project_with(&self, ty: &mut Ty, selected: &mut impl FnMut(usize, &Ty, &str)) -> Check<()> {
        match ty {
            Ty::App { head, arg } => { self.project_with(head, selected)?; self.project_with(arg, selected)?; }
            Ty::Args { slots } => for slot in slots { self.project_with(&mut slot.ty, selected)?; },
            Ty::Fn(function) => {
                for param in &mut function.params { self.project_with(&mut param.ty, selected)?; }
                self.project_with(&mut function.result, selected)?;
            }
            Ty::Assoc { of, iface, name } => {
                self.project_with(of, selected)?;
                if has_variables(of) { return Ok(()); }
                let (index, bindings) = self.implementation(iface, of)?;
                let item = self.rules[index].1.assoc.get(name)
                    .ok_or_else(|| format!("接口 `{}` 缺少关联类型 `{name}` 的实现", key(iface)))?;
                selected(index, of, name);
                *ty = faux::instances::instantiate(item, &bindings);
                self.project_with(ty, selected)?;
            }
            _ => (),
        }
        Ok(())
    }
    pub(crate) fn method_signature(&self, method: &MethodTarget) -> Check<&Interface> {
        self.decls.get(&key(&method.iface)).filter(|decl| decl.kind == Kind::Interface)
            .and_then(|decl| decl.members.iter().find(|member| member.name == method.name))
            .and_then(|member| member.api.as_ref()).ok_or_else(|| format!("接口 `{}` 没有方法 `{}`", key(&method.iface), method.name))
    }
    pub(crate) fn method_api(&self, method: &MethodTarget) -> Check<Interface> {
        let mut api = self.method_signature(method)?.clone();
        let types = Names::from([("Self".into(), method.self_type.clone())]);
        crate::lower::instantiate(&mut api.result, &types);
        for slot in &mut api.params { crate::lower::instantiate(&mut slot.ty, &types); }
        Ok(api)
    }

    fn implementation(&self, iface: &Id, ty: &Ty) -> Check<(usize, faux::instances::Bindings)> {
        let mut matches = self.rules.iter().enumerate().filter(|(_, rule)| &rule.1.iface == iface)
            .filter_map(|(index, rule)| Some((index, faux::instances::matches(rule, ty, &[], &self.rules)?)));
        let selected = matches.next().ok_or_else(|| format!("接口 `{}` 缺少目标类型的实现", key(iface)))?;
        if matches.next().is_some() { return Err(format!("接口 `{}` 的目标类型实现不唯一", key(iface))); }
        Ok(selected)
    }

    pub(crate) fn call_target(&self, plan: &Plan) -> Check<(&Decl, Vec<Ty>)> {
        let (id, types) = match &plan.target {
            PlanTarget::Decl(id) => (id, plan.types.clone()),
            PlanTarget::Method { method } => {
                let (index, bindings) = self.implementation(&method.iface, &method.self_type)?;
                let rule = &self.rules[index];
                let id = rule.1.methods.get(&method.name).ok_or_else(|| format!("接口 `{}` 没有方法 `{}`", key(&method.iface), method.name))?;
                (id, rule.0.iter().map(|param| bindings[param.name()].clone()).collect())
            }
        };
        let decl = self.decls.get(&key(id)).ok_or_else(|| format!("被调声明不存在：{}", key(id)))?;
        Ok((decl, types))
    }
}
/// 模组里一条扩展声明的归因名。
pub fn extension_source(pkg: &str, target: &str) -> String {
    format!("{pkg}::$extend({target})")
}
pub fn topo(items: &[(String, Vec<String>)], prior: &BTreeSet<String>) -> Check<Vec<String>> {
    let mut seen = prior.clone();
    let mut order = vec![];
    while order.len() < items.len() {
        let (id, _) = items
            .iter()
            .find(|(id, after)| !seen.contains(id) && after.iter().all(|k| seen.contains(k)))
            .ok_or("顺序有环、身份重复或前驱缺失")?;
        seen.insert(id.clone());
        order.push(id.clone());
    }
    Ok(order)
}
fn unique(items: impl IntoIterator<Item = String>) -> bool {
    let mut seen = BTreeSet::new();
    items.into_iter().all(|id| seen.insert(id))
}
const EFFECT_COUNT: usize = 4;
fn bits(effects: &Effects) -> [bool; EFFECT_COUNT] {
    [effects.read, effects.write, effects.suspend, effects.external == Some(true)]
}
/// 织入后多出来的效果位：声明值里没有、实际闭合出来的。
fn added(declared: &Effects, actual: &Effects) -> Effects {
    Effects {
        read: actual.read && !declared.read,
        write: actual.write && !declared.write,
        suspend: actual.suspend && !declared.suspend,
        external: (actual.external == Some(true) && declared.external != Some(true)).then_some(true),
    }
}
/// 效果变化的来源补丁。
///
/// 声明值 `Decl::effects` 是编译器在未织入的程序上算出来的，所以织入后多出来的效果位
/// 一定来自模组：要么模组补丁体的函数体自己带这个效果，要么补丁体把带这个效果的被调者
/// 接进了调用图，要么模组给和型加的 `else` 回退体带这个效果。从函数出发沿效果图的边
/// 走到带该效果位的节点，这条路径上经过的补丁（或扩展）就是来源；各个效果位分别计算
/// 再并起来。
struct EffectSources {
    sources: Names<[BTreeSet<String>; EFFECT_COUNT]>,
}
impl EffectSources {
    fn new(graph: &Names<Vec<String>>, local: &Names<Effects>, origins: &BTreeMap<String, String>) -> Self {
        // reach：从该节点出发能不能走到一个自身函数体带第 b 位的节点。
        let mut reach: Names<[bool; EFFECT_COUNT]> = graph.keys().map(|id| (id.clone(), [false; EFFECT_COUNT])).collect();
        loop {
            let mut changed = false;
            for (id, edges) in graph {
                let own = bits(&local[id]);
                let mut next = reach[id];
                for (index, slot) in next.iter_mut().enumerate() {
                    *slot = *slot || own[index] || edges.iter().any(|child| reach[child][index]);
                }
                if next != reach[id] {
                    reach.insert(id.clone(), next);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        // sources：从该节点出发到第 b 位来源的路径上经过的补丁名。
        let empty = || std::array::from_fn(|_| BTreeSet::new());
        let mut sources: Names<[BTreeSet<String>; EFFECT_COUNT]> = graph.keys().map(|id| (id.clone(), empty())).collect();
        loop {
            let mut changed = false;
            for (id, edges) in graph {
                let mut next = empty();
                for (index, slot) in next.iter_mut().enumerate() {
                    for child in edges {
                        if !reach[child][index] {
                            continue;
                        }
                        if let Some(origin) = origins.get(child) {
                            slot.insert(origin.clone());
                        }
                        slot.extend(sources[child][index].iter().cloned());
                    }
                }
                if next != sources[id] {
                    sources.insert(id.clone(), next);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        Self { sources }
    }

    /// 该函数新增效果位的来源补丁。空集表示新增的效果位不是任何补丁造成的。
    fn blame(&self, id: &str, delta: &Effects) -> BTreeSet<String> {
        let mut blamed = BTreeSet::new();
        for (index, bit) in bits(delta).iter().enumerate() {
            if *bit && let Some(sources) = self.sources.get(id) {
                blamed.extend(sources[index].iter().cloned());
            }
        }
        blamed
    }
}
fn variant_fallback(target: &Id, pkg: &str, member: &Member, prior: &[Member]) -> Check<()> {
    if let Some(tree) = &member.fallback_tree {
        if tree.decl.pkg != pkg || !tree.body.nodes.iter().any(|root| root.key == tree.body.root
            && root.ty == (Ty::Named { id: target.clone() }) && root.access == Access::Value) {
            return Err("变体回退的归属或结果类型不符".into());
        }
        crate::lower::validate_tree(&tree.body.nodes)?;
        let payload = match tree.payload.len() {
            0 if matches!(&member.ty, Ty::Prim { name } if name == "unit") => vec![],
            1 => vec![&member.ty],
            count => crate::lower::tuple_items(&member.ty).filter(|items| items.len() == count)
                .ok_or("变体回退的负载宽度不符")?,
        };
        if !unique(tree.payload.iter().flatten().map(|slot| slot.key.clone())) || tree.payload.iter().zip(payload).any(|(slot, ty)| {
            slot.as_ref().is_some_and(|slot| &slot.ty != ty || slot.mode != Mode::Val || slot.default_root.is_some())
        }) {
            return Err("变体回退的负载槽不符".into());
        }
    } else if !prior.iter().any(|earlier| Some(&earlier.name) == member.fallback.as_ref()
        && (matches!(&earlier.ty, Ty::Prim { name } if name == "unit") || earlier.ty == member.ty)) {
        return Err("变体回退必须指向更早且负载兼容的变体".into());
    }
    Ok(())
}
pub fn link(artifacts: Vec<Artifact>, ledger: Option<&dyn IdentityLedger>) -> Check<Linked> {
    link_modules(artifacts, 1, ledger)
}
pub fn link_modules(
    mut artifacts: Vec<Artifact>,
    hosts: usize,
    ledger: Option<&dyn IdentityLedger>,
) -> Check<Linked> {
    if hosts == 0 || hosts > artifacts.len() {
        return Err("本体模块数量不合法".into());
    }
    let base = artifacts.first().ok_or("缺本体制品")?.base.clone();
    for art in &mut artifacts {
        if art.base != base {
            *art = ledger
                .ok_or("跨版本装载需要身份账")?
                .translate(art.clone(), &base)?;
        }
        if art.format != 1 || art.base != base {
            return Err("格式或本体版本不符".into());
        }
    }
    if !unique(artifacts.iter().map(|a| a.pkg.clone())) {
        return Err("模块身份重复".into());
    }
    let mods = artifacts
        .iter()
        .skip(hosts)
        .map(|a| a.pkg.clone())
        .collect();
    let domains = artifacts
        .iter()
        .map(|a| (a.pkg.clone(), a.domain.clone()))
        .collect();
    let mut decls = Names::new();
    let mut patches = Names::new();
    let mut order = vec![];
    let mut changes = vec![];
    for art in &artifacts {
        for decl in &art.decls {
            crate::composition::interface(&decl.api)?;
            let id = key(&decl.id);
            if decl.id.pkg != art.pkg
                || decls.insert(id.clone(), decl.clone()).is_some()
                || !unique(decl.members.iter().map(|m| m.name.clone()))
                || !unique(decl.api.params.iter().map(|p| p.key.clone()))
                || (decl.kind == Kind::Interface) != decl.assoc.is_some()
                || (decl.kind == Kind::Impl) != decl.implementation.is_some()
                || decl.members.iter().any(|member| member.api.is_some() != (decl.kind == Kind::Interface))
                || decl.assoc.as_ref().is_some_and(|assoc| !unique(assoc.iter().cloned()))
            {
                return Err(format!("声明身份或成员不合法：{id}"));
            }
            order.push(id);
            if decl.kind == Kind::Variant {
                for (index, member) in decl.members.iter().enumerate() {
                    if member.fallback.is_some() || member.fallback_tree.is_some() {
                        variant_fallback(&decl.id, &art.pkg, member, &decl.members[..index])?;
                    }
                }
            }
        }
        for patch in &art.patches {
            let id = key(&patch.id);
            if patch.id.pkg != art.pkg || patches.insert(id, patch.clone()).is_some() {
                return Err("补丁身份不合法".into());
            }
        }
    }
    let mut rules = vec![];
    let mut rule_ids = vec![];
    let scheduled_registries = faux::library::scheduled_registries(|id| decls.get(&key(id)))
        .into_iter().map(key).collect();
    for decl in decls.values() {
        let Some(implementation) = &decl.implementation else { continue; };
        let interface_id = key(&implementation.iface);
        let interface = decls.get(&interface_id).filter(|decl| decl.kind == Kind::Interface)
            .ok_or_else(|| format!("{}：找不到接口 `{interface_id}`", decl.id.pkg))?;
        let rule = (decl.generics.clone(), implementation.clone());
        faux::instances::validate(&rule).map_err(|error| format!("{}：{error}", decl.id.pkg))?;
        rules.push(rule);
        rule_ids.push(decl.id.clone());
        let assoc = interface.assoc.as_ref().unwrap();
        if assoc.len() != implementation.assoc.len()
            || !assoc.iter().all(|name| implementation.assoc.contains_key(name)) || interface.members.len() != implementation.methods.len()
        {
            return Err(format!("{}：接口 `{interface_id}` 的实现绑定不符", decl.id.pkg));
        }
        for member in &interface.members {
            let target = implementation.methods.get(&member.name).and_then(|id| decls.get(&key(id)))
                .filter(|target| target.kind == Kind::Function && target.generics == decl.generics);
            if !target.is_some_and(|target| implementation.matches(member.api.as_ref().unwrap(), &target.api)) {
                return Err(format!("{}：接口 `{interface_id}` 的实现方法 `{}` 签名不符", decl.id.pkg, member.name));
            }
        }
    }
    if patches.keys().any(|k| decls.contains_key(k)) {
        return Err("声明与补丁重名".into());
    }
    for art in &artifacts {
        for ext in &art.extensions {
            let id = key(&ext.target);
            let decl = decls.get_mut(&id).ok_or("扩展目标不存在")?;
            if !matches!(
                decl.kind,
                Kind::Variant
                    | Kind::Record
                    | Kind::Resource
                    | Kind::Component
                    | Kind::UniqueRecord
            ) {
                return Err("不可扩展的声明".into());
            }
            let before = serde_json::to_string(&decl.members).unwrap();
            // 归因到这条扩展声明本身，而不是整个模组。
            let source = extension_source(&art.pkg, &id);
            for member in &ext.members {
                if decl.members.iter().any(|m| m.name == member.name) {
                    return Err("扩展成员重名".into());
                }
                if decl.kind == Kind::Variant {
                    variant_fallback(&ext.target, &art.pkg, member, &decl.members)?;
                } else if member.initial.is_none() {
                    return Err("扩展字段缺默认值".into());
                }
                decl.members.push(member.clone());
                changes.push(Change {
                    key: Fact::Field(id.clone(), member.name.clone()),
                    before: "null".into(),
                    after: serde_json::to_string(member).unwrap(),
                    patch: source.clone(),
                });
            }
            changes.push(Change {
                key: if decl.kind == Kind::Variant {
                    Fact::Variants(id)
                } else {
                    Fact::Layout(id)
                },
                before,
                after: serde_json::to_string(&decl.members).unwrap(),
                patch: source,
            });
        }
    }
    // 回退在匹配处展开，只有词法身份和内部锚点，没有独立的函数边界。
    let mut fallbacks = Names::new();
    for tree in artifacts.iter().flat_map(faux::lineage::fallbacks) {
        let id = key(&tree.decl);
        if decls.contains_key(&id) || patches.contains_key(&id) || fallbacks.insert(id, tree).is_some() {
            return Err("变体回退身份重复".into());
        }
    }
    for art in &artifacts {
        for import in &art.imports {
            let id = key(&import.target);
            let clause = patches.get(&id);
            if clause.is_some() || fallbacks.contains_key(&id) {
                let body = clause.and_then(|p| p.body.as_ref()).or_else(|| fallbacks.get(&id).map(|tree| &tree.body));
                if import.kind != Kind::Function || !import.members.is_empty()
                    || !import.anchor.as_ref().is_some_and(|anchor| body
                        .is_some_and(|body| anchor == "$entry" && clause.is_some_and(|p| !p.advice.is_adjustment())
                            || body.nodes.iter().any(|node| &node.key == anchor)))
                    || !art.patches.iter().any(|p| p.target.decl == import.target
                        && Some(&p.target.key) == import.anchor.as_ref()
                        && p.api.params == import.api.params && p.api.result == import.api.result)
                {
                    return Err(format!("子句引入的锚点或接口不符：{id}"));
                }
                continue;
            }
            let target = decls
                .get(&id)
                .ok_or_else(|| format!("引入目标不存在：{id}"))?;
            if target.kind != import.kind
                || !import.allowed.permits(&target.effects)
                || (target.external_effect() && import.allowed.external == Some(false))
                || !import.members.iter().all(|m| {
                    target
                        .members
                        .iter()
                        .any(|n| m.name == n.name && m.ty == n.ty)
                })
            {
                return Err(format!("引入形状不兼容：{id}"));
            }
            if import.anchor.is_none()
                && (target.api.result != import.api.result
                    || !import
                        .api
                        .params
                        .iter()
                        .all(|slot| target.api.params.iter().any(|current|
                            slot.key == current.key && slot.ty == current.ty && slot.mode == current.mode)))
            {
                return Err(format!("引入签名不兼容：{id}"));
            }
        }
        for ext in &art.extensions {
            if ext.target.pkg != art.pkg
                && !art.imports.iter().any(|import| import.target == ext.target)
            {
                return Err("扩展目标未引入".into());
            }
        }
        for patch in &art.patches {
            if patch.target.decl.pkg != art.pkg
                && !art.imports.iter().any(|import| {
                    import.target == patch.target.decl
                        && import.anchor.as_deref() == Some(patch.target.key.as_str())
                })
            {
                return Err("补丁锚点未引入".into());
            }
        }
    }
    let patches = patch_order::ordered(&artifacts, patches)?;
    let roots = patch_roots(&patches)?;
    faux::check_fallback_exits(&artifacts, &patches)?;
    let mut replacements = BTreeSet::new();
    for patch in &patches {
        let id = key(&patch.target.decl);
        let root = key(roots[&patch.id]);
        let host = decls.get(&root);
        if host.is_none() && !fallbacks.contains_key(&root) {
            return Err(format!("补丁目标不存在：{id}"));
        }
        if patch.advice == Advice::Replace && !replacements.insert(&patch.target) {
            return Err(format!("互斥替换：{id} @ {}", patch.target.key));
        }
        if let Some(body) = &patch.body {
            let nexts = body
                .nodes
                .iter()
                .filter(|node| matches!(node.op, Op::Next { .. }))
                .count();
            if nexts > 0 && patch.advice != Advice::Around {
                return Err("只有包围通知可以进入下层".into());
            }
            if matches!(patch.advice, Advice::Before | Advice::After)
                && body.nodes.iter().any(|node| matches!(node.op, Op::Ret))
            {
                return Err("前后通知不可返回节点结果".into());
            }
        }
        if patch.target.key == "$entry" {
            if let Some(parent) = patches.iter().find(|item| item.id == patch.target.decl) {
                let body = parent.body.as_ref().ok_or("子句入口缺通知体")?;
                if parent.advice.is_adjustment() || !patch.api.params.is_empty()
                    || patch.api.result != crate::stage::node(&body.nodes, &body.root)?.ty {
                    return Err(format!("子句边界签名不符：{id}"));
                }
            } else if host.is_none_or(|host| patch.target.decl != host.id || host.api.params != patch.api.params || host.api.result != patch.api.result) {
                return Err("边界签名不符".into());
            }
        }
    }
    let instances = faux::program_instances(&artifacts)?;
    let guard_owners = patch_order::guard_owners(&artifacts, &patches)?;
    let mut linked = Linked {
        guard_owners,
        decls,
        pending_literals: Names::new(),
        root_templates: Names::new(),
        entry_sources: Names::new(),
        scheduled_registries,
        rules,
        dispatch: instances.dispatch,
        closures: instances.closures.into_iter()
            .map(|(id, types)| (crate::lower::region_key(&id, &types), (id, types))).collect(),
        order,
        patches,
        mods,
        domains,
        changes,
        reach: Reaches::default(),
    };
    for (declaration, argument) in instances.roots {
        let mut root = linked.decls[&key(&declaration)].clone();
        let param = root.generics.remove(0);
        let bindings = Names::from([(param.name().into(), argument.clone())]);
        crate::lower::instantiate(&mut root.api.result, &bindings);
        // 记录每一级关联类型的实际实现。后续新增特化会同时改变布局和受影响的使用者。
        let mut projections = vec![];
        linked.project_with(&mut root.api.result, &mut |index, receiver, item| {
            let (params, rule) = &linked.rules[index];
            projections.push(RootProjection {
                iface: rule.iface.clone(),
                receiver: receiver.clone(),
                item: item.into(),
                implementation: rule_ids[index].clone(),
                requires_no_exact: !params.is_empty(),
            });
        })?;
        root.id = declaration.specialized(&argument);
        let name = key(&root.id);
        linked.root_templates.insert(name.clone(), RootTemplate {
            declaration, argument, result: root.api.result.clone(), projections,
        });
        linked.decls.insert(name, root);
    }
    crate::composition::check(&linked, &artifacts)?;
    linked.verify_effects(&artifacts)?;
    crate::stage::compose_constants(&mut linked)?;
    crate::stage::initials(&mut linked, &Default::default(), false)?;
    Ok(linked)
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum PlaceRoot {
    Local,
    Parameter,
    Elsewhere,
}
// 参数的默认表达式在调用者中求值。每个根有独立的调用图节点，
// 显式实参不连到这里，排队调用仍要计入当场求值的默认实参。
pub(crate) fn default_key(owner: &str, root: &str) -> String {
    format!("$default({owner}@{root})")
}

pub(crate) fn guard_key(id: &Id) -> String {
    format!("$when({})", key(id))
}

pub(crate) fn guard_nodes(patch: &Patch) -> Check<BTreeSet<&str>> {
    let mut visited = BTreeSet::new();
    let Some(root) = patch.when.as_deref() else { return Ok(visited); };
    let body = patch.body.as_ref().ok_or("条件缺类型图")?;
    if !matches!(&crate::stage::node(&body.nodes, root)?.ty, Ty::Prim { name } if name == "bool") {
        return Err(format!("{} 的条件接口不符", key(&patch.id)));
    }
    let index = body.nodes.iter().map(|n| (n.key.as_str(), n)).collect::<NamesRef<'_>>();
    let mut pending = vec![root];
    while let Some(k) = pending.pop() {
        if !visited.insert(k) { continue; }
        let node = *index.get(k).ok_or_else(|| format!("条件缺少节点 {}@{k}", key(&patch.id)))?;
        if matches!(node.op, Op::Next { .. } | Op::Ret) {
            return Err(format!("{} 的条件不能进入下层或返回节点结果", key(&patch.id)));
        }
        pending.extend(node.edges.iter().map(|edge| edge.child.as_str()));
    }
    if !patch.advice.is_adjustment() && (visited.contains(body.root.as_str())
        || body.nodes.iter().any(|n| !visited.contains(n.key.as_str())
            && n.edges.iter().any(|edge| visited.contains(edge.child.as_str())))) {
        return Err(format!("{} 的条件和通知体共用节点", key(&patch.id)));
    }
    Ok(visited)
}

struct EffectPart<'a> {
    id: String,
    params: &'a [Slot],
    nodes: Vec<&'a Node>,
    layers: Vec<String>,
}

struct PlaceScope<'a> {
    params: &'a [Slot],
    positions: NamesRef<'a>,
    bindings: NamesRef<'a>,
}

impl<'a> PlaceScope<'a> {
    fn new(part: &EffectPart<'a>) -> Self {
        let nodes = part.nodes.iter().copied();
        Self {
            params: part.params,
            positions: nodes.clone().map(|n| (n.key.as_str(), n)).collect(),
            bindings: nodes.filter_map(|n| match &n.op {
                Op::Bind { slot } | Op::Alias { slot } => Some((slot.key.as_str(), n)),
                _ => None,
            }).collect(),
        }
    }
}

// 捕获的可写位置沿词法宿主追溯。host 中的局部变量与别名仍然属于原调用。
fn place_root<'a>(
    scopes: &BTreeMap<&'a str, PlaceScope<'a>>,
    hosts: &BTreeMap<&'a str, &'a str>,
    mut owner: &'a str,
    mut place: Option<&'a str>,
) -> PlaceRoot {
    let mut seen = BTreeSet::new();
    while let Some(id) = place {
        if !seen.insert((owner, id)) { return PlaceRoot::Elsewhere; }
        let Some(node) = scopes[owner].positions.get(id) else { return PlaceRoot::Elsewhere; };
        place = match &node.op {
            Op::LocalPos { slot } => {
                let mut name = slot.as_str();
                while let Some(captured) = name.strip_prefix("host.") {
                    let Some(parent) = hosts.get(owner) else { return PlaceRoot::Elsewhere };
                    owner = parent;
                    name = captured;
                }
                let scope = &scopes[owner];
                match scope.bindings.get(name).map(|node| &node.op) {
                    Some(Op::Bind { .. }) => return PlaceRoot::Local,
                    Some(Op::Alias { .. }) => scope.bindings[name].edges.first().map(|e| e.child.as_str()),
                    None if scope.params.iter().any(|p| p.key == name && p.mode == Mode::Inout) => return PlaceRoot::Parameter,
                    _ => return PlaceRoot::Elsewhere,
                }
            }
            Op::Field { .. } | Op::Index | Op::Inside => node.edges.first().map(|e| e.child.as_str()),
            _ => return PlaceRoot::Elsewhere,
        };
    }
    PlaceRoot::Elsewhere
}

impl Linked {
    fn effect_parts(&self) -> Check<Vec<EffectPart<'_>>> {
        let mut parts = Vec::new();
        let mut positions = BTreeMap::new();
        for (id, body, params) in self
            .decls
            .iter()
            .map(|(id, d)| (id.clone(), d.body.as_ref(), d.api.params.as_slice()))
            .chain(self.patches.iter().map(|p| (key(&p.id), p.body.as_ref(), p.api.params.as_slice())))
            .chain(self.decls.values().flat_map(|decl| &decl.members).filter_map(|member| {
                member.fallback_tree.as_ref().map(|tree| (key(&tree.decl), Some(&tree.body), &[][..]))
            }))
        {
            let mut nodes: Vec<_> = body.into_iter().flat_map(|body| &body.nodes).collect();
            let defaults = self.decls.get(&id).map_or(&[][..], |decl| &decl.default_nodes);
            if !unique(nodes.iter().copied().chain(defaults).map(|node| node.key.clone())) {
                return Err("节点身份重复".into());
            }
            if !defaults.is_empty() {
                let index = defaults.iter().map(|n| (n.key.as_str(), n)).collect::<NamesRef<'_>>();
                for root in params.iter().filter_map(|p| p.default_root.as_deref()) {
                    let mut pending = vec![root];
                    let mut visited = BTreeSet::new();
                    let mut tree = vec![];
                    while let Some(k) = pending.pop() {
                        if !visited.insert(k) { continue; }
                        let node = *index.get(k).ok_or_else(|| format!("默认实参缺少节点 {id}@{k}"))?;
                        pending.extend(node.edges.iter().map(|edge| edge.child.as_str()));
                        tree.push(node);
                        positions.insert((id.clone(), node.key.clone()), parts.len());
                    }
                    parts.push(EffectPart { id: default_key(&id, root), params, nodes: tree, layers: vec![] });
                }
                // 旧制品中未分配给形参的节点继续按原声明检查。
                nodes.extend(defaults.iter().filter(|n| !positions.contains_key(&(id.clone(), n.key.clone()))));
            }
            positions.insert((id.clone(), "$entry".into()), parts.len());
            parts.push(EffectPart { id, params, nodes, layers: vec![] });
        }
        for patch in &self.patches {
            // 组合时还可能有另一包向条件调用的函数中织入代码。
            // 单独闭合条件的效果，通知体本身仍可按其契约写入或让出。
            if patch.when.is_none() { continue; }
            let id = key(&patch.id);
            let guard = guard_nodes(patch)?;
            let body = patch.body.as_ref().ok_or("条件缺类型图")?;
            let nodes = body.nodes.iter().filter(|n| guard.contains(n.key.as_str())).collect::<Vec<_>>();
            for node in &nodes {
                positions.insert((id.clone(), node.key.clone()), parts.len());
            }
            parts.push(EffectPart { id: guard_key(&patch.id), params: &[], nodes, layers: vec![] });
            let parent = positions[&(id, "$entry".into())];
            parts[parent].nodes.retain(|node| !guard.contains(node.key.as_str()));
            parts[parent].layers.push(guard_key(&patch.id));
        }
        for patch in &self.patches {
            let owner = key(&patch.target.decl);
            let part = positions.get(&(owner.clone(), patch.target.key.clone()))
                .or_else(|| positions.get(&(owner, "$entry".into()))).ok_or("补丁目标缺失")?;
            parts[*part].layers.push(key(&patch.id));
        }
        Ok(parts)
    }

    pub fn verify_effects(&mut self, artifacts: &[Artifact]) -> Check<()> {
        let mut graph = Names::new();
        let mut effects = Names::new();
        // 真正碰到世界的写：写调用者交来的可写形参不算，把世界里的位置交给可写形参才算。
        let mut world_writes = Names::new();
        let mut yields = Names::new();
        let mut callbacks = BTreeSet::new();
        let mut callback_limits = Names::<Vec<Effects>>::new();
        let parts = self.effect_parts()?;
        let scopes: BTreeMap<_, _> = parts.iter().map(|part| (part.id.as_str(), PlaceScope::new(part))).collect();
        let mut sites = Vec::<(&str, &str, std::ops::Range<usize>, Effect)>::new();
        let hosts = parts.iter().flat_map(|part| part.layers.iter().map(|id| (id.as_str(), part.id.as_str()))).collect();
        for part in &parts {
            let id = part.id.clone();
            let mut touches_world = false;
            let mut fx = Effects {
                read: false,
                write: false,
                suspend: false,
                external: self.decls.get(&id).and_then(|d| {
                    if d.kind == Kind::Function && d.body.is_none() {
                        Some(d.external_effect())
                    } else {
                        d.effects.external.filter(|&flag| !flag)
                    }
                }),
            };
            let mut edges = vec![];
            {
                let positions = &scopes[id.as_str()].positions;
                for &node in &part.nodes {
                    let tick = match node.op {
                        Op::Apply { .. } | Op::CallFn => Some(Tick::Call),
                        Op::Next { .. } => Some(Tick::Next),
                        Op::Loop => Some(Tick::Back),
                        Op::Start { .. } => Some(Tick::Start),
                        Op::Spawn => Some(Tick::Spawn),
                        _ => None,
                    };
                    if node.tick != tick {
                        return Err(format!("{id}/{} 计量事件不符", node.key));
                    }
                    let (start, mut own) = (edges.len(), Effect::default());
                    // 交出去的可写位置在这里记账，被调函数里对形参的写就不必再算一遍。
                    let mut lend = |edge: Option<&Edge>| {
                        touches_world |= edge.is_some_and(|edge| place_root(&scopes, &hosts, &id, Some(edge.child.as_str())) == PlaceRoot::Elsewhere);
                    };
                    match &node.op {
                        Op::Apply { plan } | Op::Arguments { plan } => {
                            let first = edges.len();
                            if let PlanTarget::Method { method } = &plan.target {
                                edges.extend(self.decls.values().filter_map(|decl| decl.implementation.as_ref())
                                    .filter(|implementation| implementation.iface == method.iface)
                                    .filter(|implementation| has_variables(&method.self_type) || self.rules.iter().any(|rule| {
                                        &rule.1 == *implementation && faux::instances::matches(rule, &method.self_type, &[], &self.rules).is_some()
                                    }))
                                    .filter_map(|implementation| implementation.methods.get(&method.name)).map(key));
                            } else {
                                edges.push(key(&self.call_target(plan)?.0.id));
                            }
                            // 实参节点持有交出去的位置；没有单独实参节点的调用自己就是实参节点。
                            let inline = matches!(node.op, Op::Arguments { .. })
                                || !node.edges.iter().any(|edge| positions.get(edge.child.as_str()).is_some_and(|child| matches!(child.op, Op::Arguments { .. })));
                            let mut defaults = vec![];
                            for callee in edges[first..].iter().filter(|_| inline) {
                                let params = self.decls.get(callee).into_iter().flat_map(|decl| &decl.api.params);
                                for (param, (_, origin)) in params.zip(&plan.slots) {
                                    if *origin == Origin::DefaultValue {
                                        let root = param.default_root.as_ref().ok_or("缺少默认实参")?;
                                        defaults.push(default_key(callee, root));
                                    }
                                    if param.mode != Mode::Inout { continue; }
                                    lend(match origin {
                                        Origin::Receiver => node.edges.first(),
                                        Origin::Arg { index } => node.edges.get(*index as usize + usize::from(plan.receiver)),
                                        Origin::DefaultValue => None,
                                    });
                                }
                            }
                            // 实参包可能交给 Start 或 Schedule。只有 Apply 在当前工作进入被调者。
                            if matches!(node.op, Op::Arguments { .. }) {
                                edges.truncate(first);
                            }
                            edges.extend(defaults);
                        }
                        Op::MakeFn { target } | Op::MakeFnInstance { target, .. } => {
                            callbacks.insert(key(target));
                            if let Ty::Fn(signature) = &node.ty {
                                let limit = Effects { external: Some(signature.permits_external()), ..signature.effects.clone() };
                                callback_limits.entry(key(target)).or_default().push(limit);
                            }
                        }
                        Op::CallFn => {
                            let callee = node.edges.first().and_then(|edge| positions.get(edge.child.as_str())).ok_or("函数值调用缺目标")?;
                            let Ty::Fn(function) = &callee.ty else { return Err("调用目标不是函数值".into()); };
                            fx.read |= function.effects.read;
                            fx.write |= function.effects.write;
                            for (edge, param) in node.edges.iter().skip(1).zip(&function.params) {
                                if param.mode == Mode::Inout { lend(Some(edge)); }
                            }
                            touches_world |= function.effects.write;
                            fx.suspend |= function.effects.suspend;
                            if function.permits_external() { fx.external = Some(true); }
                            own = Effect {
                                read: function.effects.read,
                                write: function.effects.write || function.effects.suspend,
                                external: function.permits_external(),
                            };
                        }
                        Op::MatchOn { .. } => {
                            if let Some(subject) = node.edges.first().and_then(|edge| positions.get(edge.child.as_str()))
                                && let Ty::Named { id } = &subject.ty
                                && let Some(decl) = self.decls.get(&key(id))
                            {
                                edges.extend(decl.members.iter().filter_map(|member| {
                                    member.fallback_tree.as_ref().map(|tree| key(&tree.decl))
                                }));
                            }
                        }
                        Op::Next { replace } => {
                            for (name, edge) in replace.iter().zip(&node.edges) {
                                if part.params.iter().any(|p| &p.key == name && p.mode == Mode::Inout) { lend(Some(edge)); }
                            }
                            own = Effect::UNKNOWN;
                        }
                        Op::Yield => {
                            fx.suspend = true;
                            yields.entry(id.clone()).or_insert_with(|| node.key.clone());
                        }
                        Op::Store | Op::Insert | Op::InsertKey => {
                            let root = place_root(&scopes, &hosts, &id, node.edges.first().map(|edge| edge.child.as_str()));
                            fx.write |= root != PlaceRoot::Local;
                            touches_world |= root == PlaceRoot::Elsewhere;
                        }
                        Op::Spawn
                        | Op::Destroy
                        | Op::Install { .. }
                        | Op::Remove { .. }
                        | Op::Emit
                        | Op::Start { .. }
                        | Op::Schedule { .. } => {
                            fx.write = true;
                            touches_world = true;
                        }
                        Op::Resource { .. }
                        | Op::Component { .. }
                        | Op::Events { .. }
                        | Op::Inputs
                        | Op::Snapshot
                        | Op::OpenCursor {
                            source: CursorSource::Rows { .. } | CursorSource::Inputs { .. },
                        }
                        | Op::Query { .. }
                        | Op::Advance => fx.read = true,
                        _ => (),
                    }
                    if edges.len() > start || own != Effect::default() {
                        sites.push((part.id.as_str(), node.key.as_str(), start..edges.len(), own));
                    }
                }
            }
            edges.extend(part.layers.iter().cloned());
            graph.insert(id.clone(), edges);
            world_writes.insert(id.clone(), touches_world);
            effects.insert(id, fx);
        }
        // 条件副本共享修改的效果，不改动捕获位置的词法归属。
        for (peer, owner) in &self.guard_owners {
            graph.entry(guard_key(peer)).or_default().push(guard_key(owner));
        }
        // 传播之前先留一份"只看自己函数体"的效果，效果变化的来源靠它判。
        let local = effects.clone();
        loop {
            let prev = effects.clone();
            let mut spread = false;
            for (id, edges) in &graph {
                if !world_writes[id] && edges.iter().any(|edge| world_writes.get(edge) == Some(&true)) {
                    world_writes.insert(id.clone(), true);
                    spread = true;
                }
                let fx = effects.get_mut(id).unwrap();
                for edge in edges {
                    let callee = prev
                        .get(edge)
                        .ok_or_else(|| format!("调用目标不存在：{edge}"))?;
                    fx.read |= callee.read;
                    fx.write |= callee.write;
                    fx.suspend |= callee.suspend;
                    if callee.external == Some(true) { fx.external = Some(true); }
                }
            }
            if prev == effects && !spread {
                break;
            }
        }
        let mut reach = Reaches { guards: self.guard_owners.clone(), ..Default::default() };
        for (id, fx) in &effects {
            let effect = Effect { read: fx.read, write: world_writes[id] || fx.suspend, external: fx.external == Some(true) };
            if effect != Effect::default() { reach.parts.insert(id.clone(), effect); }
        }
        for (id, node, range, mut effect) in sites {
            for edge in &graph[id][range] { effect.join(reach.parts.get(edge).copied().unwrap_or_default()); }
            if effect != Effect::default() { reach.nodes.entry(id.into()).or_default().insert(node.into(), effect); }
        }
        for patch in self.patches.iter().filter(|p| p.when.is_some()) {
            let id = guard_key(&patch.id);
            if world_writes[&id] || effects[&id].suspend {
                return Err(format!("{} 的 `when` 不能改世界或让出", key(&patch.id)));
            }
        }
        for tree in artifacts.iter().flat_map(faux::lineage::fallbacks) {
            let id = key(&tree.decl);
            let fx = &effects[&id];
            if fx.read || world_writes[&id] || fx.external == Some(true) || fx.suspend {
                return Err(format!("变体回退不能让出、读写世界或调用未声明 pure 的外部操作：{id}"));
            }
        }
        // 效果图里带"模组来源"的节点：补丁体本身、模组给和型加的 `else` 回退体、以及模组新增的接口实现方法。
        let mut origins = self
            .patches
            .iter()
            .map(|patch| (key(&patch.id), key(&patch.id)))
            .collect::<BTreeMap<_, _>>();
        for tree in self
            .decls
            .values()
            .flat_map(|decl| &decl.members)
            .filter_map(|member| member.fallback_tree.as_ref())
            .filter(|tree| self.mods.contains(&tree.decl.pkg))
        {
            origins
                .entry(key(&tree.decl))
                .or_insert_with(|| tree.decl.pkg.clone());
        }
        for decl in self
            .decls
            .values()
            .filter(|decl| self.mods.contains(&decl.id.pkg))
        {
            if let Some(implementation) = &decl.implementation {
                for method in implementation.methods.values() {
                    origins
                        .entry(key(method))
                        .or_insert_with(|| decl.id.pkg.clone());
                }
            }
        }
        let sources = EffectSources::new(&graph, &local, &origins);
        for (id, d) in &self.decls {
            let fx = &effects[id];
            let staged = matches!(d.kind, Kind::Generator | Kind::Entry | Kind::Constant | Kind::Resource);
            if (d.nosuspend
                || callbacks.contains(id)
                || staged
                || self.domains[&d.id.pkg] == Domain::View)
                && fx.suspend
            {
                let mut pending = std::collections::VecDeque::from([vec![id.clone()]]);
                let mut visited = BTreeSet::new();
                while let Some(mut path) = pending.pop_front() {
                    let last = path.last().unwrap();
                    if !visited.insert(last.clone()) {
                        continue;
                    }
                    if let Some(site) = yields.get(last) {
                        path.push(format!("yield#{site}"));
                        return Err(format!("让出到达不可挂起入口：{}", path.join(" → ")));
                    }
                    for target in &graph[last] {
                        if effects[target].suspend {
                            let mut next = path.clone();
                            next.push(target.clone());
                            pending.push_back(next);
                        }
                    }
                }
                return Err(format!("让出到达不可挂起入口：{id} → 未知间接调用"));
            }
            // 写入调用者给出的可写位置不等于写世界。每个取得此函数值的地方都要
            // 复核自己的效果上限，后装的通知也不能把具名函数变成有世界效果的回调。
            let mut actual = fx.clone();
            actual.write &= world_writes[id];
            for limit in callback_limits.get(id).into_iter().flatten() {
                if limit.external == Some(false) && actual.external == Some(true) {
                    return Err(format!("普通函数值超出外调效果上限：{id}"));
                }
                if !limit.permits(&actual) {
                    return Err(format!("函数值超出效果上限：{id}"));
                }
            }
            if d.id.derivation().is_some() && d.kind == Kind::Function && !d.effects.permits(&actual) {
                return Err(format!("派生函数超出效果上限：{id}"));
            }
            if staged && (fx.read || fx.write && world_writes[id] || fx.external == Some(true)) {
                return Err(format!("数据阶段有世界效果：{id}"));
            }
            if self.domains[&d.id.pkg] != Domain::Sim
                && (fx.write && world_writes[id] || (fx.read && self.domains[&d.id.pkg] != Domain::View))
            {
                return Err(format!("域不允许效果：{id}"));
            }
            if *fx != d.effects {
                // `patch` 填造成这次变化的那几条补丁名；若新增的效果位追不到补丁
                // （声明值本来比织入后的值宽），留空串，由归因方报"无直接补丁记录"。
                let patch = sources.blame(id, &added(&d.effects, fx)).into_iter().collect::<Vec<_>>().join(",");
                self.changes.push(Change {
                    key: Fact::Effects(id.clone()),
                    before: serde_json::to_string(&d.effects).unwrap(),
                    after: serde_json::to_string(fx).unwrap(),
                    patch,
                })
            }
        }
        for art in artifacts {
            for import in &art.imports {
                let target = key(&import.target);
                let mut actual = effects[&target].clone();
                actual.write &= world_writes[&target];
                if !import.allowed.permits(&actual) {
                    return Err("织入后超出引入效果".into());
                }
            }
        }
        self.reach = reach;
        Ok(())
    }
}
