//! 兼容运行器的系统顺序。数据阶段已在冻结注册表时排过序，即使没有系统也会检查环。
use crate::link::{Check, Linked, key, topo};
use faux::core::{Domain, Kind};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn schedule(linked: &Linked, stages: Vec<String>) -> Check<(Vec<String>, Vec<String>)> {
    let mut groups = BTreeMap::new();
    for id in &linked.order {
        let decl = &linked.decls[id];
        if decl.kind == Kind::System {
            groups
                .entry(decl.stage.as_ref().map(key))
                .or_insert_with(Vec::new)
                .push((id.clone(), decl.after.iter().map(key).collect()));
        }
    }
    if groups.is_empty() {
        return Ok(Default::default());
    }

    // 组内保留声明先后，跨组的前驱必须在更早的阶段已经执行。
    let mut systems = vec![];
    let mut views = vec![];
    let mut done = BTreeSet::new();
    for stage in std::iter::once(None).chain(stages.into_iter().map(Some)) {
        let Some(group) = groups.remove(&stage) else {
            continue;
        };
        for id in topo(&group, &done)? {
            done.insert(id.clone());
            if linked.domains[&linked.decls[&id].id.pkg] == Domain::View {
                views.push(id);
            } else {
                systems.push(id);
            }
        }
    }
    if !groups.is_empty() {
        return Err("系统阶段缺失".into());
    }
    Ok((systems, views))
}
