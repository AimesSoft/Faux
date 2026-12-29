//! 泛型定义尚不知道 T 是否是可变长集合。投影后复核与源码相同的
//! 保存和移交约束。只读传参、借用和显式移交整个自有槽仍然合法。

use super::failure;
use crate::core::*;
use std::collections::{BTreeMap, BTreeSet};

fn collection(ty: &Ty) -> bool {
    let Ty::App { head, .. } = ty else {
        return false;
    };
    match &**head {
        Ty::Prim { name } => matches!(name.as_str(), "array" | "set"),
        Ty::App { head, .. } => {
            matches!(&**head, Ty::Prim { name } if matches!(name.as_str(), "map" | "orderedMap"))
        }
        _ => false,
    }
}

#[derive(Default)]
pub(super) struct Uses<'a> {
    read_only: BTreeSet<&'a str>,
    shared: BTreeSet<&'a str>,
}

impl<'a> Uses<'a> {
    pub(super) fn record(&mut self, node: &'a Node, projected: &Ty) {
        // 已经知道的集合在源程序里就检查过。特别是显式 clone 和共享读
        // 可以发射相同的取值节点，不能在这个阶段把 clone 当成裸读取。
        if !matches!(node.ty, Ty::Var { .. } | Ty::Assoc { .. }) || !collection(projected) {
            return;
        }
        match &node.op {
            Op::LocalPos { .. } if node.access != Access::Write => {
                self.read_only.insert(&node.key);
            }
            Op::Local { .. } => {
                self.shared.insert(&node.key);
            }
            Op::Load
                if node
                    .edges
                    .first()
                    .is_some_and(|edge| edge.r#use != Use::Consume) =>
            {
                self.shared.insert(&node.key);
            }
            _ => (),
        }
    }

    pub(super) fn check(
        &self,
        nodes: &[Node],
        result: Option<&str>,
        standard: impl Fn(&Id) -> bool,
    ) -> Result<(), String> {
        if self.shared.is_empty() && self.read_only.is_empty() {
            return Ok(());
        }
        let graph = Graph::new(nodes);
        let mut saves = Vec::from_iter(result);
        let mut writes = BTreeMap::<&str, BTreeSet<Vec<String>>>::new();
        for node in nodes {
            for (index, edge) in node.edges.iter().enumerate() {
                if edge.r#use == Use::Consume {
                    if self.read_only.contains(edge.child.as_str()) {
                        return Err(failure(
                            Some(&node.site),
                            "只能移交整个自有集合槽；要复制请写 `.clone()`".into(),
                        ));
                    }
                }
                if (edge.r#use == Use::Consume
                    || index == 0 && matches!(node.op, Op::Store | Op::Insert | Op::InsertKey))
                    && let Some(slot) = graph.storage(&edge.child)
                {
                    writes.entry(&node.key).or_default().insert(slot);
                }
                let saves_value = match &node.op {
                    Op::Bind { slot } => index == 0 && slot.mode == Mode::Inout,
                    Op::Store | Op::Insert => index + 1 == node.edges.len(),
                    Op::InsertKey => index > 0,
                    Op::Construct { form, .. } => form != "tuple",
                    Op::Ret => true,
                    _ => false,
                };
                if saves_value {
                    saves.push(&edge.child);
                }
            }
            if matches!(node.op, Op::CallFn)
                && let Some((callee, args)) = node.edges.split_first()
                && let Some(target) = graph.nodes.get(callee.child.as_str())
                && let Ty::Fn(function) = &target.ty
            {
                for (param, arg) in function.params.iter().zip(args) {
                    if param.mode == Mode::Inout
                        && let Some(slot) = graph.storage(&arg.child)
                    {
                        writes.entry(&node.key).or_default().insert(slot);
                    }
                }
            }
            if let (Op::Arguments { plan }, Ty::Args { slots }) = (&node.op, &node.ty) {
                for (i, ((_, origin), slot)) in plan.slots.iter().zip(slots).enumerate() {
                    let arg = match origin {
                        Origin::Receiver => Some(0),
                        Origin::Arg { index } => usize::try_from(*index)
                            .ok()
                            .and_then(|i| i.checked_add(usize::from(plan.receiver))),
                        Origin::DefaultValue => None,
                    };
                    let Some(edge) = arg.and_then(|i| node.edges.get(i)) else {
                        continue;
                    };
                    if slot.mode == Mode::Inout
                        && let Some(slot) = graph.storage(&edge.child)
                    {
                        writes.entry(&node.key).or_default().insert(slot);
                    }
                    if i == 1
                        && let PlanTarget::Decl(target) = &plan.target
                        && crate::check::saves_element(&target.pkg, &target.name)
                        && standard(target)
                    {
                        saves.push(&edge.child);
                    }
                }
            }
        }
        if let Some(source) = graph.find(saves, true, |n| self.shared.contains(n.key.as_str())) {
            return Err(failure(
                Some(&source.site),
                "这里要保存独立的集合；请在读出处写 `.clone()` 或移交来源".into(),
            ));
        }
        if !writes.is_empty() {
            // 借用到绑定的词法退出为止。只在同一作用域中查找写入和移交，
            // 不使两个互斥分支中的使用彼此冲突。
            for node in nodes {
                let Op::Bind { slot } = &node.op else {
                    continue;
                };
                let [value, scope] = node.edges.as_slice() else {
                    continue;
                };
                if slot.mode != Mode::Val {
                    continue;
                }
                let mut origins = BTreeSet::new();
                graph.find(vec![&value.child], true, |n| {
                    if self.shared.contains(n.key.as_str())
                        && let Some(local) = graph.storage(&n.key)
                    {
                        origins.insert(local);
                    }
                    false
                });
                if !origins.is_empty()
                    && let Some(site) = graph.find(vec![&scope.child], false, |n| {
                        writes.get(n.key.as_str()).is_some_and(|slots| {
                            origins
                                .iter()
                                .any(|a| slots.iter().any(|b| crate::check::overlaps(a, b)))
                        })
                    })
                {
                    return Err(failure(
                        Some(&site.site),
                        "不能修改或移交共享的集合来源；请在读出处写 `.clone()`".into(),
                    ));
                }
            }
        }
        Ok(())
    }
}

struct Graph<'a> {
    nodes: BTreeMap<&'a str, &'a Node>,
    aliases: BTreeMap<&'a str, &'a str>,
}

impl<'a> Graph<'a> {
    fn new(nodes: &'a [Node]) -> Self {
        let mut aliases = BTreeMap::new();
        for node in nodes {
            match &node.op {
                Op::Alias { slot } => {
                    if let Some(source) = node.edges.first() {
                        aliases.insert(slot.key.as_str(), source.child.as_str());
                    }
                }
                Op::Conditions { checks } => {
                    for (cond, source) in checks.iter().zip(&node.edges) {
                        if let Condition::Probe { slot } = cond {
                            aliases.insert(slot.key.as_str(), source.child.as_str());
                        }
                    }
                }
                _ => (),
            }
        }
        Self {
            nodes: nodes.iter().map(|node| (node.key.as_str(), node)).collect(),
            aliases,
        }
    }

    fn storage(&self, key: &str) -> Option<Vec<String>> {
        let mut node = self.nodes.get(key)?;
        let mut path = vec![];
        // 投影链的长度有节点数上界，旧制品的环由通用图检查诊断。
        for _ in 0..self.nodes.len() {
            match &node.op {
                Op::Local { slot } | Op::LocalPos { slot } => {
                    if let Some(key) = self.aliases.get(slot.as_str()) {
                        node = self.nodes.get(key)?;
                        continue;
                    }
                    path.push(format!("local:{slot}"));
                    path.reverse();
                    return Some(path);
                }
                Op::Field { name } => path.push(format!("field:{name}")),
                Op::Index => path.push(
                    match &self.nodes.get(node.edges.get(1)?.child.as_str())?.op {
                        Op::Lit { v } => format!("index:{v}"),
                        _ => "index:*".into(),
                    },
                ),
                Op::Load | Op::Inside => (),
                _ => return None,
            }
            node = self.nodes.get(node.edges.first()?.child.as_str())?;
        }
        None
    }

    // 只查结果来源时，略过条件与无关的前序语句，检查全部可能的返回路径。
    fn find<'k>(
        &'k self,
        mut pending: Vec<&'k str>,
        results: bool,
        mut test: impl FnMut(&'a Node) -> bool,
    ) -> Option<&'a Node> {
        let mut seen = BTreeSet::new();
        while let Some(key) = pending.pop() {
            if !seen.insert(key) {
                continue;
            }
            let Some(node) = self.nodes.get(key) else {
                continue;
            };
            if test(node) {
                return Some(node);
            }
            let children = node.edges.iter().map(|edge| edge.child.as_str());
            if !results {
                pending.extend(children);
                continue;
            }
            match &node.op {
                Op::Block | Op::Bind { .. } | Op::Alias { .. } | Op::Mark { .. } => {
                    pending.extend(children.last())
                }
                Op::WithScope { .. } | Op::DeferScope { .. } => pending.extend(children.take(1)),
                Op::Branch | Op::MatchOn { .. } => pending.extend(children.skip(1)),
                Op::Conditions { checks } => pending.extend(children.skip(checks.len())),
                _ => (),
            }
        }
        None
    }
}
