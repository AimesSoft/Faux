mod common;

use common::*;
use faux_exec::ir::Program;
use faux_mid::{
    build,
    effects::{Family, effect},
    ir::*,
};
use std::collections::{BTreeMap, BTreeSet};

/// 构形产生的普通指令用到的值。只认构形会产生的指令。
fn op_uses(op: &Op) -> Vec<ValueId> {
    match op {
        Op::Const(_) | Op::Charge(_) | Op::Resource(_) | Op::Spawn | Op::Snapshot => vec![],
        Op::Icmp(_, left, right)
        | Op::OvArith(_, left, right)
        | Op::Arith(_, _, left, right)
        | Op::EqBits(left, right)
        | Op::Fcmp(_, left, right)
        | Op::Farith(_, left, right)
        | Op::IndexInBounds(left, right, _)
        | Op::HasKey(left, right)
        | Op::ProjIndex(left, right)
        | Op::ProjKey(left, right)
        | Op::Erase(left, right)
        | Op::Remove(left, right) => vec![*left, *right],
        Op::Fconvert(value)
        | Op::Check(_, value)
        | Op::FitI32(value)
        | Op::NarrowI32(value)
        | Op::BorrowRead(value)
        | Op::IsCase(value, _)
        | Op::Valid(value)
        | Op::CanTakeLocal(value)
        | Op::Len(value)
        | Op::Tag(value)
        | Op::Installed(value, _)
        | Op::Alive(value)
        | Op::Load(value)
        | Op::Component(value, _)
        | Op::ProjField(value, _)
        | Op::ProjCase(value, _)
        | Op::TakeLocal(value)
        | Op::Pop(value)
        | Op::Sort(value)
        | Op::Clear(value)
        | Op::Destroy(value)
        | Op::Detach(value, _) => vec![*value],
        Op::Select(test, yes, no) => vec![*test, *yes, *no],
        Op::Disjoint(places) | Op::Local(places) => places.clone(),
        Op::PackOptional(values) => values.iter().flatten().copied().collect(),
        Op::Store(place, values)
        | Op::Push(place, values)
        | Op::ArrayContains(place, values)
        | Op::Attach(place, _, values) => {
            [*place].into_iter().chain(values.iter().copied()).collect()
        }
        Op::Insert(place, key, values) | Op::Put(place, key, values) => [*place, *key]
            .into_iter()
            .chain(values.iter().copied())
            .collect(),
        Op::Schedule { args, delay, .. } => {
            args.values().flatten().copied().chain([*delay]).collect()
        }
        Op::RawOp { raw, .. } => raw.inputs.values().flatten().copied().collect(),
        other => panic!("构形不应产生 {other:?}"),
    }
}

fn state_values(state: &FrameState) -> Vec<ValueId> {
    state
        .slots
        .values()
        .chain(state.window.values())
        .flatten()
        .copied()
        .collect()
}

/// 终结指令用到的值（不含跳转实参），及各跳转目标连同"边上写出的值"的个数。
fn term_uses(term: &Term) -> (Vec<ValueId>, Vec<(&Target, Option<usize>)>) {
    match term {
        Term::Br(test, yes, no) => (vec![*test], vec![(yes, Some(0)), (no, Some(0))]),
        Term::Jump(next) => (vec![], vec![(next, Some(0))]),
        Term::Ret(values) => (values.clone(), vec![]),
        Term::Yield { state, next } => (state_values(state), vec![(next, Some(0))]),
        Term::Call {
            args: values,
            state,
            next,
            ..
        }
        | Term::Next {
            window: values,
            state,
            next,
            ..
        } => {
            let mut used: Vec<ValueId> = values.values().flatten().copied().collect();
            used.extend(state.iter().flat_map(state_values));
            // 调用结果的叶数由被调者决定，这里只核对后面的实参。
            (used, vec![(next, None)])
        }
        Term::RawTerm {
            raw,
            normal,
            exhausted,
        } => (
            raw.inputs.values().flatten().copied().collect(),
            vec![(&normal.target, None), (&exhausted.target, None)],
        ),
    }
}

/// 结构检查：值恰好定义一次；使用处被定义处支配；跳转实参与块参数的个数、类型相符；
/// 挂起点之后不沿用挂起前的值，跳往后继的实参都取自帧状态；位点只出现在应有之处。
fn verify(name: &str, function: &Function) {
    let blocks = &function.blocks;
    let index: BTreeMap<BlockId, usize> = blocks
        .iter()
        .enumerate()
        .map(|(position, block)| (block.id, position))
        .collect();
    assert_eq!(index.len(), blocks.len(), "{name}：块号重复");
    let mut defined: BTreeMap<ValueId, (usize, usize, &Type)> = BTreeMap::new();
    for (position, block) in blocks.iter().enumerate() {
        let results = block.params.iter().map(|param| (0, param)).chain(
            block
                .body
                .iter()
                .enumerate()
                .flat_map(|(at, inst)| inst.results.iter().map(move |result| (at + 1, result))),
        );
        for (at, (value, ty)) in results {
            assert!(
                defined.insert(*value, (position, at, ty)).is_none(),
                "{name}：{value} 定义了两次"
            );
        }
    }
    let mut predecessors = vec![vec![]; blocks.len()];
    let mut landings = BTreeSet::new();
    for (position, block) in blocks.iter().enumerate() {
        let (_, targets) = term_uses(&block.end.term);
        for (target, outputs) in targets {
            let to = index[&target.block];
            predecessors[to].push(position);
            let params = &blocks[to].params;
            let leading = outputs.unwrap_or_else(|| params.len() - target.args.len());
            assert_eq!(
                params.len(),
                leading + target.args.len(),
                "{name}：{} 跳往 {} 的实参个数不符",
                block.id,
                target.block
            );
            for (arg, (_, ty)) in target.args.iter().zip(&params[leading..]) {
                assert_eq!(
                    defined[arg].2, ty,
                    "{name}：{} 的实参 {arg} 类型不符",
                    block.id
                );
            }
        }
        let suspended = match &block.end.term {
            Term::Yield { state, next }
            | Term::Call {
                state: Some(state),
                next,
                ..
            }
            | Term::Next {
                state: Some(state),
                next,
                ..
            } => Some((state, next)),
            _ => None,
        };
        if let Some((state, next)) = suspended {
            let saved = state_values(state);
            assert!(
                next.args.iter().all(|arg| saved.contains(arg)),
                "{name}：{} 挂起后的实参不全取自帧状态",
                block.id
            );
            landings.insert(index[&next.block]);
        }
        for inst in &block.body {
            let effect = effect(&inst.op);
            // 可取走判断要知道所在内联帧（据此取本激活），所以也带位点。
            let sited = effect.fails
                || matches!(effect.family, Family::WorldWrite | Family::Raw)
                || matches!(inst.op, Op::Local(_) | Op::CanTakeLocal(_));
            assert_eq!(inst.at.is_some(), sited, "{name}：{} 的位点", block.id);
        }
    }
    for landing in &landings {
        assert_eq!(
            predecessors[*landing].len(),
            1,
            "{name}：挂起后继有多条入边"
        );
    }
    // 支配者：逐块迭代求交。
    let all: BTreeSet<usize> = (0..blocks.len()).collect();
    let mut dominators = vec![all; blocks.len()];
    dominators[0] = BTreeSet::from([0]);
    let mut changed = true;
    while changed {
        changed = false;
        for position in 1..blocks.len() {
            let mut set = predecessors[position]
                .iter()
                .map(|pred| dominators[*pred].clone())
                .reduce(|left, right| left.intersection(&right).copied().collect())
                .unwrap_or_else(|| panic!("{name}：{} 不可达", blocks[position].id));
            set.insert(position);
            if set != dominators[position] {
                dominators[position] = set;
                changed = true;
            }
        }
    }
    for (position, block) in blocks.iter().enumerate() {
        let mut used: Vec<(usize, ValueId)> = block
            .body
            .iter()
            .enumerate()
            .flat_map(|(at, inst)| {
                op_uses(&inst.op)
                    .into_iter()
                    .map(move |value| (at + 1, value))
            })
            .collect();
        let end = block.body.len() + 1;
        let (values, targets) = term_uses(&block.end.term);
        used.extend(values.into_iter().map(|value| (end, value)));
        used.extend(
            targets
                .iter()
                .flat_map(|(target, _)| target.args.iter().map(|value| (end, *value))),
        );
        for (at, value) in used {
            let &(home, defined_at, _) = defined
                .get(&value)
                .unwrap_or_else(|| panic!("{name}：{value} 没有定义"));
            assert!(
                dominators[position].contains(&home) && (home != position || defined_at < at),
                "{name}：{} 用到的 {value} 不被定义处支配",
                block.id
            );
            // 从使用处沿支配树上溯到定义处，途中（不含定义处）不得经过挂起后继。
            let mut walk = position;
            while walk != home {
                assert!(
                    !landings.contains(&walk),
                    "{name}：{} 越过挂起点用到 {value}",
                    block.id
                );
                walk = *dominators[walk]
                    .iter()
                    .filter(|other| **other != walk)
                    .max_by_key(|other| dominators[**other].len())
                    .unwrap();
            }
        }
    }
}

#[test]
fn every_region_builds() {
    // 按来源统计：区域数、执行形操作数、原样包装的操作数。
    let mut counts: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    for (name, program) in programs() {
        let module = build::module(&program).unwrap_or_else(|err| panic!("{name}：{err}"));
        assert_eq!(module.functions.len(), program.regions.len());
        if let Err(errors) = faux_mid::verify::verify(&module) {
            panic!("{name}：校验器拒绝构形结果：{errors:#?}");
        }
        let group = name.split('/').next().unwrap().to_owned();
        let (regions, steps, raw) = counts.entry(group).or_default();
        for (id, function) in &module.functions {
            verify(&format!("{name} {id}"), function);
            assert_eq!(*function, build::function(&program, id));
            *regions += 1;
            *steps += program.regions[id].steps.len();
            for block in &function.blocks {
                *raw += block
                    .body
                    .iter()
                    .filter(|inst| matches!(inst.op, Op::RawOp { .. }))
                    .count();
                *raw += matches!(block.end.term, Term::RawTerm { .. }) as usize;
            }
        }
        let printed = module.to_string();
        let again: Module = printed
            .parse()
            .unwrap_or_else(|err| panic!("{name}：{err}"));
        assert_eq!(again, module, "{name}：打印再解析不相等");
        assert_eq!(again.to_string(), printed, "{name}：打印不稳定");
    }
    for (group, (regions, steps, raw)) in counts {
        eprintln!("{group}：{regions} 个区域，{steps} 条执行形操作，其中 {raw} 条原样包装");
    }
}

/// 去掉注释和空行。
fn content(text: &str) -> String {
    text.lines()
        .filter(|line| {
            let line = line.trim();
            !line.is_empty() && !line.starts_with('#')
        })
        .map(|line| format!("{line}\n"))
        .collect()
}

/// 逐字比较：期望文本是逐条对着执行形语义核对过的构形结果，不含会话头。
#[test]
fn expected_text() {
    let programs: BTreeMap<String, Program> = programs().into_iter().collect();
    for (name, expected) in [
        ("scalar", include_str!("expected/scalar.mid")),
        ("shapes", include_str!("expected/shapes.mid")),
        ("loads/math", include_str!("expected/math.mid")),
        ("exec/default", include_str!("expected/default.mid")),
    ] {
        let printed = build::module(&programs[name]).unwrap().to_string();
        let (_, functions) = printed.split_once('\n').unwrap();
        assert_eq!(functions, content(expected), "{name}");
    }
}

#[test]
fn frame_states_use_canonical_liveness() {
    for (name, program) in programs() {
        let module = build::module(&program).unwrap();
        for (region, function) in &module.functions {
            let steps = &program.regions[region].steps;
            let positions: BTreeMap<String, usize> = steps
                .iter()
                .enumerate()
                .map(|(pc, step)| (step.site.to_string(), pc))
                .collect();
            let liveness = faux_exec::live::analyze(&program, &program.regions[region]);
            let params = function
                .header
                .signature
                .params
                .iter()
                .map(|(name, _)| name.clone())
                .collect::<BTreeSet<_>>();
            for block in &function.blocks {
                let state = match &block.end.term {
                    Term::Yield { state, .. } => state,
                    Term::Call {
                        state: Some(state), ..
                    }
                    | Term::Next {
                        state: Some(state), ..
                    } => state,
                    _ => continue,
                };
                let resume = positions[&state.resume.to_string()];
                let pc = resume - 1;
                let result = match &steps[pc].op {
                    faux_exec::ir::Op::Call(result, ..) | faux_exec::ir::Op::Next(result, ..) => {
                        Some(result.clone())
                    }
                    faux_exec::ir::Op::Yield => None,
                    other => unreachable!("{other:?} 不是挂起点"),
                };
                assert!(liveness.suspends(pc), "{name}/{region} @{}", state.resume);
                assert_eq!(
                    state.slots.keys().cloned().collect::<BTreeSet<_>>(),
                    liveness.saved(pc).clone(),
                    "{name}/{region} @{} 的帧状态槽",
                    state.resume
                );
                assert_eq!(
                    state.window.keys().cloned().collect::<BTreeSet<_>>(),
                    params.clone(),
                    "{name}/{region} @{} 的参数窗口",
                    state.resume
                );
                assert_eq!(&state.result, &result, "{name}/{region} @{}", state.resume);
                assert_eq!(
                    state.owner, function.header.owner,
                    "{name}/{region} @{} 的归属",
                    state.resume
                );
            }
        }
    }
}

/// 调用、层与计费操作在样例中都由构形产生，不落回原样包装；计费类别按归属，不含强制。
#[test]
fn calls_layers_and_charges_are_constructed_for_the_loads() {
    use faux_exec::ir::Op as ExecOp;
    let charged = |op: &ExecOp| {
        matches!(
            op,
            ExecOp::Call(..)
                | ExecOp::Next(..)
                | ExecOp::Back(..)
                | ExecOp::Charge(..)
                | ExecOp::ChargeNext
                | ExecOp::GuardInout(..)
        )
    };
    for (name, layers) in [("calls", 0), ("patch0", 0), ("patch1", 1), ("patch3", 3)] {
        let key = format!("loads/{name}");
        let (_, program) = programs()
            .into_iter()
            .find(|(other, _)| *other == key)
            .unwrap_or_else(|| panic!("没有样例 {key}"));
        let module = build::module(&program).unwrap();
        let (mut calls, mut nexts, mut forced, mut owned, mut inherited) = (0, 0, 0, 0, 0);
        for (region, function) in &module.functions {
            for block in &function.blocks {
                for inst in &block.body {
                    match &inst.op {
                        Op::RawOp { raw, .. } => assert!(
                            !charged(&raw.op),
                            "{name} {region}：{:?} 落回了原样包装",
                            raw.op
                        ),
                        Op::Charge(ChargeClass::Forced) => forced += 1,
                        Op::Charge(ChargeClass::Owned) => owned += 1,
                        Op::Charge(ChargeClass::Inherited) => inherited += 1,
                        _ => {}
                    }
                }
                match &block.end.term {
                    Term::RawTerm { raw, .. } => assert!(
                        !charged(&raw.op),
                        "{name} {region}：{:?} 落回了原样包装",
                        raw.op
                    ),
                    Term::Call { .. } => calls += 1,
                    Term::Next { .. } => nexts += 1,
                    _ => {}
                }
            }
        }
        assert!(calls > 0, "{name} 没有构造出调用");
        assert_eq!(nexts, layers, "{name} 的进入下层次数");
        assert_eq!(owned, layers, "{name} 的已归属计费次数");
        assert!(inherited > 0, "{name} 没有沿袭入口的计费");
        assert_eq!(forced, 0, "{name} 里没有强制计费的操作");
    }
}
