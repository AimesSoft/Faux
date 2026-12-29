//! 间接调用的第一条边给出被调者。若这条边读局部，还要比对绑定的初值。
//! 只核对 Local 的槽号会在重新编号时误拒，忽略槽号又会放过同名改绑。
use super::{bindings, name_of_slot};
use crate::core::{Access, Artifact, Edge, Id, Mode, Node, Op, Slot};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// 一次声明体中的间接调用共用同一份局部来源。
pub struct Calls<'a> {
    nodes: BTreeMap<&'a str, &'a Node>,
    bindings: BTreeMap<&'a str, (&'a Node, &'a Slot)>,
    patterns: BTreeMap<&'a str, PatternInput<'a>>,
    captures: BTreeMap<&'a str, &'a Edge>,
    parent: Option<&'a Id>,
    outer: Option<Box<Calls<'a>>>,
    shadowed: BTreeSet<&'a str>,
    writable_uses: BTreeSet<&'a str>,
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
            writable_uses: BTreeSet::new(),
        };
        let mut names = BTreeSet::new();
        let mut register = |slot: &'a str| {
            let name = name_of_slot(slot);
            if !names.insert(name) {
                result.shadowed.insert(name);
            }
        };
        for node in nodes {
            result.nodes.insert(node.key.as_str(), node);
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
    // 的词法绑定。外层可有同名的节点或槽，每层各自建立索引。
    pub fn with_captures(mut self, module: &'a Artifact, mut owner: &Id) -> Option<Self> {
        let mut inner = &mut self;
        while let Some(parent) = owner.derivation() {
            let decl = module.decls.iter().find(|d| &d.id == owner)?;
            if decl.api.captures.is_empty() {
                break;
            }
            let mut enclosing = super::all_nodes(module)
                .filter(|(id, _)| **id == *parent.owner)
                .peekable();
            inner.parent = Some(enclosing.peek()?.0);
            let outer = Self::new(enclosing.map(|(_, n)| n));
            let maker = outer
                .nodes
                .values()
                .find(|n| matches!(&n.op,Op::MakeFn{target} if target==owner))?;
            if maker.edges.len() != decl.api.captures.len() {
                return None;
            }
            for (slot, input) in decl.api.captures.iter().zip(&maker.edges) {
                inner.captures.insert(&slot.key, input);
            }
            inner = inner.outer.insert(Box::new(outer));
            owner = &parent.owner;
        }
        Some(self)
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
