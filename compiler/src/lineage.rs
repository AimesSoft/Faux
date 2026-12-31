use crate::core::{Anchor, Artifact, Body, Decl, Id, Interface, Node, Op, Patch, Slot, VariantFallback};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Move<T> {
    pub from: T,
    pub to: Vec<T>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Revision {
    pub prior: String,
    pub later: String,
    pub declarations: Vec<Move<Id>>,
    pub anchors: Vec<Move<Anchor>>,
    #[serde(default)]
    pub fields: Vec<Move<FieldId>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bindings: Vec<Move<BindingId>>,
}

#[path = "lineage_bindings.rs"]
mod bindings;
pub use bindings::{visible_fallback_slots, visible_patch_slots, visible_slots};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BindingId {
    pub owner: Id,
    pub slot: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldId {
    pub owner: Id,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Publication {
    #[serde(flatten)]
    pub artifact: Artifact,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub revisions: Vec<Revision>,
}

fn nodes(decl: &Decl) -> impl Iterator<Item = &Node> {
    decl.default_nodes.iter().chain(decl.body.iter().flat_map(|body| &body.nodes))
}

/// 声明和通知都有词法作用域。子句没有独立的调用入口，也不拥有目标的默认值树。
#[derive(Clone, Copy)]
pub struct Scope<'a> {
    pub id: &'a Id,
    pub api: &'a Interface,
    pub default_nodes: &'a [Node],
    pub body: Option<&'a Body>,
}

impl<'a> Scope<'a> {
    pub fn nodes(self) -> impl Iterator<Item = &'a Node> {
        self.default_nodes.iter().chain(self.body.into_iter().flat_map(|body| &body.nodes))
    }

    /// 自己的默认值，依次为形参名和根。通知沿用目标的签名，其中的根是目标的节点。
    pub fn defaults(self) -> impl Iterator<Item = (&'a str, &'a str)> {
        self.api.params.iter().filter_map(move |slot| {
            let root = slot.default_root.as_deref()?;
            self.default_nodes.iter().any(|node| node.key == root).then_some((slot.key.as_str(), root))
        })
    }
}

impl<'a> From<&'a Decl> for Scope<'a> {
    fn from(decl: &'a Decl) -> Self {
        Scope { id: &decl.id, api: &decl.api, default_nodes: &decl.default_nodes, body: decl.body.as_ref() }
    }
}

impl<'a> From<&'a Patch> for Scope<'a> {
    fn from(patch: &'a Patch) -> Self {
        Scope { id: &patch.id, api: &patch.api, default_nodes: &[], body: patch.body.as_ref() }
    }
}

pub fn scopes(artifact: &Artifact) -> impl Iterator<Item = Scope<'_>> {
    artifact.decls.iter().map(Scope::from).chain(artifact.patches.iter().map(Scope::from))
}

pub fn fallbacks(artifact: &Artifact) -> impl Iterator<Item = &VariantFallback> {
    artifact.decls.iter().flat_map(|decl| &decl.members)
        .chain(artifact.extensions.iter().flat_map(|extension| &extension.members))
        .filter_map(|member| member.fallback_tree.as_ref())
}

fn all_nodes(artifact: &Artifact) -> impl Iterator<Item = (&Id, &Node)> {
    scopes(artifact).flat_map(|scope| scope.nodes().map(move |node| (scope.id, node)))
        .chain(fallbacks(artifact).flat_map(|tree| tree.body.nodes.iter().map(|node| (&tree.decl, node))))
}

/// 写出匿名函数的作用域。同组的各条通知共用一个派生身份，身份里的名字总是首条，因此按
/// `MakeFn` 所在的位置找。条件在各条里都有一份，取首条。
pub fn enclosing<'a>(artifact: &'a Artifact, closure: &Id) -> Option<&'a Id> {
    all_nodes(artifact)
        .find(|(_, node)| matches!(&node.op, Op::MakeFn { target } if target == closure))
        .map(|(id, _)| id)
}

pub fn scope_nodes<'a>(artifact: &'a Artifact, owner: &Id) -> Vec<&'a Node> {
    all_nodes(artifact).filter(|(id, _)| *id == owner).map(|(_, node)| node).collect()
}

fn body_of<'a>(artifact: &'a Artifact, owner: &Id) -> Option<&'a Body> {
    scopes(artifact).find(|scope| scope.id == owner).and_then(|scope| scope.body)
        .or_else(|| fallbacks(artifact).find(|tree| &tree.decl == owner).map(|tree| &tree.body))
}

fn named(node: &Node) -> bool {
    let key = node.key.as_str();
    node.named || !key.starts_with('@') && !key.bytes().all(|byte| byte.is_ascii_digit())
        && !key.strip_prefix(['e', 'b', 's']).is_some_and(|suffix| {
            let digits = suffix.split('$').next().unwrap();
            !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
        })
}

/// 在临时值上取字段或下标时，发射器用一次局部绑定保存基值。
/// 独立编译的本体可能没有外层整式块，这个 Bind 自身就是值锚点。
pub fn temporary_projection<'a>(node: &Node, find: impl Fn(&str) -> Option<&'a Node>) -> Option<&'a Node> {
    use crate::core::{Mode, Use};
    let Op::Bind { slot } = &node.op else { return None; };
    if slot.mode != Mode::Val || !slot.key.starts_with("record$") { return None; }
    let [_, rest] = node.edges.as_slice() else { return None; };
    let read = find(&rest.child)?;
    let [edge] = read.edges.as_slice() else { return None; };
    if read.op != Op::Load || edge.r#use != Use::Forward { return None; }
    let part = find(&edge.child)?;
    if !matches!(part.op, Op::Field { .. } | Op::Index) { return None; }
    let root = find(&part.edges.first()?.child)?;
    matches!(&root.op, Op::LocalPos { slot: key } if *key == slot.key).then_some(part)
}

pub fn publish(mut artifact: Artifact, base: String, prior: Option<Publication>, manual: Vec<Move<Anchor>>) -> Result<Publication, String> {
    publish_with_keys(&mut artifact, base, prior, manual).map(|(revisions, _)| Publication { artifact, revisions })
}

pub(crate) fn publish_with_keys(artifact: &mut Artifact, base: String, prior: Option<Publication>, manual: Vec<Move<Anchor>>) -> Result<(Vec<Revision>, BTreeMap<Anchor, Anchor>), String> {
    artifact.base = base;
    let revisions = if let Some(prior) = prior {
        let mut step = revision(&prior.artifact, &artifact, manual)?;
        for past in &prior.revisions {
            for entry in &past.declarations {
                if entry.from.derivation().is_some() || entry.to.contains(&entry.from) { continue; }
                if scopes(artifact).any(|scope| *scope.id == entry.from)
                    && !prior.artifact.patches.iter().any(|patch| patch.id == entry.from) {
                    let renamed_back = step.declarations.iter().any(|current| current.from != entry.from && current.to.contains(&entry.from));
                    let reason = if renamed_back { "声明改名成环" } else { "声明旧名被占用" };
                    return Err(format!("{reason}：{}.{}", entry.from.pkg, entry.from.name));
                }
            }
            for entry in &past.fields {
                let owner = follow(entry.from.owner.clone(), &path(&prior.revisions, &past.prior, &prior.artifact.base)?, |step| &step.declarations);
                let Ok(owner) = owner else { continue; };
                let Some(owner) = step.declarations.iter().find(|current| current.from == owner).and_then(|current| match current.to.as_slice() {
                    [owner] => Some(owner), _ => None,
                }) else { continue; };
                if entry.to.iter().any(|field| field.name == entry.from.name) { continue; }
                if artifact.decls.iter().any(|decl| &decl.id == owner && decl.members.iter().any(|member| member.name == entry.from.name)) {
                    let renamed_back = step.fields.iter().any(|current| current.from.name != entry.from.name && current.to.iter().any(|field| &field.owner == owner && field.name == entry.from.name));
                    let reason = if renamed_back { "字段改名成环" } else { "字段旧名被占用" };
                    return Err(format!("{reason}：{}.{}", owner.name, entry.from.name));
                }
            }
        }
        if prior.revisions.iter().any(|prev| prev.prior == step.later || prev.later == step.later) {
            return Err(format!("本体版本已经使用：{}", step.later));
        }
        let mut revisions = prior.revisions;
        let keys = renumber(artifact, &prior.artifact, &revisions, &mut step)?;
        revisions.push(step);
        (revisions, keys)
    } else {
        if !manual.is_empty() { return Err("手工锚点映射需要上一版本的制品".into()); }
        (vec![], BTreeMap::new())
    };
    Ok(revisions)
}

fn renumber(artifact: &mut Artifact, prior: &Artifact, history: &[Revision], step: &mut Revision) -> Result<BTreeMap<Anchor, Anchor>, String> {
    let mut reserved: BTreeSet<_> = all_nodes(prior).map(|(_, node)| node.key.clone()).collect();
    for entry in history.iter().chain(std::iter::once(&*step)).flat_map(|revision| &revision.anchors) {
        reserved.insert(entry.from.key.clone());
        reserved.extend(entry.to.iter().map(|to| to.key.clone()));
    }
    let mut inherited = BTreeMap::new();
    for entry in &step.anchors {
        if let [to] = entry.to.as_slice() && to.key != "$entry" {
            if inherited.insert(to.clone(), entry.from.key.clone()).is_some() {
                return Err(format!("锚点合并不能沿用多个编号：{} @ {}", to.decl.name, to.key));
            }
        }
    }
    let mut keys = BTreeMap::<Anchor, String>::new();
    let mut closure_sources = BTreeMap::new();
    let mut counter = 0;
    let mut assigned = BTreeSet::new();
    for (owner, node) in all_nodes(artifact) {
            let anchor = Anchor { decl: owner.clone(), key: node.key.clone() };
            let key = if named(node) { node.key.clone() } else if let Some(key) = inherited.get(&anchor) {
                key.clone()
            } else {
                loop {
                    counter += 1;
                    let key = format!("@{counter}");
                    if reserved.insert(key.clone()) { break key; }
                }
            };
            if !assigned.insert((owner, key.clone())) { return Err(format!("持久编号重复：{} @ {key}", owner.name)); }
            if let Op::MakeFn { target } = &node.op && target.derivation().is_some() {
                closure_sources.insert(target.clone(), (owner.clone(), key.clone()));
            }
            keys.insert(anchor, key);
    }
    fn derived(id: &Id, sources: &BTreeMap<Id, (Id, String)>) -> Id {
        if let Some((owner, key)) = sources.get(id) { Id::derived(derived(owner, sources), key.clone()) } else { id.clone() }
    }
    let rekey = |owner: &Id, key: &mut String| {
        if let Some(next) = keys.get(&Anchor { decl: owner.clone(), key: key.clone() }) { key.clone_from(next); }
    };
    let target = |anchor: &mut Anchor| {
        rekey(&anchor.decl, &mut anchor.key);
        anchor.decl = derived(&anchor.decl, &closure_sources);
    };
    let update = |owner: &Id, node: &mut Node| {
        rekey(owner, &mut node.key);
        for edge in &mut node.edges { rekey(owner, &mut edge.child); }
        if let Op::MakeFn { target } = &mut node.op { *target = derived(target, &closure_sources); }
    };
    for decl in &mut artifact.decls {
        let owner = decl.id.clone();
        for slot in &mut decl.api.params {
            if let Some(root) = &mut slot.default_root { rekey(&owner, root); }
        }
        for node in &mut decl.default_nodes { update(&owner, node); }
        if let Some(body) = &mut decl.body {
            rekey(&owner, &mut body.root);
            for node in &mut body.nodes { update(&owner, node); }
        }
        decl.id = derived(&owner, &closure_sources);
    }
    for tree in artifact.decls.iter_mut().flat_map(|decl| &mut decl.members)
        .chain(artifact.extensions.iter_mut().flat_map(|extension| &mut extension.members))
        .filter_map(|member| member.fallback_tree.as_mut()) {
        rekey(&tree.decl, &mut tree.body.root);
        for node in &mut tree.body.nodes { update(&tree.decl, node); }
    }
    for patch in &mut artifact.patches {
        if let Some(root) = &mut patch.when { rekey(&patch.id, root); }
        if let Some(body) = &mut patch.body {
            rekey(&patch.id, &mut body.root);
            for node in &mut body.nodes { update(&patch.id, node); }
        }
        for root in patch.api.params.iter_mut().filter_map(|slot| slot.default_root.as_mut()) { rekey(&patch.target.decl, root); }
        target(&mut patch.target);
    }
    for import in &mut artifact.imports {
        for root in import.api.params.iter_mut().filter_map(|slot| slot.default_root.as_mut()) { rekey(&import.target, root); }
        if let Some(key) = &mut import.anchor { rekey(&import.target, key); }
        import.target = derived(&import.target, &closure_sources);
    }
    for entry in &mut step.anchors { for anchor in &mut entry.to { target(anchor); } }
    for entry in &mut step.declarations { for id in &mut entry.to { *id = derived(id, &closure_sources); } }
    for entry in &mut step.bindings { for id in &mut entry.to { id.owner = derived(&id.owner, &closure_sources); } }
    Ok(keys.keys().cloned().map(|from| {
        let mut to = from.clone();
        target(&mut to);
        (from, to)
    }).collect())
}

#[path = "lineage_diff.rs"]
mod diff;
#[path = "lineage_callee.rs"]
mod callee;
pub use callee::{Calls as CallBindings, Context, Effect, Installed, Outside, PatternInput, Reach, Source as CallSource, callee_source, repeats, same_callee};

/// case 的负载在进入通知前由模式绑定。编号会随文件里的其他声明移动，
/// 自动对应要求标签、嵌套位置、字面模式和作者写的名字均相同。
fn case_payload<'a>(old: &'a Patch, new: &'a Patch) -> Option<Vec<(&'a str, &'a str)>> {
    use crate::core::{Advice, Pattern};
    fn visit<'a>(a: &'a Pattern, b: &'a Pattern, slots: &mut Vec<(&'a str, &'a str)>) -> bool {
        match (a, b) {
            (Pattern::Bind { slot: a }, Pattern::Bind { slot: b }) if name_of_slot(a) == name_of_slot(b) => {
                slots.push((a, b));
                true
            }
            (Pattern::Tag { name: a, .. }, Pattern::Tag { name: b, .. }) if a != b => false,
            (Pattern::Tag { payload: a, .. }, Pattern::Tag { payload: b, .. })
            | (Pattern::Tuple { items: a }, Pattern::Tuple { items: b }) =>
                a.len() == b.len() && a.iter().zip(b).all(|(left, right)| visit(left, right, slots)),
            _ => a == b,
        }
    }
    let (Advice::ExtraCase { pattern: a }, Advice::ExtraCase { pattern: b }) = (&old.advice, &new.advice) else {
        return None;
    };
    let mut slots = vec![];
    visit(a, b, &mut slots).then_some(slots)
}

fn map_clauses(old: &Artifact, new: &Artifact, manual: &[Move<Anchor>], step: &mut Revision) -> Result<(), String> {
    for before in &old.patches {
        let explicit = manual.iter().filter(|entry| entry.from.decl == before.id)
            .flat_map(|entry| &entry.to).map(|anchor| &anchor.decl).collect::<BTreeSet<_>>();
        if explicit.iter().any(|id| !new.patches.iter().any(|patch| patch.id == **id)) {
            return Err(format!("子句不能重绑到普通声明：{}", before.id.name));
        }
        // 重新构造的同名通知可能来自另一次修改。没有显式对应时，仅接纳
        // 同一目标、通知类型和完整的结构化主体，忽略源码坐标和临时编号。
        let mut candidates = vec![];
        for after in &new.patches {
            let same = if !explicit.is_empty() {
                explicit.contains(&after.id)
            } else if before.id == after.id && before.target == after.target && before.linear == after.linear
                && (before.advice == after.advice || case_payload(before, after).is_some()) {
                match (&before.body, &after.body) {
                    (Some(a), Some(b)) => diff::same_tree((old, &before.id, &a.nodes, &a.root), (new, &after.id, &b.nodes, &b.root))?
                        && match (&before.when, &after.when) {
                            (None, None) => true,
                            (Some(left), Some(right)) => diff::same_tree((old, &before.id, &a.nodes, left),
                                (new, &after.id, &b.nodes, right))?,
                            _ => false,
                        },
                    (None, None) => before.api == after.api,
                    _ => false,
                }
            } else { false };
            if same { candidates.push(after); }
        }
        step.declarations.push(Move { from: before.id.clone(), to: candidates.iter().map(|patch| patch.id.clone()).collect() });
        let next = match candidates.as_slice() { [patch] => Some(*patch), _ => None };
        let Some(body) = &before.body else { continue; };
        if !before.advice.is_adjustment() {
            let from = Anchor { decl: before.id.clone(), key: "$entry".into() };
            let to = candidates.iter().filter(|patch| !patch.advice.is_adjustment())
                .map(|patch| Anchor { decl: patch.id.clone(), key: "$entry".into() }).collect();
            step.anchors.push(manual.iter().find(|entry| entry.from == from).cloned().unwrap_or(Move { from, to }));
        }
        let result = |patch: &Patch| matches!(patch.advice, crate::core::Advice::Map | crate::core::Advice::After)
            .then(|| BindingId { owner: patch.id.clone(), slot: "$result".into() });
        if let Some(from) = result(before) {
            step.bindings.push(Move { from, to: candidates.iter().filter_map(|patch| result(patch)).collect() });
        }
        if let Some(slots) = case_payload(before, before) {
            for (slot, _) in slots {
                let from = BindingId { owner: before.id.clone(), slot: slot.to_owned() };
                let to = candidates.iter().filter_map(|after| {
                    let (_, slot) = case_payload(before, after)?.into_iter().find(|(key, _)| *key == slot)?;
                    Some(BindingId { owner: after.id.clone(), slot: slot.to_owned() })
                }).collect();
                step.bindings.push(Move { from, to });
            }
        }
        let mut matched = next.and_then(|patch| patch.body.as_ref().map(|later| (patch, later)))
            .map(|(patch, later)| diff::compare((old, &before.id, &body.nodes, &body.root),
                (new, &patch.id, &later.nodes, &later.root), manual)).transpose()?.unwrap_or_default();
        if let (Some(left), Some(patch)) = (&before.when, next)
            && let (Some(right), Some(later)) = (&patch.when, &patch.body) {
            matched.extend(diff::compare((old, &before.id, &body.nodes, left),
                (new, &patch.id, &later.nodes, right), manual)?);
        }
        for node in &body.nodes {
            let from = Anchor { decl: before.id.clone(), key: node.key.clone() };
            if let Some(entry) = manual.iter().find(|entry| entry.from == from) {
                step.anchors.push(entry.clone());
            } else {
                let to = matched.get(node.key.as_str()).map(|key| Anchor {
                    decl: next.unwrap().id.clone(), key: (*key).into(),
                });
                step.anchors.push(Move { from, to: to.into_iter().collect() });
            }
        }
    }
    Ok(())
}

fn unchanged_nodes<'a>(old: &'a Decl, new: &'a Decl, before_artifact: &'a Artifact, after_artifact: &'a Artifact, manual: &[Move<Anchor>]) -> Result<BTreeMap<&'a str, &'a str>, String> {
    let mut matched = BTreeMap::new();
    let mut compare = |before_nodes: &'a [Node], before_root: &'a str, after_nodes: &'a [Node], after_root: &'a str| -> Result<(), String> {
        matched.extend(diff::compare((before_artifact, &old.id, before_nodes, before_root), (after_artifact, &new.id, after_nodes, after_root), manual)?);
        Ok(())
    };
    if let Some((before, after)) = old.body.as_ref().zip(new.body.as_ref()) {
        compare(&before.nodes, &before.root, &after.nodes, &after.root)?;
    }
    for before in &old.api.params {
        let after = new.api.params.iter().find(|slot| slot.key == before.key);
        if let Some((before, after)) = before.default_root.as_ref().zip(after.and_then(|slot| slot.default_root.as_ref())) {
            compare(&old.default_nodes, before, &new.default_nodes, after)?;
        }
    }
    Ok(matched)
}

pub fn revision(old: &Artifact, new: &Artifact, manual: Vec<Move<Anchor>>) -> Result<Revision, String> {
    if old.pkg != new.pkg || old.base == new.base { return Err("身份账需要同一模块的两个不同版本".into()); }
    correspondence(old, new, manual)
}

/// 修订已绑定的锚点时，只确认该位置本身。其捕获的局部仍须能由两份类型图
/// 唯一对应。不能按 host 后的名字在新作用域里另找一个同名槽。
pub fn same_captures(old: &Artifact, new: &Artifact, anchor: &Anchor, before: &[Slot], after: &[Slot]) -> bool {
    if before == after { return true; }
    if before.len() != after.len() || old.pkg != new.pkg { return false; }
    let chosen = Move { from: anchor.clone(), to: vec![anchor.clone()] };
    let Ok(step) = correspondence(old, new, vec![chosen]) else { return false };
    before.iter().zip(after).all(|(a, b)| {
        if a.ty != b.ty || a.mode != b.mode { return false; }
        if a.key == b.key { return true; }
        let binding = |slot: &Slot| BindingId { owner: anchor.decl.clone(), slot: slot.key.clone() };
        let from = binding(a);
        step.bindings.iter().any(|m| m.from == from && m.to == [binding(b)])
    })
}

fn correspondence(old: &Artifact, new: &Artifact, manual: Vec<Move<Anchor>>) -> Result<Revision, String> {
    let mut step = Revision { prior: old.base.clone(), later: new.base.clone(), declarations: vec![], anchors: vec![], fields: vec![], bindings: vec![] };
    let mut aliases = BTreeMap::<Id, Vec<&Decl>>::new();
    for after in &new.decls {
        let Some(was) = &after.was else { continue; };
        if old.decls.iter().any(|before| before.id == after.id && before.was == after.was) { continue; }
        let path = was.join(".");
        let before = old.decls.iter().find(|before| before.id.name == path || format!("{}.{}", before.id.pkg, before.id.name) == path)
            .ok_or_else(|| format!("`was {path}` 的旧声明不存在"))?;
        if before.id == after.id { return Err(format!("声明改名成环：{path}")); }
        if new.decls.iter().any(|decl| decl.id == before.id) { return Err(format!("声明旧名被占用：{path}")); }
        if before.kind != after.kind { return Err(format!("`was {path}` 的声明种类改变")); }
        aliases.entry(before.id.clone()).or_default().push(after);
    }
    let available = |artifact: &Artifact, anchor: &Anchor| artifact.decls.iter().any(|decl|
        decl.id == anchor.decl && (anchor.key == "$entry" || nodes(decl).any(|node| node.key == anchor.key)))
        || artifact.patches.iter().any(|patch| patch.id == anchor.decl
            && patch.body.as_ref().is_some_and(|body| anchor.key == "$entry" && !patch.advice.is_adjustment()
                || body.nodes.iter().any(|node| node.key == anchor.key)))
        || fallbacks(artifact).any(|tree| tree.decl == anchor.decl && tree.body.nodes.iter().any(|node| node.key == anchor.key));
    for (index, entry) in manual.iter().enumerate() {
        if !available(old, &entry.from) || !entry.to.iter().all(|dest| available(new, dest)) {
            return Err(format!("手工身份项的起点或终点不存在：{} @ {}", entry.from.decl.name, entry.from.key));
        }
        if manual[..index].iter().any(|prior| prior.from == entry.from) {
            return Err(format!("手工身份项重复：{} @ {}", entry.from.decl.name, entry.from.key));
        }
    }
    map_clauses(old, new, &manual, &mut step)?;
    // 回退可以是子句和匿名函数的词法宿主。先按所属类型和变体对应，
    // 才能让插入普通声明后序号变化的扩展参与跨版迁移。
    for before in &old.decls {
        let after = match aliases.get(&before.id).map(Vec::as_slice) {
            Some([decl]) => Some(*decl),
            Some(_) => None,
            None => new.decls.iter().find(|decl| decl.id == before.id),
        };
        for member in &before.members {
            let Some(tree) = &member.fallback_tree else { continue; };
            let next = after.and_then(|decl| decl.members.iter().find(|candidate| candidate.name == member.name))
                .and_then(|member| member.fallback_tree.as_ref());
            map_fallback(tree, next, old, new, &manual, &mut step)?;
        }
    }
    for extension in &old.extensions {
        for member in &extension.members {
            let Some(tree) = &member.fallback_tree else { continue; };
            let next = new.extensions.iter().filter(|next| next.target == extension.target).flat_map(|next| &next.members)
                .find(|next| next.name == member.name).and_then(|member| member.fallback_tree.as_ref());
            map_fallback(tree, next, old, new, &manual, &mut step)?;
        }
    }
    fn depth(id: &Id) -> usize { id.derivation().map_or(0, |derived| 1 + depth(&derived.owner)) }
    let mut declarations = old.decls.iter().collect::<Vec<_>>();
    declarations.sort_by_key(|decl| depth(&decl.id));
    for before in declarations {
        let candidates = if before.id.derivation().is_some() {
            let source = all_nodes(old)
                .find(|(_, node)| matches!(&node.op, Op::MakeFn { target } if *target == before.id))
                .map(|(owner,node)| Anchor { decl: owner.clone(), key: node.key.clone() });
            let destinations = source.and_then(|source| step.anchors.iter().find(|entry| entry.from == source));
            new.decls.iter().filter(|after| destinations.is_some_and(|entry| entry.to.iter().any(|anchor| {
                all_nodes(new).any(|(owner,node)| *owner == anchor.decl && node.key == anchor.key
                    && matches!(&node.op, Op::MakeFn { target } if *target == after.id))
            }))).collect()
        } else { aliases.get(&before.id).cloned().unwrap_or_else(|| new.decls.iter().filter(|after| after.id == before.id).collect()) };
        step.declarations.push(Move { from: before.id.clone(), to: candidates.iter().map(|decl| decl.id.clone()).collect() });
        let after = match candidates.as_slice() { [after] => Some(*after), _ => None };
        for current in &candidates {
            let mut fields = BTreeMap::<String, Vec<String>>::new();
            for member in &current.members {
                let Some(was) = &member.was else { continue; };
                if before.members.iter().any(|prior| prior.name == member.name && prior.was == member.was) { continue; }
                let path = was.join(".");
                let prior = before.members.iter().find(|prior| path == prior.name || path == format!("{}.{}", before.id.name, prior.name)
                    || path == format!("{}.{}.{}", before.id.pkg, before.id.name, prior.name))
                    .ok_or_else(|| format!("`was {path}` 的旧字段不存在"))?;
                if member.name == prior.name { return Err(format!("字段改名成环：{path}")); }
                if current.members.iter().any(|item| item.name == prior.name) { return Err(format!("字段旧名被占用：{path}")); }
                fields.entry(prior.name.clone()).or_default().push(member.name.clone());
            }
            for member in &before.members {
                let names = fields.remove(&member.name).unwrap_or_else(|| current.members.iter().filter(|item| item.name == member.name)
                    .map(|item| item.name.clone()).collect());
                step.fields.push(Move { from: FieldId { owner: before.id.clone(), name: member.name.clone() },
                    to: names.into_iter().map(|name| FieldId { owner: current.id.clone(), name }).collect() });
            }
        }
        let unchanged = after.map(|decl| unchanged_nodes(before, decl, old, new, &manual)).transpose()?.unwrap_or_default();
        for (key, source) in std::iter::once(("$entry", None)).chain(nodes(before).map(|node| (node.key.as_str(), Some(node)))) {
            let from = Anchor { decl: before.id.clone(), key: key.into() };
            if let Some(entry) = manual.iter().find(|entry| entry.from == from) {
                step.anchors.push(entry.clone());
                continue;
            }
            let destination = after.and_then(|_| {
                if source.is_none() { Some(key) } else { unchanged.get(key).copied() }
            });
            step.anchors.push(Move { from, to: destination.map(|key| Anchor {
                decl: after.unwrap().id.clone(), key: key.into(),
            }).into_iter().collect() });
        }
    }
    fn name(slot: &str) -> &str { slot.rsplit_once(['@', '$']).map_or(slot, |(name, _)| name) }
    fn unique_binder<'a>(body: &'a [Node], op: &Op, name_of_slot: &str) -> Option<(&'a Node, &'a Slot)> {
        let mut found = body.iter().filter_map(|node| match &node.op {
            Op::Bind { slot } | Op::Alias { slot }
                if std::mem::discriminant(op) == std::mem::discriminant(&node.op) && name(&slot.key) == name_of_slot => Some((node, slot)),
            _ => None,
        });
        let first = found.next()?;
        found.next().is_none().then_some(first)
    }
    let destination = |owner: &Id, slot: &str| BindingId { owner: owner.clone(), slot: slot.into() };
    let current_nodes = all_nodes(new).map(|(id,node)| ((id,node.key.as_str()),node)).collect::<BTreeMap<_,_>>();
    for (owner,node) in all_nodes(old) {
        let slots = bindings::slots(node);
        let pattern_keys = bindings::pattern_keys(node);
        if slots.is_empty() && pattern_keys.is_empty() { continue; }
        let sites = &step.anchors.iter().find(|entry| entry.from.decl == *owner && entry.from.key == node.key).unwrap().to;
        for (path, slot) in pattern_keys {
            let to = sites.iter().filter_map(|site| {
                let later = current_nodes.get(&(&site.decl, site.key.as_str()))?;
                if std::mem::discriminant(&node.op) != std::mem::discriminant(&later.op) { return None; }
                let (_, other) = bindings::pattern_keys(later).into_iter().find(|(at, other)| *at == path && name(other) == name(slot))?;
                Some(destination(&site.decl, other))
            }).collect();
            step.bindings.push(Move { from: destination(owner, slot), to });
        }
        for (index, slot) in slots {
            let mut to = sites.iter().filter_map(|site| {
                let later = current_nodes.get(&(&site.decl, site.key.as_str()))?;
                if std::mem::discriminant(&node.op) != std::mem::discriminant(&later.op) { return None; }
                let (_, other) = bindings::slots(later).into_iter().find(|(at, _)| *at == index)?;
                (name(&slot.key) == name(&other.key)).then(|| destination(&site.decl, &other.key))
            }).collect::<Vec<_>>();
            if sites.is_empty() && slot.key.contains('@')
                && !manual.iter().any(|entry| entry.from.decl == *owner && entry.from.key == node.key)
                && let Some(body) = body_of(old, owner)
                && let Some((only, _)) = unique_binder(&body.nodes, &node.op, name(&slot.key))
                && only.key == node.key
                && let [current] = step.declarations.iter().find(|entry| entry.from == *owner).unwrap().to.as_slice()
                && let Some(next) = body_of(new, current)
                && let Some((later, other)) = unique_binder(&next.nodes, &node.op, name(&slot.key))
                && diff::same_tree((old, owner, &body.nodes, &node.edges[0].child),
                    (new, current, &next.nodes, &later.edges[0].child))? {
                to.push(destination(current, &other.key));
            }
            step.bindings.push(Move { from: destination(owner, &slot.key), to });
        }
    }
    map_closure_captures(old, new, &mut step);
    Ok(step)
}

fn map_closure_captures(old: &Artifact, new: &Artifact, step: &mut Revision) {
    fn origins(artifact: &Artifact) -> BTreeMap<Id, Vec<BindingId>> {
        let mut captures = BTreeMap::new();
        let nodes = all_nodes(artifact).map(|(id,node)| ((id,node.key.as_str()),node)).collect::<BTreeMap<_,_>>();
        for (&(owner,_), node) in &nodes {
            if let Op::MakeFn { target } = &node.op && target.derivation().is_some() {
                let source = node.edges.iter().map(|edge| {
                    let Op::Local { slot } = &nodes[&(owner, edge.child.as_str())].op else { unreachable!("闭包捕获不是局部槽") };
                    BindingId { owner: owner.clone(), slot: slot.clone() }
                }).collect();
                captures.insert(target.clone(), source);
            }
        }
        captures
    }
    fn source(mut binding: BindingId, origins: &BTreeMap<Id, Vec<BindingId>>, decls: &BTreeMap<&Id, Scope>) -> BindingId {
        while let Some(inputs) = origins.get(&binding.owner)
            && let Some(index) = decls[&binding.owner].api.captures.iter().position(|slot| slot.key == binding.slot) {
            binding = inputs[index].clone();
        }
        binding
    }
    let old_origins = origins(old);
    let new_origins = origins(new);
    let old_decls = scopes(old).map(|scope| (scope.id, scope)).collect::<BTreeMap<_, _>>();
    let new_decls = scopes(new).map(|scope| (scope.id, scope)).collect::<BTreeMap<_, _>>();
    let mut moves = vec![];
    for (owner, inputs) in &old_origins {
        let destinations = &step.declarations.iter().find(|entry| &entry.from == owner).unwrap().to;
        for slot in &old_decls[owner].api.params {
            let to = destinations.iter().flat_map(|later| {
                new_decls[later].api.params.iter().filter(|candidate| name_of_slot(&candidate.key) == name_of_slot(&slot.key))
                    .map(|candidate| BindingId { owner: later.clone(), slot: candidate.key.clone() })
            }).collect();
            moves.push(Move { from: BindingId { owner: owner.clone(), slot: slot.key.clone() }, to });
        }
        for (slot, input) in old_decls[owner].api.captures.iter().zip(inputs) {
            let origin = source(input.clone(), &old_origins, &old_decls);
            let mut to = vec![];
            for later in destinations {
                let Some(current) = new_origins.get(later) else { continue; };
                for (candidate, input) in new_decls[later].api.captures.iter().zip(current) {
                    let next = source(input.clone(), &new_origins, &new_decls);
                    let same = if let Some(entry) = step.bindings.iter().find(|entry| entry.from == origin) {
                        entry.to.contains(&next)
                    } else {
                        name_of_slot(&origin.slot) == name_of_slot(&next.slot)
                            && old_decls.get(&origin.owner).is_some_and(|d| d.api.params.iter().any(|slot| slot.key == origin.slot))
                            && new_decls.get(&next.owner).is_some_and(|d| d.api.params.iter().any(|slot| slot.key == next.slot))
                            && step.declarations.iter().any(|entry| entry.from == origin.owner && entry.to.contains(&next.owner))
                    };
                    if same { to.push(BindingId { owner: later.clone(), slot: candidate.key.clone() }); }
                }
            }
            moves.push(Move { from: BindingId { owner: owner.clone(), slot: slot.key.clone() }, to });
        }
    }
    step.bindings.extend(moves);
}

fn name_of_slot(slot: &str) -> &str { slot.rsplit_once(['@', '$']).map_or(slot, |(name, _)| name) }

fn map_fallback(tree: &VariantFallback, next: Option<&VariantFallback>, old: &Artifact, new: &Artifact, manual: &[Move<Anchor>], step: &mut Revision) -> Result<(), String> {
    step.declarations.push(Move { from: tree.decl.clone(), to: next.map(|t| t.decl.clone()).into_iter().collect() });
    for (index, slot) in tree.payload.iter().enumerate() {
        let Some(slot) = slot else { continue };
        let from = BindingId { owner: tree.decl.clone(), slot: slot.key.clone() };
        let to = next.and_then(|t| {
            let later = t.payload.get(index)?.as_ref()?;
            (later.key == slot.key && later.ty == slot.ty).then(|| BindingId { owner: t.decl.clone(), slot: later.key.clone() })
        });
        step.bindings.push(Move { from, to: to.into_iter().collect() });
    }
    let anchors = &mut step.anchors;
    let matched = next.map(|next| diff::compare((old, &tree.decl, &tree.body.nodes, &tree.body.root), (new, &next.decl, &next.body.nodes, &next.body.root), manual)).transpose()?.unwrap_or_default();
    for node in &tree.body.nodes {
        let from = Anchor { decl: tree.decl.clone(), key: node.key.clone() };
        if let Some(entry) = manual.iter().find(|entry| entry.from == from) {
            anchors.push(entry.clone());
            continue;
        }
        let to = next.and_then(|next| {
            let key = *matched.get(node.key.as_str())?;
            Some(Anchor { decl: next.decl.clone(), key: key.into() })
        });
        anchors.push(Move { from, to: to.into_iter().collect() });
    }
    Ok(())
}

pub fn path<'a>(revisions: &'a [Revision], from: &str, to: &str) -> Result<Vec<&'a Revision>, String> {
    let mut current = from;
    let mut seen = BTreeSet::new();
    let mut path = vec![];
    while current != to {
        if !seen.insert(current) { return Err(format!("身份账成环：{current}")); }
        let mut next = revisions.iter().filter(|step| step.prior == current);
        let step = next.next().ok_or_else(|| format!("身份账缺少从 {current} 到 {to} 的迁移"))?;
        if next.next().is_some() { return Err(format!("身份账版本分叉：{current}")); }
        path.push(step);
        current = &step.later;
    }
    Ok(path)
}

pub fn follow<T: Clone + Eq>(mut value: T, path: &[&Revision], entries: impl Fn(&Revision) -> &[Move<T>]) -> Result<T, String> {
    for step in path {
        let mut matches = entries(step).iter().filter(|entry| entry.from == value);
        let destination = matches.next().map_or(&[][..], |entry| &entry.to);
        if matches.next().is_some() || destination.len() > 1 { return Err(format!("身份在 {} → {} 分叉", step.prior, step.later)); }
        value = destination.first().ok_or_else(|| format!("身份在 {} → {} 删除", step.prior, step.later))?.clone();
    }
    Ok(value)
}

/// 只走唯一对应。在产生分叉的那一步列出候选，供作者明确选择。
pub fn follow_anchor(mut value: Anchor, path: &[&Revision]) -> Result<Anchor, String> {
    for step in path {
        let choices = step.anchors.iter().filter(|entry| entry.from == value)
            .flat_map(|entry| &entry.to).map(|site| format!("{}::{} @ {}", site.decl.pkg, site.decl.key_name(), site.key))
            .collect::<Vec<_>>();
        value = follow(value, std::slice::from_ref(step), |step| &step.anchors)
            .map_err(|error| if choices.is_empty() { error } else { format!("{error}，候选：{}", choices.join("、")) })?;
    }
    Ok(value)
}
