//! 校验最终组合。每个 around 的 next 只进入这一层的下游。修改这个通知的
//! 另一个 around 能跳过或重复它的一部分，但不会直接获得它的下游。
use crate::core::{Advice, Condition, Id, Node, Op, Patch, Pattern};
use std::collections::{BTreeMap, BTreeSet};

type Check<T> = Result<T, String>;
const ZERO: u8 = 1;
const ONE: u8 = 2;
const MANY: u8 = 4;

#[derive(Default, Clone, Copy)]
struct Site {
    skips: bool,
    repeats: bool,
    changes_value: bool,
    extra_case: bool,
}

struct Graph<'a> {
    sites: BTreeMap<&'a str, Site>,
    nodes: BTreeMap<&'a str, &'a Node>,
    exits: u8,
    loops: Vec<(u8, u8)>,
    active: BTreeSet<&'a str>,
}

impl<'a> Graph<'a> {
    fn node(&self, key: &str) -> Check<&'a Node> {
        self.nodes
            .get(key)
            .copied()
            .ok_or_else(|| format!("通知缺节点：{key}"))
    }

    fn known(&self, test: &Node) -> Option<bool> {
        if self
            .sites
            .get(test.key.as_str())
            .is_some_and(|site| site.changes_value)
        {
            return None;
        }
        if let Op::Lit { v } = &test.op {
            v.as_bool()
        } else {
            None
        }
    }

    // 对同一位置，子通知可能不进入，也可能多次进入。重复路径按计数集合
    // 求不动点，故即使之后不返回，也不会漏掉已经发生的第二次进入。
    fn layered(
        &mut self,
        key: &str,
        incoming: u8,
        mut enter: impl FnMut(&mut Self, u8) -> Check<u8>,
    ) -> Check<u8> {
        let site = self.sites.get(key).copied().unwrap_or_default();
        let mut seen = 0;
        let mut pending = incoming;
        let mut result = if site.skips { incoming } else { 0 };
        while pending != 0 {
            seen |= pending;
            let normal = enter(self, pending)?;
            result |= normal;
            if !site.repeats {
                break;
            }
            pending = normal & !seen;
        }
        Ok(result)
    }

    fn flow(&mut self, key: &'a str, incoming: u8) -> Check<u8> {
        if incoming == 0 {
            return Ok(0);
        }
        if !self.active.insert(key) {
            return Err(format!("通知的节点引用成环：{key}"));
        }
        let node = self.node(key)?;
        // 调用阶段的实参已求值。只有调用外的整式才可撤销或重复实参。
        let normal = if matches!(
            node.op,
            Op::Apply { .. } | Op::CallFn | Op::Schedule { .. } | Op::Start { .. }
        ) {
            self.plain(node, incoming)?
        } else {
            self.layered(key, incoming, |this, counts| this.plain(node, counts))?
        };
        self.active.remove(key);
        Ok(normal)
    }

    fn plain(&mut self, node: &'a Node, incoming: u8) -> Check<u8> {
        let edges = &node.edges;
        let child = |index: usize| {
            edges
                .get(index)
                .map(|edge| edge.child.as_str())
                .ok_or("通知缺子节点")
        };
        match &node.op {
            Op::Branch => {
                let test = child(0)?;
                let counts = self.flow(test, incoming)?;
                let known = self.known(self.node(test)?);
                let yes = if known == Some(false) {
                    0
                } else {
                    self.flow(child(1)?, counts)?
                };
                let no = if known == Some(true) {
                    0
                } else {
                    self.flow(child(2)?, counts)?
                };
                return Ok(yes | no);
            }
            Op::Conditions { checks } => {
                let mut counts = incoming;
                let mut missed = 0;
                for (index, check) in checks.iter().enumerate() {
                    let test = child(index)?;
                    counts = self.flow(test, counts)?;
                    let known = if matches!(check, Condition::Test) {
                        self.known(self.node(test)?)
                    } else {
                        None
                    };
                    if known != Some(true) {
                        missed |= counts;
                    }
                    if known == Some(false) {
                        counts = 0;
                    }
                }
                return Ok(self.flow(child(checks.len())?, counts)?
                    | self.flow(child(checks.len() + 1)?, missed)?);
            }
            Op::MatchOn { .. } => {
                let counts = self.flow(child(0)?, incoming)?;
                let mut branches = if self
                    .sites
                    .get(node.key.as_str())
                    .is_some_and(|site| site.extra_case)
                {
                    counts
                } else {
                    0
                };
                for edge in &edges[1..] {
                    branches |= self.flow(&edge.child, counts)?;
                }
                return Ok(branches);
            }
            Op::Loop => {
                let mut pending = incoming;
                let mut seen = 0;
                let mut result = 0;
                while pending != 0 {
                    seen |= pending;
                    self.loops.push((0, 0));
                    let normal = self.flow(child(0)?, pending)?;
                    let (broken, continued) = self.loops.pop().unwrap();
                    result |= broken;
                    pending = (normal | continued) & !seen;
                }
                return Ok(result);
            }
            Op::Brk { depth } | Op::Cont { depth } => {
                let (broken, continued) = self
                    .loops
                    .iter_mut()
                    .rev()
                    .nth(usize::try_from(*depth).map_err(|_| "循环出口越界")?)
                    .ok_or("循环出口越界")?;
                if matches!(node.op, Op::Brk { .. }) {
                    *broken |= incoming;
                } else {
                    *continued |= incoming;
                }
                return Ok(0);
            }
            Op::AdvanceRow { pattern, .. } => {
                let counts = self.flow(child(0)?, incoming)?;
                return Ok(self.flow(child(1)?, counts)?
                    | self.flow(child(2)?, counts)?
                    | if matches!(pattern, Pattern::Any | Pattern::Bind { .. }) {
                        0
                    } else {
                        counts
                    });
            }
            Op::DeferScope { .. } => {
                let mut pending = vec![child(1)?];
                let mut visited = BTreeSet::new();
                while let Some(key) = pending.pop() {
                    if !visited.insert(key) {
                        continue;
                    }
                    let nested = self.node(key)?;
                    if matches!(nested.op, Op::Next { .. }) {
                        self.exits |= MANY;
                    }
                    pending.extend(nested.edges.iter().map(|edge| edge.child.as_str()));
                }
                return self.flow(child(0)?, incoming);
            }
            Op::Miss => return Ok(0),
            _ => {}
        }
        let mut counts = incoming;
        for edge in edges {
            counts = self.flow(&edge.child, counts)?;
        }
        if matches!(node.op, Op::Next { .. }) {
            if counts & (ONE | MANY) != 0 {
                self.exits |= MANY;
            }
            counts = (counts & ZERO) << 1;
        } else if node.op == Op::Ret {
            self.exits |= counts;
            counts = 0;
        }
        Ok(counts)
    }
}

fn summarize<'a>(
    patch: &'a Patch,
    children: &BTreeMap<&Id, Vec<&'a Patch>>,
    memo: &mut BTreeMap<&'a Id, u8>,
) -> Check<u8> {
    if let Some(counts) = memo.get(&patch.id) {
        return Ok(*counts);
    }
    let body = patch.body.as_ref().ok_or("包围通知缺通知体")?;
    let mut graph = Graph {
        sites: BTreeMap::new(),
        nodes: body
            .nodes
            .iter()
            .map(|node| (node.key.as_str(), node))
            .collect(),
        exits: 0,
        loops: vec![],
        active: BTreeSet::new(),
    };
    for layer in children.get(&patch.id).into_iter().flatten() {
        let site = graph.sites.entry(layer.target.key.as_str()).or_default();
        match layer.advice {
            Advice::Around => {
                let counts = summarize(layer, children, memo)?;
                site.skips |= counts & ZERO != 0;
                site.repeats |= counts & MANY != 0;
                site.changes_value = true;
            }
            Advice::Replace => {
                site.skips = true;
                site.changes_value = true;
            }
            Advice::Before | Advice::After => {}
            Advice::ExtraCase { .. } => site.extra_case = true,
            _ => site.changes_value = true,
        }
    }
    // 子句自己的 return 在入口处变回正常结果。入口上的包围层仍可再入。
    let normal = graph.layered("$entry", ZERO, |this, counts| {
        let normal = this.flow(&body.root, counts)?;
        let returned = this.exits & (ZERO | ONE);
        this.exits &= MANY;
        Ok(normal | returned)
    })?;
    let counts = normal | graph.exits;
    memo.insert(&patch.id, counts);
    Ok(counts)
}

/// 独立装载时还需用宿主图确认绑定整句，旧制品没有显式的 linear 标记。
pub fn check_linear<'a>(
    patches: impl IntoIterator<Item = &'a Patch>,
    bindings: &BTreeSet<Id>,
) -> Check<()> {
    let patches = patches.into_iter().collect::<Vec<_>>();
    let mut required = patches
        .iter()
        .copied()
        .filter(|p| p.linear || bindings.contains(&p.id))
        .peekable();
    if required.peek().is_none() {
        return Ok(());
    }
    crate::core::patch_roots(patches.iter().copied())?;
    let mut children = BTreeMap::<_, Vec<_>>::new();
    for patch in &patches {
        children.entry(&patch.target.decl).or_default().push(*patch);
    }
    let mut memo = BTreeMap::new();
    for patch in required {
        if patch.advice != Advice::Around {
            return Err("只有包围通知能声明 linear".into());
        }
        if summarize(patch, &children, &mut memo)? & (ZERO | MANY) != 0 {
            return Err(format!(
                "{}::{} 织入后无法证明 `linear`：正常路径必须恰好执行一次 `next()`，且不能再次进入",
                patch.id.pkg, patch.id.name
            ));
        }
    }
    Ok(())
}
