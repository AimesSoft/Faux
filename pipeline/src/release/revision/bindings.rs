//! 通配引入的提供者可以变化，即使新旧依赖集合没有交集。
//! 只比较保留下来的语法。修订体使用新节点，重交模块重新解析全部名字。
use super::*;
use faux::resolve::{SymId, Target};

#[derive(Eq, PartialEq, Ord, PartialOrd)]
enum Site {
    Node(ast::NodeId),
    Fresh(String),
    Extension(usize),
    Interface(String),
    Phase(String),
    Order(String, usize),
    Touches(String, usize),
    Bound(String, usize),
}

// 两侧各自追加的声明排在同一个下标上，不能按下标配对。函数和子句按名字，
// 其余声明不会移动，仍按下标。
fn owner(at: usize, decl: &ast::Decl) -> String {
    match &decl.kind {
        DeclKind::Routine(routine) => format!("fn {}", routine.name.join(".")),
        DeclKind::Patch(patch) => format!("patch {}", patch.name),
        _ => at.to_string(),
    }
}

// 独立编制的编辑合并时，同一文件的两处修订可能从同一个号开始。
// 旧节点仍按原号比较，新增节点只在各自修订的语法内按结构配对。
fn fresh(file: &File, limit: u32) -> Check<BTreeMap<ast::NodeId, String>> {
    fn visit(
        file: &File,
        limit: u32,
        value: &Value,
        path: &str,
        ids: &mut BTreeMap<ast::NodeId, String>,
    ) -> Check<()> {
        match value {
            Value::Object(fields) => {
                if let Some(id) = fields.get("id") {
                    let id: ast::NodeId =
                        serde_json::from_value(id.clone()).map_err(|e| e.to_string())?;
                    if id.0 > limit {
                        ids.insert(id, path.to_owned());
                        if let Some(ty) = file.state_args.get(&id) {
                            visit(file, limit, &json!(ty), &format!("{path}/state"), ids)?;
                        }
                    }
                }
                for (key, item) in fields {
                    if key != "Node" || item.get("whole").is_none() {
                        visit(file, limit, item, &format!("{path}/{key}"), ids)?;
                    }
                }
            }
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    visit(file, limit, item, &format!("{path}/{index}"), ids)?;
                }
            }
            _ => (),
        }
        Ok(())
    }
    let mut ids = BTreeMap::new();
    for (at, decl) in file.decls.iter().enumerate() {
        visit(file, limit, &json!(decl), &owner(at, decl), &mut ids)?;
    }
    visit(file, limit, &json!(file.applications), "登记", &mut ids)?;
    Ok(ids)
}

fn bindings(
    release: &Release,
    removed: &BTreeSet<String>,
    shared: &BTreeMap<&str, u32>,
) -> Check<BTreeMap<(String, Site), String>> {
    let (_, resolved) = faux::resolve_explicit_syntax(release.syntax().to_vec())
        .map_err(|errors| errors.join("\n"))?;
    let mut result = BTreeMap::new();
    let mut fresh_sites = BTreeMap::new();
    for (index, (_, file)) in release.syntax().iter().enumerate() {
        let pkg = release.modules()[index].pkg.as_str();
        if let Some(&limit) = shared.get(pkg)
            && file.nodes > limit
            && !removed.contains(pkg)
        {
            fresh_sites.insert(index, fresh(file, limit)?);
        }
    }
    let symbol = |id: SymId| &resolved.symbols[id.0];
    let target = |id| {
        let sym = symbol(id);
        format!("{}::{}", sym.module, sym.name)
    };
    let mut record = |file: usize, site, name| {
        let pkg = &release.modules()[file].pkg;
        if !removed.contains(pkg) {
            result.insert((pkg.clone(), site), name);
        }
    };
    for (&(file, node), reference) in &resolved.refs {
        // 展开产生的临时号随文件长度变化。表单和登记另按声明来源核对。
        if node.0 > release.syntax()[file].1.nodes {
            continue;
        }
        let name = match reference {
            Target::Sym(id) | Target::Method(id) | Target::Variant(id, _)
            | Target::Associated(id, _) | Target::ImplSelf(id) | Target::ImplAssociated(id)
            // 登记的出现和消失合法，表的绑定须保持。
            | Target::Entry(id, _) | Target::MissingEntry(id) => target(*id),
            Target::Intrinsic => "内建原语".into(),
            Target::Module(name) => name.clone(),
            _ => continue,
        };
        let site = fresh_sites
            .get_mut(&file)
            .and_then(|ids| ids.remove(&node))
            .map_or(Site::Node(node), Site::Fresh);
        record(file, site, name);
    }
    // 这些声明的目标不占用语法节点。保留模块内的声明顺序和声明头不会因
    // 单独修订体而变化。追加子句也不会插到已有声明之前。
    for (&(file, decl), &id) in &resolved.extends {
        record(file, Site::Extension(decl), target(id));
    }
    for (&owner, &(id, _)) in &resolved.impls {
        let sym = symbol(owner);
        record(sym.file, Site::Interface(sym.name.clone()), target(id));
    }
    for (&owner, &id) in &resolved.phases {
        let sym = symbol(owner);
        record(sym.file, Site::Phase(sym.name.clone()), target(id));
    }
    for &(owner, index, id) in &resolved.order_targets {
        let sym = symbol(owner);
        record(sym.file, Site::Order(sym.name.clone(), index), target(id));
    }
    for (owner, roots) in resolved.declared_touches() {
        let sym = symbol(owner);
        for (index, &id) in roots.iter().enumerate() {
            record(sym.file, Site::Touches(sym.name.clone(), index), target(id));
        }
    }
    // 坐标只在一份语法内有效。换回它所属的声明后才能与另一版比较。
    for (index, (_, file)) in release.syntax().iter().enumerate() {
        for (at, decl) in file.decls.iter().enumerate() {
            let pos = match &decl.kind {
                DeclKind::Routine(routine) if routine.implementation.is_none() => routine.name_pos,
                DeclKind::State { .. } | DeclKind::Impl { .. } => decl.pos,
                _ => continue,
            };
            let bounds = resolved.bounds.get(&(index, pos)).into_iter().flatten();
            for (n, &(_, id)) in bounds.enumerate() {
                record(index, Site::Bound(owner(at, decl), n), target(id));
            }
        }
    }
    Ok(result)
}

impl Release {
    pub(in crate::release) fn check_lexical_bindings(
        &self,
        after: &Release,
        removed: &BTreeSet<String>,
        parent: Option<&Release>,
    ) -> Check<()> {
        // 即使包集合没有变化，给已有包追加子句也能改变通配引入的解析结果。
        if removed.is_empty()
            && self.modules().len() == after.modules().len()
            && self
                .syntax()
                .iter()
                .zip(after.syntax())
                .all(|((_, a), (_, b))| a.module == b.module && a.decls.len() == b.decls.len())
        {
            return Ok(());
        }
        let shared = parent
            .into_iter()
            .flat_map(|r| r.modules().iter().zip(r.syntax()))
            .map(|(m, (_, file))| (m.pkg.as_str(), file.nodes))
            .collect();
        let current = bindings(after, removed, &shared)?;
        for (site, old) in bindings(self, removed, &shared)? {
            if let Some(new) = current.get(&site) {
                // 仅在声明中用到的名字（如未实际写入的 touches 根）未必出现在
                // 产物的运行依赖中。重交的同名提供者也需要重新确认。
                if new == &old {
                    if let Some((pkg, _)) = old.split_once("::")
                        && removed.contains(pkg)
                    {
                        return Err(format!("{} 仍依赖已撤销的 {pkg}，请重新确认 {old}", site.0));
                    }
                    continue;
                }
                let (module, location) = site;
                let location = match location {
                    Site::Node(id) => format!("节点 {}", id.0),
                    Site::Fresh(path) => format!("修订位置 {path}"),
                    Site::Extension(decl) => format!("扩展声明 {}", decl + 1),
                    Site::Interface(name) => format!("实现 {name}"),
                    Site::Phase(name) => format!("{name} 所属阶段"),
                    Site::Order(name, n) => format!("{name} 第 {} 条先后约束", n + 1),
                    Site::Touches(name, n) => format!("{name} 第 {} 个 touches 目标", n + 1),
                    Site::Bound(name, n) => format!("声明 {name} 第 {} 个类型约束", n + 1),
                };
                return Err(format!(
                    "{module} 的{location} 绑定从 {old} 变为 {new}，请明确修订引用或重交模块"
                ));
            }
        }
        Ok(())
    }
}
