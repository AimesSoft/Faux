//! 语法节点号属于定义图。源码删改后重读会重新分配节点号，声明内的位置和
//! 状态实参也会随之移动。按树的结构建立双射，不用代码行、下标或名字猜测。
use super::*;
use ast::NodeId;

pub(super) type Ids = BTreeMap<NodeId, NodeId>;

#[derive(Default)]
struct Pair {
    ids: Ids,
    inverse: Ids,
}

impl Pair {
    fn visit(&mut self, left: &Value, right: &Value) -> Check<()> {
        if left.is_object() && right.is_object() {
            let a = left.as_object().unwrap();
            let b = right.as_object().unwrap();
            if a.keys().eq(b.keys()) {
                for (key, x) in a {
                    let y = &b[key];
                    match key.as_str() {
                        "pos" | "name_pos" | "linear" if x.is_null() == y.is_null() => {}
                        "id" => {
                            let (old, new): (NodeId, NodeId) =
                                serde_json::from_value(json!([x, y])).map_err(|e| e.to_string())?;
                            // 泛型实现与各个方法共享同一组类型节点。
                            if self.ids.insert(old, new).is_some_and(|n| n != new)
                                || self.inverse.insert(new, old).is_some_and(|n| n != old)
                            {
                                return Err("语法节点的对应不唯一".into());
                            }
                        }
                        // 目标号属于另一个声明，由调用方在各文件建立映射后核对。
                        "Node" if x.get("whole").is_some() && x["whole"] == y["whole"] => {}
                        "Position" if x.get("line").is_some() && y.get("line").is_some() => {}
                        _ => self.visit(x, y)?,
                    }
                }
                return Ok(());
            }
        } else if let (Some(a), Some(b)) = (left.as_array(), right.as_array()) {
            if a.len() == b.len() {
                for (x, y) in a.iter().zip(b) {
                    self.visit(x, y)?;
                }
                return Ok(());
            }
        } else if left == right {
            return Ok(());
        }
        Err("源码与候选语法不对应".into())
    }
}

fn tree(file: &ast::File) -> Check<Value> {
    let mut value = serde_json::to_value(file).map_err(|e| e.to_string())?;
    value["nodes"] = Value::Null;
    value["state_args"] = Value::Null;
    Ok(value)
}

pub(super) fn correspondence(old: &ast::File, new: &ast::File) -> Check<Ids> {
    let mut pair = Pair::default();
    pair.visit(&tree(old)?, &tree(new)?)?;
    if old.state_args.len() != new.state_args.len() {
        return Err("状态实参数量与原文不符".into());
    }
    let nodes = state_arguments(pair, old, new)?;
    if old.state_args.keys().any(|id| !nodes.contains_key(id)) {
        return Err("状态实参缺少对应的名字".into());
    }
    Ok(nodes)
}

// 只比较已绑定的目标声明。草稿中的其他声明可以在同批结构化编辑里
// 追加或修订。声明内的类型实参仍须完整对应，包括只在实参中出现的名字。
pub(super) fn declaration_nodes(
    old: &ast::File,
    old_at: usize,
    new: &ast::File,
    new_at: usize,
) -> Check<Ids> {
    let mut pair = Pair::default();
    pair.visit(&json!(old.decls[old_at]), &json!(new.decls[new_at]))?;
    state_arguments(pair, old, new)
}

/// 与 declaration_nodes 相同，对应的是第 at 项用声明形式写下的登记。
pub(super) fn application_nodes(old: &ast::File, new: &ast::File, at: usize) -> Check<Ids> {
    let (_, before) = old.applications.get(at).ok_or("缺少登记")?;
    let (_, after) = new.applications.get(at).ok_or("缺少登记")?;
    let mut pair = Pair::default();
    pair.visit(&json!(before), &json!(after))?;
    state_arguments(pair, old, new)
}

fn state_arguments(mut pair: Pair, old: &ast::File, new: &ast::File) -> Check<Ids> {
    let mut pending = old.state_args.iter().collect::<BTreeMap<_, _>>();
    while !pending.is_empty() {
        let count = pending.len();
        for id in pending.keys().copied().collect::<Vec<_>>() {
            if let Some(other) = pair.ids.get(id) {
                let arg = new.state_args.get(other).ok_or("状态实参绑定不符")?;
                pair.visit(&json!(pending.remove(id).unwrap()), &json!(arg))?;
            }
        }
        if count == pending.len() {
            break;
        }
    }
    for id in new.state_args.keys() {
        if let Some(previous) = pair.inverse.get(id)
            && !old.state_args.contains_key(previous)
        {
            return Err("状态实参绑定不符".into());
        }
    }
    Ok(pair.ids)
}

pub(super) fn equivalent(old: &ast::File, new: &ast::File) -> bool {
    if old.decls.iter().zip(&new.decls).any(|(a, b)| {
        matches!((&a.kind,&b.kind),
        (ast::DeclKind::Patch(x),ast::DeclKind::Patch(y)) if json!(x.site)!=json!(y.site))
    }) {
        return false;
    }
    correspondence(old, new).is_ok()
}

// 选择器取调用、索引等表达式最左侧的源码位置，可能不同于 AST 上的运算符位置。
// 先按重解析的宿主取得实际坐标，再只保留与逻辑节点一一对应的部分。
pub(super) fn physical_positions(parsed: &ast::File, ids: &Ids) -> BTreeMap<NodeId, Pos> {
    let positions = faux::selector_positions(parsed);
    ids.iter()
        .filter_map(|(&logical, physical)| Some((logical, *positions.get(physical)?)))
        .collect()
}

// 顶层登记值的求值函数和声明形式展开的构造式也能被选中，但原文没有这些
// 节点。只有遇到这类绑定时才在两侧执行同一套声明展开，按展开后的树核对。
// 不能把旧号直接加到当前文件尾，也不能只按同名登记猜测目标。
pub(super) fn supplement_generated(
    release: &Release,
    expanded: Option<&faux::resolve::Program>,
    sources: &[Input],
    ids: &mut BTreeMap<String, Ids>,
    positions: &mut [BTreeMap<NodeId, Pos>],
) -> Check<()> {
    let mut missing = BTreeMap::<usize, BTreeSet<NodeId>>::new();
    for &(host, node) in release.position_sites.values() {
        let file = &release.syntax()[host].1;
        if node.0 > file.nodes {
            missing.entry(host).or_default().insert(node);
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    let resolve = |files| {
        faux::resolve_explicit_syntax(files)
            .map(|(program, _)| program)
            .map_err(|errors| errors.join("\n"))
    };
    let logical;
    let expanded = match expanded {
        Some(program) => program,
        None => {
            logical = resolve(release.syntax().to_vec())?;
            &logical
        }
    };
    let parsed = sources
        .iter()
        .map(|input| (input.path.clone(), input.parsed.0.clone()))
        .collect::<Vec<_>>();
    let limits = parsed
        .iter()
        .map(|(_, file)| file.nodes)
        .collect::<Vec<_>>();
    let physical = resolve(parsed)?;
    for (host, selected) in missing {
        let pkg = &release.modules()[host].pkg;
        let before = &expanded.files[host].1;
        let after = &physical.files[host].1;
        let map =
            correspondence(before, after).map_err(|why| format!("{pkg} 的声明展开不符：{why}"))?;
        let located = faux::selector_positions(after);
        let entries = ids
            .get_mut(pkg)
            .ok_or_else(|| format!("缺少模块 {pkg} 的节点记录"))?;
        for old in selected {
            let new = map
                .get(&old)
                .filter(|new| new.0 > limits[host])
                .ok_or_else(|| format!("{pkg} 的生成节点 {} 没有对应原文", old.0))?;
            entries.insert(old, *new);
            if let Some(&pos) = located.get(new) {
                positions[host].insert(old, pos);
            }
        }
    }
    Ok(())
}

// 同一批还修订了补丁正文时，先保留物理地址。用逻辑节点号临时覆盖原文，
// 再改回物理号，会破坏本无需编辑的数字的拼写。
pub(super) fn before_relocation(logical: &ast::File, source: &ast::File) -> ast::File {
    use ast::{DeclKind::Patch, Site};
    let sites = source
        .decls
        .iter()
        .filter_map(|d| match &d.kind {
            Patch(p) => Some((&p.name, &p.site)),
            _ => None,
        })
        .collect::<BTreeMap<_, _>>();
    let mut file = logical.clone();
    for d in &mut file.decls {
        if let Patch(p) = &mut d.kind
            && let Some(&old) = sites.get(&p.name)
        {
            match (old, &mut p.site) {
                (Site::Position(before), Site::Position(now)) => *now = *before,
                (Site::Node { id: before, .. }, Site::Node { id: now, .. }) => *now = *before,
                _ => (),
            }
        }
    }
    file
}

// 补丁本身也可以被选择。一个位置从一位数变成两位数时，同一行后续
// 表达式的列号会移动。只在实际坐标发生变化时继续向引用方传播。
pub(super) fn write_sites(
    release: &Release,
    inputs: &mut [Input],
    ids: &mut BTreeMap<String, Ids>,
    positions: &mut [BTreeMap<NodeId, Pos>],
) -> Check<()> {
    if release.position_sites.is_empty() {
        return Ok(());
    }
    let references = release
        .syntax()
        .iter()
        .enumerate()
        .filter(|(_, (_, file))| {
            file.decls.iter().any(|d| {
                matches!(&d.kind, ast::DeclKind::Patch(p)
            if matches!(p.site, ast::Site::Position(_) | ast::Site::Node { .. }))
            })
        })
        .collect::<Vec<_>>();
    // 每个坐标的十进制宽度最多十位。循环引用若不能稳定，拒绝写回。
    let limit = release.position_sites.len().saturating_mul(10);
    for _ in 0..=limit {
        supplement_generated(release, None, inputs, ids, positions)?;
        let mut moved = vec![];
        for &(at, (_, syntax)) in &references {
            let relocated = relocate(release, syntax, ids, positions)?;
            let file = &mut inputs[at];
            if equivalent(&file.parsed.0, &relocated) {
                continue;
            }
            file.revise(&relocated)?;
            let pkg = &release.modules()[at].pkg;
            let updated = release.selector_positions(at, &file.parsed.0, &ids[pkg]);
            if updated != positions[at] {
                moved.push((at, updated));
            }
        }
        if moved.is_empty() {
            return Ok(());
        }
        for (at, updated) in moved {
            positions[at] = updated;
        }
    }
    Err("补丁相互引用的源码坐标无法稳定，需要明确重绑".into())
}

pub(super) fn relocate(
    release: &Release,
    file: &ast::File,
    ids: &BTreeMap<String, Ids>,
    positions: &[BTreeMap<NodeId, Pos>],
) -> Check<ast::File> {
    let pkg = file.module.join(".");
    let mut out = file.clone();
    for decl in &mut out.decls {
        let ast::DeclKind::Patch(patch) = &mut decl.kind else {
            continue;
        };
        let owner = Id::named(pkg.clone(), patch.name.clone());
        match &mut patch.site {
            ast::Site::Position(pos) => {
                let (host, node) = release
                    .position_sites
                    .get(&owner)
                    .ok_or_else(|| format!("缺少补丁 {} 的位置绑定", key(&owner)))?;
                *pos = *positions
                    .get(*host)
                    .and_then(|sites| sites.get(node))
                    .ok_or_else(|| format!("{} 的目标节点 {} 缺少原文坐标", key(&owner), node.0))?;
            }
            ast::Site::Node { id, .. } => {
                let &(host, _) = release
                    .position_sites
                    .get(&owner)
                    .ok_or_else(|| format!("缺少补丁 {} 的目标", key(&owner)))?;
                let module = &release.modules()[host].pkg;
                *id = *ids.get(module).and_then(|map| map.get(id)).ok_or_else(|| {
                    format!("{} 的目标 {} 节点 {} 无对应原文", key(&owner), module, id.0)
                })?;
            }
            _ => {}
        }
    }
    Ok(out)
}
