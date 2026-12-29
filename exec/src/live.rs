//! 规范活性分析：区域里每个程序点之前哪些槽是活的，以及挂起点的局部根闭包。
//!
//! 分析只看执行形（`Program`、`Region`），不依赖优化器，供帧状态和"局部根不提升"使用。
//! 分四步：
//!
//! 1. **控制流。** 每个操作的后继。带第二个出口的原操作（探测位置、探测组件位置、四种游标
//!    推进、取行）有两个后继；返回、`Todo` 没有后继；其余落到下一步。`Yield` 和可能挂起的
//!    调用、进入下层是挂起点。
//! 2. **后向求活跃槽。** `before[pc] = uses[pc] ∪ ⋃(before[后继] − 边上写出的槽 − 边上离场的槽)`。
//!    交出存档票、取走局部都算离场，之后不再属于本段。
//! 3. **前向求到达定义。** 每个程序点之前，每个槽的值可能由哪几条指令写出来；入口参数算一种
//!    定义。两条路径都写同一个槽时两个定义都在，闭包会把两条来源都算上。
//! 4. **局部根闭包。** 挂起点恢复后活着的位置槽或 `ArrayCursor`，沿
//!    `Field/Case/Index/Key/BorrowRead/Copy/IntegerRepr/ProbePlace/OpenArray/AdvanceArray`
//!    追溯到达定义，遇到 `Local`/`ReadOnlyLocal` 就是被挂起点钉住的局部根（记入
//!    [`Liveness::pinned_locals`]）；只有在该根槽在恢复点处处在场且仍可能持有该局部定义时，
//!    才把该根槽一并收进 [`Liveness::saved`]，避免把仅在单分支初始化或已被改写的槽放进帧状态。
//!
//! 帧状态里另外三项（参数窗口、挂起调用的结果槽、计量归属）单独保存，不在活性分析里：
//! `saved` 不含窗口；挂起调用的结果槽由 `Segment.result` 单列，同时从 `saved` 里摘掉。

use crate::abi::{Id, Layout, Names, Ty};
use crate::ir::{Op, PlaceProjection, Program, Region};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

// 只有实际执行 Next 才会调用下层。Start 和 Schedule 属于新工作。
fn callee<'a>(region: &'a Region, op: &'a Op) -> Option<&'a Id> {
    match op {
        Op::Call(_, target, _) => Some(target),
        Op::Next(..) => region.header.lower.as_ref(),
        _ => None,
    }
}

/// 同步调用图上位于环中的区域，含自递归。仅通向环的调用者不在集合中。
/// 与活性分析一样，输入须已通过执行形检查。
pub fn recursive(program: &Program) -> BTreeSet<Id> {
    // Kosaraju 的两次遍历都用显式栈或队列，调用链长度不受宿主栈限制。
    // 第一次按调用边求后序，同时登记反向边。
    let mut callers: BTreeMap<_, Vec<_>> =
        program.regions.keys().map(|id| (id, Vec::new())).collect();
    let mut seen = BTreeSet::new();
    let mut order = Vec::with_capacity(program.regions.len());
    let mut stack = Vec::new();
    for root in program.regions.keys() {
        stack.push((root, false));
        while let Some((id, exiting)) = stack.pop() {
            if exiting {
                order.push(id);
            } else if seen.insert(id) {
                stack.push((id, true));
                let region = &program.regions[id];
                for target in region.steps.iter().filter_map(|s| callee(region, &s.op)) {
                    callers.get_mut(target).unwrap().push(id);
                    stack.push((target, false));
                }
            }
        }
    }

    // 逆后序沿反向边找强连通分量。单点分量只有带自边才是递归。
    seen.clear();
    let mut found = BTreeSet::new();
    let mut component = Vec::new();
    for root in order.into_iter().rev() {
        if !seen.insert(root) {
            continue;
        }
        component.clear();
        component.push(root);
        let mut index = 0;
        while let Some(&id) = component.get(index) {
            for &caller in &callers[id] {
                if seen.insert(caller) {
                    component.push(caller);
                }
            }
            index += 1;
        }
        if component.len() > 1 || callers[root].contains(&root) {
            found.extend(component.iter().copied().cloned());
        }
    }
    found
}

/// 可能挂起的区域：含 `Yield`，或调用的被调者、进入的下层可能挂起。
pub fn suspending(program: &Program) -> BTreeSet<Id> {
    let mut found = BTreeSet::new();
    loop {
        let before = found.len();
        for (id, region) in &program.regions {
            let suspends = region.steps.iter().any(|step| {
                matches!(step.op, Op::Yield)
                    || callee(region, &step.op).is_some_and(|target| found.contains(target))
            });
            if suspends {
                found.insert(id.clone());
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

/// 返回通向实际挂起点的最短同步调用路径。Start 和 Schedule 属于新工作。
pub fn suspension_path(program: &Program, root: &str) -> Vec<String> {
    let mut paths = VecDeque::from([(root, Vec::new())]);
    let mut seen = BTreeSet::new();
    while let Some((id, mut path)) = paths.pop_front() {
        if !seen.insert(id) { continue; }
        let Some(region) = program.regions.get(id) else { continue };
        for step in &region.steps {
            if matches!(step.op, Op::Yield) {
                path.push(format!("{id}@{}", step.site));
                return path;
            }
            if let Some(next) = callee(region, &step.op) {
                let mut edge = path.clone();
                edge.push(format!("{id}@{}", step.site));
                paths.push_back((next, edge));
            }
        }
    }
    Vec::new()
}

/// 一个槽值的一次定义：入口参数，或某一步在一条边上写出。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Def {
    Entry,
    At(usize),
}

/// 区域里一条控制流边。
struct Edge {
    target: usize,
    /// 这条边上写出、在后继开头有新定义的槽。带第二个出口的操作只在正常出口写。
    writes: Vec<Id>,
    /// 这条边上离场的槽：交出的存档票、取走的局部。离场之后没有新定义。
    kills: Vec<Id>,
    /// 挂起点：后继从帧状态取输入。
    suspend: bool,
}

struct Shape<'a> {
    region: &'a Region,
    /// 位点文本 → 步序，解析跳转目标用。
    positions: BTreeMap<String, usize>,
    edges: Vec<Vec<Edge>>,
    /// 每步读的槽。
    uses: Vec<BTreeSet<Id>>,
    /// 每步之前在所有路径上都在场的槽（前向取交）。
    present: Vec<BTreeSet<Id>>,
    /// 每步之前每个槽的到达定义；区域没有挂起点时为空。
    reaching: Vec<BTreeMap<Id, BTreeSet<Def>>>,
}

impl<'a> Shape<'a> {
    fn new(program: &Program, region: &'a Region, targets: &BTreeSet<Id>) -> Self {
        let steps = &region.steps;
        let types = region.types();
        let positions = steps
            .iter()
            .enumerate()
            .map(|(pc, step)| (step.site.to_string(), pc))
            .collect();
        let uses = steps
            .iter()
            .map(|step| reads(&step.op).into_iter().cloned().collect())
            .collect();
        let mut shape = Self {
            region,
            positions,
            edges: vec![],
            uses,
            present: vec![],
            reaching: vec![],
        };
        shape.edges = (0..steps.len())
            .map(|pc| shape.step_edges(pc, targets, &types, program))
            .collect();
        shape.present = shape.always_present();
        // 到达定义只用来从挂起点追溯局部根；没有挂起点的区域不必算。
        if shape.edges.iter().flatten().any(|edge| edge.suspend) {
            shape.reaching = shape.reach();
        }
        shape
    }

    /// 每步之前在所有路径上都在场的槽：前向取交，写使它到场，交出的票和取走的局部使它离场。
    /// 与 `check.rs` 的 `Slots::merge` 同一口径，用来核对活性分析没有把缺值的槽算成活的。
    fn always_present(&self) -> Vec<BTreeSet<Id>> {
        let entry = self
            .region
            .header
            .signature
            .params
            .iter()
            .map(|(param, _)| param.clone())
            .collect();
        let mut present: Vec<Option<BTreeSet<Id>>> = vec![None; self.region.steps.len()];
        present[0] = Some(entry);
        let mut work = VecDeque::from([0]);
        while let Some(pc) = work.pop_front() {
            let state = present[pc].clone().unwrap();
            for edge in &self.edges[pc] {
                let mut out = state.clone();
                for slot in &edge.kills {
                    out.remove(slot);
                }
                out.extend(edge.writes.iter().cloned());
                let merged = match &present[edge.target] {
                    Some(old) => old.intersection(&out).cloned().collect(),
                    None => out,
                };
                if present[edge.target].as_ref() != Some(&merged) {
                    present[edge.target] = Some(merged);
                    work.push_back(edge.target);
                }
            }
        }
        present.into_iter().map(|state| state.unwrap()).collect()
    }

    fn step_edges(
        &self,
        pc: usize,
        targets: &BTreeSet<Id>,
        types: &Names<Ty>,
        program: &Program,
    ) -> Vec<Edge> {
        use Op::*;
        // 这一步交出的存档票、取走的局部：之后不再属于本段，所有出口都算离场。
        let kills = consumed(program, self.region, &self.region.steps[pc].op, types);
        let edge = |target: usize, writes: Vec<Id>, suspend| Edge {
            target,
            writes,
            kills: kills.clone(),
            suspend,
        };
        let next = |writes: Vec<Id>, suspend| edge(pc + 1, writes, suspend);
        let to = |site: &str, writes: Vec<Id>| edge(self.positions[site], writes, false);
        let op = &self.region.steps[pc].op;
        match op {
            Jump(key) | Back(key) => vec![to(key, vec![])],
            Branch(_, yes, no) => vec![to(yes, vec![]), to(no, vec![])],
            Return(_) | Todo => vec![],
            Call(dst, ..) | Next(dst, _) => vec![next(
                vec![dst.clone()],
                callee(self.region, op).is_some_and(|target| targets.contains(target)),
            )],
            Yield => vec![next(vec![], true)],
            ProbeComponentPlace(dst, .., end) | ProbePlace(dst, _, _, end) => {
                vec![next(vec![dst.clone()], false), to(end, vec![])]
            }
            AdvanceArray(cursor, dst, end) => {
                vec![next(vec![cursor.clone(), dst.clone()], false), to(end, vec![])]
            }
            AdvanceInput(cursor, dst, end) | AdvanceFrozen(cursor, dst, end) => {
                let mut writes = vec![cursor.clone()];
                writes.extend(dst.iter().cloned());
                vec![next(writes, false), to(end, vec![])]
            }
            AdvanceQuery(cursor, bindings, end) => {
                let mut writes = vec![cursor.clone()];
                for binding in bindings.iter().flatten() {
                    if !writes.contains(binding) {
                        writes.push(binding.clone());
                    }
                }
                vec![next(writes, false), to(end, vec![cursor.clone()])]
            }
            Row(dst, cursor, end) => vec![
                next(vec![cursor.clone(), dst.clone()], false),
                to(end, vec![cursor.clone()]),
            ],
            other => vec![next(writes(other).into_iter().cloned().collect(), false)],
        }
    }

    /// 每步之前活跃的槽。
    fn live(&self) -> Vec<BTreeSet<Id>> {
        let mut before = vec![BTreeSet::new(); self.region.steps.len()];
        let mut predecessors = vec![vec![]; before.len()];
        for (pc, edges) in self.edges.iter().enumerate() {
            for edge in edges {
                predecessors[edge.target].push(pc);
            }
        }
        // 自后向前，后继的活跃集变了才重算。
        let mut pending: BTreeSet<usize> = (0..before.len()).collect();
        while let Some(pc) = pending.pop_last() {
            let mut live = self.uses[pc].clone();
            for edge in &self.edges[pc] {
                for slot in &before[edge.target] {
                    if !edge.writes.contains(slot) && !edge.kills.contains(slot) {
                        live.insert(slot.clone());
                    }
                }
            }
            if live != before[pc] {
                before[pc] = live;
                pending.extend(&predecessors[pc]);
            }
        }
        before
    }

    /// 每个程序点之前每个槽的到达定义。
    fn reach(&self) -> Vec<BTreeMap<Id, BTreeSet<Def>>> {
        let entry = self
            .region
            .header
            .signature
            .params
            .iter()
            .map(|(param, _)| (param.clone(), BTreeSet::from([Def::Entry])))
            .collect();
        let mut reaching: Vec<Option<BTreeMap<Id, BTreeSet<Def>>>> =
            vec![None; self.region.steps.len()];
        reaching[0] = Some(entry);
        let mut work = VecDeque::from([0]);
        while let Some(pc) = work.pop_front() {
            let state = reaching[pc].clone().unwrap();
            for edge in &self.edges[pc] {
                let mut out = state.clone();
                for slot in edge.kills.iter().chain(&edge.writes) {
                    out.remove(slot);
                }
                for slot in &edge.writes {
                    out.entry(slot.clone())
                        .or_default()
                        .insert(Def::At(pc));
                }
                let merged = match &reaching[edge.target] {
                    Some(old) => {
                        let mut merged = old.clone();
                        for (slot, defs) in out {
                            merged.entry(slot).or_default().extend(defs);
                        }
                        merged
                    }
                    None => out,
                };
                if reaching[edge.target].as_ref() != Some(&merged) {
                    reaching[edge.target] = Some(merged);
                    work.push_back(edge.target);
                }
            }
        }
        reaching
            .into_iter()
            .map(|state| state.unwrap())
            .collect()
    }

    /// `slot` 在 `at` 这一步之前的值追溯到的局部根定义：`(Local/ReadOnlyLocal 的步序, 根槽名)`。
    ///
    /// 待查项带一个程序点：某个槽在某个点之前的值，沿它的到达定义往前找。定义处派生自
    /// 哪个槽，就在**定义所在步之前**那个点继续查（操作数是那一步之前的值）。
    fn roots(&self, slot: &Id, at: usize) -> BTreeSet<(usize, Id)> {
        let mut roots = BTreeSet::new();
        let mut pending = vec![(slot.clone(), at)];
        let mut seen = BTreeSet::from([(slot.clone(), at)]);
        while let Some((slot, at)) = pending.pop() {
            let Some(defs) = self.reaching[at].get(&slot) else {
                continue;
            };
            for def in defs {
                let Def::At(pc) = def else {
                    continue;
                };
                let op = &self.region.steps[*pc].op;
                let mut derived = |source: &Id| {
                    if seen.insert((source.clone(), *pc)) {
                        pending.push((source.clone(), *pc));
                    }
                };
                match op {
                    Op::Local(dst, _) | Op::ReadOnlyLocal(dst, _) if *dst == slot => {
                        roots.insert((*pc, slot.clone()));
                    }
                    Op::Field(dst, src, _)
                    | Op::Case(dst, src, _)
                    | Op::Index(dst, src, _)
                    | Op::Key(dst, src, _)
                    | Op::KeyPlace(dst, src, _)
                    | Op::BorrowRead(dst, src)
                    | Op::Copy(dst, src)
                    | Op::IntegerRepr(dst, src)
                    | Op::OpenArray(dst, src, _)
                        if *dst == slot =>
                    {
                        derived(src);
                    }
                    Op::ProbePlace(dst, base, _, _) if *dst == slot => derived(base),
                    Op::AdvanceArray(cursor, dst, _) if *dst == slot => derived(cursor),
                    // 原地推进的游标：往前看它推进之前的值。
                    Op::AdvanceArray(cursor, _, _) if *cursor == slot => derived(cursor),
                    _ => {}
                }
            }
        }
        roots
    }
}

/// 一个区域的规范活性分析结果。
pub struct Liveness {
    before: Vec<BTreeSet<Id>>,
    present: Vec<BTreeSet<Id>>,
    saved: Vec<BTreeSet<Id>>,
    pinned: Vec<BTreeSet<usize>>,
    suspends: Vec<bool>,
}

impl Liveness {
    /// 第 `pc` 步之前活跃的槽（不含局部根闭包）。
    pub fn before(&self, pc: usize) -> &BTreeSet<Id> {
        &self.before[pc]
    }

    /// 第 `pc` 步之前在所有路径上都在场的槽，即参考执行器 `Segment.slots` 在该点必有的槽。
    /// 活性分析给出的活槽与帧状态槽必须是它的子集，否则帧状态会在缺值的那条路径上取不到值。
    pub fn always_present(&self, pc: usize) -> &BTreeSet<Id> {
        &self.present[pc]
    }

    /// 第 `pc` 步是否需要保存续体。`analyze` 下对应语言挂起点，
    /// `analyze_with_calls` 下对应 `Yield` 或指定目标的调用点。
    pub fn suspends(&self, pc: usize) -> bool {
        self.suspends[pc]
    }

    /// 挂起点要保存进帧状态的规范活槽：恢复后继处的活跃槽，加上仍在场且未被覆盖的局部根槽。
    /// 不是挂起点时为空集。参数窗口和挂起调用的结果槽另列，不在这里。
    pub fn saved(&self, pc: usize) -> &BTreeSet<Id> {
        &self.saved[pc]
    }

    /// 挂起点处被活跃衍生位置或 `ArrayCursor` 追溯到的 `Local`/`ReadOnlyLocal` 步序。
    /// 即使根槽本身仅在部分分支在场或之后已被其它 `Local` 覆盖，这些局部建立步仍不得被提升。
    pub fn pinned_locals(&self, pc: usize) -> &BTreeSet<usize> {
        &self.pinned[pc]
    }
}

/// 分析一个区域；`region` 须已通过执行形检查。
pub fn analyze(program: &Program, region: &Region) -> Liveness {
    analyze_with_calls(program, region, &suspending(program))
}

/// 按指定的同步调用目标计算续体。用 `targets` 替代 [`suspending`] 的集合，
/// `Yield` 始终保存。用于原生调用的分段执行，不改变程序可否让出的判定。
/// 若两类调用都需保存，传入两集合的并集。输入须已通过执行形检查。
pub fn analyze_with_calls(program: &Program, region: &Region, targets: &BTreeSet<Id>) -> Liveness {
    let shape = Shape::new(program, region, targets);
    let types = region.types();
    let before = shape.live();
    let mut saved = vec![BTreeSet::new(); region.steps.len()];
    let mut pinned = vec![BTreeSet::new(); region.steps.len()];
    let mut suspends = vec![false; region.steps.len()];
    for pc in 0..region.steps.len() {
        if !shape.edges[pc].iter().any(|edge| edge.suspend) {
            continue;
        }
        suspends[pc] = true;
        let resume = pc + 1;
        let mut slots = before[resume].clone();
        // 挂起调用的结果槽由 `Segment.result` 单列：挂起时它还没写，恢复时才由被调者补上。
        if let Op::Call(dst, ..) | Op::Next(dst, ..) = &shape.region.steps[pc].op {
            slots.remove(dst);
        }
        let mut roots = BTreeSet::new();
        for slot in &slots {
            if matches!(
                types.get(slot),
                Some(Ty::Inout(_) | Ty::ReadOnly(_) | Ty::ArrayCursor(..))
            ) {
                roots.extend(shape.roots(slot, resume));
            }
        }
        for (local_pc, root_slot) in roots {
            pinned[pc].insert(local_pc);
            // 只有当该根槽在恢复点处处在场且仍可能指向这条局部建立步时，才放进帧状态。
            if shape.present[resume].contains(&root_slot)
                && shape.reaching[resume]
                    .get(&root_slot)
                    .is_some_and(|defs| defs.contains(&Def::At(local_pc)))
            {
                slots.insert(root_slot);
            }
        }
        saved[pc] = slots;
    }
    Liveness {
        before,
        present: shape.present,
        saved,
        pinned,
        suspends,
    }
}

/// 操作读的槽。
/// 排除只在无用复制链中出现的读。对全区域取并集，保守保留各分支上的同名写入。
/// 可用于删除无副作用的字面量和 Copy，不能据此删除可能失败或计费的操作。
pub fn observed_slots(region: &Region) -> BTreeSet<&Id> {
    let mut copies = BTreeMap::<&Id, Vec<&Id>>::new();
    let mut pending = Vec::new();
    for step in &region.steps {
        match &step.op {
            Op::Copy(dst, src) => copies.entry(dst).or_default().push(src),
            op => pending.extend(reads(op)),
        }
    }
    let mut observed = BTreeSet::new();
    while let Some(slot) = pending.pop() {
        if observed.insert(slot) && let Some(inputs) = copies.remove(slot) {
            pending.extend(inputs);
        }
    }
    observed
}

fn reads(op: &Op) -> Vec<&Id> {
    use Op::*;
    match op {
        Int(..)
        | Const(..)
        | Mark
        | Charge(_)
        | ChargeNext
        | Snapshot(_)
        | Events(..)
        | Spawn(_)
        | OpenEntities(..)
        | OpenQuery(..)
        | OpenInputs(..)
        | OpenFrozen(..)
        | Resource(..)
        | Component(..)
        | Detach(..)
        | Open(..)
        | Yield
        | Jump(_)
        | Back(_)
        | Todo => vec![],
        Adjust { src, conditional, .. } => std::iter::once(src)
            .chain(conditional.iter().map(|(flag, _)| flag)).collect(),
        Convert(_, src)
        | Emit(_, src)
        | ProbeComponent(_, src, _)
        | ProbeComponentPlace(_, src, ..)
        | Destroy(src)
        | DetachEntity(src, _)
        | EntityComponent(_, src, _, _)
        | AdvanceEntity(_, src)
        | AdvanceQuery(src, ..)
        | AdvanceInput(src, ..)
        | AdvanceFrozen(src, ..)
        | OpenArray(_, src, _)
        | AdvanceArray(src, ..)
        | RegistryLookup(_, src, _)
        | Copy(_, src)
        | PackSum(_, _, src)
        | IsCase(_, src, _)
        | Local(_, src)
        | ReadOnlyLocal(_, src)
        | BorrowRead(_, src)
        | IntegerRepr(_, src)
        | TakeLocal(_, src)
        | Read(_, src)
        | TryRead(_, src)
        | Sort(src)
        | Clear(src)
        | Install(_, _, src)
        | Row(_, src, _)
        | Return(src)
        | Branch(src, ..) => vec![src],
        Field(_, src, _) | Case(_, src, _) => vec![src],
        Add(_, left, right)
        | Add64(_, left, right)
        | Arithmetic32(_, _, left, right)
        | Numeric(_, _, left, right)
        | Equal(_, left, right, _)
        | Less(_, left, right)
        | ProbeIndex(_, left, right)
        | Attach(left, _, right)
        | Index(_, left, right)
        | Key(_, left, right)
        | KeyPlace(_, left, right)
        | Write(left, right)
        | Remove(left, right)
        | Erase(left, right) => vec![left, right],
        Put(dst, key, src) | Insert(dst, key, src) => vec![dst, key, src],
        Builtin(_, _, args, _) | ExternCall(_, _, args, _) | GuardInout(args, _) => {
            args.iter().collect()
        }
        Start(_, args) | Call(_, _, args) | Next(_, args) => args.values().collect(),
        Schedule(_, args, delay) => args.values().chain([delay]).collect(),
        PackRecord(_, fields) => fields.values().collect(),
        ProbePlace(_, base, projection, _) => match projection {
            PlaceProjection::Index(index) | PlaceProjection::Key(index) => vec![base, index],
            _ => vec![base],
        },
    }
}

/// 只有一个出口的操作写的槽，按写入顺序。带第二个出口的操作在 `step_edges` 里按出口算。
fn writes(op: &Op) -> Vec<&Id> {
    use Op::*;
    match op {
        Int(dst, _)
        | Const(dst, _)
        | Adjust { dst, .. }
        | Add(dst, ..)
        | Add64(dst, ..)
        | Arithmetic32(dst, ..)
        | Numeric(dst, ..)
        | Convert(dst, _)
        | Builtin(dst, ..)
        | ExternCall(dst, ..)
        | Equal(dst, ..)
        | Snapshot(dst)
        | Events(dst, _)
        | ProbeIndex(dst, ..)
        | ProbeComponent(dst, ..)
        | Spawn(dst)
        | EntityComponent(dst, ..)
        | OpenEntities(dst, _)
        | OpenQuery(dst, ..)
        | OpenInputs(dst, _)
        | OpenFrozen(dst, ..)
        | OpenArray(dst, ..)
        | RegistryLookup(dst, ..)
        | Less(dst, ..)
        | Copy(dst, _)
        | PackRecord(dst, _)
        | PackSum(dst, ..)
        | IsCase(dst, ..)
        | Local(dst, _)
        | ReadOnlyLocal(dst, _)
        | BorrowRead(dst, _)
        | IntegerRepr(dst, _)
        | TakeLocal(dst, _)
        | Resource(dst, _)
        | Component(dst, ..)
        | Field(dst, ..)
        | Case(dst, ..)
        | Index(dst, ..)
        | Key(dst, ..)
        | KeyPlace(dst, ..)
        | Read(dst, _)
        | TryRead(dst, _)
        | Open(dst, _) => vec![dst],
        AdvanceEntity(dst, cursor) => vec![cursor, dst],
        Mark
        | Charge(_)
        | ChargeNext
        | GuardInout(..)
        | Destroy(_)
        | Attach(..)
        | DetachEntity(..)
        | Detach(..)
        | Install(..)
        | Write(..)
        | Put(..)
        | Remove(..)
        | Insert(..)
        | Erase(..)
        | Sort(_)
        | Clear(_)
        | Emit(..)
        | Start { .. }
        | Schedule { .. }
        | Jump(_)
        | Back(_)
        | Branch(..)
        | Return(_)
        | Todo
        | Yield
        | ProbePlace(..)
        | ProbeComponentPlace(..)
        | AdvanceArray(..)
        | AdvanceInput(..)
        | AdvanceFrozen(..)
        | AdvanceQuery(..)
        | Row(..)
        | Call(..)
        | Next(..) => vec![],
    }
}

/// 操作交出的槽：存档票被读走、转交或消耗后不再在场。
fn consumed(program: &Program, region: &Region, op: &Op, types: &Names<Ty>) -> Vec<Id> {
    use Op::*;
    let layouts = &program.config.layouts;
    let ticket = |slot: &Id| {
        matches!(types.get(slot), Some(Ty::Value(layout)) if layouts[layout] == Layout::SaveTicket)
    };
    match op {
        Builtin(_, crate::ir::Builtin::WriteSave, args, _) => vec![args[0].clone()],
        Local(_, src) | ReadOnlyLocal(_, src) if ticket(src) => vec![src.clone()],
        TakeLocal(_, src) => vec![src.clone()],
        Call(_, callee, args) => tickets(program, callee, args),
        Next(_, args) => match &region.header.lower {
            Some(lower) => tickets(program, lower, args),
            None => vec![],
        },
        _ => vec![],
    }
}

/// 转交给被调者、下层的存档票：形参声明成票据布局的，实参槽被交出去。
fn tickets(program: &Program, target: &Id, args: &Names<Id>) -> Vec<Id> {
    let layouts = &program.config.layouts;
    program.regions[target]
        .header
        .signature
        .params
        .iter()
        .filter(|(_, ty)| matches!(ty, Ty::Value(layout) if layouts[layout] == Layout::SaveTicket))
        .filter_map(|(param, _)| args.get(param).cloned())
        .collect()
}
