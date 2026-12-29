//! 声明形式只展开到普通的函数和登记，所有名字仍交给名字解析器。
use crate::{ast::*, lexer::Pos, resolve::as_path};
use std::collections::{HashMap, HashSet};

struct Schema {
    registry: Path,
    record: Path,
    fields: Vec<FieldSpec>,
}

struct FieldSpec {
    keyword: Name,
    name: Name,
    list: bool,
    registry: Option<Path>,
}

pub(crate) fn visible(file: &File, path: &[Name]) -> bool {
    let (name, module) = path.split_last().unwrap();
    module == file.module || file.uses.iter().any(|u| match &u.names {
        Imported::Itself => u.path == path,
        Imported::All => u.path == module,
        Imported::Some(names) => u.path == module && names.contains(name),
    })
}

fn full(module: &[Name], name: &str) -> Path {
    let mut path = module.to_vec();
    path.push(name.into());
    path
}

fn qualify(file: &File, path: &Path) -> Path {
    if path.len() == 1 { full(&file.module, &path[0]) } else { path.clone() }
}

fn schema(file: &File, form: &Form) -> Result<Schema, String> {
    let registry = qualify(file, &form.registry);
    let record = file.decls.iter().find_map(|d| match &d.kind {
        DeclKind::Registry { name, entry: Type::Named { path, .. } }
            if full(&file.module, name) == registry => Some(qualify(file, path)),
        _ => None,
    }).ok_or("声明形式的目标必须是记录注册表")?;
    let members = file.decls.iter().find_map(|d| match &d.kind {
        DeclKind::Record { name, fields, .. } if full(&file.module, name) == record => Some(fields),
        _ => None,
    }).ok_or("找不到注册表条目类型")?;
    let mut fields = Vec::<FieldSpec>::new();
    for (keyword, name) in &form.fields {
        if fields.iter().any(|f| f.keyword == *keyword || f.name == *name) {
            return Err(format!("声明形式的子句或字段重复：{keyword}"));
        }
        let field = members.iter().find(|f| f.name == *name).ok_or_else(|| format!("条目没有字段 `{name}`"))?;
        if keyword == "body" && !matches!(field.ty, Type::Function { .. }) {
            return Err("接收块的字段必须是函数类型".into());
        }
        let (list, ty) = match &field.ty { Type::Array(t) => (true, &**t), ty => (false, ty) };
        let registry = match ty {
            Type::Named { path, args, .. } if path == &["Id"] => match args.as_slice() {
                [Type::Named { path, .. }] => Some(qualify(file, path)),
                _ => return Err("编号缺注册表".into()),
            },
            _ => None,
        };
        fields.push(FieldSpec { keyword: keyword.clone(), name: name.clone(), list, registry });
    }
    Ok(Schema { registry, record, fields })
}

fn node(nodes: &mut u32, pos: Pos, kind: ExprKind) -> Result<Expr, String> {
    *nodes = nodes.checked_add(1).ok_or("节点号耗尽")?;
    Ok(Expr { pos, id: NodeId(*nodes), kind })
}

fn path_expr(nodes: &mut u32, pos: Pos, path: &[Name]) -> Result<Expr, String> {
    let mut expr = node(nodes, pos, ExprKind::Name(path[0].clone()))?;
    for name in &path[1..] {
        expr = node(nodes, pos, ExprKind::Field { base: Box::new(expr), name: name.clone() })?;
    }
    Ok(expr)
}

fn apply(nodes: &mut u32, schema: &Schema, mut app: Application, entries: &HashSet<Path>) -> Result<Vec<Decl>, String> {
    let pos = app.pos;
    let decl = |kind| Decl { pos, was: None, private: false, external: false, kind };
    let name = &app.routine.name[0];
    let mut fields = vec![];
    let has_body = schema.fields.iter().any(|f| f.keyword == "body");
    if has_body != app.routine.body.is_some() || !has_body && !app.routine.params.is_empty() {
        return Err("块或参数表与声明形式不符".into());
    }
    for spec in &schema.fields {
        let mut values = vec![];
        if spec.keyword == "body" {
            values.push(node(nodes, pos, ExprKind::Name(name.clone()))?);
        } else {
            for (_, args) in app.clauses.iter_mut().filter(|(k, _)| k == &spec.keyword) {
                for (optional, mut arg) in args.drain(..) {
                    if optional && (!spec.list || spec.registry.is_none()) {
                        return Err("optional 需要注册表编号列表".into());
                    }
                    if let Some(registry) = &spec.registry && let Some(path) = as_path(&arg) {
                        let path = match path.as_slice() {
                            [key] => full(registry, key),
                            [name, key] if Some(name) == registry.last() => full(registry, key),
                            _ => path,
                        };
                        if optional && !entries.contains(&path) { continue; }
                        arg = path_expr(nodes, arg.pos, &path)?;
                    }
                    values.push(arg);
                }
            }
        }
        if spec.list {
            fields.push((spec.name.clone(), node(nodes, pos, ExprKind::Array(values))?));
        } else if values.len() == 1 {
            fields.push((spec.name.clone(), values.pop().unwrap()));
        } else if !values.is_empty() {
            return Err(format!("子句 `{}` 只能给一个值", spec.keyword));
        }
    }
    if let Some((keyword, _)) = app.clauses.iter().find(|(_, args)| !args.is_empty()) {
        return Err(format!("声明形式没有子句 `{keyword}`"));
    }
    let target = path_expr(nodes, pos, &full(&schema.registry, name))?;
    let value = node(nodes, pos, ExprKind::Record { ty: schema.record.clone(), fields })?;
    let mut result = vec![];
    if has_body { result.push(decl(DeclKind::Routine(app.routine))); }
    result.push(decl(DeclKind::Define(Define { target, value })));
    Ok(result)
}

pub fn expand(files: &mut [(String, File)]) -> Result<(), Vec<String>> {
    let mut forms = HashMap::new();
    let mut entries = HashSet::new();
    let error = |path: &str, pos: Pos, msg: String| vec![format!("{path}:{}:{}: {msg}", pos.line, pos.col)];
    for (path, file) in files.iter() {
        for form in &file.forms {
            let schema = schema(file, form).map_err(|e| error(path, form.pos, e))?;
            if forms.insert(full(&file.module, &form.name), schema).is_some() {
                return Err(error(path, form.pos, "声明形式重名".into()));
            }
        }
        for decl in &file.decls {
            if let DeclKind::Define(d) = &decl.kind && let Some(mut path) = as_path(&d.target) {
                if path.len() == 2 { path.splice(..0, file.module.clone()); }
                entries.insert(path);
            }
        }
    }
    let lookup = |file: &File, app: &Application| {
        let mut found = forms.iter().filter(|(path, _)| path.last() == Some(&app.form) && visible(file, path));
        let (_, schema) = found.next().ok_or_else(|| format!("不认识的声明 `{}`", app.form))?;
        if found.next().is_some() { return Err(format!("声明形式 `{}` 不唯一", app.form)); }
        Ok(schema)
    };
    for (path, file) in files.iter() {
        for (_, app) in &file.applications {
            let schema = lookup(file, app).map_err(|e| error(path, app.pos, e))?;
            entries.insert(full(&schema.registry, &app.routine.name[0]));
            entries.insert(full(&file.module, &app.routine.name[0]));
        }
    }
    for (path, file) in files {
        for (index, app) in std::mem::take(&mut file.applications).into_iter().rev() {
            let pos = app.pos;
            let schema = lookup(file, &app).unwrap();
            let decls = apply(&mut file.nodes, schema, app, &entries).map_err(|e| error(path, pos, e))?;
            file.decls.splice(index..index, decls);
        }
        file.uses.retain_mut(|u| match &mut u.names {
            Imported::Some(names) => { names.retain(|n| !forms.contains_key(&full(&u.path, n))); !names.is_empty() }
            Imported::Itself => !forms.contains_key(&u.path),
            Imported::All => true,
        });
    }
    Ok(())
}

/// 每个有名字的条目，内容由一个没有参数的函数算出，登记时只调用它。
/// 于是条目和函数一样可以打补丁，补丁不必等到登记以后再改数据。
pub fn entries(files: &mut [(String, File)]) -> Result<(), Vec<String>> {
    for (path, file) in files {
        let mut names = HashSet::new();
        let mut added = vec![];
        for decl in &mut file.decls {
            let DeclKind::Define(define) = &mut decl.kind else { continue };
            let ExprKind::Field { base, name: key } = &define.target.kind else { continue };
            let Some(registry) = as_path(base) else { continue };
            // 函数名是编译后的身份，不随登记处写短名还是全名而变；只有撞名时才写全。
            let mut name = format!("${}.{key}", registry.last().unwrap());
            if !names.insert(name.clone()) {
                name = format!("${}.{key}", registry.join("."));
                if !names.insert(name.clone()) { continue; }
            }
            let pos = decl.pos;
            let start = file.nodes;
            file.nodes = start.checked_add(5)
                .ok_or_else(|| vec![format!("{path}:{}:{}: 节点号耗尽", pos.line, pos.col)])?;
            let callee = Expr { pos, id: NodeId(start + 1), kind: ExprKind::Name(name.clone()) };
            let call = Expr { pos, id: NodeId(start + 2),
                kind: ExprKind::Call { callee: Box::new(callee), const_args: None, args: vec![] } };
            let value = std::mem::replace(&mut define.value, call);
            let (result, stmt, block) = (NodeId(start + 3), NodeId(start + 4), NodeId(start + 5));
            added.push(Decl { pos, was: None, private: false, external: false, kind: DeclKind::Routine(Routine {
                implementation: None,
                name_pos: pos,
                flavor: RoutineKind::Fn,
                name: vec![name],
                generics: vec![],
                const_generics: vec![],
                bounds: vec![],
                params: vec![],
                result: Some(Type::EntryOf { id: result, registry }),
                phase: None,
                order: vec![],
                claims: vec![],
                body: Some(Block { id: block, pos, stmts: vec![Stmt { id: stmt, pos, label: None, kind: StmtKind::Expr(value) }] }),
            }) });
        }
        file.decls.extend(added);
    }
    Ok(())
}
