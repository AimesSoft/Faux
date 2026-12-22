//! 循环版本化：守卫加原序回退。
//!
//! 对没有账本观察者、计费次数有上界的循环，在入口前算一个不会失败、没有副作用的守卫：成立进
//! 循环的一份副本（快版），不成立进原样的循环。守卫是合取：
//!
//! - 批量预检：预算与燃料够付快版里任何路径上的全部计费。快版里的计费因此不可能耗尽，换成不看
//!   余额的扣减；余额在每个观察者和每个出口处与原顺序相同（守卫不成立时执行的就是原顺序）。
//! - 下标对长度：循环里对资源上静态字段路径处数组的下标检查，下标的区间已知时，入口读一次长度
//!   并要求它大于下标的上界。快版里这些数组位置与长度读统一用入口处那一份，下标检查随后由检查
//!   消除凭值域证明。长度若在循环里被改，校验器证不出，整项放弃。
//!
//! 计费上界与下标区间都取自校验器的分析（`verify::loop_facts`），做完由校验器在结果上重算复核；
//! 复核不过就不做（先去掉长度项再试一次）。只对最外层的这类循环做，不嵌套版本化。
//!
//! 循环里定义、循环外还在用的值，在两份循环的出口汇合处补成块参数。

use crate::{
    effects::{Kills, effect},
    inline::targets_mut,
    ir::*,
    memory::{rewrite_op, rewrite_term},
    meter::{self, Ids},
    verify::{self, IndexCheck, MeteredLoop, op_uses, term_uses},
};
use faux_exec::abi::Id;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

/// 快版的计费上界超过它就不做：守卫几乎不会成立，白白多一份代码。
const MAX_CHARGES: u64 = 1 << 22;
/// 计费上界不到它也不做：省下的检查抵不上多出来的一份循环。
const MIN_CHARGES: u64 = 64;
/// 被复制的循环体的指令条数上限。
const MAX_COPIED: usize = 8192;

const BOOL: Type = Type::Word(Scalar::Bool);

/// 对模块里每个已局部化余额的函数做循环版本化；返回改动了的函数。
pub fn run(module: &mut Module) -> BTreeSet<Id> {
    let names: Vec<Id> = module
        .functions
        .iter()
        .filter(|(_, function)| meter::is_localized(function))
        .map(|(name, _)| name.clone())
        .collect();
    let versions = {
        let module = &*module;
        crate::parallel::map(module, &names, |name| version_function(module, name))
    };
    let mut changed = BTreeSet::new();
    for (name, function) in names.into_iter().zip(versions) {
        if let Some(function) = function {
            module.functions.insert(name.clone(), function);
            changed.insert(name);
        }
    }
    changed
}

/// 一个函数版本化后的样子；没有可做的循环或复核不过时没有结果。
fn version_function(module: &Module, name: &Id) -> Option<Function> {
    let original = &module.functions[name];
    let size = |blocks: &BTreeSet<BlockId>| -> usize {
        original
            .blocks
            .iter()
            .filter(|block| blocks.contains(&block.id))
            .map(|block| block.body.len())
            .sum()
    };
    let (loops, checks) = verify::loop_facts(module, name);
    let targets: Vec<MeteredLoop> = loops
        .into_iter()
        .filter(|found| {
            (MIN_CHARGES..=MAX_CHARGES).contains(&found.bound[0])
                && size(&found.blocks) <= MAX_COPIED
        })
        .collect();
    // 各循环互不相交，依次做在同一份函数上，做完整体复核一次；带长度项的不过就只留批量预检。
    for lengths in [true, false] {
        let mut function = original.clone();
        let mut made = 0;
        for target in &targets {
            let candidate = lengths
                .then(|| version(&function, target, &checks, true))
                .flatten()
                .or_else(|| version(&function, target, &checks, false));
            if let Some(next) = candidate {
                function = next;
                made += 1;
            }
        }
        if made == 0 {
            return None;
        }
        if verify::verify_candidate(module, name, &function).is_ok() {
            return Some(function);
        }
    }
    None
}

/// 资源上的静态字段路径。
type Path = (Id, Vec<Id>);

/// 位置值若是资源根加静态字段（可夹只读借用），给出路径。
fn static_path(definitions: &BTreeMap<ValueId, &Inst>, mut place: ValueId) -> Option<Path> {
    let mut fields = vec![];
    loop {
        match &definitions.get(&place)?.op {
            Op::BorrowRead(base) => place = *base,
            Op::ProjField(base, field) => {
                fields.push(field.clone());
                place = *base;
            }
            Op::Resource(name) => {
                fields.reverse();
                return Some((name.clone(), fields));
            }
            _ => return None,
        }
    }
}

/// 循环体里有没有可能改掉这条路径上数组长度的写：整值写到它或它的祖先、对它本身的容器编辑、
/// 根不明的写、效果未知的指令。只为不白做一份候选；合法与否仍由校验器在结果上判定。
fn disturbed(
    function: &Function,
    definitions: &BTreeMap<ValueId, &Inst>,
    body: &BTreeSet<BlockId>,
    path: &Path,
) -> bool {
    // 写入位置：资源根与静态字段前缀，以及其后是否还有下标、键、分支；根不是资源时没有结果。
    let written = |mut place: ValueId| -> Option<(Id, Vec<Id>, bool)> {
        let mut fields = vec![];
        let mut deeper = false;
        loop {
            match &definitions.get(&place)?.op {
                Op::BorrowRead(base) => place = *base,
                Op::ProjField(base, field) => {
                    fields.push(field.clone());
                    place = *base;
                }
                Op::ProjIndex(base, _) | Op::ProjKey(base, _) | Op::ProjCase(base, _) => {
                    fields.clear();
                    deeper = true;
                    place = *base;
                }
                Op::Resource(name) => {
                    fields.reverse();
                    return Some((name.clone(), fields, deeper));
                }
                _ => return None,
            }
        }
    };
    function
        .blocks
        .iter()
        .filter(|block| body.contains(&block.id))
        .flat_map(|block| &block.body)
        .any(|inst| {
            let whole = match effect(&inst.op).kills {
                Kills::None
                | Kills::Spawn
                | Kills::Locals
                | Kills::AttachDetach
                | Kills::Destroy
                | Kills::TakeLocal => return false,
                Kills::All => return true,
                Kills::Store => true,
                Kills::Push
                | Kills::Pop
                | Kills::InsertErase
                | Kills::SortClear
                | Kills::Put
                | Kills::Remove => false,
            };
            // 局部根上的写碰不到资源。
            let place = op_uses(&inst.op)[0];
            let mut root = place;
            while let Some(inst) = definitions.get(&root) {
                match &inst.op {
                    Op::BorrowRead(base)
                    | Op::ProjField(base, _)
                    | Op::ProjIndex(base, _)
                    | Op::ProjKey(base, _)
                    | Op::ProjCase(base, _) => root = *base,
                    _ => break,
                }
            }
            if matches!(definitions.get(&root).map(|inst| &inst.op), Some(Op::Local(_))) {
                return false;
            }
            let Some((resource, fields, deeper)) = written(place) else {
                return true;
            };
            resource == path.0
                && !deeper
                && if whole {
                    path.1.starts_with(&fields)
                } else {
                    path.1 == fields
                }
        })
}

/// 位置值所指的布局与权限。
fn place_type(types: &BTreeMap<ValueId, Type>, place: ValueId) -> Option<(Access, &Id)> {
    match types.get(&place)? {
        Type::Place(access, layout) => Some((*access, layout)),
        _ => None,
    }
}

/// 守卫里的一项长度条件：路径、沿路径各步所指的布局、下标的上界，以及守卫块里建好的值。
struct Length {
    path: Path,
    layouts: Vec<Id>,
    high: i128,
    place: ValueId,
    borrowed: Option<ValueId>,
    len: ValueId,
}

/// 给循环 `target` 做快版，返回新函数；`lengths` 为真时守卫带上长度项，没有可带的长度项时不出候选。
fn version(
    function: &Function,
    target: &MeteredLoop,
    checks: &[IndexCheck],
    lengths: bool,
) -> Option<Function> {
    let body = &target.blocks;
    let header = function.blocks.iter().position(|block| block.id == target.header)?;
    if header == 0 || !meter::has_balance_params(&function.blocks[header]) {
        return None;
    }
    let types = meter::types(function);
    let definitions: BTreeMap<ValueId, &Inst> = function
        .blocks
        .iter()
        .flat_map(|block| &block.body)
        .flat_map(|inst| inst.results.iter().map(move |(value, _)| (*value, inst)))
        .collect();
    let mut ids = Ids::new(function);
    let mut instructions = vec![];
    let mut emit = |ids: &mut Ids, ty: Type, op: Op| {
        let value = ids.value();
        instructions.push(Inst {
            results: vec![(value, ty)],
            op,
            at: None,
        });
        value
    };
    let word = meter::ledger_type;

    // 长度项：循环里每条下标检查所对的数组若在资源的静态字段路径上，按路径归并，取下标上界的最大值。
    let mut found: Vec<Length> = vec![];
    if lengths {
        for check in checks.iter().filter(|check| body.contains(&check.block)) {
            if check.low < 0 || check.high > i128::from(i32::MAX) {
                continue;
            }
            let Some(Op::Len(array)) = definitions.get(&check.len).map(|inst| &inst.op) else {
                continue;
            };
            let Some(path) = static_path(&definitions, *array) else {
                continue;
            };
            if disturbed(function, &definitions, body, &path) {
                continue;
            }
            if let Some(known) = found.iter_mut().find(|known| known.path == path) {
                known.high = known.high.max(check.high);
                continue;
            }
            // 沿原来的投影链取各步的布局：根在前，数组在后。
            let mut layouts = vec![];
            let mut place = *array;
            loop {
                match &definitions[&place].op {
                    Op::BorrowRead(base) => place = *base,
                    Op::ProjField(base, _) => {
                        layouts.push(place_type(&types, place)?.1.clone());
                        place = *base;
                    }
                    _ => {
                        layouts.push(place_type(&types, place)?.1.clone());
                        break;
                    }
                }
            }
            layouts.reverse();
            found.push(Length {
                path,
                layouts,
                high: check.high,
                place: ValueId(0),
                borrowed: None,
                len: ValueId(0),
            });
        }
        if found.is_empty() {
            return None;
        }
    }
    // 循环里用到这些路径的只读位置时，守卫块里另备一个只读借用。
    let uses_read_only = |path: &Path| {
        function
            .blocks
            .iter()
            .filter(|block| body.contains(&block.id))
            .flat_map(|block| block.body.iter().flat_map(|inst| op_uses(&inst.op)))
            .any(|value| {
                matches!(place_type(&types, value), Some((Access::ReadOnly, _)))
                    && static_path(&definitions, value).as_ref() == Some(path)
            })
    };
    let mut conditions = vec![];
    for length in &mut found {
        let place_of = |layout: &Id| Type::Place(Access::Inout, layout.clone());
        let mut place = emit(
            &mut ids,
            place_of(&length.layouts[0]),
            Op::Resource(length.path.0.clone()),
        );
        for (field, layout) in length.path.1.iter().zip(&length.layouts[1..]) {
            place = emit(&mut ids, place_of(layout), Op::ProjField(place, field.clone()));
        }
        length.place = place;
        if uses_read_only(&length.path) {
            let layout = length.layouts.last().unwrap().clone();
            length.borrowed = Some(emit(
                &mut ids,
                Type::Place(Access::ReadOnly, layout),
                Op::BorrowRead(place),
            ));
        }
        length.len = emit(&mut ids, word(), Op::Len(place));
        let high = emit(&mut ids, word(), Op::Const(json!(length.high as u64)));
        conditions.push(emit(&mut ids, BOOL, Op::Icmp(Cmp::Lt, high, length.len)));
    }

    // 守卫块：参数照循环头的参数，余额是最后两个。
    let guard_block = ids.block();
    let guard_params: Vec<(ValueId, Type)> = function.blocks[header]
        .params
        .iter()
        .map(|(_, ty)| (ids.value(), ty.clone()))
        .collect();
    let [budget, fuel] = [guard_params.len() - 2, guard_params.len() - 1].map(|at| guard_params[at].0);
    let limits = target.bound.map(|count| emit(&mut ids, word(), Op::Const(json!(count))));
    let mut guard = emit(
        &mut ids,
        BOOL,
        Op::MeterGuardLocal(limits[0], limits[1], limits[2], budget, fuel),
    );
    if !conditions.is_empty() {
        let never = emit(&mut ids, BOOL, Op::Const(json!(false)));
        for condition in conditions {
            guard = emit(&mut ids, BOOL, Op::Select(guard, condition, never));
        }
    }

    // 快版：循环体各块的副本。块与块里定义的值换新号；长度项覆盖的位置与长度读换成守卫块里那一份。
    let block_copy: BTreeMap<BlockId, BlockId> = body.iter().map(|block| (*block, ids.block())).collect();
    let mut value_copy: BTreeMap<ValueId, ValueId> = BTreeMap::new();
    let mut dropped: BTreeSet<ValueId> = BTreeSet::new();
    let hoisted = |value: ValueId| -> Option<&Length> {
        let path = static_path(&definitions, value)?;
        found.iter().find(|length| length.path == path)
    };
    for block in function.blocks.iter().filter(|block| body.contains(&block.id)) {
        for (value, _) in &block.params {
            value_copy.insert(*value, ids.value());
        }
        for inst in &block.body {
            if let Op::Len(array) = &inst.op
                && let Some(length) = hoisted(*array)
            {
                value_copy.insert(inst.results[0].0, length.len);
                dropped.insert(inst.results[0].0);
                continue;
            }
            for (value, _) in &inst.results {
                value_copy.insert(*value, ids.value());
            }
        }
    }
    let resolve = |value: ValueId| -> ValueId {
        if let Some((access, _)) = place_type(&types, value)
            && let Some(length) = hoisted(value)
        {
            return match access {
                Access::Inout => length.place,
                Access::ReadOnly => length.borrowed.unwrap(),
            };
        }
        value_copy.get(&value).copied().unwrap_or(value)
    };
    let mut copies = vec![];
    for block in function.blocks.iter().filter(|block| body.contains(&block.id)) {
        let mut copy = block.clone();
        copy.id = block_copy[&block.id];
        for (value, _) in &mut copy.params {
            *value = value_copy[value];
        }
        copy.body.retain(|inst| !inst.results.iter().any(|(value, _)| dropped.contains(value)));
        for inst in &mut copy.body {
            rewrite_op(&mut inst.op, &resolve);
            for (value, _) in &mut inst.results {
                *value = value_copy[value];
            }
            if let Op::ChargeLocal(class, budget, fuel) = inst.op {
                inst.op = Op::DebitLocal(class, budget, fuel, guard);
            }
        }
        rewrite_term(&mut copy.end.term, &resolve);
        for target in targets_mut(&mut copy.end.term) {
            if let Some(inside) = block_copy.get(&target.block) {
                target.block = *inside;
            }
        }
        copies.push(copy);
    }

    let mut result = function.clone();
    // 循环外进循环头的边改进守卫块。
    for block in result.blocks.iter_mut().filter(|block| !body.contains(&block.id)) {
        for edge in targets_mut(&mut block.end.term) {
            if edge.block == target.header {
                edge.block = guard_block;
            }
        }
    }
    let pass: Vec<ValueId> = guard_params.iter().map(|(value, _)| *value).collect();
    let enter = |block: BlockId| Target {
        block,
        args: pass.clone(),
    };
    result.blocks.push(Block {
        id: guard_block,
        params: guard_params,
        body: instructions,
        end: Terminator {
            term: Term::Br(guard, enter(block_copy[&target.header]), enter(target.header)),
            at: None,
        },
    });
    let copied: BTreeSet<BlockId> = block_copy.values().copied().collect();
    result.blocks.extend(copies);
    merge_exits(&mut result, body, &copied, &value_copy, &types, &mut ids)?;
    Some(result)
}

/// 循环里定义、循环外还在用的值现在有两个定义（原循环里的和快版里的）：在循环外用到它的每个块
/// 取到达该块入口的那个定义，前驱不止一个的块上补一个块参数汇合。
fn merge_exits(
    function: &mut Function,
    body: &BTreeSet<BlockId>,
    copied: &BTreeSet<BlockId>,
    value_copy: &BTreeMap<ValueId, ValueId>,
    types: &BTreeMap<ValueId, Type>,
    ids: &mut Ids,
) -> Option<()> {
    let outside = |block: &BlockId| !body.contains(block) && !copied.contains(block);
    let defined: BTreeSet<ValueId> = function
        .blocks
        .iter()
        .filter(|block| body.contains(&block.id))
        .flat_map(|block| {
            block
                .params
                .iter()
                .chain(block.body.iter().flat_map(|inst| &inst.results))
                .map(|(value, _)| *value)
        })
        .collect();
    let mut predecessors: BTreeMap<BlockId, BTreeSet<BlockId>> = BTreeMap::new();
    for block in &mut function.blocks {
        let id = block.id;
        for edge in targets_mut(&mut block.end.term) {
            predecessors.entry(edge.block).or_default().insert(id);
        }
    }
    struct Merge<'a> {
        body: &'a BTreeSet<BlockId>,
        copied: &'a BTreeSet<BlockId>,
        value_copy: &'a BTreeMap<ValueId, ValueId>,
        predecessors: &'a BTreeMap<BlockId, BTreeSet<BlockId>>,
        /// （值，块）→ 该值在块入口处的定义。
        reaching: BTreeMap<(ValueId, BlockId), ValueId>,
        /// 新补的块参数：块 →（原值，参数）。
        params: BTreeMap<BlockId, Vec<(ValueId, ValueId)>>,
        /// 进入补了参数的块的每条边要添的实参：（来源块，目标块）→ 实参，与目标块新参数同序。
        args: BTreeMap<(BlockId, BlockId), Vec<ValueId>>,
    }
    impl Merge<'_> {
        fn leaving(&mut self, value: ValueId, block: BlockId, ids: &mut Ids) -> Option<ValueId> {
            if self.body.contains(&block) {
                Some(value)
            } else if self.copied.contains(&block) {
                self.value_copy.get(&value).copied()
            } else {
                self.entering(value, block, ids)
            }
        }

        fn entering(&mut self, value: ValueId, block: BlockId, ids: &mut Ids) -> Option<ValueId> {
            if let Some(known) = self.reaching.get(&(value, block)) {
                return Some(*known);
            }
            let sources: Vec<BlockId> = self.predecessors.get(&block)?.iter().copied().collect();
            if let [only] = sources[..] {
                let found = self.leaving(value, only, ids)?;
                self.reaching.insert((value, block), found);
                return Some(found);
            }
            let param = ids.value();
            self.reaching.insert((value, block), param);
            self.params.entry(block).or_default().push((value, param));
            for source in sources {
                let found = self.leaving(value, source, ids)?;
                self.args.entry((source, block)).or_default().push(found);
            }
            Some(param)
        }
    }
    let mut merge = Merge {
        body,
        copied,
        value_copy,
        predecessors: &predecessors,
        reaching: BTreeMap::new(),
        params: BTreeMap::new(),
        args: BTreeMap::new(),
    };
    // 循环外各块里对循环内定义的值的使用。
    let mut replace: BTreeMap<BlockId, BTreeMap<ValueId, ValueId>> = BTreeMap::new();
    for block in function.blocks.iter().filter(|block| outside(&block.id)) {
        let used = block
            .body
            .iter()
            .flat_map(|inst| op_uses(&inst.op))
            .chain(term_uses(&block.end.term));
        for value in used.filter(|value| defined.contains(value)) {
            let found = merge.entering(value, block.id, ids)?;
            replace.entry(block.id).or_default().insert(value, found);
        }
    }
    let Merge { params, args, .. } = merge;
    for block in &mut function.blocks {
        let id = block.id;
        // 补的参数与实参都插在两个余额之前。
        if let Some(added) = params.get(&id) {
            if !meter::has_balance_params(block) || meter::bridge_balance(block).is_some() {
                return None;
            }
            let at = block.params.len() - 2;
            let new = added.iter().map(|(value, param)| (*param, types[value].clone()));
            block.params.splice(at..at, new);
        }
        if let Some(values) = replace.get(&id) {
            let resolve = |value: ValueId| values.get(&value).copied().unwrap_or(value);
            for inst in &mut block.body {
                rewrite_op(&mut inst.op, &resolve);
            }
            rewrite_term(&mut block.end.term, &resolve);
        }
        for edge in targets_mut(&mut block.end.term) {
            if let Some(added) = args.get(&(id, edge.block)) {
                let at = edge.args.len().checked_sub(2)?;
                edge.args.splice(at..at, added.iter().copied());
            }
        }
    }
    Some(())
}
