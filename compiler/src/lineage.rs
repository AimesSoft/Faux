use crate::core::{Anchor, Artifact, Decl, Id, Node, Op, VariantFallback};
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

fn fallbacks(artifact: &Artifact) -> impl Iterator<Item = &VariantFallback> {
    artifact.decls.iter().flat_map(|decl| &decl.members)
        .chain(artifact.extensions.iter().flat_map(|extension| &extension.members))
        .filter_map(|member| member.fallback_tree.as_ref())
}

fn all_nodes(artifact: &Artifact) -> impl Iterator<Item = (&Id, &Node)> {
    artifact.decls.iter().flat_map(|decl| nodes(decl).map(|node| (&decl.id, node)))
        .chain(fallbacks(artifact).flat_map(|tree| tree.body.nodes.iter().map(|node| (&tree.decl, node))))
}

fn named(node: &Node) -> bool {
    let key = node.key.as_str();
    node.named || !key.starts_with('@') && !key.bytes().all(|byte| byte.is_ascii_digit())
        && !key.strip_prefix(['e', 'b', 's']).is_some_and(|suffix| {
            let digits = suffix.split('$').next().unwrap();
            !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
        })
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
                if artifact.decls.iter().any(|decl| decl.id == entry.from) {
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
    Ok(keys.keys().cloned().map(|from| {
        let mut to = from.clone();
        target(&mut to);
        (from, to)
    }).collect())
}

#[path = "lineage_diff.rs"]
mod diff;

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
    let mut step = Revision { prior: old.base.clone(), later: new.base.clone(), declarations: vec![], anchors: vec![], fields: vec![] };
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
        || fallbacks(artifact).any(|tree| tree.decl == anchor.decl && tree.body.nodes.iter().any(|node| node.key == anchor.key));
    for (index, entry) in manual.iter().enumerate() {
        if !available(old, &entry.from) || !entry.to.iter().all(|dest| available(new, dest)) {
            return Err(format!("手工身份项的起点或终点不存在：{} @ {}", entry.from.decl.name, entry.from.key));
        }
        if manual[..index].iter().any(|prior| prior.from == entry.from) {
            return Err(format!("手工身份项重复：{} @ {}", entry.from.decl.name, entry.from.key));
        }
    }
    fn depth(id: &Id) -> usize { id.derivation().map_or(0, |derived| 1 + depth(&derived.owner)) }
    let mut declarations = old.decls.iter().collect::<Vec<_>>();
    declarations.sort_by_key(|decl| depth(&decl.id));
    for before in declarations {
        let candidates = if let Some(derived) = before.id.derivation() {
            let source = old.decls.iter().find(|decl| decl.id == *derived.owner)
                .and_then(|owner| nodes(owner).find(|node| matches!(&node.op, Op::MakeFn { target } if *target == before.id)))
                .map(|node| Anchor { decl: (*derived.owner).clone(), key: node.key.clone() });
            let destinations = source.and_then(|source| step.anchors.iter().find(|entry| entry.from == source));
            new.decls.iter().filter(|after| destinations.is_some_and(|entry| entry.to.iter().any(|anchor| {
                new.decls.iter().find(|owner| owner.id == anchor.decl).is_some_and(|owner| nodes(owner).any(|node| {
                    node.key == anchor.key && matches!(&node.op, Op::MakeFn { target } if *target == after.id)
                }))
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
            let destination = after.and_then(|decl| {
                let Some(source) = source else { return Some(key); };
                if named(source) {
                    nodes(decl).find(|node| node.key == key && named(node)).map(|node| node.key.as_str())
                } else { unchanged.get(key).copied() }
            });
            step.anchors.push(Move { from, to: destination.map(|key| Anchor {
                decl: after.unwrap().id.clone(), key: key.into(),
            }).into_iter().collect() });
        }
    }
    for before in &old.decls {
        let [current] = step.declarations.iter().find(|entry| entry.from == before.id).unwrap().to.as_slice() else {
            for tree in before.members.iter().filter_map(|member| member.fallback_tree.as_ref()) {
                map_fallback(tree, None, old, new, &manual, &mut step.anchors)?;
            }
            continue;
        };
        let after = new.decls.iter().find(|decl| decl.id == *current).unwrap();
        for member in &before.members {
            let Some(tree) = &member.fallback_tree else { continue; };
            let next = after.members.iter().find(|candidate| candidate.name == member.name).and_then(|member| member.fallback_tree.as_ref());
            map_fallback(tree, next, old, new, &manual, &mut step.anchors)?;
        }
    }
    for extension in &old.extensions {
        for member in &extension.members {
            let Some(tree) = &member.fallback_tree else { continue; };
            let next = new.extensions.iter().filter(|next| next.target == extension.target).flat_map(|next| &next.members)
                .find(|next| next.name == member.name).and_then(|member| member.fallback_tree.as_ref());
            map_fallback(tree, next, old, new, &manual, &mut step.anchors)?;
        }
    }
    Ok(step)
}

fn map_fallback(tree: &VariantFallback, next: Option<&VariantFallback>, old: &Artifact, new: &Artifact, manual: &[Move<Anchor>], anchors: &mut Vec<Move<Anchor>>) -> Result<(), String> {
    let matched = next.map(|next| diff::compare((old, &tree.decl, &tree.body.nodes, &tree.body.root), (new, &next.decl, &next.body.nodes, &next.body.root), manual)).transpose()?.unwrap_or_default();
    for node in &tree.body.nodes {
        let from = Anchor { decl: tree.decl.clone(), key: node.key.clone() };
        if let Some(entry) = manual.iter().find(|entry| entry.from == from) {
            anchors.push(entry.clone());
            continue;
        }
        let to = next.and_then(|next| {
            let key = if named(node) { next.body.nodes.iter().find(|other| named(other) && other.key == node.key)?.key.as_str() }
                else { *matched.get(node.key.as_str())? };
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
