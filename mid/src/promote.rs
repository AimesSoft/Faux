//! 局部提升：把满足条件的 `Local` 的结果提升成 SSA 值。
//!
//! 一条 `Local` 的位置及其派生位置（字段、分支、只读借用）只被读、写、取走、有效性与分支查询、
//! 重叠门禁使用，且布局平铺、不流入块参数和帧状态时，局部的各叶就是一组 SSA 变量：
//! 读换成当前值，写更新当前值，汇合处补块参数。提升后原来的 `Local`、投影、读写都不再出现。
//!
//! 不提升的局部各有一个原因，见 [`Keep`]。除位置逃逸、流入块参数、活在帧状态、不平铺、
//! 取走后再访问、分支位置活过写这几类以外，另有两类出自现有表示与可观察行为的约束：
//! 写进和型分支位置需要字到裸字的转换而优化形没有这条指令；局部存活期间可能挂起时，
//! 挂起的世界里仍有这个局部，提升会改变挂起时的世界。
//!
//! 本遍不写变换日志：日志只覆盖外提、读合并、存读转发和内联。提升的正确性由结果上重算的
//! 事实与凭据（校验器）和求值器对照把关；前面各遍的日志要对照它们各自的快照检查。

use crate::{
    inline::{targets_mut, term_targets},
    ir::*,
    memory::{flat_leaves, rewrite_op, rewrite_term},
    verify::{op_uses, state_uses, term_uses},
};
use faux_exec::abi::{Id, Layout, Names};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

/// 局部不被提升的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Keep {
    /// 位置或派生位置被允许清单之外的指令使用：未内联的调用、进入下层、启动、定时、游标、
    /// 原样指令、返回、选择。
    Escapes,
    /// 位置或派生位置流入块参数。
    FlowsToBlock,
    /// 位置或派生位置活在某个帧状态里。
    InFrameState,
    /// 布局不平铺。
    NotFlat,
    /// 取走之后的某条路径上还有访问。
    AccessAfterTake,
    /// 有分支位置活过了对该和型或其祖先的写。
    CaseOutlivesWrite,
    /// 取走的是派生位置，不是整个局部。
    TakesDerived,
    /// 经分支位置写入。提升后要把带类型的字写回和型的裸字载荷，优化形没有字到裸字的指令；
    /// 这条转换目前只在构形里经原样指令表达，原样指令的效果最保守，不能拿来替代。
    /// 读分支位置不受影响（用 `Payload` 解释）。
    CaseWrite,
    /// 局部存活期间可能走到挂起点。挂起时参考执行器的世界里仍有这个局部，世界按值比较时
    /// （局部按激活分组对上）看得到它；哪怕帧状态里已经没有它，提升后挂起的世界也少了一个
    /// 局部。内联进来的激活在挂起前已经离场，它的局部不受此限；宿主声明 [`Suspended::Released`] 时也不受。
    Suspends,
}

/// 挂起时，续体里已经取不到的局部还在不在世界里。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Suspended {
    /// 留到激活返回，与参考执行器相同；求值器逐帧比较整个世界时须如此。
    Kept,
    /// 宿主在挂起时收回它们。取不到就观察不到，提升与否没有差别。
    Released,
}

/// 一个局部的结论。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub function: Id,
    pub local: ValueId,
    pub at: Option<At>,
    pub layout: Id,
    /// 没有时表示可以提升。
    pub keep: Option<Keep>,
}

/// 提升的结果。
#[derive(Clone, Debug)]
pub struct Output {
    pub module: Module,
    /// 每个局部的结论，按函数名和值号排列；已提升的 `keep` 为空。
    pub verdicts: Vec<Verdict>,
}

type Pos = (usize, usize);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Step {
    Field(Id),
    Case(Id),
}

struct Graph {
    succ: Vec<Vec<usize>>,
    /// 每条入边一项，同一前驱的两条边算两次。
    pred: Vec<Vec<usize>>,
}

impl Graph {
    fn new(function: &Function) -> Self {
        let ids: BTreeMap<BlockId, usize> = function
            .blocks
            .iter()
            .enumerate()
            .map(|(index, block)| (block.id, index))
            .collect();
        let succ: Vec<Vec<usize>> = function
            .blocks
            .iter()
            .map(|block| {
                term_targets(&block.end.term)
                    .into_iter()
                    .map(|target| ids[&target])
                    .collect()
            })
            .collect();
        let mut pred = vec![vec![]; succ.len()];
        for (block, targets) in succ.iter().enumerate() {
            for target in targets {
                pred[*target].push(block);
            }
        }
        Self { succ, pred }
    }

    /// 从入口出发的逆后序；不可达的块不在其中。
    fn order(&self) -> Vec<usize> {
        let mut seen = vec![false; self.succ.len()];
        let mut post = vec![];
        let mut stack = vec![(0, 0)];
        seen[0] = true;
        while let Some((block, next)) = stack.pop() {
            if let Some(&target) = self.succ[block].get(next) {
                stack.push((block, next + 1));
                if !seen[target] {
                    seen[target] = true;
                    stack.push((target, 0));
                }
            } else {
                post.push(block);
            }
        }
        post.reverse();
        post
    }

    fn idom(&self) -> Vec<usize> {
        let order = self.order();
        let mut rank = vec![usize::MAX; self.succ.len()];
        for (position, block) in order.iter().enumerate() {
            rank[*block] = position;
        }
        let mut idom = vec![usize::MAX; self.succ.len()];
        idom[0] = 0;
        let mut changed = true;
        while changed {
            changed = false;
            for &block in order.iter().skip(1) {
                let mut best = usize::MAX;
                for &pred in &self.pred[block] {
                    if idom[pred] == usize::MAX {
                        continue;
                    }
                    best = if best == usize::MAX {
                        pred
                    } else {
                        let (mut a, mut b) = (pred, best);
                        while a != b {
                            while rank[a] > rank[b] {
                                a = idom[a];
                            }
                            while rank[b] > rank[a] {
                                b = idom[b];
                            }
                        }
                        a
                    };
                }
                if idom[block] != best {
                    idom[block] = best;
                    changed = true;
                }
            }
        }
        idom
    }

    /// 从 `start` 的各后继出发能到的块，不进入 `stop`。
    fn reach(&self, start: usize, stop: Option<usize>) -> BTreeSet<usize> {
        let mut seen = BTreeSet::new();
        let mut pending: Vec<usize> = self.succ[start].clone();
        while let Some(block) = pending.pop() {
            if Some(block) == stop || !seen.insert(block) {
                continue;
            }
            pending.extend(&self.succ[block]);
        }
        seen
    }

    /// `to` 能否沿正常边走到 `from` 之后：包括 `from` 之后的块尾。
    /// `stop` 是不许穿过的定义位置；穿过它的路径上，被追踪的位置已是新的。
    fn after(&self, from: Pos, stop: Pos, to: Pos) -> bool {
        if to.0 == from.0 && to.1 > from.1 {
            let blocked = stop.0 == from.0 && stop.1 > from.1 && stop.1 <= to.1;
            if !blocked {
                return true;
            }
        }
        if stop.0 == from.0 && stop.1 > from.1 {
            return false;
        }
        let blocks = self.reach(from.0, Some(stop.0));
        blocks.contains(&to.0)
    }
}

/// 一个局部及其派生位置。
struct Family {
    root: ValueId,
    root_pos: Pos,
    layout: Id,
    members: BTreeMap<ValueId, Vec<Step>>,
    stores: Vec<(Pos, ValueId)>,
    takes: Vec<(Pos, ValueId)>,
}

struct Info<'a> {
    layouts: &'a Names<Layout>,
    function: &'a Function,
    graph: Graph,
    // 以值的编号为下标。编号密集，而这几张表每提升一个局部都要重建。
    users: Vec<Vec<Pos>>,
    defs: Vec<Option<Pos>>,
    types: Vec<Option<&'a Type>>,
}

impl<'a> Info<'a> {
    fn new(layouts: &'a Names<Layout>, function: &'a Function) -> Self {
        let count = fresh_value(function) as usize;
        let mut users: Vec<Vec<Pos>> = vec![vec![]; count];
        let mut defs = vec![None; count];
        let mut types = vec![None; count];
        // 位置依次递增，同一处的重复使用必然相邻。
        let mut used = |value: ValueId, pos: Pos| {
            let list = &mut users[value.0 as usize];
            if list.last() != Some(&pos) {
                list.push(pos);
            }
        };
        for (index, block) in function.blocks.iter().enumerate() {
            for (value, ty) in &block.params {
                types[value.0 as usize] = Some(ty);
            }
            for (at, inst) in block.body.iter().enumerate() {
                for (value, ty) in &inst.results {
                    defs[value.0 as usize] = Some((index, at));
                    types[value.0 as usize] = Some(ty);
                }
                for value in op_uses(&inst.op) {
                    used(value, (index, at));
                }
            }
            for value in term_uses(&block.end.term) {
                used(value, (index, block.body.len()));
            }
        }
        Self {
            layouts,
            function,
            graph: Graph::new(function),
            users,
            defs,
            types,
        }
    }

    fn def(&self, value: ValueId) -> Pos {
        self.defs[value.0 as usize].unwrap()
    }

    fn uses(&self, value: ValueId) -> &[Pos] {
        &self.users[value.0 as usize]
    }

    fn inst(&self, pos: Pos) -> &Inst {
        &self.function.blocks[pos.0].body[pos.1]
    }

    fn place_layout(&self, value: ValueId) -> &Id {
        match self.types[value.0 as usize].unwrap() {
            Type::Place(_, layout) => layout,
            other => panic!("{value} 不是位置：{other}"),
        }
    }

    fn family(&self, root: ValueId) -> Result<Family, Keep> {
        let root_pos = self.def(root);
        let layout = self.place_layout(root).clone();
        if flat_leaves(self.layouts, &layout, &mut vec![]).is_none() {
            return Err(Keep::NotFlat);
        }
        let mut family = Family {
            root,
            root_pos,
            layout,
            members: BTreeMap::from([(root, vec![])]),
            stores: vec![],
            takes: vec![],
        };
        let mut pending = vec![root];
        while let Some(value) = pending.pop() {
            let path = family.members[&value].clone();
            for &pos in self.uses(value) {
                let block = &self.function.blocks[pos.0];
                if pos.1 == block.body.len() {
                    return Err(terminator_use(&block.end.term, value));
                }
                let inst = &block.body[pos.1];
                match &inst.op {
                    Op::ProjField(_, field) => {
                        self.derive(
                            &mut family,
                            &mut pending,
                            inst,
                            &path,
                            Step::Field(field.clone()),
                        );
                    }
                    Op::ProjCase(_, arm) => {
                        self.derive(
                            &mut family,
                            &mut pending,
                            inst,
                            &path,
                            Step::Case(arm.clone()),
                        );
                    }
                    Op::BorrowRead(_) => {
                        let result = inst.results[0].0;
                        family.members.insert(result, path.clone());
                        pending.push(result);
                    }
                    Op::Valid(_)
                    | Op::Tag(_)
                    | Op::Load(_)
                    | Op::CanTakeLocal(_)
                    | Op::Disjoint(_) => {}
                    Op::Store(..) => {
                        if path.iter().any(|step| matches!(step, Step::Case(_))) {
                            return Err(Keep::CaseWrite);
                        }
                        family.stores.push((pos, value));
                    }
                    Op::TakeLocal(_) => {
                        if !path.is_empty() {
                            return Err(Keep::TakesDerived);
                        }
                        family.takes.push((pos, value));
                    }
                    _ => return Err(Keep::Escapes),
                }
            }
        }
        Ok(family)
    }

    /// 局部属于内联进来的激活：它在 `LeaveInline` 处离场，而可能挂起的被调者不内联，所以挂起时
    /// 它一定不在世界里。层帧不是新激活，局部归它所在的激活。
    fn inlined(&self, root: ValueId) -> bool {
        let Some(at) = &self.inst(self.def(root)).at else { return false };
        let mut frame = at.frame;
        while let Some(caller) = &self.function.frames[frame.0 as usize].caller {
            if !self.function.frames[frame.0 as usize].layer {
                return true;
            }
            frame = caller.frame;
        }
        false
    }

    fn derive(
        &self,
        family: &mut Family,
        pending: &mut Vec<ValueId>,
        inst: &Inst,
        path: &[Step],
        step: Step,
    ) {
        let result = inst.results[0].0;
        let mut path = path.to_vec();
        path.push(step);
        family.members.insert(result, path);
        pending.push(result);
    }

    fn verdict(&self, root: ValueId, suspended: Suspended) -> Option<Keep> {
        let family = match self.family(root) {
            Ok(family) => family,
            Err(keep) => return Some(keep),
        };
        // 局部存活期间可能走到挂起点。
        let start = family.root_pos.0;
        let mut blocks = self.graph.reach(start, None);
        blocks.insert(start);
        if suspended == Suspended::Kept
            && !self.inlined(root)
            && blocks.iter().any(|block| suspends(&self.function.blocks[*block].end.term))
        {
            return Some(Keep::Suspends);
        }
        // 取走之后任何路径上不再访问。
        let uses: Vec<(ValueId, Pos)> = family
            .members
            .keys()
            .flat_map(|member| {
                self.uses(*member)
                    .iter()
                    .map(move |pos| (*member, *pos))
            })
            .collect();
        for (take, _) in &family.takes {
            if uses
                .iter()
                .any(|(_, pos)| pos != take && self.graph.after(*take, family.root_pos, *pos))
            {
                return Some(Keep::AccessAfterTake);
            }
        }
        // 没有分支位置活过对该和型或其祖先的写。
        for (member, path) in &family.members {
            for (index, step) in path.iter().enumerate() {
                if !matches!(step, Step::Case(_)) {
                    continue;
                }
                let sum = &path[..index];
                for (store, target) in &family.stores {
                    if !sum.starts_with(&family.members[target]) {
                        continue;
                    }
                    let def = self.def(*member);
                    let alive = self
                        .uses(*member)
                        .iter()
                        .any(|pos| self.graph.after(*store, def, *pos));
                    if alive {
                        return Some(Keep::CaseOutlivesWrite);
                    }
                }
            }
        }
        None
    }
}

fn terminator_use(term: &Term, value: ValueId) -> Keep {
    let state = match term {
        Term::Yield { state, .. } => Some(state),
        Term::Call { state, .. } | Term::Next { state, .. } => state.as_ref(),
        _ => None,
    };
    if state.is_some_and(|state| state_uses(state).any(|used| used == value)) {
        return Keep::InFrameState;
    }
    let into_block = match term {
        Term::Br(_, yes, no) => yes.args.contains(&value) || no.args.contains(&value),
        Term::Jump(target) => target.args.contains(&value),
        _ => false,
    };
    if into_block {
        Keep::FlowsToBlock
    } else {
        Keep::Escapes
    }
}

fn suspends(term: &Term) -> bool {
    matches!(
        term,
        Term::Yield { .. } | Term::Call { state: Some(_), .. } | Term::Next { state: Some(_), .. }
    )
}

/// 各局部的结论，不改动模块。
pub fn analyze(module: &Module) -> Vec<Verdict> {
    analyze_with(module, Suspended::Kept)
}

fn analyze_with(module: &Module, suspended: Suspended) -> Vec<Verdict> {
    let mut verdicts = vec![];
    for (name, function) in &module.functions {
        let info = Info::new(&module.config.layouts, function);
        for block in &function.blocks {
            for inst in &block.body {
                if let Op::Local(_) = inst.op {
                    let (local, _) = inst.results[0];
                    verdicts.push(Verdict {
                        function: name.clone(),
                        local,
                        at: inst.at.clone(),
                        layout: info.place_layout(local).clone(),
                        keep: info.verdict(local, suspended),
                    });
                }
            }
        }
    }
    verdicts
}

/// 提升模块里所有能提升的局部。
pub fn run(module: &Module) -> Result<Output, String> {
    crate::verify::verify(module).map_err(|errors| format!("{errors:#?}"))?;
    let output = apply(module);
    crate::verify::verify(&output.module)
        .map_err(|errors| format!("提升后未通过校验：{errors:#?}"))?;
    Ok(output)
}

/// 管线里的一步：输出只查结构，事实留给管线末尾的整体校验重新证明。
pub fn step(module: &Module) -> Result<Output, String> {
    step_with(module, Suspended::Kept)
}

/// 同 [`step`]，由宿主说明挂起时怎样处置取不到的局部。
pub fn step_with(module: &Module, suspended: Suspended) -> Result<Output, String> {
    let output = apply_with(module, suspended);
    crate::verify::verify_structure(&output.module)
        .map_err(|errors| format!("提升后结构不成立：{errors:#?}"))?;
    Ok(output)
}

/// 提升但不校验。
pub fn apply(module: &Module) -> Output {
    apply_with(module, Suspended::Kept)
}

fn apply_with(module: &Module, suspended: Suspended) -> Output {
    let verdicts = analyze_with(module, suspended);
    let mut chosen: BTreeMap<&Id, Vec<ValueId>> = BTreeMap::new();
    for verdict in verdicts.iter().filter(|verdict| verdict.keep.is_none()) {
        chosen.entry(&verdict.function).or_default().push(verdict.local);
    }
    let chosen: Vec<_> = chosen.into_iter().collect();
    let functions = crate::parallel::map(module, &chosen, |(name, locals)| {
        let mut function = module.functions[*name].clone();
        for local in locals {
            promote(&module.config.layouts, &mut function, *local);
        }
        ((*name).clone(), function)
    });
    let mut module = module.clone();
    module.functions.extend(functions);
    Output { module, verdicts }
}

fn fresh_value(function: &Function) -> u32 {
    function
        .blocks
        .iter()
        .flat_map(|block| {
            block.params.iter().map(|(value, _)| value.0).chain(
                block
                    .body
                    .iter()
                    .flat_map(|inst| inst.results.iter().map(|(value, _)| value.0)),
            )
        })
        .max()
        .map_or(0, |max| max + 1)
}

/// 一个帧所属的激活：层帧不是新激活，沿调用者找到最外层非层帧。
fn activation(function: &Function, mut frame: FrameId) -> FrameId {
    while let Some(inline) = function.frames.get(frame.0 as usize) {
        match (&inline.caller, inline.layer) {
            (Some(caller), true) => frame = caller.frame,
            _ => break,
        }
    }
    frame
}

fn leaf_range(layouts: &Names<Layout>, root: &Id, path: &[Step]) -> std::ops::Range<usize> {
    let mut layout = root.clone();
    let mut offset = 0;
    for step in path {
        let (Step::Field(field), Layout::Record(fields)) = (step, &layouts[&layout]) else {
            unreachable!("写入路径只含字段")
        };
        let mut next = None;
        for (name, ty) in fields {
            let length = flat_leaves(layouts, ty, &mut vec![]).unwrap().len();
            if name == field {
                next = Some(ty.clone());
                break;
            }
            offset += length;
        }
        layout = next.unwrap();
    }
    let length = flat_leaves(layouts, &layout, &mut vec![]).unwrap().len();
    offset..offset + length
}

/// 当前各叶的值按位置的路径读出；经过分支位置时按分支解释载荷。
fn view(
    layouts: &Names<Layout>,
    root: &Id,
    state: &[ValueId],
    path: &[Step],
    next: &mut u32,
    emitted: &mut Vec<Inst>,
) -> Vec<ValueId> {
    let mut layout = root.clone();
    let mut values = state.to_vec();
    for step in path {
        match (step, &layouts[&layout]) {
            (Step::Field(field), Layout::Record(fields)) => {
                let mut offset = 0;
                for (name, ty) in fields {
                    let length = flat_leaves(layouts, ty, &mut vec![]).unwrap().len();
                    if name == field {
                        values = values[offset..offset + length].to_vec();
                        layout = ty.clone();
                        break;
                    }
                    offset += length;
                }
            }
            (Step::Case(arm), Layout::Sum(arms)) => {
                let arm_layout = arms[arm].clone();
                let leaves = flat_leaves(layouts, &arm_layout, &mut vec![]).unwrap();
                let mut decoded = vec![];
                for (leaf, ty) in leaves.into_iter().enumerate() {
                    let result = ValueId(*next);
                    *next += 1;
                    emitted.push(Inst {
                        results: vec![(result, ty)],
                        op: Op::Payload(values[1 + leaf], layout.clone(), arm.clone(), leaf as u32),
                        at: None,
                    });
                    decoded.push(result);
                }
                values = decoded;
                layout = arm_layout;
            }
            _ => unreachable!("路径与布局不符"),
        }
    }
    values
}

fn constant(ty: Type, value: serde_json::Value, result: ValueId) -> Inst {
    Inst {
        results: vec![(result, ty)],
        op: Op::Const(value),
        at: None,
    }
}

fn promote(layouts: &Names<Layout>, function: &mut Function, root: ValueId) {
    let info = Info::new(layouts, function);
    let family = info.family(root).expect("已判定可提升");
    let leaves = flat_leaves(layouts, &family.layout, &mut vec![]).unwrap();
    let width = leaves.len();
    let graph = info.graph;
    let idom = graph.idom();
    let def_block = family.root_pos.0;
    let dominated = |block: usize| {
        let mut at = block;
        loop {
            if at == def_block {
                return true;
            }
            if at == 0 || idom[at] == usize::MAX {
                return false;
            }
            at = idom[at];
        }
    };
    let region: BTreeSet<usize> = (0..function.blocks.len())
        .filter(|block| *block != def_block && dominated(*block))
        .collect();
    let joins: BTreeSet<usize> = region
        .iter()
        .copied()
        .filter(|block| graph.pred[*block].len() >= 2)
        .collect();
    let first_new = fresh_value(function);
    let mut next = first_new;
    let mut params: BTreeMap<usize, Vec<ValueId>> = BTreeMap::new();
    for &block in &joins {
        let values = (0..width)
            .map(|_| {
                let value = ValueId(next);
                next += 1;
                value
            })
            .collect();
        params.insert(block, values);
    }
    // 在区域内按逆后序走一遍，边走边改写。
    let mut order = vec![];
    {
        let mut seen = BTreeSet::from([def_block]);
        let mut stack = vec![(def_block, 0)];
        let mut post = vec![];
        while let Some((block, index)) = stack.pop() {
            if let Some(&target) = graph.succ[block].get(index) {
                stack.push((block, index + 1));
                if region.contains(&target) && seen.insert(target) {
                    stack.push((target, 0));
                }
            } else {
                post.push(block);
            }
        }
        post.reverse();
        order.extend(post);
    }
    let own_activation = {
        let at = function.blocks[def_block].body[family.root_pos.1].at.as_ref().unwrap();
        activation(function, at.frame)
    };
    let mut out: BTreeMap<usize, Vec<ValueId>> = BTreeMap::new();
    let mut replace: BTreeMap<ValueId, ValueId> = BTreeMap::new();
    let mut constants: BTreeSet<ValueId> = BTreeSet::new();
    let mut bodies: BTreeMap<usize, Vec<Inst>> = BTreeMap::new();
    for &block in &order {
        let mut state: Vec<ValueId> = if block == def_block {
            vec![]
        } else if let Some(values) = params.get(&block) {
            values.clone()
        } else {
            out[&graph.pred[block][0]].clone()
        };
        let mut body = vec![];
        for (index, inst) in std::mem::take(&mut function.blocks[block].body).into_iter().enumerate() {
            if block == def_block && index < family.root_pos.1 {
                body.push(inst);
                continue;
            }
            let member = |value: &ValueId| family.members.get(value);
            let single = |ty: Type, value| constant(ty, value, inst.results[0].0);
            match &inst.op {
                Op::Local(init) if (block, index) == family.root_pos => {
                    state = init.clone();
                }
                Op::ProjField(base, _) | Op::ProjCase(base, _) | Op::BorrowRead(base)
                    if member(base).is_some() => {}
                Op::Valid(place) if member(place).is_some() => {
                    constants.insert(inst.results[0].0);
                    body.push(single(Type::Word(Scalar::Bool), json!(true)));
                }
                Op::CanTakeLocal(place) if member(place).is_some() => {
                    let own = *place == family.root
                        && activation(function, inst.at.as_ref().unwrap().frame) == own_activation;
                    constants.insert(inst.results[0].0);
                    body.push(single(Type::Word(Scalar::Bool), json!(own)));
                }
                Op::Tag(place) if member(place).is_some() => {
                    let path = member(place).unwrap();
                    let values = view(layouts, &family.layout, &state, path, &mut next, &mut body);
                    replace.insert(inst.results[0].0, values[0]);
                }
                Op::Load(place) if member(place).is_some() => {
                    let path = member(place).unwrap();
                    let values = view(layouts, &family.layout, &state, path, &mut next, &mut body);
                    for ((result, _), value) in inst.results.iter().zip(values) {
                        replace.insert(*result, value);
                    }
                }
                Op::Store(place, values) if member(place).is_some() => {
                    let path = member(place).unwrap();
                    let range = leaf_range(layouts, &family.layout, path);
                    state.splice(range, values.iter().copied());
                }
                Op::TakeLocal(place) if member(place).is_some() => {
                    for ((result, _), value) in inst.results.iter().zip(&state) {
                        replace.insert(*result, *value);
                    }
                }
                Op::Disjoint(places) if places.iter().any(|place| member(place).is_some()) => {
                    let result = inst.results[0].0;
                    let (ours, others): (Vec<ValueId>, Vec<ValueId>) =
                        places.iter().partition(|place| member(place).is_some());
                    let overlap = ours.iter().enumerate().any(|(i, a)| {
                        ours[..i].iter().any(|b| {
                            let (a, b) = (member(a).unwrap(), member(b).unwrap());
                            a.starts_with(b) || b.starts_with(a)
                        })
                    });
                    if overlap || others.len() < 2 {
                        constants.insert(result);
                        body.push(single(Type::Word(Scalar::Bool), json!(!overlap)));
                    } else {
                        let mut kept = inst.clone();
                        kept.op = Op::Disjoint(others);
                        body.push(kept);
                    }
                }
                _ => body.push(inst),
            }
        }
        bodies.insert(block, body);
        out.insert(block, state);
    }
    // 提升后的块体与出边实参。
    for (block, body) in bodies {
        function.blocks[block].body = body;
    }
    let join_ids: BTreeSet<BlockId> = joins
        .iter()
        .map(|block| function.blocks[*block].id)
        .collect();
    for &block in out.keys() {
        let state = out[&block].clone();
        for target in targets_mut(&mut function.blocks[block].end.term) {
            if join_ids.contains(&target.block) {
                target.args.extend(state.iter().copied());
            }
        }
    }
    for (block, values) in &params {
        function.blocks[*block]
            .params
            .extend(values.iter().copied().zip(leaves.iter().cloned()));
    }
    // 汇合参数：所有入边传同一个值的换成那个值，没人用的删掉。
    let join_blocks: BTreeMap<BlockId, usize> = joins
        .iter()
        .map(|block| (function.blocks[*block].id, *block))
        .collect();
    let resolve = |replace: &BTreeMap<ValueId, ValueId>, mut value: ValueId| {
        while let Some(next) = replace.get(&value) {
            value = *next;
        }
        value
    };
    let mut alive: BTreeMap<usize, Vec<bool>> = joins
        .iter()
        .map(|block| (*block, vec![true; width]))
        .collect();
    // 入边实参：目标块号 → 各入边在实参表里新增部分的起点。
    let mut edges: BTreeMap<BlockId, Vec<Vec<ValueId>>> = BTreeMap::new();
    for block in &mut function.blocks {
        for target in targets_mut(&mut block.end.term) {
            if join_ids.contains(&target.block) {
                let start = target.args.len() - width;
                edges
                    .entry(target.block)
                    .or_default()
                    .push(target.args[start..].to_vec());
            }
        }
    }
    let mut changed = true;
    while changed {
        changed = false;
        for (id, block) in &join_blocks {
            for j in 0..width {
                if !alive[block][j] {
                    continue;
                }
                let param = params[block][j];
                let mut distinct = BTreeSet::new();
                for edge in &edges[id] {
                    let value = resolve(&replace, edge[j]);
                    if value != param {
                        distinct.insert(value);
                    }
                }
                if distinct.len() == 1 {
                    replace.insert(param, *distinct.iter().next().unwrap());
                    alive.get_mut(block).unwrap()[j] = false;
                    changed = true;
                }
            }
        }
    }
    // 全局换值。
    let map = |value| resolve(&replace, value);
    for block in &mut function.blocks {
        for inst in &mut block.body {
            rewrite_op(&mut inst.op, &map);
        }
        rewrite_term(&mut block.end.term, &map);
    }
    for edge in edges.values_mut().flatten() {
        for value in edge.iter_mut() {
            *value = map(*value);
        }
    }
    // 活性：除了喂给别的新参数的入边实参，还有人用的新参数是活的。
    let new_params: BTreeMap<ValueId, (usize, usize)> = params
        .iter()
        .flat_map(|(block, values)| {
            values
                .iter()
                .enumerate()
                .map(move |(j, value)| (*value, (*block, j)))
        })
        .collect();
    let mut live: BTreeSet<ValueId> = BTreeSet::new();
    for block in &function.blocks {
        for inst in &block.body {
            live.extend(op_uses(&inst.op).into_iter().filter(|value| value.0 >= first_new));
        }
        let mut term = block.end.term.clone();
        for target in targets_mut(&mut term) {
            if join_ids.contains(&target.block) {
                let keep = target.args.len() - width;
                target.args.truncate(keep);
            }
        }
        live.extend(term_uses(&term).into_iter().filter(|value| value.0 >= first_new));
    }
    let mut pending: Vec<ValueId> = live
        .iter()
        .copied()
        .filter(|value| new_params.contains_key(value))
        .collect();
    let mut marked: BTreeSet<ValueId> = pending.iter().copied().collect();
    while let Some(param) = pending.pop() {
        let (block, j) = new_params[&param];
        if !alive[&block][j] {
            continue;
        }
        for edge in &edges[&function.blocks[block].id] {
            let value = edge[j];
            if new_params.contains_key(&value) && marked.insert(value) {
                pending.push(value);
            }
        }
    }
    for (block, flags) in alive.iter_mut() {
        for (j, flag) in flags.iter_mut().enumerate() {
            *flag = *flag && marked.contains(&params[block][j]);
        }
    }
    // 删掉不要的参数和对应的入边实参。
    for (block, flags) in &alive {
        let keep: BTreeSet<ValueId> = flags
            .iter()
            .enumerate()
            .filter(|(_, alive)| **alive)
            .map(|(j, _)| params[block][j])
            .collect();
        let id = function.blocks[*block].id;
        function.blocks[*block]
            .params
            .retain(|(value, _)| !new_params.contains_key(value) || keep.contains(value));
        for other in &mut function.blocks {
            for target in targets_mut(&mut other.end.term) {
                if target.block == id {
                    let start = target.args.len() - width;
                    let mut args = target.args[..start].to_vec();
                    args.extend(
                        flags
                            .iter()
                            .enumerate()
                            .filter(|(_, alive)| **alive)
                            .map(|(j, _)| target.args[start + j]),
                    );
                    target.args = args;
                }
            }
        }
    }
    // 断言的条件被换成常量后，凭据改成值域。
    for block in &mut function.blocks {
        for inst in &mut block.body {
            if let Op::Assume(_, test, evidence) = &mut inst.op
                && constants.contains(test)
            {
                *evidence = Evidence::Range;
            }
        }
    }
}
