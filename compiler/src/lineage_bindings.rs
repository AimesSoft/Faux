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
    for (index, pattern) in patterns(node) { walk(pattern, &mut vec![(index, None)], &mut out); }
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

fn pattern_slots<'a>(pattern: &Pattern, ty: &Ty, decl: &impl Fn(&Id) -> Option<&'a Decl>, scope: &mut Vec<Slot>) {
    match pattern {
        Pattern::Bind { slot } => scope.push(Slot { key: slot.clone(), ty: ty.clone(), mode: Mode::Ref, default_root: None }),
        Pattern::Tuple { items } => {
            for (pattern, ty) in items.iter().zip(tuple(ty)) { pattern_slots(pattern, ty, decl, scope); }
        }
        Pattern::Tag { name, payload } if !payload.is_empty() => {
            let ty = match ty {
                Ty::Named { id } => decl(id).and_then(|decl| decl.members.iter().find(|member| member.name == *name)).map(|member| &member.ty),
                Ty::App { head, arg } if name == "some" && matches!(&**head, Ty::Prim { name } if name == "optional") => Some(&**arg),
                _ => None,
            };
            if let Some(ty) = ty {
                if let [pattern] = payload.as_slice() { pattern_slots(pattern, ty, decl, scope); }
                else { for (pattern, ty) in payload.iter().zip(tuple(ty)) { pattern_slots(pattern, ty, decl, scope); } }
            }
        }
        _ => (),
    }
}

fn find<'a>(nodes: &[Node], root: &str, target: &str, mut scope: Vec<Slot>, decl: &impl Fn(&Id) -> Option<&'a Decl>) -> Option<Vec<Slot>> {
    let nodes = nodes.iter().map(|node| (node.key.as_str(), node)).collect::<BTreeMap<_, _>>();
    fn walk<'a>(nodes: &BTreeMap<&str, &Node>, key: &str, target: &str, scope: &mut Vec<Slot>, decl: &impl Fn(&Id) -> Option<&'a Decl>) -> Option<Vec<Slot>> {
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
                        if let Ty::App { arg, .. } = &nodes[node.edges[at].child.as_str()].ty { pattern_slots(pattern, arg, decl, scope); }
                    }
                }
                Op::MatchOn { patterns } if index > 0 && index <= patterns.len() => {
                    pattern_slots(&patterns[index - 1], &nodes[node.edges[0].child.as_str()].ty, decl, scope);
                }
                Op::AdvanceRow { slots, .. } if index == 1 => scope.extend(slots.iter().cloned()),
                _ => (),
            }
            if let Some(found) = walk(nodes, &edge.child, target, scope, decl) { return Some(found); }
            scope.truncate(depth);
        }
        None
    }
    walk(&nodes, root, target, &mut scope, decl)
}

pub fn visible_slots<'a, 'b>(decl: impl Into<super::Scope<'b>>, anchor: &str, resolve: impl Fn(&Id) -> Option<&'a Decl>) -> Vec<Slot> {
    let decl = decl.into();
    if anchor == "$entry" {
        return decl.api.params.iter().chain(&decl.api.captures).cloned().collect();
    }
    if let Some(body) = &decl.body && body.nodes.iter().any(|node| node.key == anchor) {
        return find(&body.nodes, &body.root, anchor, decl.api.params.iter().chain(&decl.api.captures).cloned().collect(), &resolve).unwrap_or_default();
    }
    for (index, parameter) in decl.api.params.iter().enumerate() {
        if let Some(root) = &parameter.default_root
            && let Some(scope) = find(&decl.default_nodes, root, anchor, decl.api.params[..index].to_vec(), &resolve) {
            return scope;
        }
    }
    vec![]
}
