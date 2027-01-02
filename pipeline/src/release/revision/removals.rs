//! 从已有模块单独删除普通函数和方法。模块首次引入时的语法照旧保存，仍决定模块和其余
//! 声明的身份。删除只在定义图中留下空位，后面的声明不换下标，也不换名字。同名函数以后
//! 再写进来是一次新的追加，不会接上被删的声明。
use super::*;

/// 两份语法提供的函数名是否相同。数目相同也可能是删去一个又加了一个。
pub(in crate::release) fn same_declarations(left: &File, right: &File) -> bool {
    left.module == right.module
        && left.decls.len() == right.decls.len()
        && left.decls.iter().zip(&right.decls).all(|(a, b)| {
            matches!(a.kind, DeclKind::Removed) == matches!(b.kind, DeclKind::Removed)
                && plain_function(a) == plain_function(b)
        })
}

/// 要删除的声明 → 没有改写的使用方。
pub(in crate::release) type Remaining = BTreeMap<String, BTreeSet<String>>;

/// 把一条声明换成空位，连同它的状态实参。
fn clear(file: &mut File, at: usize) -> Check<()> {
    let decl = std::mem::replace(&mut file.decls[at], syntax::removed());
    for (id, _) in additions::state_arguments(file, &decl)? {
        file.state_args.remove(&id);
    }
    Ok(())
}

/// 草稿已删去的函数在旧语法里也换成空位，供其余声明逐条比较。另给出删去的名字。
pub(in crate::release) fn matching<'a>(
    old: &'a File,
    new: &File,
) -> Check<(Cow<'a, File>, Vec<String>)> {
    let mut file = Cow::Borrowed(old);
    let mut names = vec![];
    for (at, (a, b)) in old.decls.iter().zip(&new.decls).enumerate() {
        if matches!(b.kind, DeclKind::Removed)
            && let Some(name) = plain_function(a)
        {
            clear(file.to_mut(), at)?;
            names.push(name);
        }
    }
    Ok((file, names))
}

impl Introduction {
    /// 模块首次引入时的语法，已删除的声明换成空位。
    pub(super) fn retained(&self) -> Check<File> {
        let mut file = self.file.clone();
        for &at in &self.removed {
            if file.decls.get(at).and_then(plain_function).is_none() {
                return Err(format!(
                    "删除记录没有指向普通函数或方法：{} 第 {} 条声明",
                    file.module.join("."),
                    at + 1
                ));
            }
            clear(&mut file, at)?;
        }
        Ok(file)
    }

    /// 首次引入后追加和删除的声明在定义图中的位置。
    pub(in crate::release) fn arrangement(&self) -> Added {
        let count = self.file.decls.len();
        let applications = &self.file.applications;
        let original = self.removed.iter().map(|&index| {
            let before = applications.iter().filter(|(at, _)| *at <= index);
            (index, before.count())
        });
        let added = self.additions.iter().enumerate();
        let added = added.filter(|(_, entry)| entry.is_removed());
        let removed = original.chain(added.map(|(offset, _)| (count + offset, applications.len())));
        Added {
            functions: self.functions(),
            removed: removed.collect(),
            renamed: self.renamed_slots(),
        }
    }
}

// 名字的写法。`x.f(…)` 中的 f 按 x 的类型查找，写作类型和成员名。
fn spelling(expr: &Value, receiver: Option<&str>) -> Option<String> {
    let kind = expr.get("kind")?;
    if let Some(name) = kind.get("Name").and_then(Value::as_str) {
        return Some(name.to_owned());
    }
    let field = kind.get("Field")?;
    let name = field["name"].as_str()?;
    match receiver {
        Some(ty) => Some(format!("（{ty}）.{name}")),
        None => Some(format!("{}.{name}", spelling(&field["base"], None)?)),
    }
}

/// 空位只能来自已有的删除记录。
pub(super) fn validate(release: &Release) -> Check<()> {
    let removed = |file: &File| {
        file.decls
            .iter()
            .any(|decl| matches!(decl.kind, DeclKind::Removed))
    };
    for (_, file) in release.syntax() {
        let pkg = file.module.join(".");
        let initial = release.archive.introductions.get(&pkg);
        let recorded = initial.is_some_and(|intro| !intro.arrangement().removed.is_empty());
        if removed(file) && !recorded || initial.is_some_and(|intro| removed(&intro.file)) {
            return Err(format!("模块 {pkg} 的空位没有对应的删除记录"));
        }
    }
    Ok(())
}

impl Release {
    /// 当前语法里可以单独删除的声明的下标。
    pub(super) fn removable(&self, id: &Id) -> Check<usize> {
        let name = key(id);
        let (_, file) = self
            .syntax()
            .iter()
            .find(|(_, file)| file.module.join(".") == id.pkg)
            .ok_or_else(|| format!("目标不存在：{name}"))?;
        file.decls
            .iter()
            .position(|decl| plain_function(decl).as_ref() == Some(&id.name))
            .ok_or_else(|| match self.origins.contains_key(&name) {
                true => format!("{name} 不能单独删除或改名，只有普通函数和方法可以"),
                false => format!("目标不存在：{name}"),
            })
    }

    // 匿名函数和默认值的内部声明归到作者写下它们的声明。
    fn written_owners(&self, name: &str) -> BTreeSet<String> {
        let mut owners = BTreeSet::from([name.to_owned()]);
        let Ok(mut id) = batch::target(name) else {
            return owners;
        };
        owners.insert(self.written_target(&id));
        while let Some(parent) = id.derivation() {
            id = (*parent.owner).clone();
            owners.insert(key(&id));
        }
        owners.insert(key(&condition::owner(&id)));
        owners
    }

    /// 核对删除目标，并找出没有改写的使用方。它们仍写着原来的名字，删除后只会失效或
    /// 接到别的声明上，由 check_remaining 报告。
    pub(in crate::release) fn check_removals(
        &self,
        names: &BTreeSet<Id>,
        removed: &BTreeSet<String>,
        revisions: &[BodyEdit],
        signatures: &[SignatureEdit],
        moves: &[Retarget],
    ) -> Check<Remaining> {
        if names.is_empty() {
            return Ok(Remaining::new());
        }
        let revised = revisions.iter().map(|edit| edit.revise.as_str());
        let revised = revised.chain(signatures.iter().map(SignatureEdit::target));
        let revised = revised.collect::<BTreeSet<_>>();
        for id in names {
            let name = key(id);
            if removed.contains(&id.pkg) {
                return Err(format!("{name} 已随模块 {} 撤销", id.pkg));
            }
            self.removable(id)?;
            if let Some(edit) = revised
                .iter()
                .find(|edit| self.written_owners(edit).contains(&name))
            {
                return Err(format!("同一次修改既修订又删除 {name}：{edit}"));
            }
        }
        let names = names.iter().map(key).collect::<BTreeSet<_>>();
        // 一条补丁的各个通知共用目标，转移其中一个就转移整组。
        let moved = moves
            .iter()
            .filter_map(|edit| Some(condition::owner(&qualified(&edit.retarget).ok()?)))
            .collect::<BTreeSet<_>>();
        let package = |owner: &str| owner.split("::").next().unwrap_or(owner).to_owned();
        let withdrawn = |owner: &str| names.contains(owner) || removed.contains(&package(owner));
        let (users, _) = self.dependencies();
        let mut remaining = Remaining::new();
        for name in &names {
            for user in users.get(name).into_iter().flatten() {
                let owners = self.written_owners(user);
                if !owners
                    .iter()
                    .any(|owner| withdrawn(owner) || revised.contains(owner.as_str()))
                {
                    let user =
                        batch::target(user).map_or(user.clone(), |id| self.written_target(&id));
                    remaining.entry(name.clone()).or_default().insert(user);
                }
            }
        }
        for (id, target) in self.selectors() {
            let owners = self.written_owners(&key(&target.decl));
            let patch = condition::owner(id);
            if let Some(name) = names.iter().find(|name| owners.contains(*name))
                && !removed.contains(&patch.pkg)
                && !moved.contains(&patch)
            {
                remaining
                    .entry(name.clone())
                    .or_default()
                    .insert(format!("补丁 {}", key(&patch)));
            }
        }
        Ok(remaining)
    }

    /// files 是本批的全部候选文件。留下的写法若会接到另一个声明上，一并写明。
    pub(in crate::release) fn check_remaining(
        &self,
        files: &[Syntax],
        remaining: Remaining,
    ) -> Check<()> {
        let Some((name, users)) = remaining.into_iter().next() else {
            return Ok(());
        };
        let mut taken = BTreeSet::new();
        // 候选还有别的名字找不到时，只列使用方。
        if let Ok((_, resolved)) = faux::resolve_explicit_syntax(files.to_vec()) {
            use faux::resolve::Target::{Method, Sym};
            let targets = bindings::declared_targets(self)?;
            for (targets, (_, before)) in targets.iter().zip(self.syntax()) {
                let Some(at) = files
                    .iter()
                    .position(|(_, file)| file.module == before.module)
                else {
                    continue;
                };
                for node in targets.iter().filter(|(_, target)| **target == name) {
                    if let Some(Sym(id) | Method(id)) = resolved.refs.get(&(at, *node.0)) {
                        let symbol = &resolved.symbols[id.0];
                        taken.insert(format!("{}::{}", symbol.module, symbol.name));
                    }
                }
            }
        }
        let join = |names: BTreeSet<String>| names.into_iter().collect::<Vec<_>>().join("、");
        let taken = match taken.is_empty() {
            true => String::new(),
            false => format!("，留下的写法会改指 {}", join(taken)),
        };
        Err(format!(
            "不能删除 {name}，{} 仍在使用它{taken}，请在同一次修改中改写或删除这些引用",
            join(users)
        ))
    }

    // 每条声明里各种写法所指的目标。
    fn written_targets(&self) -> Check<BTreeMap<(String, String), BTreeSet<String>>> {
        let checked =
            faux::resolve_uses(self.syntax().to_vec()).map_err(|errors| errors.join("\n"))?;
        let targets = bindings::node_targets(self, &checked.resolution);
        let receiver = |at: &(usize, ast::NodeId)| {
            let member = self.member_calls.contains_key(at);
            member.then(|| checked.receivers.get(at).map_or("", String::as_str))
        };
        let mut result = BTreeMap::<_, BTreeSet<_>>::new();
        let named = |pkg: &str, at: usize, decl: &ast::Decl| match &decl.kind {
            DeclKind::Routine(routine) => format!("{pkg}::{}", routine.name.join(".")),
            DeclKind::Patch(patch) => format!("{pkg}::{}", patch.name),
            _ => format!("{pkg}::第 {} 条声明", at + 1),
        };
        for (file, ((_, syntax), targets)) in self.syntax().iter().zip(targets).enumerate() {
            let pkg = &self.modules()[file].pkg;
            let decls = syntax.decls.iter().enumerate();
            let decls = decls.map(|(at, decl)| (named(pkg, at, decl), json!(decl)));
            // 登记的子句和回调也会写到别的函数。
            let apps = syntax.applications.iter().map(|(_, app)| {
                let owner = format!("{pkg}::{} {}", app.form, app.routine.name.join("."));
                (owner, json!(app))
            });
            for (owner, tree) in decls.chain(apps) {
                let mut pending = vec![tree];
                while let Some(tree) = pending.pop() {
                    match tree {
                        Value::Object(ref fields) => {
                            let id = fields.get("id").and_then(Value::as_u64);
                            let id = id.and_then(|id| u32::try_from(id).ok()).map(ast::NodeId);
                            if let Some(id) = id
                                && let Some(target) = targets.get(&id)
                                && let Some(text) = spelling(&tree, receiver(&(file, id)))
                            {
                                result
                                    .entry((owner.clone(), text))
                                    .or_default()
                                    .insert(target.clone());
                            }
                            pending.extend(fields.values().cloned());
                        }
                        Value::Array(items) => pending.extend(items),
                        _ => {}
                    }
                }
            }
        }
        Ok(result)
    }

    /// 使用方改写了函数体，却留着原来的写法时，删除或改名后可能按通配引入或接口接到
    /// 另一个同名声明。节点已经换新，只能按写法核对。要用另一个声明须写明它的全名。
    pub(in crate::release) fn check_released_names(
        &self,
        after: &Release,
        names: &BTreeSet<Id>,
        removed: &BTreeSet<String>,
    ) -> Check<()> {
        if names.is_empty() {
            return Ok(());
        }
        let names = names.iter().map(key).collect::<BTreeSet<_>>();
        let current = after.written_targets()?;
        for (place, targets) in self.written_targets()? {
            let Some(name) = targets.iter().find(|target| names.contains(*target)) else {
                continue;
            };
            let (owner, text) = &place;
            let pkg = owner.split("::").next().unwrap_or(owner);
            // 使用方自己也可以在同一批里改名。
            let place = match qualified(owner)
                .ok()
                .and_then(|id| self.renamed_in(after, &id))
            {
                Some(id) => (key(&id), text.clone()),
                None => place.clone(),
            };
            let mut found = current.get(&place).into_iter().flatten();
            if !removed.contains(pkg)
                && let Some(next) = found.find(|next| !targets.contains(*next))
            {
                return Err(format!(
                    "{owner} 中的 {text} 原来指已删除或改名的 {name}，现在会改指 {}，请写明目标",
                    described(next)
                ));
            }
        }
        Ok(())
    }

    /// 修订完成后把声明换成空位，并写入各模块的引入记录。
    pub(in crate::release) fn withdraw(
        &self,
        files: &mut [Syntax],
        introductions: &mut Introductions,
        names: &BTreeSet<Id>,
    ) -> Check<()> {
        for id in names {
            // 修订体不增减声明，基础版中的下标仍然有效。
            let at = self.removable(id)?;
            let (_, file) = files
                .iter_mut()
                .find(|(_, file)| file.module.join(".") == id.pkg)
                .ok_or_else(|| format!("找不到要修改的模块：{}", id.pkg))?;
            clear(file, at)?;
            let intro = introductions
                .get_mut(&id.pkg)
                .ok_or_else(|| format!("缺少引入记录：{}", id.pkg))?;
            intro.forget_signature(&id.name);
            intro.renamed.remove(&at);
            match at.checked_sub(intro.file.decls.len()) {
                Some(offset) => intro.additions[offset].remove(),
                None => {
                    intro.removed.insert(at);
                }
            }
        }
        if !names.is_empty() {
            closures::prune(self, files, introductions);
        }
        Ok(())
    }

    /// 每个原有声明的空位之前还有多少条没有删除的原有声明。
    pub(super) fn removed_ordinals(&self, module: &Artifact) -> Vec<usize> {
        let Some(intro) = self.archive.introductions.get(&module.pkg) else {
            return vec![];
        };
        // 追加的函数排在后面，各自按下标编号，空位也不影响别的声明。
        let positions = self.removed_slots.get(&module.pkg).into_iter().flatten();
        positions
            .take(intro.removed.len())
            .map(|&at| {
                let before = module.decls[..at].iter();
                before.filter(|decl| !is_generated(&decl.id)).count()
            })
            .collect()
    }
}
