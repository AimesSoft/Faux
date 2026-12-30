//! 声明形式只展开到普通的函数和登记，所有名字仍交给名字解析器。
use crate::{
    ast::*, core::Id, emit::{FormBindings, FormCheck, FormDefinition, FormRegistration}, lexer::Pos,
    resolve::{Program, TopLevel, as_path},
};
use std::collections::{HashMap, HashSet};

struct Schema {
    form: Id,
    registry: Path,
    record: Path,
    fields: Vec<FieldSpec>,
    preserve_contributors: bool,
}

struct FieldSpec {
    keyword: Name,
    name: Name,
    list: bool,
    provider: Option<String>,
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

// 记录声明位置 → 扩展字段名 → 引入该字段的文件与声明。
type Extensions<'a> = HashMap<(usize, usize), HashMap<&'a str, (usize, &'a Field)>>;

// 声明形式、记录、注册表和登记使用者可以在不同的模块中。
// 依赖按表的声明身份核对。短名和模块名都遵守普通引入的优先级。
fn schema(
    owner: usize,
    form: &Form,
    program: &Program,
    extensions: &Extensions<'_>,
    lookup: &impl Fn(usize, &Path) -> Option<(usize, usize)>,
) -> Result<Schema, String> {
    let table_error = "声明形式的目标必须是记录注册表";
    let (table_owner, index) = lookup(owner, &form.registry).ok_or(table_error)?;
    let table = &program.files[table_owner].1;
    let DeclKind::Registry { name, entry: Type::Named { path, .. } } = &table.decls[index].kind
        else { return Err(table_error.into()) };
    let registry = full(&table.module, name);
    let preserve_contributors = crate::framework::scheduler_registry(table, index);
    let record_error = "找不到注册表条目类型";
    let (record_owner, index) = lookup(table_owner, path).ok_or(record_error)?;
    let file = &program.files[record_owner].1;
    let DeclKind::Record { name, fields: members, .. } = &file.decls[index].kind
        else { return Err(record_error.into()) };
    let record = full(&file.module, name);
    let mut fields = Vec::<FieldSpec>::new();
    for (keyword, name) in &form.fields {
        if fields.iter().any(|f| f.keyword == *keyword || f.name == *name) {
            return Err(format!("声明形式的子句或字段重复：{keyword}"));
        }
        // 字段名在完整记录上查找。字段类型里的短名按字段声明处解析。
        let (source, field) = members.iter().find(|f| f.name == *name)
            .map(|f| (record_owner, f))
            .or_else(|| extensions.get(&(record_owner, index))?.get(name.as_str()).copied())
            .ok_or_else(|| format!("条目没有字段 `{name}`"))?;
        let provider = (source != record_owner).then(|| program.files[source].1.module.join("."));
        if keyword == "body" && !matches!(field.ty, Type::Function { .. }) {
            return Err("接收块的字段必须是函数类型".into());
        }
        let (list, ty) = match &field.ty { Type::Array(t) => (true, &**t), ty => (false, ty) };
        let registry = match ty {
            Type::Named { path, args, .. } if path == &["Id"] => match args.as_slice() {
                [Type::Named { path, .. }] => {
                    let (module, index) = lookup(source, path).ok_or("编号缺注册表")?;
                    let target = &program.files[module].1;
                    let DeclKind::Registry { name, .. } = &target.decls[index].kind
                        else { return Err("编号缺注册表".into()) };
                    Some(full(&target.module, name))
                }
                _ => return Err("编号缺注册表".into()),
            },
            _ => None,
        };
        fields.push(FieldSpec { keyword: keyword.clone(), name: name.clone(), list, provider, registry });
    }
    let form = Id::named(program.files[owner].1.module.join("."), form.name.clone());
    Ok(Schema { form, registry, record, fields, preserve_contributors })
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

// 完整表名与登记所在模块都可以限定条目名。分表保存，避免另一个表的
// 登记碰巧放在与本表同名的模块中，导致可选依赖被误判为存在。
#[derive(Default)]
struct Entries(HashMap<Path, HashSet<Path>>);

impl Entries {
    fn insert(&mut self, table: &Path, module: &Path, name: &str) {
        let entries = self.0.entry(table.clone()).or_default();
        entries.insert(full(table, name));
        entries.insert(full(module, name));
    }

    fn contains(&self, table: &Path, path: &Path) -> bool {
        self.0.get(table).is_some_and(|entries| entries.contains(path))
    }
}

fn declaration_id(path: &Path) -> Id {
    let (name, module) = path.split_last().expect("已解析的声明");
    Id::named(module.join("."), name.clone())
}

enum Qualifier {
    Table(Path),
    Contributor(Path),
}

fn apply(
    owner: usize,
    nodes: &mut u32,
    schema: &Schema,
    mut app: Application,
    entries: &Entries,
    qualified: &HashMap<NodeId, Qualifier>,
    registrations: Option<&mut Vec<FormRegistration>>,
) -> Result<Vec<Decl>, String> {
    let mut checks = vec![];
    let mut arguments = std::collections::BTreeMap::new();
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
                    let source = arg.id;
                    if optional && (!spec.list || spec.registry.is_none()) {
                        return Err("optional 需要注册表编号列表".into());
                    }
                    let path = spec.registry.as_ref().and_then(|_| as_path(&arg));
                    if optional && path.is_none() {
                        return Err("optional 需要登记条目路径".into());
                    }
                    if let (Some(registry), Some(path)) = (&spec.registry, path) {
                        let key = path.last().unwrap();
                        let qualifier = qualified.get(&arg.id);
                        let lookup = match qualifier {
                            Some(Qualifier::Table(table)) => {
                                if optional && table != registry {
                                    return Err(format!("optional 条目应来自注册表 `{}`，实际为 `{}`",
                                        registry.join("."), table.join(".")));
                                }
                                full(table, key)
                            }
                            Some(Qualifier::Contributor(module)) => full(module, key),
                            None if path.len() == 1 ||
                                path.len() == 2 && path.first() == registry.last() => full(registry, key),
                            None => path.clone(),
                        };
                        let present = entries.contains(registry, &lookup);
                        if optional {
                            if registrations.is_some() {
                                checks.push(FormCheck {
                                    argument: arg.id, reference: path.join("."), pos: arg.pos,
                                    clause: spec.keyword.clone(), field: spec.name.clone(),
                                    registry: declaration_id(registry), entry: key.clone(), present,
                                });
                            }
                            if !present { continue; }
                        }
                        // 普通记录存储注册表编号。排序器还需要贡献者路径，以区分跨模块的同名声明。
                        let value = match qualifier {
                            Some(Qualifier::Table(_)) => path,
                            Some(Qualifier::Contributor(_)) if present && !schema.preserve_contributors =>
                                full(registry, key),
                            Some(Qualifier::Contributor(_)) => path,
                            None => lookup,
                        };
                        arg = path_expr(nodes, arg.pos, &value)?;
                    }
                    if registrations.is_some() {
                        arguments.insert(source, (spec.name.clone(), spec.list.then_some(values.len())));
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
    if let Some(registrations) = registrations {
        registrations.push(FormRegistration {
            file: owner, pos, target: target.id, form: schema.form.clone(), record: value.id, arguments,
            name: name.clone(), callback: has_body, registry: declaration_id(&schema.registry), checks,
        });
    }
    let mut result = vec![];
    if has_body { result.push(decl(DeclKind::Routine(app.routine))); }
    result.push(decl(DeclKind::Define(Define { target, value })));
    Ok(result)
}

pub fn expand(
    program: &mut Program,
    mut bindings: Option<&mut FormBindings>,
) -> Result<(), Vec<String>> {
    let files = &program.files;
    if files.iter().all(|(_, file)| file.forms.is_empty() && file.applications.is_empty()) {
        return Ok(());
    }
    let names = TopLevel::new(program);
    let resolve = |owner, path: &Path| names.declaration(owner, path);
    let registry = |owner: usize, expr: &Expr| -> Option<Path> {
        let ExprKind::Field { base, .. } = &expr.kind else { return None };
        let (module, index) = resolve(owner, &as_path(base)?)?;
        let file = &files[module].1;
        let DeclKind::Registry { name: table, .. } = &file.decls[index].kind else { return None };
        Some(full(&file.module, table))
    };
    let qualifier = |owner: usize, arg: &Expr| {
        if let Some(table) = registry(owner, arg) { return Some(Qualifier::Table(table)); }
        let ExprKind::Field { base, .. } = &arg.kind else { return None };
        names.module(owner, &as_path(base)?).map(Qualifier::Contributor)
    };
    let mut extensions = Extensions::new();
    for (source, (_, file)) in files.iter().enumerate() {
        for decl in &file.decls {
            if let DeclKind::Extend { target, fields, .. } = &decl.kind
                && let Some(record) = resolve(source, target)
            {
                let members = extensions.entry(record).or_default();
                for field in fields {
                    members.insert(&field.name, (source, field));
                }
            }
        }
    }
    let mut qualified = vec![];
    let mut forms = HashMap::new();
    let mut entries = Entries::default();
    let error = |path: &str, pos: Pos, msg: String| vec![format!("{path}:{}:{}: {msg}", pos.line, pos.col)];
    for (owner, (path, file)) in files.iter().enumerate() {
        for form in &file.forms {
            let schema = schema(owner, form, program, &extensions, &resolve).map_err(|e| error(path, form.pos, e))?;
            if let Some(bindings) = &mut bindings {
                let field_registries = schema.fields.iter()
                    .filter_map(|field| Some((field.name.clone(), declaration_id(field.registry.as_ref()?))))
                    .collect();
                bindings.declarations.insert(schema.form.clone(), FormDefinition {
                    registry: declaration_id(&schema.registry),
                    record: declaration_id(&schema.record),
                    field_registries,
                    field_providers: schema.fields.iter()
                        .filter_map(|f| Some((f.name.clone(), f.provider.clone()?))).collect(),
                });
            }
            if forms.insert(full(&file.module, &form.name), schema).is_some() {
                return Err(error(path, form.pos, "声明形式重名".into()));
            }
        }
        for decl in &file.decls {
            if let DeclKind::Define(d) = &decl.kind
                && let ExprKind::Field { name, .. } = &d.target.kind
                && let Some(table) = registry(owner, &d.target)
            {
                entries.insert(&table, &file.module, name);
            }
        }
        qualified.push(file.applications.iter()
            .flat_map(|(_, app)| &app.clauses)
            .flat_map(|(_, args)| args)
            .filter_map(|(_, arg)| Some((arg.id, qualifier(owner, arg)?)))
            .collect::<HashMap<_, _>>());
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
            entries.insert(&schema.registry, &file.module, &app.routine.name[0]);
        }
    }
    drop(names);
    let mut registrations = bindings.map(|b| &mut b.applications);
    for (owner, ((path, file), references)) in program.files.iter_mut().zip(qualified).enumerate() {
        let first = registrations.as_ref().map_or(0, |items| items.len());
        for (index, app) in std::mem::take(&mut file.applications).into_iter().rev() {
            let pos = app.pos;
            let schema = lookup(file, &app).unwrap();
            let decls = apply(owner, &mut file.nodes, schema, app, &entries, &references, registrations.as_deref_mut())
                .map_err(|e| error(path, pos, e))?;
            file.decls.splice(index..index, decls);
        }
        // 插入声明时从文件末尾向前展开。查询仍沿用原文件的登记顺序。
        if let Some(items) = registrations.as_deref_mut() {
            items[first..].reverse();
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
