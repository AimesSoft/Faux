//! 正常路径上的必然事实。世界读的结果是 SSA 快照，只有对应的世界事实仍存活时，才能用它
//! 证明当前位置、长度或分支的性质。

use super::range::{Interval, integer, negate, reverse};
use super::{Func, Spot, number, op_uses};
use crate::effects::{Need, Parts, Pre, effect, term_effect};
use crate::ir::*;
use crate::kill::{self, Edit, KillSet, PlaceFact, Position, Step};
use faux_exec::{
    abi::Id,
    number::{Number, Overflow},
};
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum World {
    Valid(ValueId),
    WholeLocal(ValueId, FrameId),
    UpperBound(ValueId, ValueId, bool),
    Case(ValueId, Id),
    Key(ValueId, ValueId),
    Installed(ValueId, Id),
    Alive(ValueId),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Fact {
    World(World, bool),
    CheckedWorld(World),
    Checked(ValueId),
    Branch(ValueId, bool),
    Boolean(ValueId, bool),
    FitsI32(ValueId),
    Nonnegative(ValueId),
    Excluded(ValueId, i128),
    Division(ValueId, ValueId),
}

/// 观察失效后，用该观察算出的间接条件也不能再作当前世界的凭据。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Read {
    Place(PlaceFact, ValueId),
    Predicate(World),
    Opaque,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Observation {
    Len(ValueId),
    Tag(ValueId),
    Test(World),
    /// 区间检查为假也可能是下标为负，只有为真才能说明上界关系。
    Bounds(World),
}

impl Observation {
    fn predicate(&self, yes: bool) -> Option<&World> {
        match self {
            Self::Test(world) => Some(world),
            Self::Bounds(world) if yes => Some(world),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Current {
    reads: BTreeSet<Read>,
    observation: Option<Observation>,
}

impl Current {
    fn observe(read: Read, observation: Option<Observation>) -> Self {
        Self {
            reads: BTreeSet::from([read]),
            observation,
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
struct State {
    /// 条件与已知区间矛盾：控制到不了这里。汇合时它不参与，其中的指令不需要凭据；离开所在块时
    /// 不带任何内容，走不到的循环因此不会一格一格地推区间。
    /// 没有这个标记时，已知的越多反而可能证得越少，前一遍凭条件删掉的检查会复核不回来。
    dead: bool,
    facts: BTreeSet<Fact>,
    ranges: BTreeMap<ValueId, Interval>,
    /// 状态沿每条边复制，多数条目原样带过去，共享而不深拷贝。
    current: BTreeMap<ValueId, Rc<Current>>,
    /// 条件区间：（布尔值，取值）成立时，这些值落在这些区间里。它们是 SSA 值之间的蕴含，
    /// 在汇合块上由「该布尔参数可能取这个值的那些入边」的区间取包络得到，不会被世界写杀死。
    implied: BTreeMap<(ValueId, bool), BTreeMap<ValueId, Interval>>,
}

impl State {
    fn has(&self, world: World) -> bool {
        self.facts.contains(&Fact::World(world, true))
    }

    fn learn(&mut self, world: World, yes: bool) {
        self.facts.insert(Fact::World(world, yes));
    }

    fn observe(&self, value: ValueId) -> Option<&Observation> {
        self.current.get(&value)?.observation.as_ref()
    }

    /// 汇合处只保留每条入边都成立的事实，区间取包络。
    fn merge(&mut self, other: &State) {
        if other.dead {
            return;
        }
        if self.dead {
            *self = other.clone();
            return;
        }
        self.facts.retain(|fact| other.facts.contains(fact));
        self.ranges.retain(|value, old| {
            let Some(new) = other.ranges.get(value) else {
                return false;
            };
            *old = old.union(*new);
            true
        });
        self.current.retain(|value, old| {
            let Some(new) = other.current.get(value) else {
                return false;
            };
            if Rc::ptr_eq(old, new) {
                return true;
            }
            if !new.reads.is_subset(&old.reads) {
                Rc::make_mut(old).reads.extend(new.reads.iter().cloned());
            }
            if old.observation.is_some() && old.observation != new.observation {
                Rc::make_mut(old).observation = None;
            }
            true
        });
        self.implied.retain(|key, old| {
            let Some(new) = other.implied.get(key) else {
                return false;
            };
            old.retain(|value, range| {
                let Some(other) = new.get(value) else {
                    return false;
                };
                *range = range.union(*other);
                true
            });
            !old.is_empty()
        });
    }
}

type Rename<'a> = &'a dyn Fn(ValueId) -> Option<ValueId>;

fn pair_renames<T>(
    a: ValueId,
    b: ValueId,
    choices: &dyn Fn(ValueId) -> Vec<ValueId>,
    build: impl Fn(ValueId, ValueId) -> T,
) -> Vec<T> {
    let left = choices(a);
    let right = choices(b);
    let mut out = Vec::with_capacity(left.len() * right.len());
    for &x in &left {
        for &y in &right {
            out.push(build(x, y));
        }
    }
    out
}

impl World {
    fn rename(&self, value: Rename<'_>) -> Option<Self> {
        Some(match self {
            Self::Valid(p) => Self::Valid(value(*p)?),
            Self::WholeLocal(p, frame) => Self::WholeLocal(value(*p)?, *frame),
            Self::UpperBound(p, index, inclusive) => {
                Self::UpperBound(value(*p)?, value(*index)?, *inclusive)
            }
            Self::Case(p, arm) => Self::Case(value(*p)?, arm.clone()),
            Self::Key(p, key) => Self::Key(value(*p)?, value(*key)?),
            Self::Installed(e, name) => Self::Installed(value(*e)?, name.clone()),
            Self::Alive(e) => Self::Alive(value(*e)?),
        })
    }

    fn renames(&self, choices: &dyn Fn(ValueId) -> Vec<ValueId>) -> Vec<Self> {
        let single = |v: ValueId, build: &dyn Fn(ValueId) -> Self| -> Vec<Self> {
            choices(v).into_iter().map(build).collect()
        };
        match self {
            Self::Valid(p) => single(*p, &Self::Valid),
            Self::WholeLocal(p, frame) => single(*p, &|p| Self::WholeLocal(p, *frame)),
            Self::UpperBound(p, index, inclusive) => {
                pair_renames(*p, *index, choices, |p, index| {
                    Self::UpperBound(p, index, *inclusive)
                })
            }
            Self::Case(p, arm) => single(*p, &|p| Self::Case(p, arm.clone())),
            Self::Key(p, key) => pair_renames(*p, *key, choices, Self::Key),
            Self::Installed(e, name) => single(*e, &|e| Self::Installed(e, name.clone())),
            Self::Alive(e) => single(*e, &Self::Alive),
        }
    }
}

impl Fact {
    fn renames(&self, choices: &dyn Fn(ValueId) -> Vec<ValueId>) -> Vec<Self> {
        let single = |v: ValueId, build: &dyn Fn(ValueId) -> Self| -> Vec<Self> {
            choices(v).into_iter().map(build).collect()
        };
        match self {
            Self::World(world, yes) => world
                .renames(choices)
                .into_iter()
                .map(|world| Self::World(world, *yes))
                .collect(),
            Self::CheckedWorld(world) => world
                .renames(choices)
                .into_iter()
                .map(Self::CheckedWorld)
                .collect(),
            Self::Checked(test) => single(*test, &Self::Checked),
            Self::Branch(test, yes) => single(*test, &|test| Self::Branch(test, *yes)),
            Self::Boolean(test, yes) => single(*test, &|test| Self::Boolean(test, *yes)),
            Self::FitsI32(v) => single(*v, &Self::FitsI32),
            Self::Nonnegative(v) => single(*v, &Self::Nonnegative),
            Self::Excluded(v, n) => single(*v, &|v| Self::Excluded(v, *n)),
            Self::Division(left, right) => pair_renames(*left, *right, choices, Self::Division),
        }
    }
}

impl Read {
    fn renames(&self, choices: &dyn Fn(ValueId) -> Vec<ValueId>) -> Vec<Self> {
        match self {
            Self::Place(kind, p) => choices(*p)
                .into_iter()
                .map(|p| Self::Place(*kind, p))
                .collect(),
            Self::Predicate(world) => world
                .renames(choices)
                .into_iter()
                .map(Self::Predicate)
                .collect(),
            Self::Opaque => vec![Self::Opaque],
        }
    }
}

impl Observation {
    fn rename(&self, value: Rename<'_>) -> Option<Self> {
        Some(match self {
            Self::Len(p) => Self::Len(value(*p)?),
            Self::Tag(p) => Self::Tag(value(*p)?),
            Self::Test(world) => Self::Test(world.rename(value)?),
            Self::Bounds(world) => Self::Bounds(world.rename(value)?),
        })
    }
}

impl World {
    fn all_values(&self, all: &dyn Fn(ValueId) -> bool) -> bool {
        match self {
            Self::Valid(p) | Self::WholeLocal(p, _) | Self::Case(p, _) => all(*p),
            Self::UpperBound(p, index, _) => all(*p) && all(*index),
            Self::Key(p, key) => all(*p) && all(*key),
            Self::Installed(e, _) | Self::Alive(e) => all(*e),
        }
    }
}

impl Current {
    /// 读与观察涉及的值全都满足 `kept`：沿边过去原样不变。
    fn survives(&self, kept: &dyn Fn(ValueId) -> bool) -> bool {
        self.reads.iter().all(|read| match read {
            Read::Place(_, p) => kept(*p),
            Read::Predicate(world) => world.all_values(kept),
            Read::Opaque => true,
        }) && self.observation.as_ref().is_none_or(|seen| match seen {
            Observation::Len(p) | Observation::Tag(p) => kept(*p),
            Observation::Test(world) | Observation::Bounds(world) => world.all_values(kept),
        })
    }

    fn rename(&self, value: Rename<'_>) -> Option<Self> {
        let reads = self
            .reads
            .iter()
            .map(|read| {
                Some(match read {
                    Read::Place(kind, p) => Read::Place(*kind, value(*p)?),
                    Read::Predicate(world) => Read::Predicate(world.rename(value)?),
                    Read::Opaque => Read::Opaque,
                })
            })
            .collect::<Option<_>>()?;
        let observation = self
            .observation
            .as_ref()
            .and_then(|observation| observation.rename(value));
        Some(Self { reads, observation })
    }

    fn rename_with(&self, choices: &dyn Fn(ValueId) -> Vec<ValueId>, value: Rename<'_>) -> Self {
        let mut reads = BTreeSet::new();
        for read in &self.reads {
            let expanded = read.renames(choices);
            if expanded.is_empty() {
                reads.insert(Read::Opaque);
            } else {
                reads.extend(expanded);
            }
        }
        let observation = self
            .observation
            .as_ref()
            .and_then(|observation| observation.rename(value));
        Self { reads, observation }
    }
}

pub(super) fn loop_headers(function: &Func<'_>) -> Vec<bool> {
    let blocks = &function.function.blocks;
    let count = blocks.len();
    let mut headers = vec![false; count];
    let mut seen = vec![false; count];
    let mut active = vec![false; count];
    let mut stack = vec![(0usize, 0usize)];
    seen[0] = true;
    active[0] = true;
    while let Some((block, edge_idx)) = stack.pop() {
        let targets = function.successors(&blocks[block]);
        if let Some(&next) = targets.get(edge_idx) {
            stack.push((block, edge_idx + 1));
            if active[next] {
                headers[next] = true;
            } else if !seen[next] {
                seen[next] = true;
                active[next] = true;
                stack.push((next, 0));
            }
        } else {
            active[block] = false;
        }
    }
    headers
}

/// 各块在逆后序里的位置；入口块最小。
fn postorder_ranks(function: &Func<'_>) -> Vec<usize> {
    let blocks = &function.function.blocks;
    let mut order = vec![];
    let mut seen = vec![false; blocks.len()];
    let mut stack = vec![(0usize, 0usize)];
    seen[0] = true;
    while let Some((block, next)) = stack.pop() {
        if let Some(&target) = function.successors(&blocks[block]).get(next) {
            stack.push((block, next + 1));
            if !seen[target] {
                seen[target] = true;
                stack.push((target, 0));
            }
        } else {
            order.push(block);
        }
    }
    let mut rank = vec![usize::MAX; blocks.len()];
    for (position, block) in order.iter().rev().enumerate() {
        rank[*block] = position;
    }
    rank
}

/// 一个循环头的入口状态变化这么多次之后，凡还在增长的区间都拓宽，不再只看它自己的参数。
const WIDEN_ALL: usize = 64;

/// 事实分析的不动点：各块的入口状态，以及每条边带进目标块的状态。
pub(super) struct Solution {
    entries: Vec<State>,
    /// 按目标块：（来源块，来源块终结指令的第几条出边）→ 沿这条边进入时的状态。
    incoming: Vec<BTreeMap<(usize, usize), State>>,
}

impl Solution {
    /// 这条边走不到。
    pub(super) fn unreachable(&self, to: usize, from: usize, edge: usize) -> bool {
        self.incoming[to].get(&(from, edge)).is_some_and(|state| state.dead)
    }

    /// 沿 `from` 块的第 `edge` 条出边进入 `to` 时，`to` 的整数参数 `param` 的区间。
    pub(super) fn edge_range(
        &self,
        function: &Func<'_>,
        to: usize,
        from: usize,
        edge: usize,
        param: ValueId,
    ) -> Option<Interval> {
        let state = self.incoming[to].get(&(from, edge))?;
        debug_assert!(!state.dead);
        Analysis { function }.range(state, param)
    }
}

/// 把事实传播到不动点，返回每个块的入口状态；不可达的块没有入口状态。
fn entries(function: &Func<'_>) -> Vec<State> {
    solve(function).entries
}

pub(super) fn solve(function: &Func<'_>) -> Solution {
    let analysis = Analysis { function };
    let blocks = &function.function.blocks;
    let headers = loop_headers(function);
    let mut entries = vec![None; blocks.len()];
    let mut incoming_edges: Vec<BTreeMap<(usize, usize), State>> =
        vec![BTreeMap::new(); blocks.len()];
    // 短路形的布尔参数：某条入边传进来的是布尔常量（`and`、`or` 的短路汇合）。只对它们算条件区间。
    let mut shaped: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); blocks.len()];
    for block in blocks {
        let targets: Vec<&Target> = match &block.end.term {
            Term::Br(_, yes, no) => vec![yes, no],
            Term::Jump(next) => vec![next],
            _ => vec![],
        };
        for target in targets {
            let to = function.index[&target.block];
            for (position, arg) in target.args.iter().enumerate() {
                if analysis.literal(*arg).is_some_and(Value::is_boolean) {
                    shaped[to].insert(position);
                }
            }
        }
    }
    // 按目标块：入边 →（布尔参数，取值）→ 实参取该值时沿这条边进入后的区间；实参不可能取该值时为空。
    type Cases = BTreeMap<(ValueId, bool), Option<BTreeMap<ValueId, Interval>>>;
    let mut conditional: Vec<BTreeMap<(usize, usize), Cases>> = vec![BTreeMap::new(); blocks.len()];
    // 循环头上已拓宽的界：(下界, 上界)。拓宽过的界取类型的极值，没动过的那一界保留。
    let mut widened: Vec<BTreeMap<ValueId, (bool, bool)>> = vec![BTreeMap::new(); blocks.len()];
    let mut entry = State::default();
    for (value, _) in &blocks[0].params {
        entry.current.insert(*value, Rc::default());
    }
    entries[0] = Some(entry);
    // 待处理的块按逆后序取：一个块第一次处理时，它的前向前驱都已处理过，汇合处看到的是全部
    // 前向入边（条件区间要靠这一点才完整），也少走冤枉的轮次。
    let rank = postorder_ranks(function);
    let mut pending = BTreeSet::from([(rank[0], 0)]);
    let mut changes = vec![0; blocks.len()];
    while let Some((_, index)) = pending.pop_first() {
        let block = &blocks[index];
        let mut state = entries[index].as_ref().unwrap().clone();
        for (at, inst) in block.body.iter().enumerate() {
            analysis.step(&mut state, index, at, inst);
        }
        let term = &block.end.term;
        let alias = analysis.alias(index, block.body.len() + 1);
        analysis.kill(&mut state, Edit::of_term(term), &alias);
        let edges: Vec<(&Target, Option<(ValueId, bool)>)> = match term {
            Term::Br(test, yes, no) => vec![(yes, Some((*test, true))), (no, Some((*test, false)))],
            Term::Jump(next)
            | Term::Yield { next, .. }
            | Term::Call { next, .. }
            | Term::Next { next, .. } => vec![(next, None)],
            Term::RawTerm {
                normal, exhausted, ..
            } => vec![(&normal.target, None), (&exhausted.target, None)],
            Term::Ret(_) => vec![],
        };
        let opaque = term_effect(term)
            .reads
            .intersects(Parts::WORLD.with(Parts::STRUCTURE));
        for (edge_index, (target, branch)) in edges.into_iter().enumerate() {
            // 只有分支给状态添东西，其余的边直接借用。
            let mut state = Cow::Borrowed(&state);
            if let Some((test, yes)) = branch {
                let state = state.to_mut();
                if state.current.contains_key(&test) {
                    state.facts.insert(Fact::Branch(test, yes));
                }
                analysis.learn(state, test, yes, false);
            }
            let state = &*state;
            let to = function.index[&target.block];
            let incoming = analysis.edge(state, to, target, opaque);
            if !shaped[to].is_empty() && matches!(term, Term::Br(..) | Term::Jump(_)) {
                let mut cases = Cases::new();
                for &position in &shaped[to] {
                    let (arg, param) = (target.args[position], blocks[to].params[position].0);
                    let known = analysis.truth(state, arg, true);
                    for yes in [true, false] {
                        let ranges = match known {
                            _ if incoming.dead => None,
                            Some(truth) if truth != yes => None,
                            Some(_) => Some(incoming.ranges.clone()),
                            None => {
                                let mut assumed = state.clone();
                                analysis.learn(&mut assumed, arg, yes, false);
                                (!assumed.dead).then(|| analysis.edge_ranges(&assumed, to, target))
                            }
                        };
                        cases.insert((param, yes), ranges);
                    }
                }
                conditional[to].insert((index, edge_index), cases);
            }
            incoming_edges[to].insert((index, edge_index), incoming);
            let mut joined = {
                let mut iter = incoming_edges[to].values();
                let mut acc = iter.next().unwrap().clone();
                for other in iter {
                    acc.merge(other);
                }
                acc
            };
            // 条件区间：布尔参数取某个值，只可能是从实参能取该值的那些入边进来的；各值的区间取这些
            // 入边上的包络，比无条件的汇合结果更窄的才记。它是当前各入边状态的函数，每次重算，
            // 不参与与旧入口状态的汇合（下游的入口状态照旧只升不降，吸收它的变化）。
            let own = |joined: &mut State| {
                for &position in &shaped[to] {
                    let param = blocks[to].params[position].0;
                    for yes in [true, false] {
                        joined.implied.remove(&(param, yes));
                        let mut envelope: Option<BTreeMap<ValueId, Interval>> = None;
                        let mut covered = true;
                        for key in incoming_edges[to].keys() {
                            let ranges = match conditional[to]
                                .get(key)
                                .and_then(|cases| cases.get(&(param, yes)))
                            {
                                // 这条入边不是跳转或分支，说不出参数取什么值：不记条件区间。
                                None => {
                                    covered = false;
                                    break;
                                }
                                Some(None) => continue,
                                Some(Some(ranges)) => ranges,
                            };
                            envelope = Some(match envelope {
                                None => ranges.clone(),
                                Some(mut seen) => {
                                    seen.retain(|value, range| {
                                        let Some(other) = ranges.get(value) else {
                                            return false;
                                        };
                                        *range = range.union(*other);
                                        true
                                    });
                                    seen
                                }
                            });
                        }
                        if !covered {
                            continue;
                        }
                        let tighter: BTreeMap<ValueId, Interval> = envelope
                            .into_iter()
                            .flatten()
                            .filter(|(value, range)| {
                                analysis
                                    .range(joined, *value)
                                    .is_some_and(|whole| *range != whole && range.within(whole))
                            })
                            .collect();
                        if !tighter.is_empty() {
                            joined.implied.insert((param, yes), tighter);
                        }
                    }
                }
            };
            let changed = if let Some(old) = &entries[to] {
                // 入口状态只朝保守方向走：本轮的汇合结果再与上次的入口状态汇合。传递函数并不单调——
                // 值失效后，依赖它新算出的值和它流入的块参数不再继承它的读（这些值上的检查只是
                // SSA 事实，有意如此），于是入口越保守，回边带回的状态反而可能越干净。只按最新的
                // 入边重算时，先到的入边和还停在上一轮的入边交替主导汇合，入口状态会来回摆动。
                // 与上次汇合后入口状态单调上升；事实与读集合有限，区间在循环头拓宽，迭代必然终止；
                // 所得状态覆盖每条入边的结果，凭据仍然可靠。
                // 条件区间不与旧入口状态求交：它们是 SSA 值之间恒成立的蕴含，只取各入边此刻都带着的；
                // 与旧状态求交会让后来才成形的条件区间永远进不来。
                let implied = std::mem::take(&mut joined.implied);
                joined.merge(old);
                joined.implied = implied;
                if headers[to] && changes[to] >= 3 {
                    // 拓宽只动还在长的那一界：归纳变量从常量出发单向走时，另一界是稳定的，留着它
                    // 才证得出下标与算术的范围。先只拓宽本循环头自己的参数：区间沿回边增长必经
                    // 循环头的参数，别处定义的值（外层的归纳变量）在这里变化只是跟着它自己的循环头
                    // 走，那边拓宽后这里随之稳定。变化次数再多时一律拓宽，保证迭代终止；每个值的
                    // 每一界至多拓宽一次。
                    let own: BTreeSet<ValueId> =
                        blocks[to].params.iter().map(|(value, _)| *value).collect();
                    let every = changes[to] >= WIDEN_ALL;
                    for (&value, &range) in &joined.ranges {
                        if let Some(&prev) = old.ranges.get(&value)
                            && (every || own.contains(&value))
                        {
                            let marks = widened[to].entry(value).or_default();
                            marks.0 |= range.lo < prev.lo;
                            marks.1 |= range.hi > prev.hi;
                        }
                    }
                }
                if headers[to] && changes[to] >= WIDEN_ALL {
                    joined.implied.clear();
                }
                for (&value, &(low, high)) in &widened[to] {
                    let (Some(range), Some(limits)) =
                        (joined.ranges.get(&value).copied(), analysis.full_range(value))
                    else {
                        continue;
                    };
                    let range = Interval {
                        lo: if low { limits.lo } else { range.lo },
                        hi: if high { limits.hi } else { range.hi },
                    };
                    analysis.set_range(&mut joined, value, range);
                }
                own(&mut joined);
                joined != *old
            } else {
                own(&mut joined);
                true
            };
            if changed {
                entries[to] = Some(joined);
                changes[to] += 1;
                pending.insert((rank[to], to));
            }
        }
    }

    Solution {
        entries: entries.into_iter().map(|entry| entry.unwrap()).collect(),
        incoming: incoming_edges,
    }
}

/// 每条「下标对长度」检查处下标的区间：（块，指令下标，长度值，区间）。
pub(super) fn index_checks(
    function: &Func<'_>,
    solution: &Solution,
) -> Vec<(BlockId, usize, ValueId, Interval)> {
    let analysis = Analysis { function };
    let blocks = &function.function.blocks;
    let mut checks = vec![];
    for (index, (block, entry)) in blocks.iter().zip(&solution.entries).enumerate() {
        let mut state = entry.clone();
        for (at, inst) in block.body.iter().enumerate() {
            if let Op::Check(_, test) = &inst.op
                && let Some(Op::IndexInBounds(item, len, false)) =
                    analysis.inst(*test).map(|inst| &inst.op)
                && let Some(range) = analysis.range(&state, *item)
            {
                checks.push((block.id, at, *len, range));
            }
            analysis.step(&mut state, index, at, inst);
        }
    }
    checks
}

/// 等回边与汇合都稳定后再报错。只看到首条入边时，事实可能过强。
pub(super) fn verify(function: &Func<'_>, solution: &Solution) -> Vec<(Spot, String)> {
    let analysis = Analysis { function };
    let blocks = &function.function.blocks;
    let mut errors = vec![];
    for (index, (block, entry)) in blocks.iter().zip(&solution.entries).enumerate() {
        let mut state = entry.clone();
        for (at, inst) in block.body.iter().enumerate() {
            if let Err(message) = analysis.check(&state, index, at, inst) {
                errors.push((Spot::Inst(block.id, at), message));
            }
            analysis.step(&mut state, index, at, inst);
        }
    }
    errors
}

/// 每处检查的凭据：条件能由结构性恒真或同条件检查的支配证明时给出。
pub(super) fn evidence(function: &Func<'_>) -> Vec<(Spot, Evidence)> {
    let analysis = Analysis { function };
    let blocks = &function.function.blocks;
    let mut evidence = vec![];
    for (index, (block, entry)) in blocks.iter().zip(entries(function)).enumerate() {
        let mut state = entry;
        for (at, inst) in block.body.iter().enumerate() {
            if let Op::Check(_, test) = &inst.op {
                let alias = analysis.alias(index, at + 1);
                let proof = [Evidence::Structural, Evidence::Dominated, Evidence::Range]
                    .into_iter()
                    .find(|evidence| analysis.proves(&state, &alias, *test, evidence));
                if let Some(proof) = proof {
                    evidence.push((Spot::Inst(block.id, at), proof));
                }
            }
            analysis.step(&mut state, index, at, inst);
        }
    }
    evidence
}

struct Analysis<'f, 'a> {
    function: &'f Func<'a>,
}

impl Analysis<'_, '_> {
    fn inst(&self, value: ValueId) -> Option<&Inst> {
        let def = &self.function.defs[&value];
        let index = def.position.checked_sub(1)?;
        Some(&self.function.function.blocks[def.block].body[index])
    }

    fn literal(&self, value: ValueId) -> Option<&Value> {
        match &self.inst(value)?.op {
            Op::Const(value) => Some(value),
            _ => None,
        }
    }

    fn canonical(&self, mut value: ValueId) -> ValueId {
        while let Some(Inst {
            op: Op::BorrowRead(place),
            ..
        }) = self.inst(value)
        {
            value = *place;
        }
        value
    }

    /// 杀死集按根和投影路径匹配。位置的有效性仍由携带见证的 SSA 值标识。
    fn position(&self, mut value: ValueId) -> Place {
        let mut path = vec![];
        while let Some(inst) = self.inst(value) {
            let (base, step) = match &inst.op {
                Op::BorrowRead(place) => {
                    value = *place;
                    continue;
                }
                Op::ProjField(place, name) => (*place, Step::Field(name.clone())),
                Op::ProjCase(place, name) => (*place, Step::Case(name.clone())),
                Op::ProjIndex(place, index) => (*place, Step::Index(*index)),
                Op::ProjKey(place, key) => (*place, Step::Key(*key)),
                _ => break,
            };
            path.push(step);
            value = base;
        }
        path.reverse();
        Place { root: value, path }
    }

    /// 边上的参数是同时赋值的。旧块参数与本块指令的上一圈结果不能留在新一圈。
    /// 沿边进入 `to` 时带过去的区间：支配 `to` 的值原样保留，块参数取实参的区间。
    fn edge_ranges(
        &self,
        state: &State,
        to: usize,
        target: &Target,
    ) -> BTreeMap<ValueId, Interval> {
        let params = &self.function.function.blocks[to].params;
        let outputs = params.len() - target.args.len();
        let mut ranges: BTreeMap<ValueId, Interval> = state
            .ranges
            .iter()
            .filter(|(value, _)| {
                let from = self.function.defs[value].block;
                from != to && self.function.dominates(from, to)
            })
            .map(|(value, range)| (*value, *range))
            .collect();
        for (arg, (param, _)) in target.args.iter().zip(&params[outputs..]) {
            if let Some(&range) = state.ranges.get(arg) {
                ranges.insert(*param, range);
            }
        }
        ranges
    }

    fn edge(&self, state: &State, to: usize, target: &Target, opaque: bool) -> State {
        let params = &self.function.function.blocks[to].params;
        let outputs = params.len() - target.args.len();
        let copies = target.args.iter().copied().zip(&params[outputs..]);
        let mut names: BTreeMap<ValueId, Vec<ValueId>> = BTreeMap::new();
        for (arg, (param, _)) in copies.clone() {
            names.entry(arg).or_default().push(*param);
            let root = self.canonical(arg);
            if root != arg {
                names.entry(root).or_default().push(*param);
            }
        }
        let keep = |value: ValueId| {
            let from = self.function.defs[&value].block;
            (from != to && self.function.dominates(from, to)).then_some(value)
        };
        let choices = |value: ValueId| -> Vec<ValueId> {
            let mut out: Vec<ValueId> = keep(value).into_iter().collect();
            if let Some(mapped) = names.get(&value) {
                for &param in mapped {
                    if !out.contains(&param) {
                        out.push(param);
                    }
                }
            }
            out
        };
        let rename = |value: ValueId| {
            names
                .get(&value)
                .and_then(|mapped| mapped.first().copied())
                .or_else(|| keep(value))
        };
        if state.dead {
            return State {
                dead: true,
                ..State::default()
            };
        }
        let mut next = State::default();
        for fact in &state.facts {
            next.facts.extend(fact.renames(&choices));
        }
        next.ranges = self.edge_ranges(state, to, target);
        for (&value, current) in &state.current {
            if keep(value).is_some()
                && let Some(current) = if current.survives(&|value| keep(value).is_some()) {
                    Some(current.clone())
                } else {
                    current
                        .rename(&keep)
                        .or_else(|| current.rename(&rename))
                        .map(Rc::new)
                }
            {
                next.current.insert(value, current);
            }
        }
        for (&(test, yes), ranges) in &state.implied {
            if keep(test).is_none() {
                continue;
            }
            let kept: BTreeMap<ValueId, Interval> = ranges
                .iter()
                .filter(|(value, _)| keep(**value).is_some())
                .map(|(value, range)| (*value, *range))
                .collect();
            if !kept.is_empty() {
                next.implied.insert((test, yes), kept);
            }
        }
        for (arg, (param, _)) in copies {
            let current = state
                .current
                .get(&arg)
                .map(|current| current.rename_with(&choices, &rename))
                .unwrap_or_default();
            next.current.insert(*param, Rc::new(current));
            if self.structural_valid(state, arg) {
                next.learn(World::Valid(*param), true);
            }
        }
        for (param, _) in &params[..outputs] {
            let current = if opaque {
                Current::observe(Read::Opaque, None)
            } else {
                Current::default()
            };
            next.current.insert(*param, Rc::new(current));
        }
        next
    }
}

type Place = Position<ValueId, ValueId>;
type Kills = KillSet<ValueId, ValueId, ValueId>;

enum Root<'a> {
    Resource(&'a str),
    Local,
    Component(ValueId, &'a str),
    Unknown,
}

struct Aliases<'b, 'f, 'a> {
    analysis: &'b Analysis<'f, 'a>,
    block: usize,
    position: usize,
}

impl Analysis<'_, '_> {
    fn alias(&self, block: usize, position: usize) -> Aliases<'_, '_, '_> {
        Aliases {
            analysis: self,
            block,
            position,
        }
    }

    fn root(&self, value: ValueId) -> Root<'_> {
        match self.inst(value).map(|inst| &inst.op) {
            Some(Op::Resource(name)) => Root::Resource(name),
            Some(Op::Component(entity, name)) => Root::Component(*entity, name),
            Some(Op::Local(_)) => Root::Local,
            _ => Root::Unknown,
        }
    }

    fn kill(
        &self,
        state: &mut State,
        edit: Edit<ValueId, ValueId, ValueId>,
        alias: &Aliases<'_, '_, '_>,
    ) {
        if matches!(edit, Edit::Nothing) {
            return;
        }
        let set = edit.kills(self.function.layouts);
        state.facts.retain(|fact| match fact {
            Fact::World(world, yes) => !alias.kills_world(&set, world, *yes),
            Fact::CheckedWorld(world) => !alias.kills_world(&set, world, true),
            _ => true,
        });
        state.current.retain(|_, current| {
            current.reads.iter().all(|read| match read {
                Read::Place(kind, place) => {
                    !alias.kills_place(&set, *kind, *place)
                        && !alias.kills_place(&set, PlaceFact::Valid, *place)
                }
                Read::Predicate(world) => {
                    !alias.kills_world(&set, world, true)
                        && (state.facts.contains(&Fact::World(world.clone(), true))
                            || !alias.kills_world(&set, world, false))
                }
                Read::Opaque => false,
            })
        });
        state.facts.retain(|fact| match fact {
            Fact::Checked(test) | Fact::Branch(test, _) => state.current.contains_key(test),
            _ => true,
        });
    }
}

use kill::Alias;

impl Aliases<'_, '_, '_> {
    fn older_than_local(&self, other: ValueId, local: ValueId) -> bool {
        let function = self.analysis.function;
        let fresh = &function.defs[&local];
        let older = &function.defs[&other];
        fresh.block == self.block
            && fresh.position < self.position
            && if older.block == fresh.block {
                older.position < fresh.position
            } else {
                function.dominates(older.block, fresh.block)
            }
    }

    fn kills_place(&self, set: &Kills, kind: PlaceFact, value: ValueId) -> bool {
        let place = self.analysis.position(value);
        // 两个不透明的基点即使同根，也可能在不同深度。此时相对路径不能用来排除覆盖。
        if let Some(root) = set.root
            && root != place.root
            && (matches!(self.analysis.root(root), Root::Unknown)
                || matches!(self.analysis.root(place.root), Root::Unknown))
            && self.may_same_root(&root, &place.root)
            && set.areas.iter().any(|area| area.facts.has(kind))
        {
            return true;
        }
        set.hits(&kill::Fact::At(kind, place), self)
    }

    fn kills_world(&self, set: &Kills, world: &World, yes: bool) -> bool {
        let place = |kind, value| self.kills_place(set, kind, value);
        match world {
            World::Valid(p) | World::WholeLocal(p, _) => place(PlaceFact::Valid, *p),
            World::UpperBound(p, ..) | World::Key(p, ..) => {
                place(PlaceFact::Valid, *p) || place(PlaceFact::Len, *p)
            }
            World::Case(p, _) => place(PlaceFact::Valid, *p) || place(PlaceFact::Tag, *p),
            World::Installed(e, name) => set.hits(&kill::Fact::Installed(*e, name.clone()), self),
            World::Alive(e) if yes => set.hits(&kill::Fact::Alive(*e), self),
            World::Alive(e) => set.hits(&kill::Fact::NotAlive(*e), self),
        }
    }
}

impl Alias for Aliases<'_, '_, '_> {
    type Root = ValueId;
    type Operand = ValueId;
    type Entity = ValueId;

    fn may_same_root(&self, a: &ValueId, b: &ValueId) -> bool {
        if a == b {
            return true;
        }
        match (self.analysis.root(*a), self.analysis.root(*b)) {
            (Root::Resource(a), Root::Resource(b)) => a == b,
            (Root::Component(a, c), Root::Component(b, d)) => {
                c == d && self.may_same_entity(&a, &b)
            }
            (Root::Local, Root::Local) => false,
            (Root::Local, Root::Unknown) => !self.older_than_local(*b, *a),
            (Root::Unknown, Root::Local) => !self.older_than_local(*a, *b),
            (Root::Unknown, _) | (_, Root::Unknown) => true,
            _ => false,
        }
    }

    fn may_same_operand(&self, a: &ValueId, b: &ValueId) -> bool {
        self.analysis
            .literal(*a)
            .zip(self.analysis.literal(*b))
            .is_none_or(|(a, b)| integer(a).zip(integer(b)).map_or(a == b, |(a, b)| a == b))
    }

    fn may_same_entity(&self, a: &ValueId, b: &ValueId) -> bool {
        self.may_same_operand(a, b)
    }

    fn may_reach(&self, index: &ValueId, from: &ValueId) -> bool {
        let exact = |value| self.analysis.literal(value).and_then(integer);
        exact(*index)
            .zip(exact(*from))
            .is_none_or(|(index, from)| index >= from)
    }

    fn may_be_last(&self, _array: &Place, _index: &ValueId) -> bool {
        true
    }

    fn may_be_component(&self, root: &ValueId, entity: &ValueId, component: Option<&str>) -> bool {
        match self.analysis.root(*root) {
            Root::Resource(_) | Root::Local => false,
            Root::Unknown => true,
            Root::Component(value, name) => {
                component.is_none_or(|component| component == name)
                    && self.may_same_entity(&value, entity)
            }
        }
    }

    fn may_be_local(&self, root: &ValueId) -> bool {
        matches!(self.analysis.root(*root), Root::Local | Root::Unknown)
    }
}

impl Analysis<'_, '_> {
    fn full_range(&self, value: ValueId) -> Option<Interval> {
        Interval::of(number(&self.function.defs[&value].ty)?)
    }

    fn range(&self, state: &State, value: ValueId) -> Option<Interval> {
        state
            .ranges
            .get(&value)
            .copied()
            .or_else(|| self.full_range(value))
    }

    fn set_range(&self, state: &mut State, value: ValueId, range: Interval) {
        if self.full_range(value) == Some(range) {
            state.ranges.remove(&value);
        } else {
            state.ranges.insert(value, range);
        }
    }

    fn excludes(&self, state: &State, value: ValueId, point: i128) -> bool {
        self.range(state, value)
            .is_some_and(|range| !range.contains(point))
            || state.facts.contains(&Fact::Excluded(value, point))
    }

    fn arithmetic(&self, state: &State, op: ArithOp, a: ValueId, b: ValueId) -> Option<Interval> {
        let left = self.range(state, a)?;
        let right = self.range(state, b)?;
        let fix = number(&self.function.defs[&a].ty) == Some(Number::Fix);
        if matches!(op, ArithOp::Div | ArithOp::Rem)
            && right.contains(0)
            && self.excludes(state, b, 0)
        {
            let mut result: Option<Interval> = None;
            for part in [
                Interval {
                    lo: right.lo,
                    hi: -1,
                },
                Interval {
                    lo: 1,
                    hi: right.hi,
                },
            ] {
                if part.lo <= part.hi {
                    let range = left.arithmetic(op, part, fix)?;
                    result = Some(result.map_or(range, |prior| prior.union(range)));
                }
            }
            result
        } else {
            left.arithmetic(op, right, fix)
        }
    }

    fn activation(&self, at: &Option<At>) -> Option<FrameId> {
        let frames = &self.function.function.frames;
        let mut frame = match at {
            Some(at) => at.frame,
            None if frames.len() == 1 => FrameId(0),
            None => return None,
        };
        while let Some(inline) = frames.get(frame.0 as usize) {
            if !inline.layer {
                break;
            }
            let Some(caller) = &inline.caller else {
                break;
            };
            frame = caller.frame;
        }
        Some(frame)
    }

    fn read(&self, state: &State, inst: &Inst) -> Current {
        use Op::*;
        let op = &inst.op;
        let place = |p| self.canonical(p);
        let predicate = |world: World| {
            Current::observe(
                Read::Predicate(world.clone()),
                Some(Observation::Test(world)),
            )
        };
        let read =
            |kind, p, observation| Current::observe(Read::Place(kind, place(p)), observation);
        let observed = |value| state.observe(value);
        match op {
            Resource(_) | Component(..) | Local(_) | BorrowRead(_) | ProjField(..)
            | ProjCase(..) | ProjIndex(..) | ProjKey(..) => return Current::default(),
            Valid(p) => return predicate(World::Valid(place(*p))),
            CanTakeLocal(p) => {
                return if let Some(frame) = self.activation(&inst.at) {
                    predicate(World::WholeLocal(place(*p), frame))
                } else {
                    Current::observe(Read::Opaque, None)
                };
            }
            Installed(e, name) => return predicate(World::Installed(*e, name.clone())),
            Alive(e) => return predicate(World::Alive(*e)),
            HasKey(p, key) => return predicate(World::Key(place(*p), *key)),
            Len(p) => return read(PlaceFact::Len, *p, Some(Observation::Len(place(*p)))),
            Tag(p) => return read(PlaceFact::Tag, *p, Some(Observation::Tag(place(*p)))),
            Load(p) | TakeLocal(p) | ArrayContains(p, _) => return read(PlaceFact::Val, *p, None),
            Pop(p) | Remove(p, _) => return read(PlaceFact::Val, *p, None),
            // 收窄不改数值：收窄后的长度仍是那次长度读的观察，拿它作上界的比较照样成立。
            NarrowI32(value) => {
                if let Some(current) = state.current.get(value) {
                    return Current::clone(current);
                }
            }
            IsCase(tag, name) => {
                if let Some(Observation::Tag(p)) = observed(*tag) {
                    return predicate(World::Case(*p, name.clone()));
                }
            }
            IndexInBounds(index, len, inclusive) => {
                if let Some(Observation::Len(p)) = observed(*len) {
                    let world = World::UpperBound(*p, *index, *inclusive);
                    return Current::observe(
                        Read::Predicate(world.clone()),
                        Some(Observation::Bounds(world)),
                    );
                }
            }
            Icmp(cmp, a, b) => {
                let upper = |cmp, index, len| match (cmp, observed(len)) {
                    (Cmp::Lt | Cmp::Le, Some(Observation::Len(p))) => {
                        Some(predicate(World::UpperBound(*p, index, cmp == Cmp::Le)))
                    }
                    _ => None,
                };
                if let Some(current) = upper(*cmp, *a, *b).or_else(|| upper(reverse(*cmp), *b, *a))
                {
                    return current;
                }
            }
            RawOp { .. }
                if effect(op)
                    .reads
                    .intersects(Parts::WORLD.with(Parts::STRUCTURE)) =>
            {
                return Current::observe(Read::Opaque, None);
            }
            _ => {}
        }
        let mut current = Current::default();
        for value in op_uses(op) {
            if let Some(used) = state.current.get(&value) {
                current.reads.extend(used.reads.iter().cloned());
            }
        }
        current
    }

    fn result_range(&self, state: &State, op: &Op, value: ValueId) -> Option<Interval> {
        let limits = self.full_range(value)?;
        let range = |value| self.range(state, value);
        let result = match op {
            Op::Const(literal) => Interval::point(integer(literal)?),
            Op::Len(_) => Interval {
                lo: 0,
                hi: limits.hi,
            },
            Op::NarrowI32(a) => range(*a)?.intersect(limits)?,
            Op::Arith(op, OnOverflow::Saturate, a, b) => {
                self.arithmetic(state, *op, *a, *b)?.clamp(limits)
            }
            Op::Arith(op, OnOverflow::Wrap, a, b) | Op::OvArith(op, a, b) => {
                self.arithmetic(state, *op, *a, *b)?
            }
            Op::Select(test, yes, no) => match self.truth(state, *test, true) {
                Some(true) => range(*yes)?,
                Some(false) => range(*no)?,
                None => range(*yes)?.union(range(*no)?),
            },
            Op::Min(a, b) | Op::Max(a, b) => {
                let (a, b) = (range(*a)?, range(*b)?);
                let pick = if matches!(op, Op::Min(..)) {
                    i128::min
                } else {
                    i128::max
                };
                Interval {
                    lo: pick(a.lo, b.lo),
                    hi: pick(a.hi, b.hi),
                }
            }
            _ => return None,
        };
        result.within(limits).then_some(result)
    }

    fn step(&self, state: &mut State, block: usize, at: usize, inst: &Inst) {
        let alias = self.alias(block, at + 1);
        let op = &inst.op;
        match op {
            Op::Check(_, test) => {
                if state.current.contains_key(test) {
                    state.facts.insert(Fact::Checked(*test));
                }
                self.learn(state, *test, true, true);
            }
            // 凭据成立时条件确为真，与通过的检查一样留下"此处已检查"和该观察的事实；
            // 同一条件的后续检查因此仍可凭"已被支配的同条件检查"证明。
            Op::Assume(_, test, evidence) if self.proves(state, &alias, *test, evidence) => {
                if state.current.contains_key(test) {
                    state.facts.insert(Fact::Checked(*test));
                }
                self.learn(state, *test, true, true);
            }
            _ => {}
        }
        let edit = Edit::of(
            op,
            |place| self.position(place),
            |place| {
                let Type::Place(_, layout) = &self.function.defs[&place].ty else {
                    unreachable!()
                };
                layout.clone()
            },
        );
        self.kill(state, edit, &alias);
        if !inst.results.is_empty() {
            let current = Rc::new(self.read(state, inst));
            for (value, ty) in &inst.results {
                if let Some(range) = self.result_range(state, op, *value) {
                    self.set_range(state, *value, range);
                }
                state.current.insert(*value, current.clone());
                if *ty == Type::Word(Scalar::Bool)
                    && let Some(yes) = self.truth(state, *value, false)
                {
                    state.facts.insert(Fact::Boolean(*value, yes));
                }
            }
        }
        match op {
            Op::Resource(_)
            | Op::Local(_)
            | Op::Component(..)
            | Op::ProjField(..)
            | Op::ProjCase(..)
            | Op::ProjIndex(..)
            | Op::ProjKey(..) => {
                let result = inst.results[0].0;
                state.learn(World::Valid(result), true);
                if matches!(op, Op::Local(_))
                    && let Some(frame) = self.activation(&inst.at)
                {
                    state.learn(World::WholeLocal(result, frame), true);
                }
            }
            Op::Spawn => state.learn(World::Alive(inst.results[0].0), true),
            Op::Attach(entity, name, _) => {
                state.learn(World::Installed(*entity, name.clone()), true)
            }
            Op::Detach(entity, name) => state.learn(World::Installed(*entity, name.clone()), false),
            Op::Destroy(entity) => state.learn(World::Alive(*entity), false),
            _ => {}
        }
    }
}

impl Analysis<'_, '_> {
    /// 只细化顺着已通过的检查或所选分支能推出的条件。
    fn learn(&self, state: &mut State, test: ValueId, yes: bool, checked: bool) {
        let mut pending = vec![(test, yes)];
        let mut seen = BTreeSet::new();
        while let Some((test, yes)) = pending.pop() {
            if !seen.insert((test, yes)) {
                continue;
            }
            // 条件区间本身就是该取值下的界；与已知区间不相交说明这条路径上取不到该值。
            if let Some(ranges) = state.implied.get(&(test, yes)).cloned() {
                for (value, range) in ranges {
                    if let Some(have) = self.range(state, value) {
                        match have.intersect(range) {
                            Some(range) => self.set_range(state, value, range),
                            None => state.dead = true,
                        }
                    }
                }
            }
            if let Some(world) = state
                .observe(test)
                .and_then(|read| read.predicate(yes))
                .cloned()
            {
                state.learn(world.clone(), yes);
                if checked && yes {
                    state.facts.insert(Fact::CheckedWorld(world));
                }
            }
            let Some(inst) = self.inst(test) else {
                continue;
            };
            match &inst.op {
                Op::Icmp(cmp, a, b) => {
                    let cmp = if yes { *cmp } else { negate(*cmp) };
                    let (left, right) = (
                        self.range(state, *a).unwrap(),
                        self.range(state, *b).unwrap(),
                    );
                    for (value, have, cmp, want) in
                        [(*a, left, cmp, right), (*b, right, reverse(cmp), left)]
                    {
                        match have.refine(cmp, want) {
                            Some(range) => self.set_range(state, value, range),
                            None => state.dead = true,
                        }
                        if cmp == Cmp::Ne
                            && let Some(n) = want.exact()
                        {
                            state.facts.insert(Fact::Excluded(value, n));
                        }
                    }
                }
                Op::FitI32(a) if yes => {
                    state.facts.insert(Fact::FitsI32(*a));
                    match self.range(state, *a).unwrap().intersect(Interval::I32) {
                        Some(range) => self.set_range(state, *a, range),
                        None => state.dead = true,
                    }
                }
                Op::IndexInBounds(index, len, inclusive) if yes => {
                    state.facts.insert(Fact::Nonnegative(*index));
                    let index_range = self.range(state, *index).unwrap();
                    let len = self.range(state, *len).unwrap();
                    let bounds = Interval {
                        lo: 0,
                        hi: len.hi - i128::from(!*inclusive),
                    };
                    match index_range.intersect(bounds) {
                        Some(range) => self.set_range(state, *index, range),
                        None => state.dead = true,
                    }
                }
                Op::OvArith(ArithOp::Div, a, b)
                    if yes && inst.results[1].0 == test && self.checked_integer(*a) =>
                {
                    state.facts.insert(Fact::Division(*a, *b));
                }
                Op::Select(condition, on_true, on_false) => {
                    // 合取与析取用 Select 表示。结论与其中一臂矛盾时，成立的必是另一臂。
                    let left = self.truth(state, *on_true, true);
                    let right = self.truth(state, *on_false, true);
                    if left == Some(!yes) {
                        pending.extend([(*condition, false), (*on_false, yes)]);
                    } else if right == Some(!yes) {
                        pending.extend([(*condition, true), (*on_true, yes)]);
                    } else if let Some(taken) = self.truth(state, *condition, true) {
                        pending.push((if taken { *on_true } else { *on_false }, yes));
                    }
                }
                _ => {}
            }
        }
    }

    fn truth(&self, state: &State, test: ValueId, facts: bool) -> Option<bool> {
        // 只递推 Select，避免长布尔表达式重复展开或占用调用栈。
        let mut values = BTreeMap::<ValueId, Option<bool>>::new();
        let mut pending = vec![(test, false)];
        while let Some((value, visited)) = pending.pop() {
            if values.contains_key(&value) {
                continue;
            }
            let mut answer = self.basic_truth(state, value, facts);
            if answer.is_none()
                && let Some(Inst {
                    op: Op::Select(condition, yes, no),
                    ..
                }) = self.inst(value)
            {
                if !visited {
                    pending.extend([
                        (value, true),
                        (*no, false),
                        (*yes, false),
                        (*condition, false),
                    ]);
                    continue;
                }
                answer = match values[condition] {
                    Some(true) => values[yes],
                    Some(false) => values[no],
                    None if values[yes] == values[no] => values[yes],
                    None => None,
                };
            }
            values.insert(value, answer);
        }
        values[&test]
    }

    fn basic_truth(&self, state: &State, value: ValueId, facts: bool) -> Option<bool> {
        let range = |value| self.range(state, value);
        let numeric = match self.inst(value).map(|inst| &inst.op) {
            Some(Op::Const(literal)) => literal.as_bool(),
            Some(Op::Icmp(cmp, a, b)) if a == b => Some(matches!(cmp, Cmp::Eq | Cmp::Ge | Cmp::Le)),
            Some(Op::Icmp(cmp, a, b)) => {
                let (left, right) = (range(*a)?, range(*b)?);
                if matches!(cmp, Cmp::Eq | Cmp::Ne)
                    && (left.exact().is_some_and(|n| self.excludes(state, *b, n))
                        || right.exact().is_some_and(|n| self.excludes(state, *a, n)))
                {
                    Some(*cmp == Cmp::Ne)
                } else {
                    left.compare(*cmp, right)
                }
            }
            Some(Op::FitI32(a)) => {
                let range = range(*a)?;
                if range.within(Interval::I32) {
                    Some(true)
                } else if range.intersect(Interval::I32).is_none() {
                    Some(false)
                } else {
                    None
                }
            }
            Some(Op::IndexInBounds(index, len, inclusive)) => {
                let (index, len) = (range(*index)?, range(*len)?);
                let upper = index.compare(if *inclusive { Cmp::Le } else { Cmp::Lt }, len);
                if index.hi < 0 || upper == Some(false) {
                    Some(false)
                } else if index.lo >= 0 {
                    upper
                } else {
                    None
                }
            }
            Some(Op::OvArith(op, a, b)) => {
                if !self.checked_integer(*a)
                    && number(&self.function.defs[a].ty) != Some(Number::Fix)
                {
                    return Some(true);
                }
                self.arithmetic(state, *op, *a, *b)
                    .zip(self.full_range(*a))
                    .and_then(|(exact, limits)| {
                        if exact.within(limits) {
                            Some(true)
                        } else if exact.intersect(limits).is_none() {
                            Some(false)
                        } else {
                            None
                        }
                    })
            }
            Some(Op::IsCase(tag, name)) => self
                .literal(*tag)
                .and_then(Value::as_str)
                .map(|tag| tag == name),
            _ => None,
        };
        if numeric.is_some() {
            return numeric;
        }
        for yes in [true, false] {
            if state.facts.contains(&Fact::Boolean(value, yes)) {
                return Some(yes);
            }
        }
        if facts && state.current.contains_key(&value) {
            if state.facts.contains(&Fact::Checked(value)) {
                return Some(true);
            }
            let read = state.observe(value);
            for yes in [true, false] {
                if state.facts.contains(&Fact::Branch(value, yes))
                    || read.is_some_and(|read| self.observed_truth(state, read, yes))
                {
                    return Some(yes);
                }
            }
        }
        None
    }

    fn observed_truth(&self, state: &State, read: &Observation, yes: bool) -> bool {
        let Some(world) = read.predicate(yes) else {
            return false;
        };
        if !self.satisfies_observation(state, read) {
            return false;
        }
        state.facts.contains(&Fact::World(world.clone(), yes))
            || (yes && matches!(world, World::Valid(place) if self.structural_valid(state, *place)))
    }

    fn satisfies_observation(&self, state: &State, observation: &Observation) -> bool {
        match observation {
            Observation::Bounds(World::UpperBound(_, index, _)) => self.nonnegative(state, *index),
            _ => true,
        }
    }

    fn structural_valid(&self, state: &State, place: ValueId) -> bool {
        let place = self.position(place);
        place.path.iter().all(|step| matches!(step, Step::Field(_)))
            && match self.root(place.root) {
                Root::Resource(_) => true,
                Root::Local => state.has(World::Valid(place.root)),
                _ => false,
            }
    }

    fn valid(&self, state: &State, place: ValueId) -> bool {
        let place = self.canonical(place);
        state.has(World::Valid(place))
            || state.facts.iter().any(
                |fact| matches!(fact, Fact::World(World::WholeLocal(p, _), true) if *p == place),
            )
            || self.structural_valid(state, place)
    }

    fn disjoint(&self, a: ValueId, b: ValueId, alias: &Aliases<'_, '_, '_>) -> bool {
        let (a, b) = (self.position(a), self.position(b));
        !alias.may_same_root(&a.root, &b.root)
            || (a.root == b.root
                && a.path
                    .iter()
                    .zip(b.path)
                    .any(|(a, b)| matches!((a, b), (Step::Field(a), Step::Field(b)) if *a != b)))
    }

    fn proves(
        &self,
        state: &State,
        alias: &Aliases<'_, '_, '_>,
        test: ValueId,
        evidence: &Evidence,
    ) -> bool {
        match evidence {
            Evidence::Range => self.truth(state, test, false) == Some(true),
            // 同一个条件值已通过检查；或者条件观察的世界事实此刻仍成立：它由支配这里的检查、
            // 所选的分支或建立该位置的投影留下，其间没有被杀死。条件值自己的观察也还活着，
            // 所以它算出时世界上的这条性质与此刻相同。
            Evidence::Dominated => {
                state.current.contains_key(&test) && state.facts.contains(&Fact::Checked(test))
                    || state
                        .observe(test)
                        .is_some_and(|read| self.observed_truth(state, read, true))
            }
            Evidence::Structural => match self.inst(test).map(|inst| &inst.op) {
                Some(Op::Valid(place)) => self.structural_valid(state, *place),
                Some(Op::CanTakeLocal(place)) => {
                    let place = self.canonical(*place);
                    matches!(self.root(place), Root::Local)
                        && self
                            .activation(&self.inst(test).unwrap().at)
                            .is_some_and(|frame| state.has(World::WholeLocal(place, frame)))
                }
                Some(Op::Disjoint(places)) => places.iter().enumerate().all(|(i, place)| {
                    places[..i]
                        .iter()
                        .all(|other| self.disjoint(*place, *other, alias))
                }),
                _ => false,
            },
            Evidence::Guard(guard) => {
                state.current.contains_key(guard)
                    && state.facts.contains(&Fact::Branch(*guard, true))
                    && self.truth(state, test, true) == Some(true)
            }
            // 优化形目前只携带冻结键。仅凭键无法推出条件，必须能从最终形独立证真。
            Evidence::Premise(_) => self.truth(state, test, true) == Some(true),
        }
    }

    fn bounds(&self, state: &State, place: ValueId, index: ValueId, inclusive: bool) -> bool {
        let place = self.canonical(place);
        self.nonnegative(state, index)
            && (state.has(World::UpperBound(place, index, false))
                || inclusive && state.has(World::UpperBound(place, index, true)))
    }

    fn nonnegative(&self, state: &State, index: ValueId) -> bool {
        self.range(state, index).unwrap().lo >= 0 || state.facts.contains(&Fact::Nonnegative(index))
    }

    fn checked_integer(&self, value: ValueId) -> bool {
        matches!(
            number(&self.function.defs[&value].ty),
            Some(Number::Integer {
                overflow: Overflow::Check,
                ..
            })
        )
    }

    fn check(&self, state: &State, block: usize, at: usize, inst: &Inst) -> Result<(), String> {
        if state.dead {
            return Ok(());
        }
        let op = &inst.op;
        let valid = |place| {
            if self.valid(state, place) {
                Ok(())
            } else {
                Err(format!("缺少 {place} 的有效性事实"))
            }
        };
        let bounds = |place, index, inclusive| {
            if self.bounds(state, place, index, inclusive) {
                Ok(())
            } else {
                Err(format!("缺少 {index} 对 {place} 的当前下标范围事实"))
            }
        };
        if let Pre::Needs(needs) = effect(op).pre {
            let operands = op_uses(op);
            for need in needs {
                match *need {
                    Need::Valid(p) => valid(operands[p])?,
                    Need::Bounds(p, i) => bounds(operands[p], operands[i], false)?,
                    Need::Case(p) => {
                        let Op::ProjCase(_, arm) = op else {
                            unreachable!()
                        };
                        let place = self.canonical(operands[p]);
                        if !state.has(World::Case(place, arm.clone())) {
                            return Err(format!("缺少 {place} 的当前分支事实 {arm}"));
                        }
                    }
                    Need::Installed(e) => {
                        let Op::Component(_, component) = op else {
                            unreachable!()
                        };
                        let entity = operands[e];
                        if !state.has(World::Installed(entity, component.clone())) {
                            return Err(format!("缺少 {entity} 的组件安装事实 {component}"));
                        }
                    }
                    Need::FitI32(i) => {
                        let value = operands[i];
                        if !self.range(state, value).unwrap().within(Interval::I32)
                            && !state.facts.contains(&Fact::FitsI32(value))
                        {
                            return Err(format!("缺少 {value} 的 i32 范围事实"));
                        }
                    }
                    Need::Divisor(i) => {
                        let (a, b) = (operands[0], operands[i]);
                        if !self.excludes(state, b, 0) {
                            return Err(format!("缺少 {b} 的非零事实"));
                        }
                        if matches!(op, Op::Arith(..))
                            && let Some(Number::Integer { signed: true, .. }) =
                                number(&self.function.defs[&a].ty)
                        {
                            let min = self.full_range(a).unwrap().lo;
                            if !self.excludes(state, a, min)
                                && !self.excludes(state, b, -1)
                                && !state.facts.contains(&Fact::Division(a, b))
                            {
                                return Err(format!("缺少 {a}、{b} 排除 MIN/-1 的事实"));
                            }
                        }
                    }
                }
            }
        }
        match op {
            Op::Assume(_, test, evidence) => {
                if !self.proves(state, &self.alias(block, at + 1), *test, evidence) {
                    return Err(format!("无法复核 {test} 的断言凭据 {evidence:?}"));
                }
            }
            Op::DebitLocal(.., guard) => {
                if !(state.current.contains_key(guard)
                    && state.facts.contains(&Fact::Branch(*guard, true)))
                {
                    return Err(format!("不在守卫 {guard} 成立的一侧"));
                }
            }
            Op::ProjKey(map, key) => {
                valid(*map)?;
                if !state.has(World::Key(self.canonical(*map), *key)) {
                    return Err(format!("缺少 {map} 上键 {key} 的存在性检查"));
                }
            }
            Op::TakeLocal(place) => {
                if !self.activation(&inst.at).is_some_and(|frame| {
                    state.has(World::WholeLocal(self.canonical(*place), frame))
                }) {
                    return Err(format!("缺少 {place} 是当前激活内有效整局部的事实"));
                }
            }
            Op::Store(place, _)
            | Op::Push(place, _)
            | Op::Pop(place)
            | Op::Sort(place)
            | Op::Clear(place)
            | Op::Put(place, ..)
            | Op::Remove(place, _) => valid(*place)?,
            Op::Insert(place, index, _) | Op::Erase(place, index) => {
                valid(*place)?;
                bounds(*place, *index, matches!(op, Op::Insert(..)))?;
            }
            _ => {}
        }
        Ok(())
    }
}
