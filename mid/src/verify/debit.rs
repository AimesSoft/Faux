//! 批量预检覆盖的计费：复核守卫给的上界够用。
//!
//! `DebitLocal` 不看余额，凭的是它所在分支的守卫里那条 `MeterGuardLocal(预算, 强制加已归属的燃料,
//! 沿袭入口的燃料, …)`。这里在最终形上重算守卫成立一侧（守卫分支的真出口支配的全部块，下称区域）
//! 里任何执行路径上计费次数的上界，要求不超过守卫的三个数。区域里不得有账本观察者，终结指令
//! 只能是跳转与分支。
//!
//! 上界按循环嵌套自内向外算：循环的上界 = 回边次数的上界 × 循环头到回边最贵的路径 + 最后不完整的
//! 那一圈：循环头到出口，或到某条可能失败的指令为止，最贵的路径（失败的那一圈已经付过它之前的
//! 计费，少算它就会越过耗尽、报出后面的故障）；内层循环在外层的路径上当作一个带权的点。三类次数各取
//! 各的最贵路径。回边次数的上界来自归纳变量：循环头的一个整数参数，每条回边传回的都是它加上（或都是
//! 减去）一个正的常量，且那次算术的溢出已被检查或证明。回边上传回的值于是严格单调，回边次数不
//! 超过这些值所在区间的宽度除以步长再加一；区间取事实分析在回边上的状态。找不到这样的参数、
//! 控制流不可约、或中途算术饱和，都算作没有上界。

use super::facts::Solution;
use super::range::integer;
use super::{Func, Spot};
use crate::effects::{effect, term_effect};
use crate::ir::*;
use std::collections::{BTreeMap, BTreeSet};

/// 三类次数：全部计费（预算）、强制加已归属（必计燃料）、沿袭入口（入口计量时才计燃料）。
pub type Cost = [u64; 3];

fn plus(a: Cost, b: Cost) -> Option<Cost> {
    Some([
        a[0].checked_add(b[0])?,
        a[1].checked_add(b[1])?,
        a[2].checked_add(b[2])?,
    ])
}

fn times(a: Cost, count: u64) -> Option<Cost> {
    Some([
        a[0].checked_mul(count)?,
        a[1].checked_mul(count)?,
        a[2].checked_mul(count)?,
    ])
}

fn longer(a: Cost, b: Cost) -> Cost {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])]
}

/// 块里从第 `from` 条指令起的计费次数。
fn block_cost(block: &Block, from: usize) -> Cost {
    let mut cost = [0; 3];
    for inst in &block.body[from..] {
        if let Op::Charge(class) | Op::ChargeLocal(class, ..) | Op::DebitLocal(class, ..) = &inst.op
        {
            cost[0] += 1;
            cost[if *class == ChargeClass::Inherited { 2 } else { 1 }] += 1;
        }
    }
    cost
}

/// 块里最后一条可能失败的指令之后的计费次数：在块里失败时付不到它们。没有这样的指令时没有结果。
fn unpaid_at_failure(block: &Block) -> Option<Cost> {
    let last = block.body.iter().rposition(|inst| effect(&inst.op).fails)?;
    Some(block_cost(block, last))
}

fn minus(a: Cost, b: Cost) -> Cost {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// 区域里的自然循环：按循环体从小到大排列的循环头，各自的循环体，以及紧邻的外层循环。
struct Loops {
    headers: Vec<usize>,
    body: BTreeMap<usize, BTreeSet<usize>>,
    parent: BTreeMap<usize, Option<usize>>,
}

impl Loops {
    /// 含有块 `block` 的最内层循环。
    fn innermost(&self, block: usize) -> Option<usize> {
        self.headers
            .iter()
            .copied()
            .find(|header| self.body[header].contains(&block))
    }
}

struct Region<'f, 'a> {
    function: &'f Func<'a>,
    solution: &'f Solution,
    blocks: &'f BTreeSet<usize>,
}

/// 缩并后的图上的点：直属的块，或紧邻的内层循环。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Node {
    Block(usize),
    Loop(usize),
}

impl Region<'_, '_> {
    fn successors(&self, block: usize) -> Vec<usize> {
        self.function
            .successors(&self.function.function.blocks[block])
            .into_iter()
            .filter(|next| self.blocks.contains(next))
            .collect()
    }

    /// 找出区域里的自然循环；有不指向支配者的回退边（不可约）时没有结果。
    fn loops(&self, entry: usize) -> Option<Loops> {
        let mut back = vec![];
        let mut seen = BTreeSet::from([entry]);
        let mut active = BTreeSet::from([entry]);
        let mut stack = vec![(entry, 0)];
        while let Some((block, next)) = stack.pop() {
            let Some(&target) = self.successors(block).get(next) else {
                active.remove(&block);
                continue;
            };
            stack.push((block, next + 1));
            if active.contains(&target) {
                if !self.function.dominates(target, block) {
                    return None;
                }
                back.push((block, target));
            } else if seen.insert(target) {
                active.insert(target);
                stack.push((target, 0));
            }
        }
        let mut predecessors: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &block in self.blocks {
            for next in self.successors(block) {
                predecessors.entry(next).or_default().push(block);
            }
        }
        let mut body: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for (latch, header) in back {
            let members = body.entry(header).or_insert_with(|| BTreeSet::from([header]));
            let mut pending = vec![latch];
            while let Some(block) = pending.pop() {
                if members.insert(block) {
                    pending.extend(predecessors.get(&block).into_iter().flatten());
                }
            }
        }
        let mut headers: Vec<usize> = body.keys().copied().collect();
        headers.sort_by_key(|header| (body[header].len(), *header));
        let parent = headers
            .iter()
            .map(|header| {
                let outer = headers.iter().copied().find(|other| {
                    other != header
                        && body[other].len() > body[header].len()
                        && body[other].contains(header)
                });
                (*header, outer)
            })
            .collect();
        Some(Loops {
            headers,
            body,
            parent,
        })
    }

    /// `block` 在范围 `scope`（某个循环，或整个区域）的缩并图上属于哪个点。
    fn node(&self, loops: &Loops, scope: Option<usize>, block: usize) -> Node {
        let mut inner = loops.innermost(block);
        if inner == scope {
            return Node::Block(block);
        }
        while let Some(header) = inner {
            if loops.parent[&header] == scope {
                return Node::Loop(header);
            }
            inner = loops.parent[&header];
        }
        Node::Block(block)
    }

    /// 范围里从入口到每个点（含）最贵的路径；内层循环的权取 `totals`。
    fn distances(
        &self,
        loops: &Loops,
        scope: Option<usize>,
        entry: usize,
        totals: &BTreeMap<usize, Cost>,
    ) -> Option<BTreeMap<Node, Cost>> {
        let inside = |block: usize| scope.is_none_or(|header| loops.body[&header].contains(&block));
        let edges = |node: Node| -> Vec<Node> {
            let sources: Vec<usize> = match node {
                Node::Block(block) => vec![block],
                Node::Loop(header) => loops.body[&header].iter().copied().collect(),
            };
            let mut targets = BTreeSet::new();
            for block in sources {
                for next in self.successors(block) {
                    let leaves = match node {
                        Node::Block(_) => true,
                        Node::Loop(header) => !loops.body[&header].contains(&next),
                    };
                    if leaves && inside(next) && Some(next) != scope {
                        targets.insert(self.node(loops, scope, next));
                    }
                }
            }
            targets.into_iter().collect()
        };
        // 缩并图上的后序；可约且内层循环已缩并时它没有环，仍遇到环就放弃。
        let start = self.node(loops, scope, entry);
        let mut order = vec![];
        let mut seen = BTreeSet::from([start]);
        let mut active = BTreeSet::from([start]);
        let mut stack = vec![(start, edges(start), 0)];
        while let Some((node, targets, next)) = stack.pop() {
            let Some(&target) = targets.get(next) else {
                active.remove(&node);
                order.push(node);
                continue;
            };
            stack.push((node, targets, next + 1));
            if active.contains(&target) {
                return None;
            }
            if seen.insert(target) {
                active.insert(target);
                stack.push((target, edges(target), 0));
            }
        }
        let weight = |node: Node| match node {
            Node::Block(block) => Some(block_cost(&self.function.function.blocks[block], 0)),
            Node::Loop(header) => totals.get(&header).copied(),
        };
        let mut distance = BTreeMap::from([(start, weight(start)?)]);
        for &node in order.iter().rev() {
            let here = distance[&node];
            for target in edges(node) {
                let reached = plus(here, weight(target)?)?;
                let best = distance.entry(target).or_insert(reached);
                *best = longer(*best, reached);
            }
        }
        Some(distance)
    }

    /// 循环 `header` 一次进入里回边次数的上界。
    fn trips(&self, loops: &Loops, header: usize) -> Option<u64> {
        let function = self.function;
        let blocks = &function.function.blocks;
        let body = &loops.body[&header];
        // 回边：（来源块，它的第几条出边，传给循环头的实参）。
        let mut back = vec![];
        for &block in body {
            let targets: Vec<&Target> = match &blocks[block].end.term {
                Term::Br(_, yes, no) => vec![yes, no],
                Term::Jump(next) => vec![next],
                _ => return None,
            };
            for (edge, target) in targets.into_iter().enumerate() {
                // 走不到的回边不算圈数。
                if target.block == blocks[header].id && !self.solution.unreachable(header, block, edge) {
                    back.push((block, edge, &target.args));
                }
            }
        }
        if back.is_empty() {
            return Some(0);
        }
        let constant = |value: ValueId| -> Option<i128> {
            let def = &function.defs[&value];
            let inst = blocks[def.block].body.get(def.position.checked_sub(1)?)?;
            match &inst.op {
                Op::Const(literal) => integer(literal),
                _ => None,
            }
        };
        // 回边实参是参数加减一个常量、且溢出已被检查或证明时的步长。
        let step = |param: ValueId, arg: ValueId| -> Option<i128> {
            let def = &function.defs[&arg];
            if !body.contains(&def.block) {
                return None;
            }
            let at = def.position.checked_sub(1)?;
            let inst = &blocks[def.block].body[at];
            let Op::OvArith(op, left, right) = &inst.op else {
                return None;
            };
            if inst.results[0].0 != arg {
                return None;
            }
            let flag = inst.results[1].0;
            let guarded = blocks[def.block].body[at + 1..].iter().any(|later| {
                matches!(&later.op, Op::Check(_, test) | Op::Assume(_, test, _) if *test == flag)
            });
            let amount = match op {
                ArithOp::Add if *left == param => constant(*right)?,
                ArithOp::Add if *right == param => constant(*left)?,
                ArithOp::Sub if *left == param => -constant(*right)?,
                _ => return None,
            };
            (guarded && amount != 0).then_some(amount)
        };
        let mut best: Option<u64> = None;
        for (position, (param, ty)) in blocks[header].params.iter().enumerate() {
            if !matches!(ty, Type::Word(Scalar::Number(number)) if !matches!(number, faux_exec::number::Number::F32 | faux_exec::number::Number::F64))
            {
                continue;
            }
            let mut least = i128::MAX;
            let mut range: Option<(i128, i128)> = None;
            let mut direction = 0;
            let mut usable = !back.is_empty();
            for (block, edge, args) in &back {
                let Some(amount) = args.get(position).and_then(|arg| step(*param, *arg)) else {
                    usable = false;
                    break;
                };
                if direction != 0 && direction != amount.signum() {
                    usable = false;
                    break;
                }
                direction = amount.signum();
                least = least.min(amount.abs());
                let Some(seen) = self
                    .solution
                    .edge_range(function, header, *block, *edge, *param)
                else {
                    usable = false;
                    break;
                };
                range = Some(match range {
                    Some((lo, hi)) => (lo.min(seen.lo), hi.max(seen.hi)),
                    None => (seen.lo, seen.hi),
                });
            }
            if !usable {
                continue;
            }
            let (lo, hi) = range?;
            let Ok(count) = u64::try_from((hi - lo) / least + 1) else {
                continue;
            };
            best = Some(best.map_or(count, |old| old.min(count)));
        }
        best
    }

    /// 没有账本观察者，终结指令只有跳转与分支。
    fn plain(&self, blocks: impl IntoIterator<Item = usize>) -> bool {
        blocks.into_iter().all(|block| {
            let block = &self.function.function.blocks[block];
            matches!(block.end.term, Term::Br(..) | Term::Jump(_))
                && !term_effect(&block.end.term).observes_ledger
                && block.body.iter().all(|inst| {
                    !effect(&inst.op).observes_ledger
                        && !matches!(inst.op, Op::ReadLedger | Op::WriteLedger(..))
                })
        })
    }

    /// 各循环一次进入的计费上界，自内向外；算不出的循环不在结果里（它的外层也就算不出）。
    fn totals(&self, loops: &Loops) -> BTreeMap<usize, Cost> {
        let mut totals = BTreeMap::new();
        for &header in &loops.headers {
            let total = (|| {
                let distance = self.distances(loops, Some(header), header, &totals)?;
                let lap = distance
                    .iter()
                    .filter(|(node, _)| {
                        let sources: Vec<usize> = match node {
                            Node::Block(block) => vec![*block],
                            Node::Loop(inner) => loops.body[inner].iter().copied().collect(),
                        };
                        sources
                            .into_iter()
                            .any(|block| self.successors(block).contains(&header))
                    })
                    .fold([0; 3], |best, (_, cost)| longer(best, *cost));
                // 最后不完整的一圈：从循环头走到某个有出边离开循环的点，或停在某条失败的指令上。
                let body = &loops.body[&header];
                let partial = distance
                    .iter()
                    .filter(|(node, _)| {
                        let sources: Vec<usize> = match node {
                            Node::Block(block) => vec![*block],
                            Node::Loop(inner) => loops.body[inner].iter().copied().collect(),
                        };
                        sources.into_iter().any(|block| {
                            self.function
                                .successors(&self.function.function.blocks[block])
                                .iter()
                                .any(|next| !body.contains(next))
                        })
                    })
                    .fold([0; 3], |best, (_, cost)| longer(best, *cost));
                let failing = distance
                    .iter()
                    .filter_map(|(node, cost)| match node {
                        Node::Block(block) => {
                            let block = &self.function.function.blocks[*block];
                            Some(minus(*cost, unpaid_at_failure(block)?))
                        }
                        // 内层循环的上界已含它自己停在失败上的那一圈。
                        Node::Loop(inner) => loops.body[inner]
                            .iter()
                            .any(|block| {
                                unpaid_at_failure(&self.function.function.blocks[*block]).is_some()
                            })
                            .then_some(*cost),
                    })
                    .fold([0; 3], longer);
                let partial = longer(partial, failing);
                plus(times(lap, self.trips(loops, header)?)?, partial)
            })();
            if let Some(total) = total {
                totals.insert(header, total);
            }
        }
        totals
    }

    /// 从 `entry` 进入区域后任何路径上计费次数的上界。
    fn bound(&self, entry: usize) -> Option<Cost> {
        if !self.plain(self.blocks.iter().copied()) {
            return None;
        }
        let loops = self.loops(entry)?;
        let totals = self.totals(&loops);
        let distance = self.distances(&loops, None, entry, &totals)?;
        Some(distance.values().fold([0; 3], |best, cost| longer(best, *cost)))
    }
}

/// 一个没有账本观察者、算得出计费上界的循环：循环头、循环体、一次进入的计费上界。
pub(super) struct Metered {
    pub header: usize,
    pub body: BTreeSet<usize>,
    pub bound: Cost,
}

/// 函数里最外层的这类循环：外层循环有观察者或算不出上界时再看它的内层。
pub(super) fn metered_loops(function: &Func<'_>, solution: &Solution) -> Vec<Metered> {
    let blocks: BTreeSet<usize> = (0..function.function.blocks.len())
        .filter(|block| function.reachable[*block])
        .collect();
    let region = Region {
        function,
        solution,
        blocks: &blocks,
    };
    let Some(loops) = region.loops(0) else {
        return vec![];
    };
    let totals = region.totals(&loops);
    let mut found: Vec<Metered> = vec![];
    for &header in loops.headers.iter().rev() {
        let body = &loops.body[&header];
        if found.iter().any(|outer| outer.body.contains(&header)) {
            continue;
        }
        if let Some(bound) = totals.get(&header)
            && region.plain(body.iter().copied())
        {
            found.push(Metered {
                header,
                body: body.clone(),
                bound: *bound,
            });
        }
    }
    found
}

/// 守卫 `guard` 里的那条批量预检：所在块、块内位置、三个上界。守卫是它本身，或以它为一个合取项。
fn meter_guard(function: &Func<'_>, guard: ValueId) -> Option<(usize, usize, [ValueId; 3])> {
    let def = &function.defs[&guard];
    let at = def.position.checked_sub(1)?;
    let inst = function.function.blocks[def.block].body.get(at)?;
    match &inst.op {
        Op::MeterGuardLocal(budget, owned, inherited, ..) => {
            Some((def.block, at, [*budget, *owned, *inherited]))
        }
        Op::Select(left, right, otherwise) => {
            let other = &function.defs[otherwise];
            let literal = function.function.blocks[other.block]
                .body
                .get(other.position.checked_sub(1)?)?;
            if !matches!(&literal.op, Op::Const(value) if value.as_bool() == Some(false)) {
                return None;
            }
            meter_guard(function, *left).or_else(|| meter_guard(function, *right))
        }
        _ => None,
    }
}

/// 复核每个守卫覆盖的计费上界。
pub(super) fn verify(function: &Func<'_>, solution: &Solution) -> Vec<(Spot, String)> {
    let blocks = &function.function.blocks;
    let mut guards: BTreeMap<ValueId, Vec<(usize, usize)>> = BTreeMap::new();
    for (index, block) in blocks.iter().enumerate() {
        for (at, inst) in block.body.iter().enumerate() {
            if let Op::DebitLocal(.., guard) = &inst.op {
                guards.entry(*guard).or_default().push((index, at));
            }
        }
    }
    let mut errors = vec![];
    for (guard, debits) in guards {
        let spot = Spot::Inst(blocks[debits[0].0].id, debits[0].1);
        if let Err(message) = covered(function, solution, guard, &debits) {
            errors.push((spot, format!("守卫 {guard}：{message}")));
        }
    }
    errors
}

fn covered(
    function: &Func<'_>,
    solution: &Solution,
    guard: ValueId,
    debits: &[(usize, usize)],
) -> Result<(), String> {
    let blocks = &function.function.blocks;
    let mut branches = blocks.iter().enumerate().filter_map(|(index, block)| {
        match &block.end.term {
            Term::Br(test, yes, no) if *test == guard => Some((index, yes, no)),
            _ => None,
        }
    });
    let (Some((source, yes, no)), None) = (branches.next(), branches.next()) else {
        return Err("应恰好是一个分支的条件".into());
    };
    let entry = function.index[&yes.block];
    if yes.block == no.block {
        return Err("两个出口去了同一个块".into());
    }
    // 入口的前驱除了守卫分支，只能是它自己支配的块（回边）。
    let foreign = blocks.iter().enumerate().any(|(index, block)| {
        index != source
            && !function.dominates(entry, index)
            && function.successors(block).contains(&entry)
    });
    if foreign {
        return Err("成立一侧的入口还有别的前驱".into());
    }
    let (block, at, limits) =
        meter_guard(function, guard).ok_or("里面没有批量预检".to_owned())?;
    if block != source {
        return Err("批量预检不在守卫分支所在的块里".into());
    }
    let mut limit = [0; 3];
    for (slot, value) in limit.iter_mut().zip(limits) {
        let def = &function.defs[&value];
        let literal = def
            .position
            .checked_sub(1)
            .and_then(|position| blocks[def.block].body.get(position))
            .and_then(|inst| match &inst.op {
                Op::Const(literal) => literal.as_u64(),
                _ => None,
            });
        *slot = literal.ok_or("批量预检的上界应是常量".to_owned())?;
    }
    let region: BTreeSet<usize> = (0..blocks.len())
        .filter(|block| function.dominates(entry, *block))
        .collect();
    if debits.iter().any(|(block, _)| !region.contains(block)) {
        return Err("有扣减不在成立一侧支配的范围里".into());
    }
    let inside = Region {
        function,
        solution,
        blocks: &region,
    };
    let bound = inside
        .bound(entry)
        .and_then(|bound| plus(bound, block_cost(&blocks[source], at + 1)))
        .ok_or("成立一侧算不出计费上界（有账本观察者、没有可用的归纳变量或控制流不可约）".to_owned())?;
    if bound.iter().zip(limit).any(|(need, have)| *need > have) {
        return Err(format!("计费上界 {bound:?} 超过预检的 {limit:?}"));
    }
    Ok(())
}
