use super::*;
use faux::core::{Kind, PlanTarget, Ty};

pub(super) mod diff;
mod locations;
mod registry;
pub use diff::RevisionDiff;

pub(super) fn named(ty: &Ty, output: &mut BTreeSet<String>) {
    match ty {
        Ty::Named { id } => {
            output.insert(key(id));
        }
        Ty::App { head, arg } => {
            named(head, output);
            named(arg, output);
        }
        Ty::Args { slots } => {
            for slot in slots {
                named(&slot.ty, output)
            }
        }
        Ty::Fn(f) => {
            for p in &f.params {
                named(&p.ty, output)
            }
            named(&f.result, output);
        }
        Ty::Assoc { of, iface, .. } => {
            output.insert(key(iface));
            named(of, output);
        }
        Ty::Const { ty, .. } => named(ty, output),
        _ => (),
    }
}

// 后来追加的声明，来源在所在模块之外还要计入那次追加。
fn stamp_addition(origin: &mut Value, addition: Option<String>) -> Check<()> {
    if let Some(addition) = addition {
        origin["change"] = json!(digest(
            &serde_json::to_vec(&(&origin["change"], &addition)).map_err(|e| e.to_string())?
        ));
        origin["addition"] = json!(addition);
    }
    Ok(())
}

impl crate::link::RootTemplate {
    fn references(&self) -> BTreeSet<String> {
        let mut result = BTreeSet::new();
        named(&self.argument, &mut result);
        named(&self.result, &mut result);
        for choice in &self.projections {
            result.insert(key(&choice.iface));
            result.insert(key(&choice.implementation));
            named(&choice.receiver, &mut result);
        }
        result
    }
}

pub(super) fn references(node: &Node) -> (Vec<String>, Option<&'static str>) {
    partial_references(node, &node.ty)
}

// 只取用结果的一部分时，类型以那一部分的 ty 为准。
pub(super) fn partial_references(node: &Node, ty: &Ty) -> (Vec<String>, Option<&'static str>) {
    let mut output = BTreeSet::new();
    let mut unknown = None;
    named(ty, &mut output);
    match &node.op {
        Op::Apply { plan } | Op::Start { plan } | Op::Schedule { plan } => {
            for ty in &plan.types {
                named(ty, &mut output);
            }
            match &plan.target {
                PlanTarget::Decl(id) => {
                    output.insert(key(id));
                }
                PlanTarget::Method { method } => {
                    output.insert(key(&method.iface));
                    named(&method.self_type, &mut output);
                    unknown = Some("interface");
                }
            }
        }
        Op::Resource { id, argument } => {
            output.insert(key(id));
            if let Some(ty) = argument {
                named(ty, &mut output);
            }
        }
        Op::MakeFn { target }
        | Op::Constant { id: target }
        | Op::Component { id: target }
        | Op::RegistryGet { id: target }
        | Op::Register {
            registry: target, ..
        }
        | Op::RegisterValue { registry: target }
        | Op::OpenCursor {
            source: faux::core::CursorSource::Registry { id: target },
        }
        | Op::EntryId {
            registry: target, ..
        }
        | Op::Install { id: target }
        | Op::Remove { id: target }
        | Op::Events { event_type: target } => {
            output.insert(key(target));
        }
        Op::CallFn => unknown = Some("indirect"),
        Op::Alias { .. } => unknown = Some("alias"),
        _ => (),
    }
    (output.into_iter().collect(), unknown)
}

// 位置被一次值读取包住时，反向查询与修订追踪都指向该读取。
// 赋值、借用和继续投影直接引用位置，不得把它们改为值。
pub(super) fn site_references(node: &Node, nodes: &[&Node]) -> (Vec<String>, Option<&'static str>) {
    if matches!(node.op, Op::Resource { .. } | Op::Component { .. })
        && nodes.iter().any(|n| {
            n.op == Op::Load && n.edges.first().is_some_and(|e| e.child == node.key)
                && fields::read_place(n, nodes).is_some()
        })
    {
        return (vec![], None);
    }
    if node.op == Op::Load
        && let Some(place) = fields::read_place(node, nodes)
    {
        return references(place);
    }
    references(node)
}

// 函数值沿着不可写的局部追到最初的计算，真正调用的实现仍属 indirect。
// 这里列的是计算函数值所需的引用，不把它们添加到调用本身的直接依赖。
pub(super) fn describe_callee(release: &Release, owner:&Id, node: &Node, item: &mut Value) {
    describe_indexed_callee(release, node, &release.nodes(owner), &release.fields(), &release.callee_index(owner), item)
}

pub(super) fn describe_indexed_callee<'a>(
    release: &Release, node: &Node, nodes: &[&'a Node], fields: &BTreeMap<String, fields::Field<'_>>,
    index: &std::cell::OnceCell<faux::lineage::CallBindings<'a>>, item: &mut Value,
) {
    let node = if node.op == Op::Block && node.key.ends_with("$expr") {
        let Some(edge) = node.edges.first() else { return };
        let Some(child) = nodes.iter().find(|n| n.key == edge.child) else { return };
        *child
    } else {
        node
    };
    if node.op != Op::CallFn { return; }
    let index = index.get_or_init(|| faux::lineage::CallBindings::new(nodes.iter().copied()));
    let Some((source, path)) = index.source(node) else { return };
    let mut source_info = json!(source);
    let mut refs = site_references(source, nodes).0;
    refs.extend(release.mentioned(source, nodes, fields));
    source_info["references"] = json!(refs);
    let bindings = |path:Vec<&Node>| path.into_iter().filter_map(|binding| {
        let (slot, alias) = match &binding.op {
            Op::Bind { slot } => (slot, false),
            Op::Alias { slot } => (slot, true),
            _ => return None,
        };
        Some(json!({"key":binding.key,"slot":slot.key,"mode":slot.mode,
            "alias":alias,"initial":binding.edges.first()?.child}))
    }).collect::<Vec<_>>();
    item["callee"] = json!({"kind":"indirect","source":source_info,"bindings":bindings(path)});
    let mut captures=Vec::new();
    let (mut scope,mut local)=(index,source);
    while let Some((owner,outer,origin,path))=scope.captured(local) {
        captures.push(json!({"owner":key(owner),"source":origin,"bindings":bindings(path)}));
        (scope,local)=(outer,origin);
    }
    if !captures.is_empty() {
        item["callee"]["captures"]=Value::Array(captures);
    }
    if let Some((binding, subject)) = index.pattern(source) {
        item["callee"]["pattern"] = json!(binding);
        item["callee"]["subject"] = json!(subject);
        if let Some(selected) = index.selected(binding) {
            item["callee"]["selected"] = json!(selected);
        }
    }
}

impl Release {
    fn callee_index(&self, owner:&Id) -> std::cell::OnceCell<faux::lineage::CallBindings<'_>> {
        let calls=std::cell::OnceCell::new();
        if owner.derivation().is_some() && let Some(index)=self.call_bindings(owner) {
            let _=calls.set(index);
        }
        calls
    }
    /// 对同一版本只读预检。检查候选的执行形，但不创建实例或准备执行后端。
    /// 失败报告与 build_change 一致，保留可供作者显式重绑的位置。
    pub fn preview_report(&self, edits: &Value, name: &str) -> Result<Value, Value> {
        let (change, next) = self.preview_with_conflicts(edits)?;
        let failed = |error: String| {
            let mut report = json!({"version":self.version(),"error":error});
            self.stamp(&mut report);
            report
        };
        crate::evolution::Revision::from_release(&next).map_err(|e| failed(e.to_string()))?;
        let candidate = next.inspect(name).map_err(failed)?;
        let mut report = json!({
            "version":self.version(), "change":change,
            "impact":self.impact(&next), "candidate":candidate,
        });
        self.stamp(&mut report);
        if let Some(target) = next.project_revision() {
            report["targetProjectRevision"] = json!(target);
            if self.project_revision().is_some() {
                report["projectDiff"] = project_diff(self, &next).map_err(failed)?;
            }
        }
        Ok(report)
    }

    // 编译器在处理函数体时遇到匿名函数才会发射派生声明。发射序会因
    // 另一个体内新增匿名函数而变化，不能拿来标识某个匿名函数。
    pub(super) fn definition_origins(&self) -> Check<BTreeMap<String, Value>> {
        let mut origins = BTreeMap::new();
        let changes = self.source_identities()?;
        let packages = self
            .modules()
            .iter()
            .map(|m| m.pkg.as_str())
            .zip(&changes)
            .collect::<BTreeMap<_, _>>();
        for (at, module) in self.definitions_by_module().enumerate() {
            let change = &changes[at];
            let (path, file) = &self.syntax()[at];
            let bodies = self.derived_bodies(module, file, &packages)?;
            for (ordinal, id) in self.definition_ordinals(module, file) {
                let mut origin = json!({"change":change,"application":"default","ordinal":ordinal,"module":module.pkg,"path":path});
                stamp_addition(&mut origin, self.addition_identity(&id)?)?;
                if let Some(derived) = id.derivation() {
                    origin["change"] = json!(bodies[&id]);
                    origin["ordinal"] = json!(derived.node);
                    // 一个 patch 的各通知可以各自引入匿名函数。
                    let owner = if derived.owner.derivation().is_some() {
                        key(&derived.owner)
                    } else {
                        key(&self.closure_owner(file, &id))
                    };
                    origin["owner"] = json!(self.introduced_address(owner));
                    if let Some((parameter, _)) = syntax::argument_lambda(file, &id) {
                        origin["parameter"] = json!(parameter);
                    } else if let Some((index, _)) = self.form_lambda(file, &id) {
                        origin["formArgument"] = json!(index);
                    } else if syntax::condition_lambda(file, &id).is_some() {
                        origin["condition"] = json!(true);
                    }
                }
                origins.insert(key(&id), origin);
            }
        }
        for (name, field) in self.fields() {
            let at = field.package;
            let (ordinal, addition) = self.member_identity(&field)?;
            let mut origin = json!({"change":changes[at],"application":"default","ordinal":ordinal,
                "extension":field.extension,"module":self.modules()[at].pkg,"path":self.syntax()[at].0});
            stamp_addition(&mut origin, addition)?;
            if let Some(default) = field
                .member
                .initial
                .as_ref()
                .and_then(|initial| initial.from.as_ref())
                && let Some(internal) = origins.get_mut(&key(default))
            {
                internal["ordinal"] = json!(["default", field.extension, ordinal]);
                // 默认值的内部常量与字段同时引入。
                if let Some(addition) = origin.get("addition") {
                    internal["change"] = origin["change"].clone();
                    internal["addition"] = addition.clone();
                }
            }
            origins.insert(name, origin);
        }
        // 子句可以选中字段默认值和变体回退，要等成员的来源齐备。
        self.bind_clause_origins(&mut origins)?;
        Ok(origins)
    }

    pub(super) fn definitions(&self) -> BTreeMap<String, (&Id, Value)> {
        let mut definitions = BTreeMap::new();
        for module in self.definitions_by_module() {
            for decl in &module.decls {
                definitions.insert(key(&decl.id), (&decl.id, json!(decl)));
            }
            for patch in &module.patches {
                definitions.insert(key(&patch.id), (&patch.id, json!(patch)));
            }
        }
        for (id, _) in self
            .conditions
            .iter()
            .filter(|(_, c)| c.enabled == Some(false))
        {
            let (name, number) = revision::clause(&id.name);
            let advice = self
                .syntax()
                .iter()
                .find(|(_, f)| f.module.join(".") == id.pkg)
                .and_then(|(_, file)| {
                    file.decls.iter().find_map(|decl| match &decl.kind {
                        ast::DeclKind::Patch(p) if p.name == name => p.advice.get(number),
                        _ => None,
                    })
                });
            if let Some((_, definition)) = definitions.get_mut(&key(id)) {
                definition["enabled"] = json!(false);
                definition["sourceAdvice"] = json!(advice);
            }
        }
        definitions
    }

    fn patch_order(&self, id: &Id) -> &[faux::core::PatchOrder] {
        if id.derivation().is_some() { return &[]; }
        let (name, _) = revision::clause(&id.name);
        self.modules().iter().find(|module| module.pkg == id.pkg)
            .and_then(|module| module.patch_groups.iter().find(|group| group.id.name == name))
            .map_or(&[], |group| &group.order)
    }

    // 序号按未筛选的源声明计算。未安装模块上的可选边仍占自己的区间。
    fn order_edges(&self) -> impl Iterator<Item = (&Id, usize, &faux::core::PatchOrder)> {
        self.modules().iter().flat_map(|module| &module.patch_groups)
            .flat_map(|group| group.order.iter().enumerate().map(|(i, edge)| (&group.id, i, edge)))
            .filter(|(_, _, edge)| !edge.optional || self.modules().iter().any(|m| m.pkg == edge.target.pkg))
    }

    pub(super) fn dependencies(&self) -> (BTreeMap<String, BTreeSet<String>>, Vec<Value>) {
        self.dependencies_at(false, |_, _, _, _, _, _| {})
    }

    fn dependencies_at(
        &self,
        locations: bool,
        mut at: impl FnMut(&str, &str, &str, &str, Option<&faux::core::Source>, Option<usize>),
    ) -> (BTreeMap<String, BTreeSet<String>>, Vec<Value>) {
        let mut users = BTreeMap::<String, BTreeSet<String>>::new();
        let mut unknown = Vec::new();
        let fields = self.fields();
        for (name, (id, _)) in self.definitions() {
            let guard = self.conditions.get(id);
            let nodes = self.nodes(id);
            for node in &nodes {
                let (deps, open) = site_references(node, &nodes);
                if let Some(kind) = open {
                    unknown.push(json!({"owner":name,"key":node.key,"kind":kind}));
                }
                // 登记使构造该值的声明成为注册表的依赖。间接调用仍保留未知标记。
                let output = match &node.op {
                    Op::Register { registry, .. } | Op::RegisterValue { registry } => {
                        Some(key(registry))
                    }
                    _ => None,
                };
                if let Some(registry) = &output {
                    at(registry, &name, "registration", &node.key, Some(&node.site), None);
                    users
                        .entry(name.clone())
                        .or_default()
                        .insert(registry.clone());
                }
                for dep in fields::field_defaults(node, &fields) {
                    at(&name, dep, "fieldDefault", &node.key, Some(&node.site), None);
                    users.entry(dep.into()).or_default().insert(name.clone());
                }
                for dep in deps.into_iter().chain(self.mentioned(node, &nodes, &fields)) {
                    if output.as_ref() != Some(&dep) {
                        let kind = match &node.op {
                            _ if guard.is_some_and(|c| c.sites.contains(&node.key)) => "condition",
                            Op::Apply { plan } | Op::Start { plan } | Op::Schedule { plan }
                                if matches!(&plan.target, PlanTarget::Decl(target) if key(target) == dep) => "call",
                            _ => "reference",
                        };
                        at(&name, &dep, kind, &node.key, Some(&node.site), None);
                        users.entry(dep).or_default().insert(name.clone());
                    }
                }
            }
        }
        for (id, c) in self.conditions.iter() {
            for reference in &c.references {
                // 条件中折叠前的依赖仍有效。词法位置已由上面的类型图给出。
                users.entry(key(reference)).or_default().insert(key(id));
            }
        }
        for (owner, i, edge) in self.order_edges() {
            at(&key(owner), &key(&edge.target), "order", "$order", None, Some(i));
            users.entry(key(&edge.target)).or_default().insert(key(owner));
        }
        for choice in &self.dispatch {
            for source in [&choice.method, &choice.implementation] {
                at(&key(&choice.site.decl), &key(source), "dispatch", &choice.site.key, None, None);
                users
                    .entry(key(source))
                    .or_default()
                    .insert(key(&choice.site.decl));
            }
        }
        // 同一模板可能有多份状态，每份分别指向实际选中的关联类型实现。
        for (root, template) in self.root_templates.iter() {
            let owner = key(&template.declaration);
            for target in template.references() {
                at(&owner, &target, "stateType", root, None, None);
                users.entry(target).or_default().insert(owner.clone());
            }
        }
        let members = fields::member_names(&fields);
        for (name, field) in &fields {
            let nodes = self.member_nodes(field);
            if let Some(id) = field.body_owner() {
                users.entry(key(id)).or_default().insert(name.clone());
            }
            for node in &nodes {
                let (references, open) = site_references(node, &nodes);
                if let Some(kind) = open {
                    unknown.push(json!({"owner":name,"key":node.key,"kind":kind}));
                }
                for dep in fields::field_defaults(node, &fields) {
                    at(name, dep, "fieldDefault", &node.key, Some(&node.site), None);
                    users.entry(dep.into()).or_default().insert(name.clone());
                }
                for reference in references
                    .into_iter()
                    .chain(self.mentioned(node, &nodes, &fields))
                {
                    at(name, &reference, "field", &node.key, Some(&node.site), None);
                    users.entry(reference).or_default().insert(name.clone());
                }
            }
            users.entry(name.clone()).or_default().insert(key(field.owner));
        }
        for patch in self.patches() {
            for member in self.case_members(patch, &fields) {
                at(&key(&patch.id), &member, "pattern", "$entry", None, None);
                users.entry(member).or_default().insert(key(&patch.id));
            }
            let raw = key(&patch.target.decl);
            let owner = members.get(&raw).unwrap_or(&raw);
            let source = if locations && patch.target.key != "$entry" {
                self.nodes(&patch.target.decl).into_iter()
                    .find(|node| node.key == patch.target.key)
                    .map(|node| &node.site)
            } else {
                None
            };
            at(owner, &key(&patch.id), "layer", &patch.target.key, source, None);
            users.entry(key(&patch.id)).or_default().insert(owner.clone());
            // 字段默认值还可能单独发射为常量声明。保留它的实际依赖。
            if *owner != raw && self.origins.contains_key(&raw) {
                at(&raw, &key(&patch.id), "layer", &patch.target.key, source, None);
                users.entry(key(&patch.id)).or_default().insert(raw);
            }
            if self.in_condition(&patch.target) {
                let owner = &patch.target.decl;
                for peer in self.conditions.keys().filter(|id| {
                    *id != owner && id.pkg == owner.pkg && revision::clause(&id.name).0 == owner.name
                }) {
                    at(&key(peer), &key(&patch.id), "layer", &patch.target.key, source, None);
                    users.entry(key(&patch.id)).or_default().insert(key(peer));
                }
            }
        }
        for d in self.modules().iter().flat_map(|m| &m.decls) {
            if d.kind == Kind::Function && d.body.is_none() {
                unknown.push(json!({"owner":key(&d.id),"kind":"external"}));
            }
        }
        (users, unknown)
    }

    // 复制一包时拿到当前语法。目标程序须重新解析绑定并执行完整检查。
    // 来源和原始版本另列，不能作为新模块的身份导入。
    fn inspect_package(&self, pkg: &str) -> Check<Value> {
        let index = self
            .modules()
            .iter()
            .position(|m| m.pkg == pkg)
            .ok_or_else(|| format!("没有模块：{pkg}"))?;
        let module = &self.modules()[index];
        let (path, file) = &self.syntax()[index];
        let sources = self.source_identities()?;
        let dependencies = revision::dependencies(self, module);
        let (forms, applications) = self.form_bindings(index);
        let bindings = self
            .modules()
            .iter()
            .zip(&sources)
            .filter(|(m, _)| dependencies.contains(&m.pkg))
            .map(|(m, source)| (&m.pkg, source))
            .collect::<BTreeMap<_, _>>();
        let definitions = revision::definition_order(self.complete(module), file)
            .map(|id| key(&id))
            .collect::<Vec<_>>();
        let members = self
            .fields()
            .into_iter()
            .filter_map(|(name, field)| (field.package == index).then_some(name))
            .collect::<Vec<_>>();
        let initial = self
            .archive
            .introductions
            .get(pkg)
            .map(|source| json!([{"module":source.file,"path":path}]));
        Ok(
            json!({"id":format!("{pkg}::*"),"version":self.version(),"module":pkg,
            "index":index,"host":index<self.hosts(),"origin":sources[index],"bindings":bindings,
            "forms":forms,"formApplications":applications,
            "definitions":definitions,"members":members,"moduleEdits":[{"module":project::compact(file),"path":path}],
            "introducedEdits":initial}),
        )
    }

    pub fn inspect(&self, name: &str) -> Check<Value> {
        let mut info = self.inspect_definition(name)?;
        self.annotate_query(name, &mut info);
        Ok(info)
    }

    /// 按解析后的被调声明查找直接调用。函数值引用、间接调用和同名声明不算。
    pub(crate) fn direct_calls(&self, owner: &str, target: &str) -> Vec<&str> {
        let (Ok(owner), Ok(target)) = (qualified(owner), qualified(target)) else {
            return Vec::new();
        };
        self.nodes(&owner)
            .into_iter()
            .filter_map(|node| match &node.op {
                Op::Apply { plan } if matches!(&plan.target, PlanTarget::Decl(id) if id == &target) => {
                    Some(node.key.as_str())
                }
                _ => None,
            })
            .collect()
    }

    fn inspect_definition(&self, name: &str) -> Check<Value> {
        if let Some(pkg) = name.strip_suffix("::*") {
            return self.inspect_package(pkg);
        }
        let definitions = self.definitions();
        if name.is_empty() {
            return Ok(
                json!({"version":self.version(),"definitions":definitions.keys().collect::<Vec<_>>(),
                    "packages":self.modules().iter().map(|m|format!("{}::*",m.pkg)).collect::<Vec<_>>(),
                    "members":self.fields().keys().collect::<Vec<_>>() }),
            );
        }
        let Some(&(id, ref definition)) = definitions.get(name) else {
            return self.inspect_field(name);
        };
        let fields = self.fields();
        let mut members = fields
            .iter()
            .filter(|(_, f)| f.owner == id)
            .collect::<Vec<_>>();
        members.sort_by_key(|(_, field)| (field.extension, field.package, field.ordinal));
        let members = members
            .into_iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>();
        let mut defaults = BTreeMap::<String, Vec<Value>>::new();
        let mut omitted = |node: &Node, usage: &Value| {
            if let Op::Apply { plan } | Op::Start { plan } | Op::Schedule { plan } = &node.op
                && matches!(&plan.target, PlanTarget::Decl(callee) if callee == id)
            {
                for (param, origin) in &plan.slots {
                    if matches!(origin, faux::core::Origin::DefaultValue) {
                        defaults.entry(param.clone()).or_default().push(usage.clone());
                    }
                }
            }
        };
        let (mut uses, _) = self.member_uses(name, &fields, &mut omitted);
        // when 的图在每条通知中有执行副本。使用位置必须能直接交给变更接口，
        // 只报告一次声明中实际可编辑的节点，不能返回合成的 $when 或副本。
        let guards = self.patches()
            .filter(|p| p.when.is_some())
            .map(|p| Ok((&p.id, crate::link::guard_nodes(p)?)))
            .collect::<Check<BTreeMap<_, _>>>()?;
        for (owner, i, edge) in self.order_edges().filter(|(_, _, edge)| &edge.target == id) {
            let owner = key(owner);
            let mut item = json!({"owner":owner,"kind":"order","after":edge.after,"key":"$order"});
            if let Some(source) = self.project_order(&owner, i) {
                item["projectSource"] = source;
            }
            uses.push(item);
        }
        let order = self.patch_order(id).iter().map(|edge| {
            let bound = self.modules().iter().any(|m| m.pkg == edge.target.pkg);
            json!({"target":key(&edge.target),"after":edge.after,"optional":edge.optional,"bound":bound})
        }).collect::<Vec<_>>();
        let mut sites = Vec::new();
        let mut anonymous = Vec::new();
        let member_bodies = fields::member_names(&fields);
        for (owner, (target, _)) in &definitions {
            let nodes = self.nodes(target);
            let guard = guards.get(target);
            let calls = if owner == name { self.callee_index(target) } else { Default::default() };
            let (name_of_patch, ordinal) = revision::clause(&target.name);
            for node in &nodes {
                let condition = guard.is_some_and(|sites| sites.contains(node.key.as_str()));
                let (mut deps, _) = site_references(node, &nodes);
                deps.extend(self.mentioned(node, &nodes, &fields));
                if (!condition || ordinal == 0) && !member_bodies.contains_key(owner)
                    && deps.iter().any(|dep| dep == name) {
                    let mut usage = json!({"owner":owner,"key":node.key,"site":node.site});
                    if condition { usage["kind"] = json!("condition"); }
                    omitted(node, &usage);
                    uses.push(usage);
                }
                if owner == name {
                    if let Op::MakeFn { target } = &node.op
                        && target.derivation().is_some()
                    {
                        anonymous.push(key(target));
                    }
                    let mut item = json!(node);
                    item["references"] = json!(deps);
                    let omitted = fields::field_defaults(node, &fields);
                    if !omitted.is_empty() {
                        item["fieldDefaults"] = json!(omitted);
                    }
                    describe_indexed_callee(self, node, &nodes, &fields, &calls, &mut item);
                    if condition {
                        item["condition"] = json!(true);
                        item["owner"] = json!(format!("{}::{name_of_patch}", target.pkg));
                    }
                    sites.push(item);
                }
            }
        }
        let dispatch = self
            .dispatch
            .iter()
            .filter(|choice| {
                &choice.site.decl == id
                    || &choice.iface == id
                    || &choice.implementation == id
                    || &choice.method == id
            })
            .collect::<Vec<_>>();
        let roots = self.root_templates.iter()
            .filter(|(_, t)| &t.declaration == id || t.references().contains(name))
            .map(|(root, t)| json!({
                "name":root,"declaration":key(&t.declaration),"argument":t.argument,
                "result":t.result,"projections":t.projections
            }))
            .collect::<Vec<_>>();
        let mut layers = Vec::new();
        let (shared, ordinal) = revision::clause(&id.name);
        for patch_id in &self.order {
            let patch = self.patches().find(|p| &p.id == patch_id).unwrap();
            if &patch.target.decl == id {
                layers.push(
                    json!({"id":key(&patch.id),"key":patch.target.key,"advice":patch.advice}),
                );
            } else if ordinal > 0 && patch.target.decl.pkg == id.pkg && patch.target.decl.name == shared
                && guards.get(id).is_some_and(|sites| sites.contains(patch.target.key.as_str())) {
                layers.push(json!({"id":key(&patch.id),"key":patch.target.key,"advice":patch.advice,
                    "owner":key(&patch.target.decl),"condition":true}));
            }
        }
        let (_, unknown) = self.dependencies();
        let unknown = unknown
            .into_iter()
            .filter(|info| info["owner"] == name)
            .collect::<Vec<_>>();
        let (at, _) = self
            .modules()
            .iter()
            .enumerate()
            .find(|(_, m)| m.pkg == id.pkg)
            .unwrap();
        let file = &self.syntax()[at].1;
        let default_arguments = self.default_arguments(file, id, &mut defaults, &mut sites)?;
        let form_arguments = self.form_arguments(file, id, &mut sites)?;
        let active = self.modules()[at].decls.iter().any(|decl| &decl.id == id)
            || self.order.contains(id);
        let normalized = self.modules()[at].decls.iter().find(|d| &d.id == id)
            .and_then(|d| self.registration_revision(d))
            .or_else(|| self.patch_revision(id, definition));
        let revision = diff::revision(normalized.as_ref().unwrap_or(definition))?;
        let mut info = json!({"id":name,"version":self.version(),"definition":definition,"revision":revision,
            "origin":self.origins[name],"members":members,"editableBody":self.published_body(file,id)?,
            "introducedBody":self.introduced_body(file,id)?,"defaultArguments":default_arguments,
            "declarationForm":self.declaration_form(at, id),
            "condition":self.inspect_condition(file,id)?,"order":order,"active":active,
            "registryChecks":self.registry_checks(id),"registrations":self.registrations(id),
            "sites":sites,"anonymous":anonymous,"uses":uses,"layers":layers,"dispatch":dispatch,
            "stateRoots":roots,"unknown":unknown});
        let [signature, introduced] = self.inspect_signature(file, id)?;
        if !signature.is_null() {
            info["editableSignature"] = signature;
            info["introducedSignature"] = introduced;
        }
        if !form_arguments.is_empty() {
            info["formArguments"] = Value::Array(form_arguments);
        }
        if let Some(patch) = self.patches().find(|patch| &patch.id == id) {
            if matches!(patch.advice, faux::core::Advice::ExtraCase { .. }) {
                info["patternReferences"] = json!(self.case_members(patch, &fields));
            }
            info["editableTarget"] = fields::editable_target(&patch.target, &member_bodies);
            self.introduced_target(id, &mut info);
        }
        // 外部实现仍为未知。列出本版所有实际调用形，让工具按布局构造试验记录。
        if unknown.iter().any(|item| item["kind"] == "external") {
            match self.analysis_program() {
                Ok(loaded) => {
                    let layouts = crate::evolution::ReplayLayouts::new(&loaded, Some(self));
                    info["externalLayouts"] = json!(layouts.choices(name));
                }
                Err(reason) => info["unavailable"] = json!(reason),
            }
        }
        Ok(info)
    }

    pub(crate) fn reintroduced<'a>(&'a self, next: &'a Release) -> impl Iterator<Item = &'a String> {
        next.origins.iter().filter_map(|(id, origin)| {
            let old = self.origins.get(&*next.address_in(self, id)?)?;
            (old != origin).then_some(id)
        })
    }

    pub fn impact(&self, next: &Release) -> Value {
        let before = self.revision_definitions();
        let after = next.revision_definitions();
        // 改名前后是同一个声明，不算一删一增。
        let renames = self.renames(next);
        let renamed = renames
            .iter()
            .map(|(old, new)| (key(old), key(new)))
            .collect::<BTreeMap<_, _>>();
        // 名字让给另一条声明时，同一个地址在两版中不是同一个声明。
        let added = after
            .keys()
            .filter(|id| {
                let old = next.address_in(self, id);
                old.is_none_or(|old| !before.contains_key(&*old))
            })
            .collect::<Vec<_>>();
        let removed = before
            .keys()
            .filter(|id| {
                let current = self.address_in(next, id);
                current.is_none_or(|name| !after.contains_key(&*name))
            })
            .collect::<Vec<_>>();
        let changed = after
            .keys()
            .filter(|id| {
                next.address_in(self, id).as_deref() == Some(id.as_str())
                    && before.get(*id).is_some_and(|old| *old != after[*id])
            })
            .collect::<Vec<_>>();
        let old_fields = self.fields();
        let fields = next.fields();
        let previous = |id: &str| old_fields.get(&*next.address_in(self, id)?);
        let new_members = fields
            .keys()
            .filter(|id| previous(id).is_none())
            .collect::<Vec<_>>();
        let removed_members = old_fields
            .keys()
            .filter(|id| {
                let current = self.address_in(next, id);
                current.is_none_or(|name| !fields.contains_key(&*name))
            })
            .collect::<Vec<_>>();
        let changed_members = fields
            .keys()
            .filter(|id| {
                previous(id).is_some_and(|old| {
                    self.member_content(old) != next.member_content(&fields[*id])
                })
            })
            .collect::<Vec<_>>();
        let reintroduced = self.reintroduced(next).collect::<Vec<_>>();
        let mut users = BTreeMap::<String, BTreeSet<String>>::new();
        for (name, items) in self.dependencies().0 {
            let items = items.into_iter().map(|user| self.reported_address(next, user));
            users.entry(self.reported_address(next, name)).or_default().extend(items);
        }
        let (new_users, unknown) = next.dependencies();
        let mut affected = BTreeSet::new();
        let withdrawn = removed.iter().chain(&removed_members);
        let mut pending = withdrawn
            .map(|name| self.reported_address(next, (*name).clone()))
            .collect::<Vec<_>>();
        let current = added
            .iter()
            .chain(&changed)
            .chain(&reintroduced)
            .chain(&new_members)
            .chain(&changed_members);
        pending.extend(current.copied().chain(renamed.values()).cloned());
        for module in self.modules().iter().chain(next.modules()) {
            if self.modules().iter().find(|m| m.pkg == module.pkg)
                != next.modules().iter().find(|m| m.pkg == module.pkg)
            {
                pending.extend(module.extensions.iter().map(|e| key(&e.target)));
            }
        }
        while let Some(id) = pending.pop() {
            if affected.insert(id.clone()) {
                for graph in [&users, &new_users] {
                    if let Some(items) = graph.get(&id) {
                        pending.extend(items.iter().cloned());
                    }
                }
            }
        }
        let mut report = json!({"base":self.version(),"target":next.version(),"added":added,"removed":removed,
            "members":{"added":new_members,"removed":removed_members,"changed":changed_members},
            "changed":changed,"reintroduced":reintroduced,"affected":affected,"unknown":unknown});
        if !renamed.is_empty() {
            report["renamed"] = json!(renamed);
        }
        if let Some(base) = self.project_revision() {
            report["baseProjectRevision"] = json!(base);
        }
        if let Some(target) = next.project_revision() {
            report["targetProjectRevision"] = json!(target);
        }
        report
    }
}
