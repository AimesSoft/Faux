//! 修改体时保留引入时的包和绑定。发布物只需当前语法及有修订的包的初始记录，
//! 不需要沿着历次版本重放变更。
use super::*;
use ast::{Advice, Block, DeclKind, File, Site};

mod choices;
mod additions;
mod bindings;
mod closures;
mod condition;
mod forms;
mod generated;
mod members;
mod parameters;
mod retarget;
mod sources;
pub(super) use additions::{Function, plain_function};
pub(super) use retarget::Retarget;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BodyEdit {
    revise: String,
    parameter: Option<String>,
    #[serde(rename = "formArgument")]
    form_argument: Option<usize>,
    #[serde(default)]
    condition: bool,
    body: syntax::Input,
    #[serde(default)]
    targets: BTreeMap<String, String>,
}

impl BodyEdit {
    fn owner(&self, id: &Id) -> Id {
        if self.condition { condition::owner(id) } else { id.clone() }
    }

    // 编制后的变更只带结构。接收端重查绑定及类型，无需再次解析文本。
    pub(super) fn pinned(self, mut edit: Value) -> Check<Value> {
        if let syntax::Input::Text(text) = self.body {
            edit["body"] = json!(syntax::parsed_body(&text, &self.revise)?);
        }
        Ok(edit)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Introduction {
    pub file: File,
    pub dependencies: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    group: Option<sources::Group>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    closures: Vec<closures::Source>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    selectors: BTreeMap<String, retarget::Original>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    additions: Vec<additions::Addition>,
}

pub(super) type Introductions = BTreeMap<String, Introduction>;
type Targets = BTreeMap<Id, String>;

pub(super) fn dependencies(release: &Release, module: &Artifact) -> BTreeSet<String> {
    unconfirmed_dependencies(release, module, &BTreeSet::new())
}

// 仅明确转移的选择器可以引用重交的同名模块。带 anchor 的引入是选择器的
// 接口副本，逐条从 patch 或条件取出目标。普通引入、条件体、偏序仍独立检查。
pub(super) fn unconfirmed_dependencies(
    release: &Release,
    module: &Artifact,
    moved: &BTreeSet<Id>,
) -> BTreeSet<String> {
    dependencies_except_new_names(release, module, moved, None)
}

// 文件中同时改了定义和使用位置时，包名仍然相同。只有两端的普通
// 导入都在另一版中彻底不存在，才证明已无旧引用。保留任何同名目标、
// 选择器、偏序、条件、扩展或表单的依赖都仍须重交或明确转移。
pub(super) fn renamed_imports(
    base: &Release,
    old: &Artifact,
    result: &Release,
    now: &Artifact,
    moved: &BTreeSet<Id>,
    package: &str,
) -> bool {
    !dependencies_except_new_names(base, old, &BTreeSet::new(), Some(result)).contains(package)
        && !dependencies_except_new_names(result, now, moved, Some(base)).contains(package)
}

fn dependencies_except_new_names(
    release: &Release,
    module: &Artifact,
    moved: &BTreeSet<Id>,
    other: Option<&Release>,
) -> BTreeSet<String> {
    let module = release.complete(module);
    module
        .imports
        .iter()
        .filter(|i| moved.is_empty() || i.anchor.is_none())
        .filter(|i| {
            i.anchor.is_some()
                || !matches!(i.kind, faux::core::Kind::Function | faux::core::Kind::Constant)
                || i.target.derivation().is_some()
                || other.is_none_or(|r| {
                    let name = key(&i.target);
                    !release.origins.contains_key(&name) || r.origins.contains_key(&name)
                })
        })
        .map(|i| &i.target)
        .chain(module.extensions.iter().map(|e| &e.target))
        .chain(release.forms.declarations.iter()
            .filter(|(form, _)| form.pkg == module.pkg)
            .flat_map(|(_, d)| [&d.registry, &d.record].into_iter().chain(d.field_registries.values())))
        .chain(release.forms.applications.iter()
            .filter(|app| release.modules()[app.file].pkg == module.pkg)
            .map(|app| &app.form))
        .chain(module.patches.iter().filter(|p| !moved.contains(&p.id)).map(|p| &p.target.decl))
        .chain(
            module
                .patch_groups
                .iter()
                .flat_map(|group| &group.order)
                .filter(|order| {
                    !order.optional || release.modules().iter().any(|m| m.pkg == order.target.pkg)
                })
                .map(|order| &order.target),
        )
        .chain(
            release
                .conditions
                .iter()
                .filter(|(id, _)| id.pkg == module.pkg)
                .flat_map(|(id, condition)| {
                    (!moved.contains(id)).then_some(&condition.target.decl)
                        .into_iter().chain(&condition.references)
                }),
        )
        .filter(|id| id.pkg != module.pkg)
        .map(|id| id.pkg.clone())
        .chain(release.extension_uses.get(&module.pkg).into_iter().flat_map(|uses| uses.values().cloned()))
        .collect()
}

impl Release {
    // 展开的登记只能看到表和记录，无法区分引入的同名形式。检查同一
    // 声明和同一应用位置的绑定，禁止撤回后自动改用另一个模块的 form。
    pub(super) fn check_form_bindings(&self, result: &Release, removed: &BTreeSet<String>) -> Check<()> {
        for (id, definition) in &self.forms.declarations {
            if !removed.contains(&id.pkg) && result.forms.declarations.get(id) != Some(definition) {
                return Err(format!("声明形式 {} 的绑定已变化", key(id)));
            }
        }
        fn applications(release: &Release) -> BTreeMap<&str, Vec<&Id>> {
            let mut uses = BTreeMap::<&str, Vec<&Id>>::new();
            for app in &release.forms.applications {
                uses.entry(&release.modules()[app.file].pkg).or_default().push(&app.form);
            }
            uses
        }
        let candidate = applications(result);
        for (pkg, forms) in applications(self) {
            if !removed.contains(pkg) && candidate.get(pkg) != Some(&forms) {
                return Err(format!("{pkg} 的声明形式绑定已变化"));
            }
        }
        Ok(())
    }
}

fn advice_body(advice: &mut Advice) -> Option<&mut Block> {
    match advice {
        Advice::Around { body, .. }
        | Advice::Replace { body, .. }
        | Advice::Before(body)
        | Advice::After { body, .. }
        | Advice::Map { body, .. }
        | Advice::Case { body, .. } => Some(body),
        Advice::Adjust { .. } => None,
    }
}

fn discard_args(body: &Block, args: &mut std::collections::HashMap<ast::NodeId, ast::Type>) {
    faux::walk::block(body, &mut |_| {}, &mut |expr| {
        args.remove(&expr.id);
    });
}

// 只抹去 revise 能独立替换的部分。选择器和目标的对应需另行确认。
pub(super) fn without_bodies(file: &File) -> File {
    let mut template = file.clone();
    template.nodes = 0;
    members::erase(&mut template);
    let mut erase = |body: &mut Block| {
        discard_args(body, &mut template.state_args);
        body.stmts.clear();
        body.id = ast::NodeId(0);
        body.pos = Pos { line: 0, col: 0 };
    };
    for (_, app) in &mut template.applications {
        if let Some(body) = app.routine.body.as_mut() {
            erase(body);
        }
    }
    for decl in &mut template.decls {
        match &mut decl.kind {
            DeclKind::Routine(routine) => {
                if let Some(body) = &mut routine.body {
                    erase(body);
                }
            }
            DeclKind::Generate { body, .. } => erase(body),
            DeclKind::Patch(patch) => {
                for body in patch.advice.iter_mut().filter_map(advice_body) {
                    erase(body);
                }
            }
            _ => {}
        }
    }
    template
}

// 不能借由携带旧的引入记录使不同的类型、字段、根、参数或词法声明同源。
fn signature(file: &File, introduction: &Introduction) -> Check<Vec<u8>> {
    let mut template = without_bodies(file);
    for decl in &mut template.decls {
        if let DeclKind::Patch(patch) = &mut decl.kind {
            patch.site = Site::Boundary;
            if introduction.selectors.contains_key(&patch.name) {
                patch.target.clear();
            }
        }
    }
    serde_json::to_vec(&template).map_err(|e| e.to_string())
}

pub(super) fn validate(release: &Release) -> Check<()> {
    let files = release.syntax();
    let introductions = &release.archive.introductions;
    if introductions.is_empty() {
        return Ok(());
    }
    let current = files
        .iter()
        .map(|(_, file)| (file.module.join("."), file))
        .collect::<BTreeMap<_, _>>();
    for (pkg, initial) in introductions {
        syntax::validate(&initial.file)?;
        let template = initial.with_additions(release, pkg)?;
        let file = current
            .get(pkg)
            .ok_or_else(|| format!("引入记录失去目标：{pkg}"))?;
        closures::validate(release, file, &initial.closures)?;
        retarget::validate(release, pkg, initial)?;
        if signature(&template, initial)? != signature(file, initial)? {
            return Err(format!("修订与引入记录的声明不一致：{pkg}"));
        }
        if initial.group.is_none()
            && let Some(missing) = initial
                .dependencies
                .iter()
                .find(|dep| *dep == pkg || !current.contains_key(*dep))
        {
            return Err(format!("引入记录的依赖不符：{pkg} → {missing}"));
        }
    }
    Ok(())
}

pub(super) fn clause(name: &str) -> (&str, usize) {
    name.rsplit_once('@')
        .and_then(|(base, n)| Some((base, n.parse::<usize>().ok()?.checked_sub(1)?)))
        .unwrap_or((name, 0))
}

fn same_body(
    left: &Block,
    right: &Block,
    args: &std::collections::HashMap<ast::NodeId, ast::Type>,
) -> Check<bool> {
    Ok(comparable_body(left, args)? == comparable_body(right, args)?)
}

pub(super) fn comparable_body(
    block: &Block,
    args: &std::collections::HashMap<ast::NodeId, ast::Type>,
) -> Check<Value> {
    fn plain(tree: &mut Value) {
        match tree {
            Value::Object(fields) => {
                fields.remove("id");
                fields.remove("pos");
                fields.values_mut().for_each(plain);
            }
            Value::Array(items) => items.iter_mut().for_each(plain),
            _ => {}
        }
    }
    let mut types = vec![];
    faux::walk::block(block, &mut |_| {}, &mut |expr| {
        types.push(args.get(&expr.id))
    });
    let mut tree = serde_json::to_value((block, types)).map_err(|e| e.to_string())?;
    plain(&mut tree);
    Ok(tree)
}

fn replace(file: &mut File, id: &Id, edit: &BodyEdit) -> Check<()> {
    let (name, number) = clause(&id.name);
    if let Some(index) = syntax::state(file, id) {
        let previous = syntax::expression(file, id)
            .map(|expr| syntax::expression_block(file, expr))
            .transpose()?;
        let next = match &edit.body {
            syntax::Input::Implicit { default: true } => {
                let previous = previous.ok_or_else(|| format!("重复修订：{}", edit.revise))?;
                discard_args(&previous, &mut file.state_args);
                None
            }
            syntax::Input::Implicit { default: false } => return Err("default 必须为 true".into()),
            _ => Some(if let Some(previous) = previous {
                members::replacement(file, edit, &previous)?
            } else {
                let block = edit.body.insert(file, &edit.revise)?;
                members::expression(file, block)?
            }),
        };
        let DeclKind::State { value, .. } = &mut file.decls[index].kind else {
            unreachable!()
        };
        *value = next;
        return Ok(());
    }
    if let Some(expr) = syntax::expression(file, id) {
        let previous = syntax::expression_block(file, expr)?;
        let expr = members::replacement(file, edit, &previous)?;
        let destination = file
            .decls
            .iter_mut()
            .find_map(|decl| match &mut decl.kind {
                DeclKind::Const { name, value, .. } if name == &id.name => Some(value),
                DeclKind::Patch(patch) if patch.name == name => {
                    match patch.advice.get_mut(number)? {
                        Advice::Adjust { amount, .. } => Some(amount),
                        _ => None,
                    }
                }
                _ => None,
            })
            .ok_or_else(|| format!("表达式目标丢失：{}", edit.revise))?;
        *destination = expr;
        return Ok(());
    }
    let body = edit.body.insert(file, &edit.revise)?;
    let previous = file
        .decls
        .iter_mut()
        .find_map(|decl| match &mut decl.kind {
            DeclKind::Routine(routine) if routine.name.join(".") == id.name => {
                routine.body.as_mut()
            }
            DeclKind::Generate { name, body, .. } if name == &id.name => Some(body),
            DeclKind::Patch(patch) if patch.name == name => {
                patch.advice.get_mut(number).and_then(advice_body)
            }
            _ => None,
        })
        .or_else(|| {
            file.applications
                .iter_mut()
                .find(|(_, app)| app.routine.body.is_some() && app.routine.name.join(".") == id.name)
                .and_then(|(_, app)| app.routine.body.as_mut())
        })
        .ok_or_else(|| format!("没有可修订的函数或子句体：{}", edit.revise))?;
    if same_body(previous, &body, &file.state_args)? {
        return Err(format!("重复修订：{}", edit.revise));
    }
    discard_args(previous, &mut file.state_args);
    *previous = body;
    Ok(())
}

fn operation<'a>(release: &'a Release, patch: &Anchor) -> Option<&'a Node> {
    let nodes = release.nodes(&patch.decl);
    let node = nodes.iter().copied().find(|n| n.key == patch.key)?;
    // 整个调用的外层是一个合成块，真正的目标仍在其内部。
    if matches!(node.op, Op::Block) && node.key.ends_with("$expr") {
        let edge = node.edges.first()?;
        return nodes.into_iter().find(|child| child.key == edge.child);
    }
    Some(fields::read_place(node, &nodes).unwrap_or(node))
}

impl Release {
    pub(super) fn revise(
        &self,
        files: &mut [Syntax],
        removed: &BTreeSet<String>,
        added: &[Syntax],
        edits: Vec<BodyEdit>,
        moves: &[Retarget],
        appending: &BTreeSet<String>,
    ) -> Check<(Introductions, Targets)> {
        let mut introductions = self.archive.introductions.clone();
        introductions.retain(|name, _| !removed.contains(name));
        let mut targets = Targets::new();
        // 安装或撤回可选排序目标会改变当前绑定，不改变原包的引入身份。
        let added = added
            .iter()
            .map(|(_, file)| file.module.join("."))
            .collect::<BTreeSet<_>>();
        let changed_orders = self
            .modules()
            .iter()
            .filter(|module| {
                !removed.contains(&module.pkg)
                    && module
                        .patch_groups
                        .iter()
                        .flat_map(|group| &group.order)
                        .any(|edge| {
                            edge.optional
                                && (removed.contains(&edge.target.pkg)
                                    || added.contains(&edge.target.pkg))
                        })
            })
            .collect::<Vec<_>>();
        if edits.is_empty() && changed_orders.is_empty() && moves.is_empty() && appending.is_empty() {
            return Ok((introductions, targets));
        }
        let groups = self.introduction_groups()?;
        let mut changed = BTreeSet::new();
        let mut changed_parameters = BTreeSet::new();
        let mut changed_conditions = BTreeSet::new();
        let mut changed_arguments = BTreeSet::new();
        let mut remember = |pkg: &str| -> Check<usize> {
            let index = files
                .iter()
                .position(|(_, f)| f.module.join(".") == pkg)
                .ok_or_else(|| format!("找不到要修订的模块：{pkg}"))?;
            if introductions.get(pkg).is_some_and(|i| i.group.is_some()) {
                return Ok(index);
            }
            let group = &groups[pkg];
            for name in group.packages() {
                if removed.contains(name)
                    || introductions.get(name).is_some_and(|i| i.group.is_some())
                {
                    continue;
                }
                let module = self
                    .modules()
                    .iter()
                    .find(|m| m.pkg == name)
                    .ok_or_else(|| format!("初次引入的模块不存在：{name}"))?;
                let initial = introductions.entry(name.to_owned()).or_insert_with(|| {
                    let file = &files
                        .iter()
                        .find(|(_, f)| f.module.join(".") == name)
                        .unwrap()
                        .1;
                    Introduction {
                        file: file.clone(),
                        dependencies: dependencies(self, module),
                        group: None,
                        closures: vec![],
                        selectors: BTreeMap::new(),
                        additions: vec![],
                    }
                });
                initial.group = Some(group.clone());
            }
            Ok(index)
        };
        for module in changed_orders {
            remember(&module.pkg)?;
        }
        for edit in moves {
            remember(&qualified(&edit.retarget)?.pkg)?;
        }
        let fields = self.fields();
        let mut prepared = vec![];
        let mut changed_files = appending.clone();
        for pkg in appending {
            remember(pkg)?;
        }
        for edit in &edits {
            let id = batch::target(&edit.revise)?;
            let field = fields.get(&edit.revise);
            if field.is_none() && !self.origins.contains_key(&edit.revise) {
                return Err(format!("目标没有可修订的体：{}", edit.revise));
            }
            if let Some(index) = edit.form_argument {
                if edit.condition || edit.parameter.is_some() || self.form_index(&id).is_none()
                    || !changed_arguments.insert((id.clone(), index))
                {
                    return Err(format!("登记实参无效或重复：{} {index}", edit.revise));
                }
            } else if edit.condition {
                if !self.conditions.contains_key(&id)
                    || edit.parameter.is_some()
                    || !changed_conditions.insert(condition::owner(&id))
                {
                    return Err(format!("条件修订无效或重复：{}", edit.revise));
                }
            } else if let Some(parameter) = &edit.parameter {
                if field.is_some() || !changed_parameters.insert((id.clone(), parameter.clone())) {
                    return Err(format!("目标参数无效或重复：{} {parameter}", edit.revise));
                }
            } else if !changed.insert(id.clone()) {
                return Err(format!("目标重复：{}", edit.revise));
            }
            let package = field.map_or(&id.pkg, |field| &self.modules()[field.package].pkg);
            changed_files.insert(package.clone());
            let index = remember(package)?;
            prepared.push((index, id.clone(), field, edit));
            let owner = field.and_then(fields::Field::body_owner).cloned()
                .unwrap_or_else(|| edit.owner(&id));
            for (dependent, anchor) in &edit.targets {
                let dependent = qualified(dependent)?;
                let (_, old) = self
                    .selectors()
                    .find(|(p, target)| **p == dependent && target.decl == owner)
                    .ok_or_else(|| format!("{} 没有作用于 {}", key(&dependent), edit.revise))?;
                if self.parameter(old) != edit.parameter.as_deref()
                    || self.in_condition(old) != edit.condition
                    || self.form_argument(old) != edit.form_argument
                {
                    return Err(format!("{} 的目标不在被修订的体中", key(&dependent)));
                }
                if old.key == "$entry" || anchor.is_empty() || anchor == "$entry" {
                    return Err("内部位置的对应不能改变为声明边界".into());
                }
                remember(&dependent.pkg)?;
                // 一个 patch 中的多个通知共用同一个选择器，必须共同转移。
                let (name, _) = clause(&dependent.name);
                for (peer, _) in self
                    .selectors()
                    .filter(|(p, _)| p.pkg == dependent.pkg && clause(&p.name).0 == name)
                {
                    if let Some(existing) = targets.insert(peer.clone(), anchor.clone())
                        && existing != *anchor
                    {
                        return Err(format!(
                            "子句组对应有歧义：{} → {existing}, {anchor}",
                            key(&dependent)
                        ));
                    }
                }
            }
        }
        // 生成节点会随文件中的其他修订移动。保留补丁的原始选择器，供重开核对。
        for (id, &(host, node)) in self.position_sites.iter() {
            if node.0 > self.syntax()[host].1.nodes
                && changed_files.contains(&self.modules()[host].pkg)
                && !removed.contains(&id.pkg)
            {
                remember(&id.pkg)?;
            }
        }
        self.remember_closures(
            &changed,
            &changed_parameters,
            &changed_conditions,
            &changed_arguments,
            &mut introductions,
        )?;
        for (index, id, field, edit) in prepared {
            if let Some(position) = edit.form_argument {
                self.replace_form_argument(&mut files[index].1, &id, position, edit)?;
            } else if edit.condition {
                condition::replace(&mut files[index].1, &id, edit)?;
            } else if let Some(parameter) = &edit.parameter {
                parameters::replace(&mut files[index].1, &id, parameter, edit)?;
            } else if let Some(field) = field {
                field.replace(&mut files[index].1, edit)?;
            } else if let Some(at) = self.entry_index(&files[index].1, &id) {
                let file = &mut files[index].1;
                let DeclKind::Define(entry) = &file.decls[at].kind else {
                    unreachable!()
                };
                let original = syntax::expression_block(file, &entry.value)?;
                let value = members::replacement(file, edit, &original)?;
                let DeclKind::Define(entry) = &mut file.decls[at].kind else {
                    unreachable!()
                };
                entry.value = value;
            } else if id.derivation().is_some() {
                closures::replace(self, &mut files[index].1, &id, edit)?;
            } else {
                replace(&mut files[index].1, &id, edit)?;
            }
        }
        closures::prune(self, files, &mut introductions);
        for (id, anchor) in &targets {
            let (_, old) = self.selectors().find(|(p, _)| *p == id).unwrap();
            let member = fields.values().find(|f| f.body_owner() == Some(&old.decl)).map(fields::Field::id);
            let site = batch::site(self, files, member.as_ref().unwrap_or(&old.decl), anchor);
            let file = &mut files
                .iter_mut()
                .find(|(_, f)| f.module.join(".") == id.pkg)
                .unwrap()
                .1;
            let (name, _) = clause(&id.name);
            let patch = file
                .decls
                .iter_mut()
                .find_map(|decl| match &mut decl.kind {
                    DeclKind::Patch(patch) if patch.name == name => Some(patch),
                    _ => None,
                })
                .ok_or_else(|| format!("子句来源丢失：{}", key(id)))?;
            patch.site = site;
        }
        Ok((introductions, targets))
    }

    pub(super) fn check_targets(
        &self,
        next: &Release,
        include: impl Fn(&Id) -> bool,
        targets: &Targets,
    ) -> Check<()> {
        let generated = self.batch_generated_targets(next, &include)?;
        self.check_generated_targets(next, include, targets, &generated)
    }

    pub(super) fn check_generated_targets(
        &self,
        next: &Release,
        include: impl Fn(&Id) -> bool,
        targets: &Targets,
        generated: &Targets,
    ) -> Check<()> {
        for (id, old) in self
            .selectors()
            .filter(|(id, _)| include(id))
        {
            let (_, now) = next
                .selectors()
                .find(|(other, _)| *other == id)
                .ok_or_else(|| format!("子句丢失：{}", key(id)))?;
            // 自动迁移只更新预期节点号。仍须复查操作、类型、效果与捕获。
            let expected = targets.get(id).or_else(|| generated.get(id)).unwrap_or(&old.key);
            let same_captures = || {
                let Some(before) = self.patches().find(|p| &p.id == id) else { return false };
                let Some(after) = next.patches().find(|p| &p.id == id) else { return false };
                if before.api.captures.is_empty() || before.api.captures == after.api.captures {
                    return true;
                }
                let pkg = &old.decl.pkg;
                let Some(left) = self.definitions_by_module().find(|m| &m.pkg == pkg) else { return false };
                let Some(right) = next.definitions_by_module().find(|m| &m.pkg == pkg) else { return false };
                // 只修订通知体时允许作者主动改变捕获。修改了宿主时，须复核局部对应。
                self.nodes(&old.decl) == next.nodes(&now.decl)
                    || faux::lineage::same_captures(left, right, old, &before.api.captures, &after.api.captures)
            };
            // 同名锚点不保证仍在调用原来的函数，显式对应之外还要核对操作与类型。
            let same_operation = || {
                if self.parameter(old) != next.parameter(now)
                    || self.form_argument(old) != next.form_argument(now)
                {
                    return false;
                }
                let old_node = operation(self, old);
                let new_node = operation(next, now);
                old_node.zip(new_node).is_some_and(|(a, b)| {
                    let same_target = match (
                        self.registry_lookup(&old.decl, a),
                        next.registry_lookup(&now.decl, b),
                    ) {
                        // 同一可选条目的有无可以变化，改查另一个条目需要显式对应。
                        (Some((left, lkey, _)), Some((right, rkey, _))) => {
                            left == right && lkey == rkey
                        }
                        (None, None) => a.op == b.op
                            && (!matches!(a.op, Op::Field { .. }) ||
                                fields::projected(a, &self.nodes(&old.decl)) == fields::projected(b, &next.nodes(&now.decl)))
                            && (a.op != Op::CallFn || self.call_bindings(&old.decl)
                                .zip(next.call_bindings(&now.decl)).is_some_and(|(before, after)| before.same_source(&after, a, b))),
                        _ => false,
                    };
                    same_target && a.ty == b.ty && a.access == b.access && a.tick == b.tick
                })
            };
            if now.decl != old.decl
                || now.key != *expected
                || self.in_condition(old) != next.in_condition(now)
                || old.key != "$entry" && !targets.contains_key(id) && !same_operation()
            {
                return Err(format!(
                    "{} 的对应未确认：原位置 {} @ {}，预期 {}，候选 {} @ {}",
                    key(id),
                    key(&old.decl),
                    old.key,
                    expected,
                    key(&now.decl),
                    now.key
                ));
            }
            if old.key != "$entry" && !targets.contains_key(id) && !same_captures() {
                return Err(format!("{} 的捕获对应未确认：{} @ {}", key(id), key(&old.decl), old.key));
            }
        }
        Ok(())
    }

    pub(super) fn call_bindings(&self, owner: &Id) -> Option<faux::lineage::CallBindings<'_>> {
        let module = self.definitions_by_module().find(|m| m.pkg == owner.pkg)?;
        faux::lineage::CallBindings::new(self.nodes(owner)).with_captures(module, owner)
    }
}

// 修改函数体可以增删匿名函数。源声明和子句排在派生体前面，序号不因此移动。
pub(super) fn definition_order<'a>(
    module: &'a Artifact,
    file: &'a File,
) -> impl Iterator<Item = Id> + 'a {
    let decls = module.decls.iter().map(|decl| &decl.id);
    let generated = |id: &&Id| id.derivation().is_some() || id.name.starts_with("$default.");
    // 静态条件开关不改变同包后续子句的局部序号。
    let patches = file
        .decls
        .iter()
        .filter_map(|decl| match &decl.kind {
            DeclKind::Patch(patch) => Some(patch),
            _ => None,
        })
        .flat_map(move |patch| {
            (0..patch.advice.len()).map(move |n| {
                let name = if n == 0 {
                    patch.name.clone()
                } else {
                    format!("{}@{}", patch.name, n + 1)
                };
                Id::named(module.pkg.clone(), name)
            })
        });
    decls
        .clone()
        .filter(move |id| !generated(id))
        .cloned()
        .chain(patches)
        .chain(decls.filter(generated).cloned())
}
