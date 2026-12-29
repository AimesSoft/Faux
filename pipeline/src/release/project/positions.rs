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
    // 一个实参的类型中还可能有带实参的名字。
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
            return Err("状态实参缺少对应的名字".into());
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
                let (_, target) = release
                    .selectors()
                    .find(|(p, _)| **p == owner)
                    .ok_or_else(|| format!("缺少补丁 {} 的目标", key(&owner)))?;
                let fields = release.fields();
                let module = fields
                    .get(&key(&target.decl))
                    .map(|field| &release.modules()[field.package].pkg)
                    .unwrap_or(&target.decl.pkg);
                *id = *ids.get(module).and_then(|map| map.get(id)).ok_or_else(|| {
                    format!("{} 的目标 {} 节点 {} 无对应原文", key(&owner), module, id.0)
                })?;
            }
            _ => {}
        }
    }
    Ok(out)
}
