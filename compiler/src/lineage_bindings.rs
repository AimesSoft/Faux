use crate::core::{Condition, Decl, Id, Mode, Node, Op, Pattern, Slot, Ty};
use std::collections::BTreeMap;

pub(super) fn slots(node: &Node) -> Vec<(usize, &Slot)> {
    match &node.op {
        Op::Bind { slot } | Op::Alias { slot } => vec![(0, slot)],
        Op::Conditions { checks } => checks.iter().enumerate().filter_map(|(index, check)| match check {
            Condition::Probe { slot } => Some((index, slot)),
            _ => None,
        }).collect(),
        Op::AdvanceRow { slots, .. } => slots.iter().enumerate().collect(),
        _ => vec![],
    }
}

pub(super) fn patterns(node: &Node) -> impl Iterator<Item = (usize, &Pattern)> {
    let (arms, checks) = match &node.op {
        Op::MatchOn { patterns } => (patterns.as_slice(), &[][..]),
        Op::Conditions { checks } => (&[][..], checks.as_slice()),
        _ => (&[][..], &[][..]),
    };
    arms.iter().enumerate().chain(checks.iter().enumerate().filter_map(|(index, check)| match check {
        Condition::Present { pattern } => Some((index, pattern)),
        _ => None,
    }))
}

pub(super) fn pattern_keys(node: &Node) -> Vec<(Vec<(usize, Option<String>)>, &str)> {
    pattern_paths(patterns(node))
}

pub(super) fn pattern_paths<'a>(inputs: impl Iterator<Item = (usize, &'a Pattern)>) -> Vec<(Vec<(usize, Option<String>)>, &'a str)> {
    fn walk<'a>(pattern: &'a Pattern, path: &mut Vec<(usize, Option<String>)>, out: &mut Vec<(Vec<(usize, Option<String>)>, &'a str)>) {
        match pattern {
            Pattern::Bind { slot } => out.push((path.clone(), slot)),
            Pattern::Tag { payload, .. } | Pattern::Tuple { items: payload } => {
                for (index, item) in payload.iter().enumerate() {
                    path.push((index, match pattern { Pattern::Tag { name, .. } => Some(name.clone()), _ => None }));
                    walk(item, path, out);
                    path.pop();
                }
            }
            _ => (),
        }
    }
    let mut out = vec![];
    for (index, pattern) in inputs { walk(pattern, &mut vec![(index, None)], &mut out); }
    out
}

fn tuple(ty: &Ty) -> Vec<&Ty> {
    let mut items = vec![];
    let mut head = ty;
    while let Ty::App { head: next, arg } = head {
        items.push(&**arg);
        head = next;
    }
    items.reverse();
    items
}

fn pattern_slots<'a>(pattern: &Pattern, ty: &Ty, member: &impl Fn(&Id, &str) -> Option<&'a Ty>, scope: &mut Vec<Slot>) {
    match pattern {
        Pattern::Bind { slot } => scope.push(Slot { key: slot.clone(), ty: ty.clone(), mode: Mode::Ref, default_root: None }),
        Pattern::Tuple { items } => {
            for (pattern, ty) in items.iter().zip(tuple(ty)) { pattern_slots(pattern, ty, member, scope); }
        }
        Pattern::Tag { name, payload } if !payload.is_empty() => {
            let ty = match ty {
                Ty::Named { id } => member(id, name),
                Ty::App { head, arg } if name == "some" && matches!(&**head, Ty::Prim { name } if name == "optional") => Some(&**arg),
                _ => None,
            };
            if let Some(ty) = ty {
                if let [pattern] = payload.as_slice() { pattern_slots(pattern, ty, member, scope); }
                else { for (pattern, ty) in payload.iter().zip(tuple(ty)) { pattern_slots(pattern, ty, member, scope); } }
            }
        }
        _ => (),
    }
}

fn find<'a>(nodes: &[Node], root: &str, target: &str, mut scope: Vec<Slot>, member: &impl Fn(&Id, &str) -> Option<&'a Ty>) -> Option<Vec<Slot>> {
    let nodes = nodes.iter().map(|node| (node.key.as_str(), node)).collect::<BTreeMap<_, _>>();
    fn walk<'a>(nodes: &BTreeMap<&str, &Node>, key: &str, target: &str, scope: &mut Vec<Slot>, member: &impl Fn(&Id, &str) -> Option<&'a Ty>) -> Option<Vec<Slot>> {
        if key == target { return Some(scope.clone()); }
        let node = nodes.get(key)?;
        let bindings = slots(node);
        for (index, edge) in node.edges.iter().enumerate() {
            let depth = scope.len();
            match &node.op {
                Op::Bind { slot } | Op::Alias { slot } if index == 1 => scope.push(slot.clone()),
                Op::Conditions { checks } if index <= checks.len() => {
                    scope.extend(bindings.iter().filter(|(at, _)| *at < index).map(|(_, slot)| (*slot).clone()));
                    for (at, pattern) in patterns(node).filter(|(at, _)| *at < index) {
                        if let Ty::App { arg, .. } = &nodes[node.edges[at].child.as_str()].ty { pattern_slots(pattern, arg, member, scope); }
                    }
                }
                Op::MatchOn { patterns } if index > 0 && index <= patterns.len() => {
                    pattern_slots(&patterns[index - 1], &nodes[node.edges[0].child.as_str()].ty, member, scope);
                }
                Op::AdvanceRow { slots, .. } if index == 1 => scope.extend(slots.iter().cloned()),
                _ => (),
            }
            if let Some(found) = walk(nodes, &edge.child, target, scope, member) { return Some(found); }
            scope.truncate(depth);
        }
        None
    }
    walk(&nodes, root, target, &mut scope, member)
}

pub fn visible_fallback_slots<'a>(tree: &super::VariantFallback, anchor: &str,
    member: impl Fn(&Id, &str) -> Option<&'a Ty>) -> Vec<Slot> {
    let payload = tree.payload.iter().flatten().cloned().collect();
    find(&tree.body.nodes, &tree.body.root, anchor, payload, &member).unwrap_or_default()
}

pub fn visible_slots<'a, 'b>(decl: impl Into<super::Scope<'b>>, anchor: &str, resolve: impl Fn(&Id) -> Option<&'a Decl>) -> Vec<Slot> {
    let decl = decl.into();
    let member = |id: &Id, name: &str| resolve(id)?.members.iter().find(|m| m.name == name).map(|m| &m.ty);
    if anchor == "$entry" {
        return decl.api.params.iter().chain(&decl.api.captures).cloned().collect();
    }
    if let Some(body) = &decl.body && body.nodes.iter().any(|node| node.key == anchor) {
        return find(&body.nodes, &body.root, anchor, decl.api.params.iter().chain(&decl.api.captures).cloned().collect(), &member).unwrap_or_default();
    }
    for (index, parameter) in decl.api.params.iter().enumerate() {
        if let Some(root) = &parameter.default_root
            && let Some(scope) = find(&decl.default_nodes, root, anchor, decl.api.params[..index].to_vec(), &member) {
            return scope;
        }
    }
    vec![]
}

/// 与通知体的检查环境相同。宿主捕获不是下一层的局部，条件也不能使用
/// 通知体的参数、模式或下游结果。枚举成员可能来自另一个包的扩展。
pub fn visible_patch_slots<'a>(
    patch: &crate::core::Patch, anchor: &str, subject: Option<&Ty>,
    member: impl Fn(&Id, &str) -> Option<&'a Ty>,
) -> Vec<Slot> {
    use crate::core::Advice;
    let Some(body) = &patch.body else { return vec![] };
    if let Some(test) = &patch.when
        && let Some(scope) = find(&body.nodes, test, anchor, vec![], &member) {
        return scope;
    }
    let mut scope = vec![];
    match &patch.advice {
        Advice::Around | Advice::Replace => scope.extend(patch.api.params.iter().cloned()),
        Advice::After | Advice::Map => scope.push(Slot {
            key: "$result".into(), ty: patch.api.result.clone(), mode: Mode::Ref, default_root: None,
        }),
        Advice::ExtraCase { pattern } => if let Some(ty) = subject {
            pattern_slots(pattern, ty, &member, &mut scope);
        },
        _ => (),
    }
    if anchor == "$entry" { return scope; }
    find(&body.nodes, &body.root, anchor, scope, &member).unwrap_or_default()
}
