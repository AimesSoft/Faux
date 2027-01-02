//! 按第一次出现确定包序。同一包中的源码声明在其原位置展开，前后可插入结构化子句。
//! 先放齐全部声明，最后才解析目标，允许同批声明间的前向引用。
use super::*;
use ast::{Advice, DeclKind};

impl Release {
    /// 独立分发的变更必须绑定同一基础版本。按调用者给出的包序合并，
    /// 保留各份变更的绑定，不用本机可用的标准库改写已固定的依赖。
    pub fn derive_batch(&self, changes: &[Change]) -> Check<Self> {
        self.preview_batch(changes).map(|(_, next)| next)
    }

    /// 产生可保存、查询或申请采用的有序变更。与 derive_batch 共享整批检查。
    pub fn preview_batch(&self, changes: &[Change]) -> Check<(Change, Self)> {
        let mut all = Vec::new();
        let mut removals = BTreeMap::new();
        let mut retargets = BTreeMap::new();
        let mut dependencies = std::collections::HashSet::new();
        for (i, change) in changes.iter().enumerate() {
            if change.base() != self.version() {
                return Err("变更预期的基础版本不符".into());
            }
            if change.project_revision() != self.project_revision() {
                return Err("变更预期的工程修订不符".into());
            }
            let edits = change.edits().as_array().ok_or("变更需要操作数组")?;
            if edits.is_empty() {
                return Err("缺少变更".into());
            }
            document::check_value(change.edits(), 1)?;
            for pkg in edits.iter().filter_map(|e| e.get("remove")?.as_str()) {
                removals.insert(pkg, i);
            }
            for name in edits.iter().filter_map(|e| e.get("retarget")?.as_str()) {
                let id = qualified(name)?;
                let group = revision::clause(&id.name).0;
                for (peer, _) in self.selectors().filter(|(p, _)|
                    p.pkg == id.pkg && revision::clause(&p.name).0 == group)
                {
                    retargets.insert(peer.clone(), i);
                }
            }
            // 两份变化在同一基础上首次使用同一个库时，都会携带完整的库定义。
            // 仅共享逐项相同且标为依赖的编辑。不同路径、版本或显式声明仍须报冲突。
            for edit in edits {
                if changes.len() > 1 && edit["dependency"] == true && !dependencies.insert(edit) {
                    continue;
                }
                all.push(edit.clone());
            }
        }
        let edits = Value::Array(all);
        let next = self.apply_edits(&edits)?;
        if changes.len() > 1 {
            let parts = changes.iter().map(|change| self.derive(change)).collect::<Check<Vec<_>>>()?;
            // 在整批检查前，新增子句不在基础程序的选择器表中。只检查
            // 合并结果会把它直接编到另一份变更重建的声明或同名调用上。
            for (i, change) in changes.iter().enumerate() {
                let part = &parts[i];
                let others = parts.iter().enumerate().filter(|(at, _)| *at != i).map(|(_, part)| part);
                self.check_independent_signatures(part, &others.collect::<Vec<_>>(), |id| {
                    removals.contains_key(id.pkg.as_str()) || retargets.contains_key(id)
                }, &next)?;
                // 独立修订通知体时，next 和 host 是在原目标上检查的。另一份变更
                // 若要同时改它的目标，需要作为同一个编辑数组重新提交检查。
                for name in change.edits().as_array().unwrap().iter()
                    .filter_map(|edit| edit.get("revise")?.as_str())
                {
                    let id = target(name)?;
                    let clause = Id::named(id.pkg, id.name);
                    if retargets.get(&clause).is_some_and(|owner| *owner != i) {
                        return Err(format!("{} 的修订与目标转移来自不同变更", key(&clause)));
                    }
                }
                for name in change.edits().as_array().unwrap().iter()
                    .filter_map(|edit| edit.get("patch")?.as_str())
                {
                    let id = qualified(name)?;
                    if removals.get(id.pkg.as_str()).is_some_and(|owner| *owner != i)
                        && self.modules().iter().any(|module| module.pkg == id.pkg)
                    {
                        return Err(format!("{} 的所属模块已被另一份变更撤销", key(&id)));
                    }
                }
                let inherited: BTreeSet<_> = self
                    .modules()
                    .iter()
                    .filter(|m| removals.get(m.pkg.as_str()) != Some(&i))
                    .map(|m| m.pkg.clone())
                    .collect();
                part.check_targets(&next, |id| !inherited.contains(&id.pkg)
                    || !self.origins.contains_key(&key(id))
                    || retargets.get(id) == Some(&i),
                    &Default::default())?;
                let removed_elsewhere = removals.iter()
                    .filter(|(_, owner)| **owner != i)
                    .map(|(pkg, _)| (*pkg).to_owned())
                    .collect();
                let moved_elsewhere = retargets.iter()
                    .filter(|(_, owner)| **owner != i)
                    .map(|(id, _)| id.clone())
                    .collect();
                part.check_dependencies(&next, &removed_elsewhere, &moved_elsewhere)?;
                part.check_lexical_bindings(&next, &removed_elsewhere, revision::Pairing::Independent(self), &|_, _| None)?;
            }
        }
        Ok((Change {
            base: self.version.clone(),
            project_revision: self.project_revision().map(String::from),
            edits,
        }, next))
    }
}

pub(super) fn target(text: &str) -> Check<Id> {
    if let Some((_, derived)) = text.split_once("::#derived") {
        let derived: faux::core::DerivedId =
            serde_json::from_str(derived).map_err(|e| e.to_string())?;
        let id = Id::derived(*derived.owner, derived.node);
        if key(&id) == text {
            return Ok(id);
        }
        return Err(format!("派生位置的身份不符：{text}"));
    }
    qualified(text)
}

pub(super) struct Pending {
    id: Id,
    target: Id,
    anchor: String,
    op: String,
    value: Value,
    before: bool,
}

#[derive(Default)]
struct Package {
    source: Option<Syntax>,
    patches: Vec<Pending>,
}

#[derive(Default)]
pub(super) struct Packages {
    order: Vec<String>,
    packages: BTreeMap<String, Package>,
}

impl Packages {
    pub fn has_source(&self, name: &str) -> bool {
        self.packages.get(name).is_some_and(|p| p.source.is_some())
    }

    fn package(&mut self, name: &str) -> &mut Package {
        self.packages.entry(name.into()).or_insert_with(|| {
            self.order.push(name.into());
            Package::default()
        })
    }

    pub fn source(&mut self, file: Syntax) -> Check<()> {
        syntax::validate(&file.1)?;
        let pkg = file.1.module.join(".");
        let package = self.package(&pkg);
        if package.source.replace(file).is_some() {
            return Err(format!("重复声明模块：{pkg}"));
        }
        Ok(())
    }

    pub fn patch(&mut self, id: Id, target: Id, anchor: Option<String>, op: String, value: Value) {
        let package = self.package(&id.pkg);
        package.patches.push(Pending {
            id,
            target,
            anchor: anchor.unwrap_or_else(|| "$entry".into()),
            op,
            value,
            before: package.source.is_none(),
        });
    }

    pub fn split(mut self, base: &Release, removed: &BTreeSet<String>)
        -> Check<(Vec<Syntax>, Vec<Pending>, BTreeSet<String>)>
    {
        let mut files = vec![];
        let mut patches = vec![];
        let mut appending = BTreeSet::new();
        for pkg in self.order {
            let mut package = self.packages.remove(&pkg).unwrap();
            if package.source.is_none() && !removed.contains(&pkg)
                && let Some(at) = base.modules().iter().position(|m| m.pkg == pkg)
            {
                if at < base.hosts() {
                    return Err(format!("不能向基础模块 {pkg} 追加扩展子句"));
                }
                // 现有扩展在本批之前已引入，原有子句的顺序和局部序号不动。
                for patch in &mut package.patches {
                    if base.origins.contains_key(&key(&patch.id)) {
                        return Err(format!("重复声明：{}", key(&patch.id)));
                    }
                    patch.before = false;
                }
                appending.insert(pkg);
                patches.extend(package.patches);
                continue;
            }
            files.push(
                package
                    .source
                    .unwrap_or_else(|| (format!("{pkg}.fox"), syntax::empty(&pkg))),
            );
            patches.extend(package.patches);
        }
        Ok((files, patches, appending))
    }
}

// e17、b17 也可能是作者写下的标签。仅没有同名标签时才解释成结构化节点号。
// 同批写进扩展的成员的默认值或回退。扩展可以在别的模块，写法也不一定带模块名，以查到的声明为
// 准。这时其他补丁可能还没有改选目标，不能要求整份语法已经解析得了。
fn extended<'a>(files: &'a [Syntax], owner: &Id, member: &str) -> Option<&'a ast::Expr> {
    let find = |decl: &'a ast::Decl| match &decl.kind {
        DeclKind::Extend { fields, variants, .. } => {
            let field = fields.iter().find(|field| field.name == member);
            let variant = variants.iter().find(|variant| variant.name == member);
            let value = field.and_then(|field| field.default.as_ref());
            value.or_else(|| variant?.fallback.as_ref())
        }
        _ => None,
    };
    let found = files.iter().enumerate().flat_map(|(at, (_, file))| {
        let decls = file.decls.iter().enumerate();
        decls.filter_map(move |(index, decl)| Some(((at, index), find(decl)?)))
    });
    let mut found = found.peekable();
    found.peek()?;
    let targets = faux::extension_targets(files.to_vec());
    found.find_map(|(at, value)| (targets.get(&at) == Some(owner)).then_some(value))
}

fn named(release: &Release, files: &[Syntax], target: &Id, anchor: &str) -> bool {
    let label = anchor.strip_suffix("$expr").unwrap_or(anchor);
    if !label.starts_with(['e', 'b']) {
        return false;
    }
    let mut found = false;
    let mut statement = false;
    let mut check_stmt = |stmt: &ast::Stmt| {
        statement |= stmt.label.as_deref() == Some(label);
    };
    let mut check = |expr: &ast::Expr| {
        found |= matches!(&expr.kind,ast::ExprKind::Labeled { label: name, .. } if name == label);
    };
    // 目标是候选中的地址。同批新增了同名方法时，字段写作 #member，而基础版的字段还
    // 用原来的地址。不带标记的地址这时指方法。
    let name = key(target);
    let fields = release.fields();
    let method = files.iter().filter(|(_, file)| file.module.join(".") == target.pkg)
        .flat_map(|(_, file)| &file.decls)
        .any(|decl| matches!(&decl.kind, DeclKind::Routine(r) if r.name.join(".") == target.name));
    if !method && let Some(field) = fields.get(&name).or_else(|| fields.get(&name.replacen(".#member.", ".", 1)))
        && let Some((_, file)) = files.iter().find(|(_, f)| f.module.join(".") == release.modules()[field.package].pkg)
        && let Some(expr) = field.expression(file)
    {
        faux::walk::expr(expr, &mut check_stmt, &mut check);
        return found || statement;
    }
    // 同批新增的类型不在基础版的成员表里，从候选语法中查找。
    let member = target.name.split_once(".#member.")
        .or_else(|| target.name.split_once('.').filter(|_| !method));
    if let Some((owner, member)) = member
        && let owner = Id::named(target.pkg.clone(), owner.to_owned())
        && let Some(value) = extended(files, &owner, member)
    {
        faux::walk::expr(value, &mut check_stmt, &mut check);
    }
    for (_, file) in files
        .iter()
        .filter(|(_, file)| file.module.join(".") == target.pkg)
    {
        if let Some((owner, member)) = member {
            let value = file.decls.iter().find_map(|decl| match &decl.kind {
                DeclKind::Record { name, fields, .. } if name == owner =>
                    fields.iter().find(|f| f.name == member)?.default.as_ref(),
                DeclKind::Enum { name, variants } if name == owner =>
                    variants.iter().find(|v| v.name == member)?.fallback.as_ref(),
                _ => None,
            });
            if let Some(value) = value {
                faux::walk::expr(value, &mut check_stmt, &mut check);
            }
        }
        if let Some(index) = release.entry_index(file, target)
            && let DeclKind::Define(registration) = &file.decls[index].kind
        {
            faux::walk::expr(&registration.value, &mut check_stmt, &mut check);
        }
        if let Some(i) = release.form_index(target)
            && let Some((_, app)) = file.applications.get(i)
        {
            for (_, expr) in app.clauses.iter().flat_map(|(_, args)| args) {
                faux::walk::expr(expr, &mut check_stmt, &mut check);
            }
        }
        if let Some(app) = syntax::application(file, target) {
            for expr in app.routine.params.iter().filter_map(|p| p.default.as_ref()) {
                faux::walk::expr(expr, &mut check_stmt, &mut check);
            }
            if let Some(body) = &app.routine.body {
                faux::walk::block(body, &mut check_stmt, &mut check);
            }
        }
        for decl in &file.decls {
            match &decl.kind {
                DeclKind::Routine(routine) if routine.name.join(".") == target.name => {
                    for expr in routine.params.iter().filter_map(|p| p.default.as_ref()) {
                        faux::walk::expr(expr, &mut check_stmt, &mut check);
                    }
                    if let Some(body) = &routine.body {
                        faux::walk::block(body, &mut check_stmt, &mut check);
                    }
                }
                DeclKind::Patch(patch) if patch.name == revision::clause(&target.name).0 => {
                    for body in patch.advice.iter().filter_map(Advice::body) {
                        faux::walk::block(body, &mut check_stmt, &mut check);
                    }
                    if let Some(when) = &patch.when {
                        faux::walk::expr(when, &mut check_stmt, &mut check);
                    }
                }
                DeclKind::Generate { name, body, .. } if name == &target.name => {
                    faux::walk::block(body, &mut check_stmt, &mut check);
                }
                DeclKind::Const { name, value, .. }
                | DeclKind::State {
                    name,
                    value: Some(value),
                    ..
                } if name == &target.name => {
                    faux::walk::expr(value, &mut check_stmt, &mut check);
                }
                _ => {}
            }
        }
    }
    found || statement
}

pub(super) fn apply(
    release: &Release,
    files: &mut [Syntax],
    patches: Vec<Pending>,
) -> Check<Vec<(Id, Id, String)>> {
    if patches.is_empty() {
        return Ok(vec![]);
    }
    let mut offsets = BTreeMap::<String, usize>::new();
    let mut replacements = BTreeSet::new();
    let mut anchors = vec![];
    for Pending {
        id,
        target,
        anchor,
        op,
        value,
        before,
    } in patches
    {
        // 匿名函数体的节点仍以匿名函数为目标，选择器在它的词法声明内求解。
        let member = lexical_member(release, &target).map(explicit_member);
        let lexical = member.as_ref().unwrap_or(&target);
        let site = site(release, files, lexical, &anchor);
        let path = match &member {
            Some(member) => member_path(member),
            None => path(files, lexical),
        };
        let file = &mut files
            .iter_mut()
            .rev()
            .find(|(_, file)| file.module.join(".") == id.pkg)
            .unwrap()
            .1;
        let decl = declaration(file, &id, path, &op, value, site)?;
        if before {
            let at = offsets.entry(id.pkg.clone()).or_default();
            file.decls.insert(*at, decl);
            *at += 1;
            for (index, _) in &mut file.applications {
                *index = index.checked_add(1).ok_or("声明展开位置越界")?;
            }
        } else {
            file.decls.push(decl);
        }
        if op == "replace" {
            replacements.insert(id.clone());
        }
        anchors.push((id, target, anchor));
    }
    if !replacements.is_empty() {
        for (_, file) in files.iter() {
            syntax::validate(file)?;
        }
        let arities = faux::patch_arities(files.to_vec()).map_err(|errors| errors.join("\n"))?;
        for (_, file) in files {
            for decl in &mut file.decls {
                let DeclKind::Patch(patch) = &mut decl.kind else {
                    continue;
                };
                let id = Id::named(file.module.join("."), patch.name.clone());
                if !replacements.contains(&id) {
                    continue;
                }
                let Some(arity) = arities.get(&id) else {
                    continue;
                }; // 缺少绑定时保留完整检查的诊断。
                let [Advice::Replace { params, .. }] = patch.advice.as_mut_slice() else {
                    continue;
                };
                for i in 0..*arity {
                    file.nodes = file.nodes.checked_add(1).ok_or("变更节点过多")?;
                    params.push(ast::Binder {
                        id: ast::NodeId(file.nodes),
                        name: format!("arg{i}"),
                    });
                }
            }
        }
    }
    Ok(anchors)
}

pub(super) fn lexical_member(release: &Release, target: &Id) -> Option<Id> {
    target.derivation()?;
    let (_, file) = release.syntax().iter().find(|(_, f)| f.module.join(".") == target.pkg)?;
    let owner = release.closure_owner(file, target);
    release.fields().contains_key(&key(&owner)).then_some(owner)
}

/// 匿名函数所在的成员改写成带 #member 的地址，查找标签时不会落到同批新增的同名方法。
pub(super) fn explicit_member(mut member: Id) -> Id {
    if !member.name.contains(".#member.") {
        member.name = member.name.replacen('.', ".#member.", 1);
    }
    member
}

/// 成员的明确地址。同批可能新增了同名方法，不能再按名字在 files 中选择。
pub(super) fn member_path(member: &Id) -> ast::Path {
    let mut path = member.pkg.split('.').map(str::to_owned).collect::<Vec<_>>();
    let mut parts = member.name.split('.').filter(|part| *part != "#member");
    path.extend(parts.next().map(str::to_owned));
    path.push("#member".into());
    path.extend(parts.map(str::to_owned));
    path
}

pub(super) fn path(files: &[Syntax], target: &Id) -> ast::Path {
    let mut path = target.pkg.split('.').map(str::to_owned).collect::<Vec<_>>();
    let parent = target.name.split('@').next().unwrap();
    // 登记值的生成函数是一个完整符号。它的名字本身包含点。
    if parent.starts_with('$') {
        path.push(parent.into());
    } else if parent.contains('.') && files.iter().any(|(_, file)| {
        file.module == path && file.decls.iter().any(|decl| {
            matches!(&decl.kind, DeclKind::Routine(r) if r.name.len() > 1 && r.name.join(".") == parent)
        })
    }) {
        // 采用声明模块和完整的方法名。类型可能来自别处，也可能在以后被扩展。
        path.push("#method".into());
        path.push(parent.into());
    } else if let Some((owner, member)) = parent.split_once('.')
        && !member.contains('.')
        && files.iter().any(|(_, file)| {
            file.module == path && file.decls.iter().any(|decl| {
                matches!(&decl.kind, DeclKind::Record { name, .. } | DeclKind::Enum { name, .. } if name == owner)
            })
        })
    {
        // 扩展方法的声明包可与此类型不同。按地址选成员时不能落到该方法上。
        path.extend([owner.into(), "#member".into(), member.into()]);
    } else {
        path.extend(parent.split('.').map(str::to_owned));
    }
    path
}

pub(super) fn site(release: &Release, files: &[Syntax], target: &Id, anchor: &str) -> ast::Site {
    use ast::{NodeId, Site};
    if anchor == "$entry" {
        match revision::clause(&target.name).1 {
            0 => Site::Boundary,
            ordinal => Site::Clause(ordinal),
        }
    } else {
        let (label, whole) = anchor
            .strip_suffix("$expr")
            .map_or((anchor, false), |s| (s, true));
        let numbered = label
            .strip_prefix('e')
            .map(|s| (s.strip_suffix("$read").unwrap_or(s), whole))
            .or_else(|| anchor.strip_prefix('b').map(|s| (s, true)))
            .or_else(|| {
                anchor
                    .strip_prefix('s')?
                    .strip_suffix("$stmt")
                    .map(|s| (s, true))
            });
        if let Some((digits, whole)) = numbered
            && let Ok(index) = digits.parse()
            && !named(release, files, target, anchor)
        {
            Site::Node {
                id: NodeId(index),
                whole,
            }
        } else {
            Site::Anchor {
                name: label.into(),
                whole,
            }
        }
    }
}

fn declaration(
    file: &mut ast::File,
    id: &Id,
    target: ast::Path,
    op: &str,
    value: Value,
    site: ast::Site,
) -> Check<ast::Decl> {
    use ast::{Advice, BinOp, Block, Decl, DeclKind, Expr, ExprKind, NodeId, Stmt, StmtKind};
    let offset = file.nodes;
    file.nodes = offset.checked_add(6).ok_or("变更节点过多")?;
    let pos = Pos {
        line: offset + 1,
        col: 1,
    };
    let value = Expr {
        id: NodeId(offset + 1),
        pos,
        kind: literal(value)?,
    };
    let body = |e: Expr| Block {
        id: NodeId(offset + 2),
        pos,
        stmts: vec![Stmt {
            id: NodeId(offset + 3),
            pos,
            label: None,
            kind: StmtKind::Expr(e),
        }],
    };
    let binder = |i: usize| ast::Binder {
        id: NodeId(offset + i as u32 + 6),
        name: format!("arg{i}"),
    };
    let advice = match op {
        "replace" => Advice::Replace {
            params: vec![],
            body: body(value),
        },
        "add" | "scale" => Advice::Map {
            result: binder(0),
            body: body(Expr {
                id: NodeId(offset + 4),
                pos,
                kind: ExprKind::Binary {
                    op: if op == "add" { BinOp::Add } else { BinOp::Mul },
                    left: Box::new(Expr {
                        id: NodeId(offset + 5),
                        pos,
                        kind: ExprKind::Name(binder(0).name),
                    }),
                    right: Box::new(value),
                },
            }),
        },
        "atLeast" | "atMost" => Advice::Adjust {
            op: if op == "atLeast" {
                ast::Adjust::AtLeast
            } else {
                ast::Adjust::AtMost
            },
            amount: value,
        },
        _ => return Err(format!("未知操作：{op}")),
    };
    let patch = ast::Patch {
        name: id.name.clone(),
        target,
        site,
        when: None,
        order: vec![],
        advice: vec![advice],
    };
    Ok(Decl {
        pos,
        was: None,
        private: false,
        external: false,
        kind: DeclKind::Patch(patch),
    })
}
