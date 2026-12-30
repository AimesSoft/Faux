//! 先排补丁声明，再展开各自的通知。旧模组没有声明表，沿用平铺通知的 after。
use super::*;

/// 格式 1 在每条通知体内保存同一个 when 的执行副本。按已检查的声明分组
/// 共享条件上的修改，不能按名字后缀猜测无分组旧模块里的两个声明有关。
pub(super) fn guard_owners(artifacts: &[Artifact], patches: &[Patch]) -> Check<BTreeMap<Id, Id>> {
    let mut owners = BTreeMap::new();
    for module in artifacts {
        let mut pending = module.patches.as_slice();
        for group in &module.patch_groups {
            let (members, rest) = pending.split_at(group.count);
            pending = rest;
            let [first, peers @ ..] = members else {
                continue;
            };
            if peers.is_empty() || first.when.is_none() {
                continue;
            }
            let guard = guard_nodes(first)?;
            let targets = patches
                .iter()
                .filter(|p| p.target.decl == first.id && guard.contains(p.target.key.as_str()))
                .collect::<Vec<_>>();
            for peer in peers {
                let local = guard_nodes(peer)?;
                if patches
                    .iter()
                    .any(|p| p.target.decl == peer.id && local.contains(p.target.key.as_str()))
                {
                    return Err(format!("共享条件的修改应指向 {}", key(&first.id)));
                }
                if targets.is_empty() {
                    continue;
                }
                let canonical = first.body.as_ref().ok_or("共享条件缺类型图")?;
                let copy = peer.body.as_ref().ok_or("共享条件缺副本")?;
                for p in &targets {
                    let selected = &p.target.key;
                    if !local.contains(selected.as_str()) {
                        return Err("共享条件缺少目标位置".into());
                    }
                    let a = crate::stage::node(&canonical.nodes, selected)?;
                    let b = crate::stage::node(&copy.nodes, selected)?;
                    if a.op != b.op || a.ty != b.ty || a.access != b.access || a.tick != b.tick {
                        return Err("共享条件的目标位置不一致".into());
                    }
                }
                owners.insert(peer.id.clone(), first.id.clone());
            }
        }
    }
    Ok(owners)
}

pub(super) fn ordered(artifacts: &[Artifact], mut patches: Names<Patch>) -> Check<Vec<Patch>> {
    let installed = artifacts.iter().map(|a| &a.pkg).collect::<BTreeSet<_>>();
    let mut declarations = vec![];
    let mut members = BTreeMap::new();
    let mut edges = Vec::new();
    for art in artifacts {
        if art.patch_groups.is_empty() {
            for patch in &art.patches {
                let name = key(&patch.id);
                declarations.push((
                    name.clone(),
                    patch.after.iter().map(key).collect::<Vec<_>>(),
                ));
                members.insert(name.clone(), vec![name]);
            }
            continue;
        }
        let mut pending = art.patches.as_slice();
        for group in &art.patch_groups {
            let name = key(&group.id);
            if group.id.pkg != art.pkg || members.contains_key(&name) || group.count > pending.len()
            {
                return Err(format!("补丁分组不合法：{name}"));
            }
            let (advice, rest) = pending.split_at(group.count);
            pending = rest;
            let mut body = vec![];
            for (i, patch) in advice.iter().enumerate() {
                let mut expected = group.id.clone();
                if i != 0 {
                    expected.name = format!("{}@{}", expected.name, i + 1);
                }
                if patch.id != expected
                    || patch.target != advice[0].target
                    || patch.after != advice[0].after
                {
                    return Err(format!("补丁分组与通知不符：{name}"));
                }
                body.push(key(&patch.id));
            }
            for constraint in &group.order {
                if constraint.optional && !installed.contains(&constraint.target.pkg) {
                    continue;
                }
                let other = key(&constraint.target);
                edges.push(if constraint.after {
                    (other, name.clone())
                } else {
                    (name.clone(), other)
                });
            }
            declarations.push((name.clone(), vec![]));
            members.insert(name, body);
        }
        if !pending.is_empty() {
            return Err(format!("{} 的补丁分组缺少通知", art.pkg));
        }
    }
    let indices = declarations
        .iter()
        .enumerate()
        .map(|(i, (id, _))| (id.clone(), i))
        .collect::<BTreeMap<_, _>>();
    for (from, to) in edges {
        let Some(&index) = indices.get(&to) else {
            return Err(format!("补丁顺序目标缺失：{from} → {to}"));
        };
        if !indices.contains_key(&from) {
            return Err(format!("补丁顺序前驱缺失：{from} → {to}"));
        }
        declarations[index].1.push(from);
    }
    let mut result = Vec::with_capacity(patches.len());
    for id in topo(&declarations, &BTreeSet::new())? {
        for child in &members[&id] {
            result.push(
                patches
                    .remove(child)
                    .ok_or_else(|| format!("补丁通知缺失：{child}"))?,
            );
        }
    }
    Ok(result)
}
