//! 标准运行器对库声明的降级。这里识别的是注册表和接口的完整身份，不是声明关键字。
use crate::{ast::*, resolve::{as_path, Program, Resolution, Target}};

mod bindings;
mod access;
pub(crate) use access::{Access, call_access};
pub(crate) use bindings::Bindings;
pub use bindings::column_role;

pub fn query(name: &str) -> Option<usize> {
    let count = name.strip_prefix("query")?;
    if count.starts_with('0') { return None; }
    count.parse().ok()
}

// 外部游标及列操作以类型为参数，执行形用一组带读写方式的列描述。
pub fn column_method(callee: &Expr) -> bool {
    matches!(&callee.kind, ExprKind::Field { name, .. } if matches!(name.as_str(), "remove" | "has"))
}

pub fn column_args(callee: &Expr) -> bool {
    column_method(callee) || matches!(&callee.kind, ExprKind::Name(name) | ExprKind::Field { name, .. }
        if query(name).is_some() || matches!(name.as_str(), "events" | "inputs"))
}

pub fn arguments(call: &Expr) -> &[Arg] {
    let ExprKind::Call { callee, args, const_args } = &call.kind else { unreachable!() };
    if column_args(callee) {
        if !args.is_empty() { return &[]; }
        const_args.as_deref().unwrap_or_default()
    } else {
        args
    }
}

pub fn imports(files: &mut Vec<(String, File)>) -> Result<(), Vec<String>> {
    let supplied = |path: &[String]| files.iter().any(|(_, f)| f.module == path);
    let game = !files.iter().any(|(_, f)| f.module == ["std", "game"]) && files.iter().any(|(_, f)| f.uses.iter()
        .any(|u| crate::library::standard_module(u, supplied) == Some("game")));
    if !game && !files.iter().any(|(_, f)| crate::library::needs_index_prelude(f)) { return Ok(()); }
    for name in ["core", "game"] {
        if name == "game" && !game { continue; }
        let module = format!("std.{name}");
        if files.iter().any(|(_, f)| f.module.join(".") == module) { continue; }
        let text = crate::library::source(name).ok_or_else(|| vec![format!("请显式提供模块 {module}")])?;
        let source = crate::SourceFile { path: module.clone(), text: text.into(), is_mod: false };
        let (_, mut file) = crate::parse_sources(&[source])?.pop().unwrap();
        file.implicit = true;
        if module == "std.core" {
            file.decls.retain(|d| matches!(d.kind, DeclKind::Interface { .. }));
        }
        files.push((module, file));
    }
    Ok(())
}

// 同一个调度协议要能从未降级的语法和已发布的类型图两端识别。
enum Slot<'a> { Order(&'a str), Phase, Run }

fn schema(registry: &str, entry: &str, fields: usize, has: impl Fn(&str, Slot<'_>) -> bool) -> bool {
    // 调度降级会消耗整条登记，不能丢弃框架自己声明的字段。
    match (registry, entry, fields) {
        ("Phases", "Phase", 2) => (),
        ("Systems", "System", 4) if has("run", Slot::Run) && has("phase", Slot::Phase) => (),
        _ => return false,
    }
    has("after", Slot::Order(registry)) && has("before", Slot::Order(registry))
}

fn registry_id(file: &File, ty: &Type, name: &str) -> bool {
    matches!(ty, Type::Named { path, args, .. } if path == &["Id"] &&
        matches!(args.as_slice(), [Type::Named { path, .. }]
            if path == &[name] && bindings::local_name(file, name) || path == &["std", "game", name]))
}

// 只提供阶段表的旧库仍可单独约束阶段。若同时声明系统表，必须整体验证，
// 否则会提前消耗普通回调仍需读取的阶段登记。
fn scheduler_tables<T>(lookup: impl Fn(&str) -> Option<T>, valid: impl Fn(&T) -> bool) -> Vec<T> {
    let Some(phases) = lookup("Phases").filter(&valid) else { return vec![] };
    match lookup("Systems") {
        None => vec![phases],
        Some(systems) if valid(&systems) => vec![phases, systems],
        Some(_) => vec![],
    }
}

fn source_tables(file: &File) -> Vec<usize> {
    if file.module != ["std", "game"] { return vec![]; }
    scheduler_tables(
        |key| file.decls.iter().position(|decl|
            matches!(&decl.kind, DeclKind::Registry { name, .. } if name == key)),
        |&index| source_table(file, index),
    )
}

pub fn scheduler_registry(file: &File, index: usize) -> bool {
    source_tables(file).contains(&index)
}

fn source_table(file: &File, index: usize) -> bool {
    let DeclKind::Registry { name, entry: Type::Named { path, .. } } = &file.decls[index].kind else { return false };
    let Some((entry, module)) = path.split_last() else { return false };
    if !module.is_empty() && module != file.module { return false; }
    if module.is_empty() && !bindings::local_name(file, entry) { return false; }
    let Some(fields) = file.decls.iter().find_map(|decl| match &decl.kind {
        DeclKind::Record { name, fields, flavor: Record::Struct } if name == entry => Some(fields),
        _ => None,
    }) else { return false };
    schema(name, entry, fields.len(), |key, slot| fields.iter().any(|field| field.name == key && match slot {
        Slot::Order(registry) => matches!(&field.ty, Type::Array(ty) if registry_id(file, ty, registry)),
        Slot::Phase => registry_id(file, &field.ty, "Phases"),
        Slot::Run => matches!(&field.ty, Type::Function { params, sim: true, result, escaping: false }
            if params.is_empty() && matches!(result.as_ref(), Type::Tuple(items) if items.is_empty())),
    }))
}

/// 系统的阶段编号也必须指向调度器自己的表。
pub fn scheduled_registries<'a>(
    lookup: impl Fn(&crate::core::Id) -> Option<&'a crate::core::Decl>,
) -> Vec<&'a crate::core::Id> {
    use crate::core::{Id, Kind, Ty};
    scheduler_tables(
        |name| lookup(&Id::named("std.game".into(), name.into())).filter(|decl| decl.kind == Kind::Registry),
        |table| matches!(&table.api.result, Ty::Named { id }
            if lookup(id).is_some_and(|entry| scheduled_registry(table, entry))),
    ).into_iter().map(|table| &table.id).collect()
}

/// 已发布的表仅在条目类型满足运行器的调度协议时被折叠，普通同名表仍可读写和导出。
pub fn scheduled_registry(table: &crate::core::Decl, entry: &crate::core::Decl) -> bool {
    use crate::core::{Kind, Ty};
    if table.kind != Kind::Registry || entry.kind != Kind::Record ||
        !crate::library::scheduler_registry(&table.id.pkg, &table.id.name) || entry.id.pkg != table.id.pkg ||
        !matches!(&table.api.result, Ty::Named { id } if id == &entry.id) { return false; }
    let is_id = |ty: &Ty, registry: &str| matches!(ty, Ty::App { head, arg }
        if matches!(head.as_ref(), Ty::Prim { name } if name == "Id")
        && matches!(arg.as_ref(), Ty::Named { id } if id.pkg == table.id.pkg && id.name == registry));
    schema(&table.id.name, &entry.id.name, entry.members.len(), |key, slot| entry.members.iter().any(|field| field.name == key && match slot {
        Slot::Order(registry) => matches!(&field.ty, Ty::App { head, arg }
            if matches!(head.as_ref(), Ty::Prim { name } if name == "array") && is_id(arg, registry)),
        Slot::Phase => is_id(&field.ty, "Phases"),
        Slot::Run => matches!(&field.ty, Ty::Fn(f) if f.params.is_empty() && f.effects.read && f.effects.write &&
            !f.effects.suspend && f.permits_external() && !f.escaping &&
            matches!(f.result.as_ref(), Ty::Prim { name } if name == "unit")),
    }))
}

// 注册表中的函数仍是原来的声明，调度信息单独交给已有的段排序器。
pub fn registrations(program: &mut Program) -> Result<(), Vec<String>> {
    let Some((game, (_, library))) = program.files.iter().enumerate()
        .find(|(_, (_, file))| file.module == ["std", "game"]) else { return Ok(()) };
    let tables = source_tables(library);
    if tables.is_empty() { return Ok(()); }
    let lookup = crate::resolve::top_level(program);
    let mut entries = vec![];
    for (owner, (source, file)) in program.files.iter().enumerate() {
        for i in (0..file.decls.len()).rev() {
            let DeclKind::Define(d) = &file.decls[i].kind else { continue };
            let Some(mut path) = as_path(&d.target) else { continue };
            let Some(name) = path.pop() else { continue };
            let Some((module, index)) = lookup(owner, &path) else { continue };
            if module != game || !tables.contains(&index) { continue; }
            let DeclKind::Registry { name: registry, entry: Type::Named { path: expected, .. } } =
                &library.decls[index].kind else { unreachable!() };
            if let ExprKind::Record { ty, .. } = &d.value.kind
                && lookup(owner, ty) != lookup(game, expected)
            {
                let pos = file.decls[i].pos;
                return Err(vec![format!("{source}:{}:{}: 条目应为 {}", pos.line, pos.col, expected.join("."))]);
            }
            let entry = |value: &Expr, expected: &str| -> Result<Path, String> {
                let mut path = as_path(value).ok_or("需要条目编号")?;
                if path.len() == 1 { return Ok(path); }
                let key = path.pop().unwrap();
                if let Some((module, index)) = lookup(owner, &path) {
                    if module == game && tables.contains(&index)
                        && matches!(&library.decls[index].kind, DeclKind::Registry { name, .. } if name == expected)
                    {
                        return Ok(vec![key]);
                    }
                    return Err(format!("条目需要来自 std.game.{expected}"));
                }
                // 允许跨模块的先后约束，如 `after other.start`，留给排序器解析。
                path.push(key);
                Ok(path)
            };
            let pos = file.decls[i].pos;
            let error = |reason: String| vec![format!("{source}:{}:{}: {reason}", pos.line, pos.col)];
            let (phase, order) = registration(d, registry, &name, entry).map_err(error)?;
            let routine = if phase.is_some() {
                let routine = lookup(owner, &vec![name.clone()]).filter(|(module, index)| *module == owner &&
                    matches!(file.decls[*index].kind, DeclKind::Routine(_)));
                Some(routine.ok_or_else(|| error("找不到同名入口函数".into()))?.1)
            } else { None };
            entries.push((owner, i, name, routine, phase, order));
        }
    }
    drop(lookup);
    // 先设置所有函数，再倒序删除登记，保持预解析得到的声明编号有效。
    let mut consumed = vec![];
    for (owner, i, name, routine, phase, order) in entries {
        let (source, file) = &mut program.files[owner];
        if let Some(index) = routine {
            let pos = file.decls[i].pos;
            let error = |reason: &str| vec![format!("{source}:{}:{}: {reason}", pos.line, pos.col)];
            let DeclKind::Routine(routine) = &mut file.decls[index].kind else { unreachable!() };
            if routine.phase.is_some() { return Err(error("入口重复登记")); }
            if routine.flavor != RoutineKind::Fn || routine.body.is_none()
                || !routine.generics.is_empty() || !routine.const_generics.is_empty()
                || !routine.params.is_empty() || routine.result.is_some()
            {
                return Err(error("入口应当是有函数体、无参数、无返回值的非泛型普通函数"));
            }
            routine.flavor = RoutineKind::System;
            routine.phase = phase;
            routine.order = order;
            consumed.push((owner, i));
        } else {
            file.decls[i].kind = DeclKind::Phase { name, order };
        }
    }
    for (owner, i) in consumed { program.files[owner].1.decls.remove(i); }
    Ok(())
}

fn registration(define: &Define, registry: &str, name: &str,
    entry: impl Fn(&Expr, &str) -> Result<Path, String>) -> Result<(Option<Name>, Vec<Order>), String>
{
    let phases = registry == "Phases";
    let ExprKind::Record { fields, .. } = &define.value.kind else { return Err("条目需要记录字面量".into()) };
    let mut phase = None;
    let mut order = vec![];
    let mut seen = std::collections::HashSet::new();
    for (field, value) in fields {
        if !seen.insert(field.as_str()) { return Err(format!("条目字段重复：{field}")); }
        match (field.as_str(), &value.kind) {
            ("before" | "after", ExprKind::Array(items)) => {
                for item in items {
                    let target = entry(item, registry)?;
                    order.push(Order { after: field == "after", optional: false, target });
                }
            }
            ("phase", _) if !phases => {
                let mut target = entry(value, "Phases")?;
                if target.len() != 1 { return Err("条目需要来自 std.game.Phases".into()); }
                phase = target.pop();
            }
            ("run", ExprKind::Name(target)) if !phases && target == name => (),
            _ => return Err(format!("注册表字段 `{field}` 不符合运行器的要求")),
        }
    }
    if !phases {
        if !seen.contains("run") { return Err("条目缺少入口函数".into()); }
        if phase.is_none() { return Err("条目缺少阶段".into()); }
    }
    Ok((phase, order))
}

pub fn columns(program: &mut Program, res: &Resolution) -> Result<(), Vec<String>> {
    for (&id, (iface, _)) in &res.impls {
        let symbol = &res.symbols[id.0];
        let interface = &res.symbols[iface.0];
        let Some(role) = res.runner.columns.get(iface) else { continue };
        let (path, file) = &program.files[symbol.file];
        let decl = &file.decls[symbol.decl];
        let bad = || vec![format!("{path}:{}:{}: 运行器需要普通记录实现 {}", decl.pos.line, decl.pos.col, interface.name)];
        let DeclKind::Impl { for_type: Type::Named { id, .. }, .. } = &decl.kind else { return Err(bad()); };
        let Some(Target::Sym(record)) = res.refs.get(&(symbol.file, *id)) else { return Err(bad()); };
        let target = &res.symbols[record.0];
        let message = bad();
        let DeclKind::Record { flavor, .. } = &mut program.files[target.file].1.decls[target.decl].kind else { return Err(message); };
        if *flavor != Record::Struct { return Err(message); }
        *flavor = role.clone();
    }
    Ok(())
}
