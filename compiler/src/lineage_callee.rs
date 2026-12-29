//! 间接调用的第一条边给出被调者。若这条边读局部，还要比对绑定的初值。
//! 只核对 Local 的槽号会在重新编号时误拒，忽略槽号又会放过同名改绑。
use super::name_of_slot;
use crate::core::{Access, Mode, Node, Op, Slot};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Calls<'a> {
    nodes: BTreeMap<&'a str, &'a Node>,
    bindings: BTreeMap<&'a str, (&'a Node, &'a Slot)>,
    shadowed: BTreeSet<&'a str>,
    writable_uses: BTreeSet<&'a str>,
}

impl<'a> Calls<'a> {
    pub(super) fn new(nodes: impl IntoIterator<Item = &'a Node>) -> Self {
        let mut result = Self {
            nodes: BTreeMap::new(),
            bindings: BTreeMap::new(),
            shadowed: BTreeSet::new(),
            writable_uses: BTreeSet::new(),
        };
        let mut names = BTreeSet::new();
        for node in nodes {
            result.nodes.insert(node.key.as_str(), node);
            if let Op::LocalPos { slot } = &node.op
                && node.access == Access::Write
            {
                result.writable_uses.insert(slot);
            }
            if let Op::Bind { slot } | Op::Alias { slot } = &node.op {
                let name = name_of_slot(&slot.key);
                if !names.insert(name) {
                    result.shadowed.insert(name);
                }
                result.bindings.insert(&slot.key, (node, slot));
            }
        }
        result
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
        let mut pending = vec![(left, right)];
        let mut seen = BTreeSet::new();
        while let Some((left, right)) = pending.pop() {
            if left.r#use != right.r#use {
                return false;
            }
            if !seen.insert((&left.child, &right.child)) {
                continue;
            }
            let (Some(a), Some(b)) = (
                self.nodes.get(left.child.as_str()),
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
            pending.extend(a.edges.iter().zip(&b.edges));
            let (l, r) = match (&a.op, &b.op) {
                (Op::Local { slot: l }, Op::Local { slot: r })
                | (Op::LocalPos { slot: l }, Op::LocalPos { slot: r }) => (l, r),
                _ if aligned(a, b) => continue,
                _ => return false,
            };
            match (
                self.bindings.get(l.as_str()),
                after.bindings.get(r.as_str()),
            ) {
                (Some((old, x)), Some((new, y))) => {
                    let name = name_of_slot(l);
                    if name != name_of_slot(r)
                        || x.ty != y.ty
                        || x.mode != y.mode
                        || std::mem::discriminant(&old.op) != std::mem::discriminant(&new.op)
                        || old.edges.len() != 2
                        || new.edges.len() != 2
                        || (l != r
                            && (self.shadowed.contains(name) || after.shadowed.contains(name)))
                    {
                        return false;
                    }
                    pending.push((&old.edges[0], &new.edges[0]));
                    // 可写局部在调用前还可能重新赋值。不能仅凭相同初值自动对应。
                    if x.mode == Mode::Inout
                        && (self.writable_uses.contains(l.as_str())
                            || after.writable_uses.contains(r.as_str()))
                    {
                        pending.push((&old.edges[1], &new.edges[1]));
                    }
                }
                (None, None) if aligned(a, b) => (),
                _ => return false,
            }
        }
        true
    }
}

/// 同一发布物修订前后保留已绑定的声明身份，只有局部编号允许变化。
pub fn same_callee<'a, 'b>(
    old: impl IntoIterator<Item = &'a Node>,
    new: impl IntoIterator<Item = &'b Node>,
    a: &Node,
    b: &Node,
) -> bool {
    Calls::new(old).same(&Calls::new(new), a, b, |a, b| a.op == b.op)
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
    let index = Calls::new(nodes);
    let mut node = *index.nodes.get(call.edges.first()?.child.as_str())?;
    let mut path = vec![];
    let mut seen = BTreeSet::new();
    while let Op::Local { slot } | Op::LocalPos { slot } = &node.op {
        let Some(&(binding, slot)) = index.bindings.get(slot.as_str()) else {
            break;
        };
        if !seen.insert(&binding.key) {
            return None;
        }
        path.push(binding);
        if !matches!(binding.op, Op::Bind { .. }) || slot.mode != Mode::Val {
            break;
        }
        node = *index.nodes.get(binding.edges.first()?.child.as_str())?;
    }
    Some((node, path))
}
