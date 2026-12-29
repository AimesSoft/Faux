//! 全速入口会展开整棵小调用树。若只改叶函数，保留中间层的展开，
//! 叶函数仍按本次会话的入口表调用。中间层有变化时还可选普通读表入口。
use super::{BTreeMap, BTreeSet, Op, Program, Ty, hosted, optimize_inlined, scalar};
use faux_mid::{build, inline};
use faux_runtime::RuntimeIds;

pub(super) fn compile(
    program: &Program,
    ids: &RuntimeIds,
    versions: &BTreeMap<String, [Option<usize>; 3]>,
    entries: &mut Vec<hosted::Lowering>,
    data: &mut hosted::StaticData,
) -> Result<BTreeMap<String, usize>, String> {
    let mut partial = BTreeMap::new();
    if !super::INLINING.with(std::cell::Cell::get) {
        return Ok(partial);
    }
    // 只为较小的标量调用树多生成一个版本。不能只裁掉一个中间函数，
    // 送给中端的函数集须对调用边闭合。
    let mut reverse = BTreeMap::<_, Vec<_>>::new();
    let mut removed = vec![];
    let mut leaves = BTreeSet::new();
    let mut active = BTreeSet::new();
    for (id, region) in &program.regions {
        let sig = &region.header.signature;
        if region.header.lower.is_some()
            || region.header.owner.is_some()
            || !versions.contains_key(id)
            || !scalar(&program.config.layouts[&sig.result])
            || !sig
                .params
                .iter()
                .all(|(_, ty)| matches!(ty, Ty::Value(t) if scalar(&program.config.layouts[t])))
            || region.steps.iter().any(|s| {
                matches!(
                    s.op,
                    Op::Next(..) | Op::Start(..) | Op::Schedule(..) | Op::Yield
                )
            })
        {
            removed.push(id);
            continue;
        }
        let mut leaf = true;
        for step in &region.steps {
            if let Op::Call(_, target, _) = &step.op {
                reverse.entry(target).or_default().push(id);
                leaf = false;
            }
        }
        if leaf {
            leaves.insert(id.clone());
        }
        active.insert(id);
    }
    while let Some(id) = removed.pop() {
        if let Some(parents) = reverse.remove(id) {
            removed.extend(parents.into_iter().filter(|parent| active.remove(parent)));
        }
    }
    if !reverse
        .keys()
        .any(|id| active.contains(id) && !leaves.contains(*id))
    {
        return Ok(partial);
    }

    let mut module = build::open_module(program)?;
    module.functions.retain(|id, _| active.contains(id));
    let inlined = inline::step_beside(&module, inline::Options::capped(256), &leaves)?;
    let module = optimize_inlined(inlined.module, true)?;
    for (name, f) in &module.functions {
        if f.frames.len() == 1 {
            continue;
        }
        let (strings, sites) = (data.strings.len(), data.sites.len());
        let slot = entries.len();
        match hosted::Lowering::compile_optimized(
            program, &module, ids, name, slot, false, true, None, data,
        ) {
            Ok(entry) if !entry.calls.is_empty() => {
                partial.insert(name.clone(), slot);
                entries.push(entry);
            }
            _ => {
                data.strings.truncate(strings);
                data.sites.truncate(sites);
            }
        }
    }
    Ok(partial)
}
