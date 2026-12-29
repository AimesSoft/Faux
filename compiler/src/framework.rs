//! 标准运行器对库声明的降级。这里识别的是注册表和接口的完整身份，不是声明关键字。
use crate::{ast::*, lexer, parser, resolve::{as_path, Program, Resolution, Symbol, Target}};

pub fn column_role(symbol: &Symbol) -> Option<Record> {
    match (symbol.module.as_str(), symbol.name.as_str()) {
        ("std.game", "Component") => Some(Record::Component),
        ("std.game", "Event") => Some(Record::Event),
        _ => None,
    }
}

pub fn component_store(symbol: &Symbol) -> bool {
    symbol.module == "std.game" && symbol.name == "components"
}

pub fn runner_primitive(symbol: &Symbol) -> bool {
    match (symbol.module.as_str(), symbol.name.as_str()) {
        ("std.game", "Entity" | "spawn" | "destroy" | "emit" | "events" | "inputs" | "pairs")
        | ("std.shell", "snapshot") => true,
        ("std.game", name) => query(name).is_some(),
        _ => false,
    }
}

pub fn query(name: &str) -> Option<usize> {
    name.strip_prefix("query")?.parse().ok()
}

// 外部游标及列操作以类型为参数，执行形用一组带读写方式的列描述。
pub fn column_args(callee: &Expr) -> bool {
    match &callee.kind {
        ExprKind::Name(name) => query(name).is_some() || matches!(name.as_str(), "events" | "inputs"),
        ExprKind::Field { name, .. } => matches!(name.as_str(), "remove" | "has"),
        _ => false,
    }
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
    if !files.iter().any(|(_, f)| f.module == ["std", "game"] ||
        f.uses.iter().any(|u| crate::library::standard_module(u, supplied) == Some("game"))) { return Ok(()); }
    for name in ["core", "game"] {
        let module = format!("std.{name}");
        if files.iter().any(|(_, f)| f.module.join(".") == module) { continue; }
        let text = crate::library::source(name).ok_or_else(|| vec![format!("请显式提供模块 {module}")])?;
        let tokens = lexer::lex(text).map_err(|e| vec![format!("{module}: {}", e.message)])?;
        let mut file = parser::parse(tokens).map_err(|e| vec![format!("{module}:{}: {}", e.pos.line, e.message)])?;
        file.implicit = true;
        if module == "std.core" {
            file.decls.retain(|d| matches!(d.kind, DeclKind::Interface { .. }));
        }
        files.push((module, file));
    }
    Ok(())
}

// 注册表中的函数仍是原来的声明，调度信息单独交给已有的段排序器。
pub fn registrations(files: &mut [(String, File)]) -> Result<(), Vec<String>> {
    for (source, file) in files {
        for i in (0..file.decls.len()).rev() {
            let DeclKind::Define(d) = &file.decls[i].kind else { continue };
            let Some(mut path) = as_path(&d.target) else { continue };
            let Some(name) = path.pop() else { continue };
            let Some(registry) = path.last() else { continue };
            if !matches!(registry.as_str(), "Phases" | "Systems") { continue; }
            let full = vec!["std".into(), "game".into(), registry.clone()];
            if path != full && !(path.len() == 1 && crate::forms::visible(file, &full)
                && !file.decls.iter().any(|d| matches!(&d.kind, DeclKind::Registry { name, .. } if name == registry))) {
                continue;
            }
            let pos = file.decls[i].pos;
            registration(file, i, &full, name).map_err(|e| vec![format!("{source}:{}:{}: {e}", pos.line, pos.col)])?;
        }
    }
    Ok(())
}

fn registration(file: &mut File, i: usize, registry: &[Name], name: Name) -> Result<(), String> {
    let phases = registry.last().unwrap() == "Phases";
    let DeclKind::Define(define) = &file.decls[i].kind else { unreachable!() };
    let ExprKind::Record { ty, fields } = &define.value.kind else { return Err("条目需要记录字面量".into()) };
    let record = if phases { "Phase" } else { "System" };
    if ty != &[record] && ty != &["std", "game", record] { return Err(format!("条目应为 {record}")); }
    let mut phase = None;
    let mut order = vec![];
    let mut seen = std::collections::HashSet::new();
    for (field, value) in fields {
        if !seen.insert(field.as_str()) { return Err(format!("条目字段重复：{field}")); }
        match (field.as_str(), &value.kind) {
            ("before" | "after", ExprKind::Array(items)) => {
                for item in items {
                    let mut path = as_path(item).ok_or("先后约束应当是条目编号")?;
                    if path.starts_with(registry) { path.drain(..registry.len()); }
                    else if path.first() == registry.last() { path.remove(0); }
                    if path.is_empty() { return Err("先后约束缺少条目名".into()); }
                    order.push(Order { after: field == "after", optional: false, target: path });
                }
            }
            ("phase", _) if !phases => phase = as_path(value).and_then(|mut p| p.pop()),
            ("run", ExprKind::Name(target)) if !phases && target == &name => (),
            _ => return Err(format!("注册表字段 `{field}` 不符合运行器的要求")),
        }
    }
    if phases {
        file.decls[i].kind = DeclKind::Phase { name, order };
    } else {
        if !seen.contains("run") { return Err("条目缺少入口函数".into()); }
        let routine = file.decls.iter_mut().find_map(|decl| match &mut decl.kind {
            DeclKind::Routine(routine) if routine.name == [name.as_str()] => Some(routine),
            _ => None,
        }).ok_or("找不到同名入口函数")?;
        if routine.phase.is_some() { return Err("入口重复登记".into()); }
        if !routine.params.is_empty() || routine.result.is_some() { return Err("入口应当是无参数、无返回值的函数".into()); }
        routine.flavor = RoutineKind::System;
        routine.phase = Some(phase.ok_or("条目缺少阶段")?);
        routine.order = order;
        file.decls.remove(i);
    }
    Ok(())
}

pub fn columns(program: &mut Program, res: &Resolution) -> Result<(), Vec<String>> {
    for (&id, (iface, _)) in &res.impls {
        let symbol = &res.symbols[id.0];
        let interface = &res.symbols[iface.0];
        let Some(role) = column_role(interface) else { continue };
        let (path, file) = &program.files[symbol.file];
        let decl = &file.decls[symbol.decl];
        let bad = || vec![format!("{path}:{}:{}: 运行器需要普通记录实现 {}", decl.pos.line, decl.pos.col, interface.name)];
        let DeclKind::Impl { for_type: Type::Named { id, .. }, .. } = &decl.kind else { return Err(bad()); };
        let Some(Target::Sym(record)) = res.refs.get(&(symbol.file, *id)) else { return Err(bad()); };
        let target = &res.symbols[record.0];
        let message = bad();
        let DeclKind::Record { flavor, .. } = &mut program.files[target.file].1.decls[target.decl].kind else { return Err(message); };
        if *flavor != Record::Struct { return Err(message); }
        *flavor = role;
    }
    Ok(())
}
