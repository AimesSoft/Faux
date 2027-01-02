//! 区间只属于本次重解析的文件。身份、修订和使用关系取自复核过的发布物，
//! 包括被静态条件关闭的子句以及折叠前的初值。执行图里的行列号不能反推字节位置。
use super::super::{Release, fields, key, query, revision, syntax};
use super::{Check, Snapshot};
use faux::{
    SourceRanges,
    ast::{DeclKind, ExprKind, File, NodeId},
    core::{Id, Kind, Node},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, ops::Range, sync::Arc};

type Span = Range<usize>;

// 参数和返回类型等名字可能没有执行节点。词法引用单列，不能把它们当成
// 可织入的调用，也不能用行号或展开后分配的局部变量号充当绑定身份。
pub(super) fn lexical(
    release: &Release,
    resolution: &faux::resolve::Resolution,
    ids: &BTreeMap<String, super::positions::Ids>,
    parsed: &[super::Input],
) -> Vec<Value> {
    use faux::resolve::{SymId, Target};
    let symbol = |id: SymId| {
        let sym = &resolution.symbols[id.0];
        key(&Id::named(sym.module.clone(), sym.name.clone()))
    };
    let span = |at: usize, node: NodeId| {
        let parsed_id = ids.get(&release.modules().get(at)?.pkg)?.get(&node)?;
        parsed.get(at)?.parsed.1.nodes.get(parsed_id)
    };
    let locals = resolution
        .binders
        .iter()
        .map(|(&(at, node), &local)| ((at, local.0), node))
        .collect::<BTreeMap<_, _>>();
    let mut result = vec![BTreeMap::new(); parsed.len()];
    for (&(at, node), target) in &resolution.refs {
        let Some(range) = span(at, node) else {
            continue;
        };
        let mut item = match target {
            Target::Sym(id) | Target::Method(id) => json!({"target":symbol(*id)}),
            Target::Variant(id, member) => {
                json!({"target":release.member_key(&symbol(*id), member)})
            }
            Target::Entry(id, name) => json!({"target":symbol(*id),"entry":name}),
            Target::MissingEntry(id) => json!({"target":symbol(*id),"missing":true}),
            Target::Associated(id, parameter) => {
                json!({"target":symbol(*id),"parameter":parameter})
            }
            Target::ImplSelf(id) | Target::ImplAssociated(id) => json!({"target":symbol(*id)}),
            Target::Module(name) => json!({"module":name}),
            Target::Local(local) => {
                let binder = locals.get(&(at, local.0));
                match binder.and_then(|&id| span(at, id)) {
                    Some(range) => json!({"binder":binder,"binderRange":range}),
                    None => json!({"binder":binder,"generatedBinder":true}),
                }
            }
            Target::Host(name) => json!({"host":name}),
            Target::Intrinsic => json!({"kind":"intrinsic"}),
            Target::Generic => json!({"kind":"generic"}),
            Target::ConstGeneric => json!({"kind":"constGeneric"}),
            Target::Next => json!({"kind":"next"}),
        };
        item["node"] = json!(node);
        item["range"] = json!(range);
        result[at].insert(node, item);
    }
    result
        .into_iter()
        .map(|refs| Value::Array(refs.into_values().collect()))
        .collect()
}

pub(super) fn numbered(key: &str) -> Option<NodeId> {
    let (base, suffix) = key.split_once('$').unwrap_or((key, ""));
    let (kind, number) = base.split_at_checked(1)?;
    match (kind, suffix) {
        ("e", "" | "expr" | "read") | ("s", "" | "stmt") | ("b", "") => {
            number.parse().ok().map(NodeId)
        }
        _ => None,
    }
}

struct Locations<'a> {
    release: &'a Release,
    file: &'a File,
    fields: BTreeMap<String, fields::Field<'a>>,
    ids: &'a BTreeMap<NodeId, NodeId>,
    ranges: &'a SourceRanges,
    unmapped: Vec<Value>,
    legacy: bool,
}

impl Locations<'_> {
    fn node(&self, id: NodeId) -> Option<&Span> {
        self.ranges.nodes.get(self.ids.get(&id)?)
    }

    // e17 也可以是作者给出的名字。按原词法作用域取标签，内层匿名函数另查。
    fn labels(&self, owner: &Id) -> BTreeMap<String, NodeId> {
        let mut expressions = BTreeMap::new();
        let mut statements = BTreeMap::new();
        let mut visit = |e: &faux::ast::Expr| {
            if let ExprKind::Labeled { label, inner } = &e.kind {
                expressions.insert(label.clone(), inner.id);
                expressions.insert(format!("{label}$expr"), e.id);
            }
        };
        let mut statement = |stmt: &faux::ast::Stmt| {
            if let Some(label) = &stmt.label {
                statements.insert(label.clone(), stmt.id);
            }
        };
        self.scan(owner, &mut statement, &mut visit);
        expressions.extend(statements);
        expressions
    }

    // 逐个访问声明里写出的语句和表达式。
    fn scan(
        &self,
        owner: &Id,
        statement: &mut dyn FnMut(&faux::ast::Stmt),
        visit: &mut dyn FnMut(&faux::ast::Expr),
    ) {
        if let Some(block) = self.release.body(self.file, owner) {
            faux::walk::scope(block, &mut *statement, &mut *visit);
        }
        let mut expr = |e| {
            if self.legacy {
                faux::walk::expression_scope(e, &mut *visit);
            } else {
                faux::walk::expression_scope_with_statements(e, &mut *statement, &mut *visit);
            }
        };
        if owner.derivation().is_none() {
            if let Some(routine) = syntax::routine(self.file, owner) {
                routine
                    .params
                    .iter()
                    .filter_map(|p| p.default.as_ref())
                    .for_each(&mut expr);
            }
            if let Some(arg) = self.release.form_index(owner) {
                for (_, args) in &self.file.applications[arg].1.clauses {
                    for (_, value) in args {
                        expr(value);
                    }
                }
            }
            if let Some(value) = self
                .release
                .value_expression(self.file, owner)
                .or_else(|| self.fields.get(&key(owner))?.expression(self.file))
            {
                expr(value);
            }
            if let Some(condition) = syntax::condition(self.file, owner) {
                expr(condition);
            }
        }
    }

    fn sites(&mut self, owner: &Id, nodes: &[&Node]) -> Vec<Value> {
        let labels = nodes
            .iter()
            .any(|node| node.named)
            .then(|| self.labels(owner));
        let guard = self.release.conditions.get(owner);
        let mut result = Vec::new();
        let mut generated = Vec::new();
        for node in nodes {
            let number = if node.named {
                labels
                    .as_ref()
                    .and_then(|names| names.get(&node.key))
                    .copied()
            } else {
                numbered(&node.key)
            };
            let span = number.and_then(|n| self.node(n));
            let (mut deps, unknown) = query::site_references(node, nodes);
            deps.extend(self.release.mentioned(node, nodes, &self.fields));
            let defaults = fields::field_defaults(node, &self.fields);
            if span.is_none() {
                // 内部临时位置没有独立原文，不能借用相邻节点的范围。
                generated.push(&node.key);
                if deps.is_empty() && defaults.is_empty() && unknown.is_none() {
                    continue;
                }
            }
            let mut site = json!({"key":node.key, "range":span});
            if !deps.is_empty() {
                site["references"] = json!(deps);
            }
            if !defaults.is_empty() {
                site["fieldDefaults"] = json!(defaults);
            }
            if let Some(kind) = unknown {
                site["unknown"] = json!(kind);
            }
            if guard.is_some_and(|g| g.sites.contains(&node.key)) {
                site["condition"] = json!(true);
            }
            result.push(site);
        }
        if !generated.is_empty() {
            self.unmapped
                .push(json!({"owner":key(owner), "keys":generated}));
        }
        // 查询完整定义时逐一回填每个使用点，按键二分查找，避免重复扫描函数体。
        result.sort_unstable_by(|a, b| a["key"].as_str().cmp(&b["key"].as_str()));
        result
    }
}

/// 第 at 个模块写下的 owner 中带有这个标签的语法节点。
pub(super) fn label_node(release: &Release, at: usize, owner: &Id, label: &str) -> Option<NodeId> {
    let (ids, ranges) = (BTreeMap::new(), SourceRanges::default());
    locations(release, at, &ids, &ranges)
        .labels(owner)
        .remove(label)
}

/// 第 at 个模块写下的 owner 中，outer 和 call 是不是同一个调用表达式。标签可以叠用，外面的给
/// outer 命名，最里面的给 call 命名，没有标签时以编号为键。
pub(super) fn same_call(
    release: &Release,
    at: usize,
    owner: &Id,
    [outer, call]: [&Node; 2],
) -> bool {
    let mut found = false;
    let mut visit = |expr: &faux::ast::Expr| {
        let (mut expr, mut names, mut ids) = (expr, vec![], vec![expr.id]);
        while let Some(inner) = syntax::transparent(expr) {
            if let ExprKind::Labeled { label, .. } = &expr.kind {
                names.push(label.as_str());
            }
            expr = inner;
            ids.push(expr.id);
        }
        let is = |node: &Node| match node.named {
            true => names.contains(&node.key.as_str()),
            false => numbered(&node.key).is_some_and(|id| ids.contains(&id)),
        };
        found |= matches!(expr.kind, ExprKind::Call { .. }) && is(outer) && is(call);
    };
    let (ids, ranges) = (BTreeMap::new(), SourceRanges::default());
    locations(release, at, &ids, &ranges).scan(owner, &mut |_| {}, &mut visit);
    found
}

fn locations<'a>(
    release: &'a Release,
    at: usize,
    ids: &'a BTreeMap<NodeId, NodeId>,
    ranges: &'a SourceRanges,
) -> Locations<'a> {
    Locations {
        release,
        file: &release.syntax()[at].1,
        fields: release.fields(),
        ids,
        ranges,
        unmapped: vec![],
        legacy: false,
    }
}

pub(super) fn index(
    release: &Release,
    at: usize,
    parsed: &File,
    ranges: &SourceRanges,
    ids: &BTreeMap<NodeId, NodeId>,
) -> Result<Value, String> {
    build_index(release, at, parsed, ranges, ids, false)
}

// 早期工程缺少排序边的区间，独立表达式内的语句标签也没有单独定位。
// 仅在新表与归档不符时，按当时规则整份重建。不能直接忽略收到的索引差异。
pub(super) fn legacy_snapshot(release: &Release) -> Check<Arc<Snapshot>> {
    let mut legacy = release.snapshot()?.clone();
    for (at, doc) in legacy.constructing()?.iter_mut().enumerate() {
        let parsed = super::arranged(&doc.parse()?, &release.added_functions(at))?;
        let (file, ranges) = parsed.as_ref();
        let ids = serde_json::from_value(doc.index["nodes"].clone()).map_err(|e| e.to_string())?;
        let mut old = build_index(release, at, file, ranges, &ids, true)?;
        for field in ["definitions", "unmapped"] {
            doc.index[field] = old[field].take();
        }
    }
    legacy.revision = legacy.identity()?;
    Ok(Arc::new(legacy))
}

fn build_index(
    release: &Release,
    at: usize,
    parsed: &File,
    ranges: &SourceRanges,
    ids: &BTreeMap<NodeId, NodeId>,
    legacy: bool,
) -> Result<Value, String> {
    let module = release.complete(&release.modules()[at]);
    let file = &release.syntax()[at].1;
    if file.module != parsed.module
        || ranges.decls.len() != parsed.decls.len()
        || ranges.forms.len() != parsed.forms.len()
        || ranges.applications.len() != parsed.applications.len()
        || ranges.uses.len() != parsed.uses.len()
    {
        return Err(format!("{} 的源码区间与模块不对应", module.pkg));
    }
    let mut locations = Locations {
        release,
        file,
        fields: release.fields(),
        ids,
        ranges,
        unmapped: vec![],
        legacy,
    };
    let mut names = BTreeMap::new();
    let mut extensions = Vec::new();
    let mut entries = BTreeMap::new();
    for (index, decl) in parsed.decls.iter().enumerate() {
        use DeclKind::*;
        let name = match &decl.kind {
            Record { name, .. }
            | Enum { name, .. }
            | Interface { name, .. }
            | Impl { name, .. }
            | Registry { name, .. }
            | Stage { name, .. }
            | Phase { name, .. }
            | Generate { name, .. }
            | Const { name, .. }
            | State { name, .. } => name.clone(),
            Routine(routine) => routine.name.join("."),
            Patch(patch) => patch.name.clone(),
            Extend { .. } => {
                extensions.push(index);
                continue;
            }
            Define(define) => {
                entries.insert(define.target.id, &ranges.decls[index]);
                continue;
            }
            Removed => continue,
        };
        names.insert(name, index);
    }

    // 登记展开出的声明按展开时的绑定回到 define 或应用，不能按同名函数推断。
    let mut generated = BTreeMap::new();
    let mut applications = vec![];
    let mut targets = BTreeMap::new();
    for (index, app) in release
        .forms
        .applications
        .iter()
        .filter(|a| a.file == at)
        .enumerate()
    {
        let span = ranges
            .applications
            .get(index)
            .ok_or("登记应用缺少源码区间")?;
        targets.insert(app.target, span);
        if app.callback
            || !release
                .entries
                .iter()
                .any(|(owner, e)| owner.pkg == module.pkg && e.target == app.target)
        {
            generated.insert(Id::named(module.pkg.clone(), app.name.clone()), span);
        }
        applications.push(json!({"form":key(&app.form),"registry":key(&app.registry),"entry":app.name,"range":span}));
    }
    for (owner, registration) in release
        .entries
        .iter()
        .filter(|(id, _)| id.pkg == module.pkg)
    {
        if let Some(span) = targets
            .get(&registration.target)
            .or_else(|| entries.get(ids.get(&registration.target)?))
        {
            generated.insert(owner.clone(), *span);
            generated.insert(registration.value.clone(), *span);
        }
    }

    let mut definitions = BTreeMap::new();
    let member_names = fields::member_names(&locations.fields);
    let mut defaults = BTreeMap::new();
    let local_fields = locations
        .fields
        .iter()
        .filter(|(_, f)| f.package == at)
        .map(|(name, _)| name.clone())
        .collect::<Vec<_>>();
    for name in local_fields {
        let field = &locations.fields[&name];
        let index = if field.extension {
            extensions.get(field.ordinal.0)
        } else {
            names.get(&field.owner.name)
        };
        let span = index
            .and_then(|i| ranges.members.get(i))
            .and_then(|items| items.get(field.ordinal.1))
            .ok_or_else(|| format!("成员 {name} 缺少源码区间"))?;
        if let Some(id) = field.body_owner() {
            defaults.insert(id.clone(), span);
        }
        let id = field.id();
        let nodes = release.member_nodes(field);
        let revision = query::diff::revision(&json!((field.member, &nodes)))?;
        let mut def = json!({"kind":"member", "range":span, "owner":key(field.owner),
            "extension":field.extension, "revision":revision,"origin":release.origins[&name]});
        def["sites"] = json!(locations.sites(&id, &nodes));
        definitions.insert(name, def);
    }

    for decl in &module.decls {
        let id = &decl.id;
        let name = key(id);
        let position = id
            .derivation()
            .is_none()
            .then(|| names.get(&id.name))
            .flatten();
        let span = if let Some(derived) = id.derivation() {
            numbered(&derived.node).and_then(|number| locations.node(number))
        } else {
            position
                .map(|i| &ranges.decls[*i])
                .or_else(|| defaults.get(id).or_else(|| generated.get(id)).copied())
        };
        let content = release
            .registration_revision(decl)
            .unwrap_or_else(|| json!(decl));
        let mut def = json!({"kind":decl.kind, "origin":release.origins[&name],
            "revision":query::diff::revision(&content)?, "range":span});
        if position.is_none() && id.derivation().is_none() {
            def["generated"] = json!(true);
        }
        if span.is_none() {
            locations.unmapped.push(json!({"owner":name}));
        }
        if decl.kind == Kind::Function && decl.body.is_none() || decl.extern_record == Some(true) {
            def["external"] =
                json!({"api":decl.api, "effects":decl.effects, "implementation":false});
        }
        if let Some(member) = member_names.get(&name) {
            def["member"] = json!(member);
        } else {
            let nodes = faux::lineage::Scope::from(decl)
                .nodes()
                .chain(release.folded_nodes(id))
                .collect::<Vec<_>>();
            def["sites"] = json!(locations.sites(id, &nodes));
        }
        if let Some(i) = position
            && matches!(parsed.decls[*i].kind, DeclKind::Interface { .. })
        {
            def["methods"] = json!(
                decl.members
                    .iter()
                    .zip(ranges.members.get(i).into_iter().flatten())
                    .map(|(method, span)| (&method.name, span))
                    .collect::<BTreeMap<_, _>>()
            );
        }
        definitions.insert(name, def);
    }
    for patch in &module.patches {
        let id = &patch.id;
        let name = key(id);
        let (base, ordinal) = revision::clause(&id.name);
        let index = *names
            .get(base)
            .ok_or_else(|| format!("子句 {name} 没有源码声明"))?;
        let DeclKind::Patch(source) = &parsed.decls[index].kind else {
            return Err(format!("子句 {name} 与源码声明不对应"));
        };
        let clause = ranges
            .advice
            .get(&index)
            .and_then(|items| items.get(ordinal))
            .ok_or_else(|| format!("子句 {name} 缺少源码区间"))?;
        let raw = json!(patch);
        let content = release.patch_revision(id, &raw).unwrap_or(raw);
        let nodes = faux::lineage::Scope::from(patch)
            .nodes()
            .collect::<Vec<_>>();
        let mut def = json!({"kind":"patch", "origin":release.origins[&name],
            "revision":query::diff::revision(&content)?, "range":ranges.decls[index],
            "clauseRange":clause, "selector":{"target":source.target,"site":source.site},
            "selectorRange":ranges.patch_sites.get(&index), "targetRange":ranges.patch_targets.get(&index),
            "editableTarget":fields::editable_target(&patch.target, &member_names),
            "explicitlyRetargeted":release.explicitly_retargeted(id), "active":release.order.contains(id),
            "sites":locations.sites(id, &nodes)});
        release.introduced_target(id, &mut def);
        if let Some(group) = module
            .patch_groups
            .iter()
            .find(|group| group.id.name == base)
            && !group.order.is_empty()
        {
            def["order"] = json!(group.order);
            if !legacy {
                let spans = ranges
                    .orders
                    .get(&index)
                    .filter(|spans| spans.len() == group.order.len())
                    .ok_or_else(|| format!("子句 {name} 的先后约束缺少源码区间"))?;
                def["orderRanges"] = json!(spans);
            }
        }
        if let Some(condition) = release.conditions.get(id) {
            def["conditionRange"] = json!(ranges.patch_conditions.get(&index));
            def["enabled"] = json!(condition.enabled);
        }
        let members = release.case_members(patch, &locations.fields);
        if !members.is_empty() {
            def["patternReferences"] = json!(members);
        }
        definitions.insert(name, def);
    }

    let imports = parsed
        .uses
        .iter()
        .zip(&ranges.uses)
        .map(|(u, span)| json!({"path":u.path,"names":u.names,"range":span}))
        .collect::<Vec<_>>();
    let forms = parsed.forms.iter().zip(&ranges.forms).map(|(form, span)| {
        let id = Id::named(module.pkg.clone(), form.name.clone());
        let binding = &release.forms.declarations[&id];
        json!({"id":key(&id),"range":span,"registry":key(&binding.registry),"record":key(&binding.record),
            "fields":binding.field_providers})
    }).collect::<Vec<_>>();
    Ok(
        json!({"definitions":definitions,"forms":forms,"applications":applications,"imports":imports,
        "unmapped":locations.unmapped}),
    )
}

#[cfg(test)]
mod tests {
    use super::super::positions::correspondence;
    use super::*;
    use faux::SourceFile;

    fn program(texts: &[&str]) -> Release {
        let sources = texts
            .iter()
            .enumerate()
            .map(|(at, text)| SourceFile {
                path: format!("{at}.fox"),
                text: text.to_string(),
                is_mod: at > 0,
            })
            .collect::<Vec<_>>();
        Release::compile(&sources).unwrap()
    }

    fn inspect(release: &Release, at: usize, text: &str) -> Value {
        let (file, ranges) = faux::parse_with_ranges(text).unwrap();
        let ids = correspondence(&release.syntax()[at].1, &file).unwrap();
        let map = index(release, at, &file, &ranges, &ids).unwrap();
        for (name, def) in map["definitions"].as_object().unwrap() {
            let existing = release.inspect(name).unwrap();
            assert_eq!(def["origin"], existing["origin"], "{name}");
            assert_eq!(def["revision"], existing["revision"], "{name}");
        }
        map
    }

    fn snippet<'a>(text: &'a str, span: &Value) -> &'a str {
        let span: Span = serde_json::from_value(span.clone()).unwrap();
        &text[span]
    }

    fn uses<'a>(text: &'a str, definition: &Value, name: &str) -> Vec<&'a str> {
        definition["sites"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| {
                s["references"]
                    .as_array()
                    .is_some_and(|refs| refs.iter().any(|r| r == name))
            })
            .map(|s| snippet(text, &s["range"]))
            .collect()
    }

    #[test]
    fn older_index_must_match_in_full_and_only_changes_on_an_actual_edit() {
        let files = [
            ("base.fox", "module b : sim\nfn f(x:i32=if true { #pick: let k=2; k } else { 3 })->i32 { x }"),
            ("extra.fox", "module m : sim\npatch first on b.f { map(v) { v*3 } }\npatch second on b.f { order after first\n map(v) { v+2 } }"),
        ].map(|(path, text)| SourceFile {
            path: path.into(), text: text.into(), is_mod: path == "extra.fox",
        });
        let current = Release::compile_project(&files).unwrap();
        let legacy = legacy_snapshot(&current).unwrap();
        let mut old = current.clone();
        Arc::make_mut(&mut old.archive).project = Some(legacy.clone());
        assert_ne!(old.project_revision(), current.project_revision());
        for reopened in [
            Release::decode(&old.encode().unwrap()).unwrap(),
            Release::decode_project(&old.encode_project().unwrap()).unwrap(),
        ] {
            assert_eq!(reopened.encode().unwrap(), old.encode().unwrap());
            let same = reopened
                .with_project_files(&files, &BTreeMap::new(), &json!([]))
                .unwrap();
            assert_eq!(same.project_revision(), old.project_revision());
            let mut moved = files.clone();
            moved[1].text.insert_str(0, "// 新修订\n");
            let next = reopened
                .with_project_files(&moved, &BTreeMap::new(), &json!([]))
                .unwrap();
            assert_eq!(next.version(), current.version());
            assert_ne!(next.project_revision(), old.project_revision());
            let order = &next.inspect("m::second").unwrap()["order"][0];
            assert_eq!(order["projectSource"]["path"], "extra.fox");
            let sites = &next.inspect("b::f").unwrap()["sites"];
            assert!(
                sites
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|s| s["key"] == "pick" && s["projectSource"]["path"] == "base.fox")
            );
        }
        // 旧表、新表各取一部分，即便重新计算 S，仍不符合任何一版规则。
        let mut hybrid = (*legacy).clone();
        hybrid.constructing().unwrap()[0].index = current.snapshot().unwrap().documents().unwrap()
            [0]
        .index
        .clone();
        hybrid.revision = hybrid.identity().unwrap();
        Arc::make_mut(&mut old.archive).project = Some(Arc::new(hybrid));
        assert!(Release::decode(&old.encode().unwrap()).is_err());
        assert!(Release::decode_project(&old.encode_project().unwrap()).is_err());
    }

    #[test]
    fn uses_in_patches_follow_reparsed_offsets_and_preserve_explicit_choices() {
        let base = "module service : sim\nfn decode(x:i32)->i32 { x }";
        let rule = "module rule : sim\nfn weight(x:i32)->i32 { x*2 }\npatch double on service.decode {around(x) { weight(1) }}";
        let correction = "module correction : sim\npatch premium on rule.double at call weight {around(x) {next(x)+3}}";
        let old = program(&[base, rule, correction]);
        let before = inspect(&old, 2, correction);
        let premium = &before["definitions"]["correction::premium"];
        assert_eq!(premium["explicitlyRetargeted"], false);
        assert_eq!(
            snippet(correction, &premium["selectorRange"]),
            "at call weight"
        );
        let changed = old
            .edit(&json!([{"revise":"rule::weight","body":"{x*4+1}"}]))
            .unwrap();
        let text = format!(
            "// 调整\r\n{}",
            rule.replace("x*2", "x * 4 + 1").replace('\n', "\r\n\t")
        );
        let map = inspect(&changed, 1, &text);
        let defs = &map["definitions"];
        assert_eq!(
            snippet(&text, &defs["rule::weight"]["range"]),
            "fn weight(x:i32)->i32 { x * 4 + 1 }"
        );
        assert_eq!(
            uses(&text, &defs["rule::double"], "rule::weight"),
            ["weight(1)"]
        );
        let split = changed
            .edit(
                &json!([{"revise":"rule::double","body":"{ #e1 weight(x) + #paid weight(2) }",
            "targets":{"correction::premium":"paid"}}]),
            )
            .unwrap();
        let next = Release::decode(&split.encode().unwrap()).unwrap();
        let updated = correction.replace("at call weight", "at #paid");
        let after = inspect(&next, 2, &updated);
        let active = &after["definitions"]["correction::premium"];
        assert_eq!(active["explicitlyRetargeted"], true);
        assert_eq!(active["editableTarget"]["key"], "paid");
        assert_eq!(active["introducedTarget"], premium["editableTarget"]);
        assert_eq!(snippet(&updated, &active["selectorRange"]), "at #paid");
        let revised = text.replace("weight(1)", "#e1 weight(x) + #paid weight(2)");
        let map = inspect(&next, 1, &revised);
        assert_eq!(
            uses(
                &revised,
                &map["definitions"]["rule::double"],
                "rule::weight"
            ),
            ["weight(x)", "weight(2)"]
        );
    }

    #[test]
    fn members_methods_external_interfaces_and_lambdas_keep_separate_locations() {
        let text = "module cart : sim
struct Row { n:i32=1 }
extern fn score(x:i32)->i32 pure
fn Row.n(self:Row)->i32 { self.n+10 }
fn sample()->i32 { let row=Row{}; let add = fn(x:i32) { x+score(1) }; 100*row.n+add(row.n()) }";
        let extension = "module extra : sim\nuse cart.Row\nextend Row { k:i32=3 }";
        let release = program(&[text, extension]);
        let map = inspect(&release, 0, text);
        let defs = &map["definitions"];
        let field = "cart::Row.#member.n";
        let method = "cart::Row.n";
        assert_eq!(snippet(text, &defs[field]["range"]), "n:i32=1");
        assert_eq!(uses(text, &defs["cart::sample"], field), ["row.n"]);
        assert_eq!(uses(text, &defs["cart::sample"], method), ["row.n()"]);
        assert_eq!(defs["cart::score"]["external"]["implementation"], false);
        let closure = &release.inspect("cart::sample").unwrap()["anonymous"][0];
        let closure = &defs[closure.as_str().unwrap()];
        assert_eq!(snippet(text, &closure["range"]), "fn(x:i32) { x+score(1) }");
        assert_eq!(uses(text, closure, "cart::score"), ["score(1)"]);
        let ext = inspect(&release, 1, extension);
        assert_eq!(
            snippet(extension, &ext["definitions"]["cart::Row.k"]["range"]),
            "k:i32=3"
        );
        assert_eq!(
            ext["definitions"]["cart::Row.k"]["origin"]["module"],
            "extra"
        );
    }

    #[test]
    fn generated_registrations_and_inactive_clauses_keep_their_sources() {
        let base = "module catalog : sim
struct Item { stock:i32 }
registry Items:Item
define Items.regular=Item{stock:1}
fn price()->i32 { 3 }";
        let ext = "module extras : sim
use catalog.Items
form item for Items { count:stock }
item first count 7
patch pair when false on catalog.price {
    before { let unused=1 }
    map(n) { n+2 }
}";
        let release = program(&[base, ext]);
        for (i, text, source) in [
            (0, base, "define Items.regular=Item{stock:1}"),
            (1, ext, "item first count 7"),
        ] {
            let map = inspect(&release, i, text);
            let generated = map["definitions"]
                .as_object()
                .unwrap()
                .values()
                .filter(|def| def["generated"] == true && def["kind"] != "stage")
                .map(|def| snippet(text, &def["range"]))
                .collect::<Vec<_>>();
            assert!(!generated.is_empty());
            assert!(generated.iter().all(|part| *part == source));
        }
        let info = inspect(&release, 1, ext);
        assert_eq!(
            snippet(ext, &info["applications"][0]["range"]),
            "item first count 7"
        );
        let second = &info["definitions"]["extras::pair@2"];
        assert_eq!(second["active"], false);
        assert_eq!(snippet(ext, &second["clauseRange"]), "map(n) { n+2 }");
        assert_eq!(snippet(ext, &second["conditionRange"]), "when false");
    }
}
