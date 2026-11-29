use super::{Move, named};
use crate::core::{Anchor, Artifact, Id, Node, Op, Use};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

type Tree<'a> = (&'a Artifact, &'a Id, &'a [Node], &'a str);
type Key<'a> = &'a str;

#[derive(Default)]
struct Index<'a> {
    nodes: BTreeMap<Key<'a>, Shape<'a>>,
    hashes: BTreeMap<usize, Vec<Key<'a>>>,
}

struct Shape<'a> {
    node: &'a Node,
    head: usize,
    hash: usize,
    height: usize,
}

#[derive(Default)]
struct Fingerprints(HashMap<String, usize>);

impl Fingerprints {
    fn intern(&mut self, value: Value) -> usize {
        let next = self.0.len();
        *self.0.entry(value.to_string()).or_insert(next)
    }

    fn index<'a>(&mut self, (artifact, owner, nodes, root): Tree<'a>, side: &str) -> Result<Index<'a>, String> {
        let nodes = nodes.iter().map(|node| (node.key.as_str(), node)).collect::<BTreeMap<_, _>>();
        let mut pending = vec![root];
        let mut operations = BTreeMap::new();
        let mut slots = BTreeMap::<String, BTreeSet<String>>::new();
        while let Some(key) = pending.pop() {
            if operations.contains_key(key) { continue; }
            let node = nodes.get(key).ok_or_else(|| format!("{} @ {key}：身份账引用的节点不存在", owner.name))?;
            let mut op = json!(node.op);
            if has_slots(&node.op) {
                visit_slots(&mut op, &mut |slot| {
                    if let Some(base) = generated(slot) { slots.entry(base.into()).or_default().insert(slot.clone()); }
                });
            }
            operations.insert(key, op);
            pending.extend(node.edges.iter().map(|edge| edge.child.as_str()));
        }
        let mut index = Index::default();
        let mut pending = vec![(root, false)];
        let mut visiting = BTreeSet::new();
        while let Some((key, ready)) = pending.pop() {
            if index.nodes.contains_key(key) { continue; }
            let node = nodes[key];
            if !ready {
                if !visiting.insert(key) { return Err(format!("{} @ {key}：身份账的节点树成环", owner.name)); }
                pending.push((key, true));
                pending.extend(node.edges.iter().map(|edge| (edge.child.as_str(), false)));
                continue;
            }
            visiting.remove(key);
            let mut op = operations.remove(key).unwrap();
            if has_slots(&node.op) {
                visit_slots(&mut op, &mut |slot| {
                    if let Some(base) = generated(slot) {
                        *slot = if slots[base].len() == 1 { base.to_owned() } else { format!("{side}:{slot}") };
                    }
                });
            }
            let mut closure = Value::Null;
            if let Op::MakeFn { target } = &node.op
                && target.derivation().is_some_and(|source| *source.owner == *owner) {
                let decl = artifact.decls.iter().find(|decl| decl.id == *target).ok_or("身份账的匿名函数缺少声明")?;
                let body = decl.body.as_ref().ok_or("身份账的匿名函数缺少函数体")?;
                let body_index = self.index((artifact, target, &body.nodes, &body.root), side)?;
                op = json!({"derivedFn": true});
                closure = json!([decl.api, decl.effects, body_index.nodes[body.root.as_str()].hash]);
            }
            let head = self.intern(json!([op, node.ty, node.access, node.tick, named(node).then_some(key)]));
            let children = node.edges.iter().map(|edge| (&edge.r#use, index.nodes[edge.child.as_str()].hash)).collect::<Vec<_>>();
            let hash = self.intern(json!([head, closure, children]));
            let height = 1 + node.edges.iter().map(|edge| index.nodes[edge.child.as_str()].height).max().unwrap_or(0);
            index.nodes.insert(key, Shape { node, head, hash, height });
            index.hashes.entry(hash).or_default().push(key);
        }
        Ok(index)
    }
}

fn generated(slot: &str) -> Option<&str> {
    let (base, suffix) = slot.rsplit_once(['@', '$'])?;
    (!suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())).then_some(&slot[..base.len() + 1])
}

fn has_slots(op: &Op) -> bool {
    matches!(op, Op::Local { .. } | Op::LocalPos { .. } | Op::Bind { .. } | Op::Alias { .. }
        | Op::Conditions { .. } | Op::MatchOn { .. } | Op::AdvanceRow { .. })
}

fn visit_slots(value: &mut Value, visit: &mut impl FnMut(&mut String)) {
    match value {
        Value::Object(object) => for (field, value) in object {
            match (field.as_str(), value) {
                ("slot" | "key", Value::String(slot)) => visit(slot),
                ("v" | "value", _) => (),
                (_, value) => visit_slots(value, visit),
            }
        },
        Value::Array(items) => items.iter_mut().for_each(|value| visit_slots(value, visit)),
        _ => (),
    }
}

struct Alignment<'a> {
    before: Index<'a>,
    after: Index<'a>,
    pairs: BTreeMap<Key<'a>, Key<'a>>,
    used: BTreeSet<Key<'a>>,
    reserved: BTreeSet<Key<'a>>,
    blocked: BTreeSet<Key<'a>>,
    pending: Vec<(Key<'a>, Key<'a>)>,
}

impl<'a> Alignment<'a> {
    fn pair(&mut self, before: Key<'a>, after: Key<'a>) {
        if !self.blocked.contains(before) && !self.pairs.contains_key(before)
            && !self.reserved.contains(after) && self.used.insert(after) {
            self.pairs.insert(before, after);
            self.pending.push((before, after));
        }
    }

    fn position(&mut self, before: Key<'a>, after: Key<'a>) {
        let left = &self.before.nodes[before];
        let right = &self.after.nodes[after];
        let same_match = matches!(left.node.op, Op::MatchOn { .. }) && matches!(right.node.op, Op::MatchOn { .. })
            && left.node.ty == right.node.ty && left.node.access == right.node.access && left.node.tick == right.node.tick;
        if !named(left.node) && !named(right.node) && (left.head == right.head || same_match) {
            self.pair(before, after);
        }
    }

    fn descend(&mut self, exact: bool) {
        let mut deferred = vec![];
        while let Some((before, after)) = self.pending.pop() {
            let left = &self.before.nodes[before];
            let right = &self.after.nodes[after];
            let edges = |node: &'a Node| -> Vec<(Key<'a>, &'a Use)> {
                node.edges.iter().map(|edge| (edge.child.as_str(), &edge.r#use)).collect()
            };
            let left_edges = edges(left.node);
            let right_edges = edges(right.node);
            if left.hash == right.hash {
                for ((old, _), (new, _)) in left_edges.into_iter().zip(right_edges) { self.pair(old, new); }
                continue;
            }
            if exact { deferred.push((before, after)); continue; }
            if let (Op::MatchOn { patterns: old }, Op::MatchOn { patterns: new }) = (&left.node.op, &right.node.op) {
                let mut positions = vec![(0, 0), (old.len() + 1, new.len() + 1)];
                for (index, pattern) in old.iter().enumerate() {
                    if let Some(other) = new.iter().position(|item| item == pattern)
                        && new.iter().filter(|item| *item == pattern).count() == 1
                        && old.iter().filter(|item| *item == pattern).count() == 1 {
                        positions.push((index + 1, other + 1));
                    }
                }
                for (old, new) in positions {
                    let (old, old_usage) = left_edges[old];
                    let (new, new_usage) = right_edges[new];
                    if old_usage == new_usage { self.position(old, new); }
                }
                continue;
            }
            let right_positions = right_edges.iter().enumerate().map(|(index, (key, _))| (*key, index)).collect::<BTreeMap<_, _>>();
            let boundaries = left_edges.iter().enumerate().filter_map(|(index, (key, _))| {
                self.pairs.get(key).and_then(|key| right_positions.get(key)).map(|other| (index + 1, other + 1))
            }).chain(std::iter::once((left_edges.len() + 1, right_edges.len() + 1))).collect::<Vec<_>>();
            if !boundaries.windows(2).all(|window| window[0].1 < window[1].1) { continue; }
            let (mut left_start, mut right_start) = (0, 0);
            for (left_stop, right_stop) in boundaries {
                let left_gap = &left_edges[left_start..left_stop - 1];
                let right_gap = &right_edges[right_start..right_stop - 1];
                if left_gap.len() == right_gap.len() {
                    for (&(old, old_usage), &(new, new_usage)) in left_gap.iter().zip(right_gap) {
                        let old_hash = self.before.nodes[old].hash;
                        let new_hash = self.after.nodes[new].hash;
                        let unambiguous = old_hash == new_hash ||
                            (!right_gap.iter().any(|(key, _)| self.after.nodes[key].hash == old_hash)
                            && !left_gap.iter().any(|(key, _)| self.before.nodes[key].hash == new_hash));
                        if old_usage == new_usage && unambiguous { self.position(old, new); }
                    }
                }
                (left_start, right_start) = (left_stop, right_stop);
            }
        }
        self.pending = deferred;
    }
}

pub(super) fn same_tree(before: Tree<'_>, after: Tree<'_>) -> Result<bool, String> {
    let mut fingerprints = Fingerprints::default();
    Ok(fingerprints.index(before, "旧")?.nodes[before.3].hash == fingerprints.index(after, "新")?.nodes[after.3].hash)
}

pub(super) fn compare<'a>(before: Tree<'a>, after: Tree<'a>, manual: &[Move<Anchor>]) -> Result<BTreeMap<Key<'a>, Key<'a>>, String> {
    let mut fingerprints = Fingerprints::default();
    let mut alignment = Alignment {
        before: fingerprints.index(before, "旧")?, after: fingerprints.index(after, "新")?,
        pairs: BTreeMap::new(), used: BTreeSet::new(), reserved: BTreeSet::new(), blocked: BTreeSet::new(), pending: vec![],
    };
    for entry in manual {
        if &entry.from.decl == before.1 && let Some((&key, _)) = alignment.before.nodes.get_key_value(entry.from.key.as_str()) {
            alignment.blocked.insert(key);
        }
        for destination in &entry.to {
            if &destination.decl == after.1 && let Some((&key, _)) = alignment.after.nodes.get_key_value(destination.key.as_str()) {
                alignment.reserved.insert(key);
            }
        }
        if let [destination] = entry.to.as_slice() && &entry.from.decl == before.1 && &destination.decl == after.1
            && let Some((&old, _)) = alignment.before.nodes.get_key_value(entry.from.key.as_str())
            && let Some((&new, _)) = alignment.after.nodes.get_key_value(destination.key.as_str()) {
            alignment.pairs.insert(old, new);
            alignment.pending.push((old, new));
        }
    }
    let named = alignment.before.nodes.iter().filter_map(|(&key, shape)| {
        (named(shape.node) && alignment.after.nodes.get(key).is_some_and(|shape| named(shape.node))).then_some(key)
    }).collect::<Vec<_>>();
    for key in named { alignment.pair(key, key); }
    let mut exact = alignment.before.hashes.iter().filter_map(|(hash, nodes)| {
        let [old] = nodes.as_slice() else { return None; };
        let [new] = alignment.after.hashes.get(hash)?.as_slice() else { return None; };
        Some((alignment.before.nodes[old].height, *old, *new))
    }).collect::<Vec<_>>();
    exact.sort_unstable_by(|left, right| right.cmp(left));
    alignment.descend(true);
    for (_, old, new) in exact { alignment.pair(old, new); alignment.descend(true); }
    alignment.position(before.3, after.3);
    alignment.descend(false);
    Ok(alignment.pairs)
}
