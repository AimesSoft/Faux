use crate::{Script, link::{Check, IdentityLedger, key}};
use faux::{core::*, lineage::{self, Publication}};
use serde::Serialize;
use faux_exec::abi::Names;

pub struct Ledger<'a>(pub &'a Publication);

pub struct Ledgers<'a>(pub &'a [Publication]);

fn import_identity(import: &Import, steps: &[&lineage::Revision]) -> Vec<Issue> {
    let mut issues = vec![];
    let label = key(&import.target);
    let target = match lineage::follow(import.target.clone(), steps, |step| &step.declarations) {
        Ok(target) => Some(target),
        Err(message) => { issues.push(issue(&label, message)); None }
    };
    if let Some(anchor) = &import.anchor {
        let from = Anchor { decl: import.target.clone(), key: anchor.clone() };
        if let Err(message) = lineage::follow(from, steps, |step| &step.anchors) {
            issues.push(issue(&format!("{label} @ {anchor}"), message));
        }
    }
    if target.is_some() && matches!(import.kind, Kind::Record | Kind::UniqueRecord | Kind::Component | Kind::Resource) {
        for member in &import.members {
            let from = lineage::FieldId { owner: import.target.clone(), name: member.name.clone() };
            if let Err(message) = lineage::follow(from, steps, |step| &step.fields) {
                issues.push(issue(&format!("{label}.{}", member.name), message));
            }
        }
    }
    issues
}

impl IdentityLedger for Ledgers<'_> {
    fn translate(&self, mut artifact: Artifact, base: &str) -> Check<Artifact> {
        let mut relocation = crate::relocate::Relocation::default();
        let hosts = self.0.iter().filter(|host| artifact.imports.iter().any(|import| import.target.pkg == host.artifact.pkg)).collect::<Vec<_>>();
        for host in &hosts {
            Ledger(host).resolve_package(&mut artifact, base, &mut relocation)?;
        }
        relocation.artifact(&mut artifact)?;
        for host in hosts {
            Ledger(host).complete_package(&mut artifact)?;
        }
        artifact.base = base.into();
        Ok(artifact)
    }
}

impl IdentityLedger for Ledger<'_> {
    fn translate(&self, artifact: Artifact, base: &str) -> Check<Artifact> {
        if let Some(import) = artifact.imports.iter().find(|import| import.target.pkg != self.0.artifact.pkg) {
            return Err(format!("身份账未覆盖引入的模块：{}", import.target.pkg));
        }
        Ledgers(std::slice::from_ref(self.0)).translate(artifact, base)
    }
}

impl Ledger<'_> {
    fn resolve_import(&self, import: &mut Import, steps: &[&lineage::Revision], relocation: &mut crate::relocate::Relocation) -> Check<()> {
        let target = lineage::follow(import.target.clone(), steps, |step| &step.declarations)
            .map_err(|error| format!("{}：{error}", key(&import.target)))?;
        if matches!(import.kind, Kind::Record | Kind::UniqueRecord | Kind::Component | Kind::Resource) {
            for member in &import.members {
                let from = lineage::FieldId { owner: import.target.clone(), name: member.name.clone() };
                let destination = lineage::follow(from, steps, |step| &step.fields)
                    .map_err(|error| format!("{}.{}：{error}", key(&import.target), member.name))?;
                relocation.fields.insert((import.target.clone(), member.name.clone()), destination);
            }
        }
        if let Some(anchor) = &mut import.anchor {
            let from = Anchor { decl: import.target.clone(), key: anchor.clone() };
            let dest = lineage::follow(from, steps, |step| &step.anchors)
                .map_err(|error| format!("{} @ {anchor}：{error}", key(&import.target)))?;
            if dest.decl != target { return Err("锚点与其声明迁移不一致".into()); }
            *anchor = dest.key;
        }
        relocation.declarations.insert(import.target.clone(), target);
        Ok(())
    }

    fn resolve_package(&self, artifact: &mut Artifact, base: &str, relocation: &mut crate::relocate::Relocation) -> Check<()> {
        let steps = lineage::path(&self.0.revisions, &artifact.base, base)?;
        let relocate = |anchor: Anchor| {
            let label = format!("{} @ {}", key(&anchor.decl), anchor.key);
            lineage::follow(anchor, &steps, |step| &step.anchors).map_err(|error| format!("{label}：{error}"))
        };
        for import in &mut artifact.imports {
            if import.target.pkg != self.0.artifact.pkg { continue; }
            self.resolve_import(import, &steps, relocation)?;
        }
        for patch in &mut artifact.patches {
            if patch.target.decl.pkg != self.0.artifact.pkg { continue; }
            patch.target = relocate(patch.target.clone())?;
        }
        Ok(())
    }

    fn complete_package(&self, artifact: &mut Artifact) -> Check<()> {
        for patch in &mut artifact.patches {
            if patch.target.decl.pkg != self.0.artifact.pkg { continue; }
            if patch.target.key == "$entry" {
                let target = self.decl(&patch.target.decl)?;
                compatible_api(&patch.api, &target.api).map_err(|message| format!("{}：{message}", key(&patch.id)))?;
                patch.api.params.clone_from(&target.api.params);
            }
        }
        for nodes in artifact.decls.iter_mut().map(|decl| &mut decl.default_nodes)
            .chain(artifact.patches.iter_mut().filter_map(|patch| patch.body.as_mut().map(|body| &mut body.nodes))) {
            self.complete(nodes)?;
        }
        for decl in &mut artifact.decls {
            if let Some(body) = &mut decl.body { self.complete(&mut body.nodes)?; }
            for member in &mut decl.members {
                if let Some(tree) = &mut member.fallback_tree { self.complete(&mut tree.body.nodes)?; }
            }
        }
        for member in artifact.extensions.iter_mut().flat_map(|extension| &mut extension.members) {
            if let Some(tree) = &mut member.fallback_tree { self.complete(&mut tree.body.nodes)?; }
        }
        Ok(())
    }

    fn decl(&self, id: &Id) -> Check<&Decl> {
        self.0.artifact.decls.iter().find(|decl| decl.id == *id).ok_or_else(|| format!("引入的声明不存在：{}", key(id)))
    }

    fn complete(&self, nodes: &mut [Node]) -> Check<()> {
        for node in nodes {
            let arguments = matches!(node.op, Op::Arguments { .. });
            let plan = match &mut node.op {
                Op::Arguments { plan } | Op::Apply { plan } | Op::Start { plan } | Op::Schedule { plan } => plan,
                _ => continue,
            };
            let PlanTarget::Decl(id) = &plan.target else { continue; };
            if id.pkg != self.0.artifact.pkg { continue; }
            let decl = self.decl(id)?;
            for (name, _) in &plan.slots {
                if !decl.api.params.iter().any(|slot| slot.key == *name) { return Err(format!("{} 已无参数 `{name}`", key(id))); }
            }
            let types = decl.generics.iter().map(|param| param.name().to_owned()).zip(plan.types.iter().cloned()).collect::<Names<_>>();
            let mut slots = vec![];
            let mut origins = vec![];
            for slot in &decl.api.params {
                let origin = match plan.slots.iter().find(|(name, _)| *name == slot.key) {
                    Some((_, origin)) => origin.clone(),
                    None if slot.default_root.is_some() => Origin::DefaultValue,
                    None => return Err(format!("{} 新增参数 `{}` 没有默认值", key(id), slot.key)),
                };
                origins.push((slot.key.clone(), origin));
                let mut ty = slot.ty.clone();
                crate::lower::instantiate(&mut ty, &types);
                slots.push(ArgSlot { key: slot.key.clone(), ty, mode: slot.mode.clone() });
            }
            plan.slots = origins;
            if arguments { node.ty = Ty::Args { slots }; }
        }
        Ok(())
    }
}

pub(crate) fn compatible_api(old: &Interface, new: &Interface) -> Check<()> {
    let issues = api_issues(old, new);
    if issues.is_empty() { Ok(()) } else { Err(issues.join("；")) }
}

fn api_issues(old: &Interface, new: &Interface) -> Vec<String> {
    let mut issues = vec![];
    if old.result != new.result { issues.push("结果类型改变".into()); }
    for slot in &old.params {
        if !new.params.iter().any(|current| current.key == slot.key && current.ty == slot.ty && current.mode == slot.mode) {
            issues.push(format!("参数 `{}` 不存在或类型、传递方式已改变", slot.key));
        }
    }
    for slot in &new.params {
        if !old.params.iter().any(|prior| prior.key == slot.key) && slot.default_root.is_none() {
            issues.push(format!("新增参数 `{}` 缺默认值", slot.key));
        }
    }
    for slot in &old.captures {
        let capture = new.captures.iter().find(|current| current.key == slot.key);
        let parameter = new.params.iter().find(|current| current.key == slot.key);
        let writable = match capture.or(parameter) {
            Some(current) if current.ty == slot.ty => match current.mode {
                Mode::Inout => Some(true),
                Mode::Own if capture.is_none() => Some(true),
                _ => Some(false),
            },
            _ => None,
        };
        if !writable.is_some_and(|writable| writable || slot.mode == Mode::Ref) {
            issues.push(format!("捕获 `{}` 不存在或类型、传递方式已改变", slot.key));
        }
    }
    issues
}

#[derive(Serialize)]
pub struct Report {
    pub module: String,
    pub shape: Vec<Issue>,
    pub composition: Option<Check<()>>,
    pub behavior: Vec<Issue>,
}

#[derive(Serialize)]
pub struct Issue {
    pub target: String,
    pub message: String,
}

fn issue(target: &str, message: impl Into<String>) -> Issue {
    Issue { target: target.into(), message: message.into() }
}

fn variant_behavior(artifact: &Artifact, target: &Id, output: &mut Vec<Issue>) {
    let ty = Ty::Named { id: target.clone() };
    let label = key(target);
    let mut find = |owner: &Id, nodes: &[Node]| {
        for node in nodes {
            let name = match &node.op {
                Op::Binary { name } if matches!(name.as_str(), "eq" | "ne") => "比较",
                Op::MatchOn { patterns } if patterns.iter().any(|pattern| matches!(pattern, Pattern::Any | Pattern::Bind { .. })) => "通配",
                _ => continue,
            };
            if node.edges.first().is_some_and(|edge| nodes.iter().any(|child| child.key == edge.child && child.ty == ty)) {
                output.push(issue(&format!("{} @ {}", key(owner), node.key), format!("{name}的枚举 {label} 新增了变体，行为可能改变")));
            }
        }
    };
    for decl in &artifact.decls {
        find(&decl.id, &decl.default_nodes);
        if let Some(body) = &decl.body { find(&decl.id, &body.nodes); }
    }
    for patch in &artifact.patches {
        if let Some(body) = &patch.body { find(&patch.id, &body.nodes); }
    }
    for member in artifact.decls.iter().flat_map(|decl| &decl.members).chain(artifact.extensions.iter().flat_map(|extension| &extension.members)) {
        if let Some(tree) = &member.fallback_tree { find(&tree.decl, &tree.body.nodes); }
    }
}

pub fn report(old: &Publication, new: &Publication, module: Artifact) -> Report {
    report_modules(std::slice::from_ref(old), std::slice::from_ref(new), module)
}

pub fn report_modules(old: &[Publication], new: &[Publication], module: Artifact) -> Report {
    let mut report = Report { module: module.pkg.clone(), shape: vec![], composition: None, behavior: vec![] };
    let base = &new[0].artifact.base;
    if old.iter().any(|host| host.artifact.base != module.base) {
        report.shape.push(issue(&report.module, "模组的编译版本与所给旧本体不符"));
        return report;
    }
    let mut migrated = module.clone();
    let mut originals = vec![];
    let mut relocation = crate::relocate::Relocation::default();
    if &module.base != base {
        migrated.imports.clear();
        for original in &module.imports {
            let mut import = original.clone();
            let label = key(&import.target);
            let Some(host) = new.iter().find(|host| host.artifact.pkg == import.target.pkg) else {
                report.shape.push(issue(&label, "找不到引入的本体模块"));
                continue;
            };
            let outcome = lineage::path(&host.revisions, &module.base, base).and_then(|steps| {
                let issues = import_identity(&import, &steps);
                if !issues.is_empty() {
                    report.shape.extend(issues);
                    return Ok(false);
                }
                Ledger(host).resolve_import(&mut import, &steps, &mut relocation)?;
                Ok(true)
            });
            match outcome {
                Ok(true) => { originals.push(original); migrated.imports.push(import); }
                Ok(false) => (),
                Err(message) => report.shape.push(issue(&label, message)),
            }
        }
        for patch in &mut migrated.patches { relocation.id(&mut patch.target.decl); }
        if let Err(message) = relocation.artifact(&mut migrated) {
            report.shape.push(issue(&report.module, message));
            return report;
        }
    } else { originals.extend(&module.imports); }
    for (original, import) in originals.into_iter().zip(&migrated.imports) {
        let label = key(&import.target);
        let Some(decl) = new.iter().flat_map(|host| &host.artifact.decls).find(|decl| decl.id == import.target) else {
            report.shape.push(issue(&label, "引入的声明不存在"));
            continue;
        };
        let mut error = |message| report.shape.push(issue(&label, message));
        if decl.kind != import.kind { error(format!("种类从 {:?} 改成 {:?}", import.kind, decl.kind)); }
        if import.uses.contains(&Usage::Copy) && decl.kind == Kind::UniqueRecord {
            error("当前类型不可复制，模组需要复制整个值".into());
        }
        if (decl.effects.read && !import.allowed.read) || (decl.effects.write && !import.allowed.write)
            || (decl.effects.suspend && !import.allowed.suspend) { error("效果超出引入上限".into()); }
        for member in &import.members {
            match decl.members.iter().find(|current| current.name == member.name) {
                None => error(format!("成员 `{}` 不存在", member.name)),
                Some(current) if current.ty != member.ty => error(format!("成员 `{}` 的类型改变", member.name)),
                _ => (),
            }
        }
        let entry = import.anchor.as_deref().is_none_or(|anchor| anchor == "$entry");
        if entry && (import.anchor.is_some() || import.uses.contains(&Usage::Call)) {
            for message in api_issues(&import.api, &decl.api) { error(message); }
        }
        if let Some(anchor) = import.anchor.as_deref().filter(|anchor| *anchor != "$entry") {
            let nodes = decl.default_nodes.iter().chain(decl.body.iter().flat_map(|body| &body.nodes));
            if let Some(node) = nodes.clone().find(|node| node.key == anchor) {
                let binding = matches!(node.op, Op::Bind { .. } | Op::Alias { .. });
                let result = if binding { Ty::Prim { name: "unit".into() } } else { node.ty.clone() };
                let mut params = vec![];
                if let Op::Apply { plan } = &node.op
                    && let Some(arguments) = nodes.clone().find(|child| child.key == node.edges[0].child)
                    && let Ty::Args { slots } = &arguments.ty {
                    let target = match &plan.target {
                        PlanTarget::Decl(id) => new.iter().flat_map(|host| &host.artifact.decls).find(|decl| decl.id == *id),
                        PlanTarget::Method { .. } => None,
                    };
                    for slot in slots {
                        let default_root = target.and_then(|target| target.api.params.iter().find(|param| param.key == slot.key))
                            .and_then(|param| param.default_root.clone());
                        params.push(Slot { key: slot.key.clone(), ty: slot.ty.clone(), mode: slot.mode.clone(), default_root });
                    }
                }
                let expected = Interface { params: import.api.params.clone(), result: import.api.result.clone(), captures: vec![] };
                for message in api_issues(&expected, &Interface { params, result, captures: vec![] }) {
                    error(format!("锚点 `{anchor}`：{message}"));
                }
            } else {
                error(format!("锚点 `{anchor}` 不存在"));
            }
        }
        if let Some(before) = old.iter().flat_map(|host| &host.artifact.decls).find(|before| before.id == original.target) {
            let old_names: Vec<_> = if let Some(host) = new.iter().find(|host| host.artifact.pkg == import.target.pkg)
                && let Ok(steps) = lineage::path(&host.revisions, &module.base, base)
                && matches!(decl.kind, Kind::Record | Kind::UniqueRecord | Kind::Component | Kind::Resource) {
                before.members.iter().filter_map(|member| lineage::follow(lineage::FieldId {
                    owner: before.id.clone(), name: member.name.clone(),
                }, &steps, |step| &step.fields).ok().map(|field| field.name)).collect()
            } else { before.members.iter().map(|member| member.name.clone()).collect() };
            let added = decl.members.iter().filter(|member| !old_names.contains(&member.name)).collect::<Vec<_>>();
            if decl.kind == Kind::Variant {
                for member in &added {
                    if member.fallback.is_none() && member.fallback_tree.is_none() { error(format!("新增变体 `{}` 缺回退", member.name)); }
                }
                if !added.is_empty() && import.uses.iter().any(|usage| matches!(usage, Usage::Compare | Usage::Wildcard)) {
                    variant_behavior(&migrated, &decl.id, &mut report.behavior);
                }
            } else if import.uses.contains(&Usage::Construct) {
                for member in &added {
                    if member.initial.is_none() { error(format!("新增字段 `{}` 缺默认值", member.name)); }
                }
            }
            if entry && import.uses.iter().any(|usage| matches!(usage, Usage::Wrap { .. }))
                && decl.api.params.iter().any(|slot| !before.api.params.iter().any(|old| old.key == slot.key)) {
                for patch in migrated.patches.iter().filter(|patch| patch.target.decl == decl.id && patch.target.key == "$entry" && patch.advice == Advice::Around) {
                    report.behavior.push(issue(&key(&patch.id), format!("包围的声明 {label} 新增了参数")));
                }
            }
        }
    }
    if report.shape.is_empty() {
        let script = Script { frames: 0, call: None, inputs: vec![], budget: crate::budget(), fuel: crate::fuel(), depth: crate::depth() };
        let mut artifacts = new.iter().map(|host| host.artifact.clone()).collect::<Vec<_>>();
        artifacts.push(module);
        report.composition = Some(crate::load_modules_with_ledger(artifacts, new.len(), &script, Some(&Ledgers(new)))
            .and_then(|loaded| loaded.program.check()));
    }
    report
}
