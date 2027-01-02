//! 普通函数和方法的改名。依据只有作者写明的对应：原文写作 `was 旧名 fn 新名(…)`，结构化
//! 编辑写作 `{"rename":"模块::旧名","to":"模块::新名"}`。名字相近或内容相同都不算。
//! 引入时的声明照旧保存，声明的身份不变。全部引用按已解析的绑定原地换名，节点号不变，
//! 选中这些引用的补丁和写在里面的匿名函数也就不变。
use super::additions::Addition;
use super::*;
use ast::{Imported, NodeId, SelectorStep, Use};
use faux::resolve::{Selector, SymId};

/// 旧地址 → 新地址。
pub(in crate::release) type Renames = BTreeMap<Id, Id>;

fn last(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

fn package(id: &Id) -> Vec<String> {
    id.pkg.split('.').map(str::to_owned).collect()
}

// 匿名函数跟随写下它的声明。
fn rooted(id: &Id, find: &impl Fn(&Id) -> Option<Id>) -> Option<Id> {
    match id.derivation() {
        Some(parent) => Some(Id::derived(
            rooted(&parent.owner, find)?,
            parent.node.clone(),
        )),
        None => find(id),
    }
}

impl Introduction {
    /// 改过名的声明：下标、引入时的名字和此后依次用过的名字。
    fn renamed(&self) -> impl Iterator<Item = (usize, String, &Vec<String>)> {
        self.renamed.iter().filter_map(|(&at, names)| {
            let introduced = match at.checked_sub(self.file.decls.len()) {
                Some(offset) => self.additions.get(offset)?.introduced_name()?,
                None => plain_function(self.file.decls.get(at)?)?,
            };
            Some((at, introduced, names))
        })
    }

    /// 现在叫 name 的声明依次用过的名字，引入时的在最前。name 只是别的声明用过的旧名时没有
    /// 结果。
    pub(super) fn names_of(&self, name: &str) -> Option<Vec<String>> {
        let mut renamed = self.renamed();
        let used = |names: &[String]| names.iter().any(|other| other == name);
        match renamed.find(|(_, introduced, names)| introduced == name || used(names)) {
            Some((_, introduced, names)) => {
                let all = std::iter::once(introduced).chain(names.iter().cloned());
                (names.last()? == name).then(|| all.collect())
            }
            None => Some(vec![name.to_owned()]),
        }
    }

    /// 曾经叫 name 的声明现在的名字。
    pub(super) fn latest_name(&self, name: &str) -> String {
        let mut renamed = self.renamed();
        let used = |names: &[String]| names.iter().any(|other| other == name);
        let found = renamed.find(|(_, introduced, names)| introduced == name || used(names));
        found
            .and_then(|(_, _, names)| names.last().cloned())
            .unwrap_or_else(|| name.to_owned())
    }

    /// 去掉现在叫 name 的声明改签名时留下的记录。
    pub(super) fn forget_signature(&mut self, name: &str) {
        for name in self.names_of(name).into_iter().flatten() {
            self.signatures.remove(&name);
        }
    }

    pub(super) fn renamed_slots(&self) -> BTreeSet<usize> {
        self.renamed.keys().copied().collect()
    }

    pub(super) fn current_name(&self, at: usize) -> Option<&String> {
        self.renamed.get(&at)?.last()
    }

    /// 引入记录中的声明换用现在的名字。
    pub(super) fn apply_renames(&self, template: &mut File) -> Check<()> {
        let pkg = template.module.join(".");
        for (&at, names) in &self.renamed {
            let invalid = || format!("改名记录没有指向普通函数或方法：{pkg} 第 {} 条声明", at + 1);
            let decl = template.decls.get_mut(at).ok_or_else(invalid)?;
            let old = plain_function(decl).ok_or_else(invalid)?;
            let DeclKind::Routine(routine) = &mut decl.kind else {
                return Err(invalid());
            };
            if names.is_empty() || names.iter().any(|name| !same_owner(&old, name)) {
                return Err(invalid());
            }
            for name in names {
                routine.name = name.split('.').map(str::to_owned).collect();
            }
            decl.was = None;
        }
        Ok(())
    }
}

// 改名只换最后一段。方法换到另一个类型上，或在函数和方法之间变化，都是另一个声明。
fn same_owner(old: &str, new: &str) -> bool {
    let prefix = |name: &str| name.rsplit_once('.').map(|(owner, _)| owner.to_owned());
    prefix(old) == prefix(new)
}

fn identifier(name: &str) -> bool {
    name.split('.').all(|part| {
        let mut chars = part.chars();
        chars.next().is_some_and(|c| c == '_' || c.is_alphabetic())
            && chars.all(|c| c == '_' || c.is_alphanumeric())
    })
}

/// 改过名的声明仍在时，它用过的名字不能指另一个声明，历史记录才不会有两种读法。
pub(super) fn validate(release: &Release) -> Check<()> {
    for (pkg, intro) in &release.archive.introductions {
        let Some((_, file)) = release
            .syntax()
            .iter()
            .find(|(_, file)| file.module.join(".") == *pkg)
        else {
            continue;
        };
        if intro.renamed().count() != intro.renamed.len() {
            return Err(format!("模块 {pkg} 的改名记录无效"));
        }
        for (at, introduced, names) in intro.renamed() {
            let current = file.decls.get(at).and_then(plain_function);
            if current.as_ref() != names.last() {
                return Err(format!("模块 {pkg} 的改名记录与声明不符"));
            }
            let earlier = std::iter::once(&introduced)
                .chain(names)
                .collect::<BTreeSet<_>>();
            for (index, decl) in file.decls.iter().enumerate() {
                if let DeclKind::Routine(routine) = &decl.kind
                    && let name = routine.name.join(".")
                    && index != at
                    && earlier.contains(&name)
                {
                    return Err(format!(
                        "{pkg}::{name} 是 {pkg}::{} 用过的名字，不能再指另一个声明",
                        names.last().unwrap_or(&introduced)
                    ));
                }
            }
        }
    }
    Ok(())
}

/// 一批改名涉及的全部写法，按基础版的绑定找出。
pub(in crate::release) struct Plan {
    names: Renames,
    /// 模块 → 要换名的名字和成员表达式。
    nodes: BTreeMap<String, BTreeMap<NodeId, Id>>,
    /// 补丁 → on 的目标，以及选择器里点名的函数。
    patches: BTreeMap<Id, (Option<Id>, BTreeMap<String, Id>)>,
    /// 引入清单点名了这些函数的模块。
    imports: BTreeSet<String>,
    /// 与函数同路径的子模块和声明形式。引入清单先找到它们，找不到才是函数。
    submodules: BTreeSet<Id>,
    forms: BTreeSet<Id>,
}

impl Plan {
    /// 含有要换名的声明或引用的模块。
    pub(in crate::release) fn packages(&self) -> BTreeSet<String> {
        let names = self.names.keys().map(|id| id.pkg.clone());
        let patches = self.patches.keys().map(|id| id.pkg.clone());
        let nodes = self.nodes.keys().cloned();
        names
            .chain(patches)
            .chain(nodes)
            .chain(self.imports.iter().cloned())
            .collect()
    }

    /// 旧地址换成新地址。没有改名的地址原样返回。
    fn renamed(&self, path: &mut ast::Path, id: &Id) {
        let Some(next) = self.names.get(id) else {
            return;
        };
        let Some(text) = path.last_mut() else { return };
        // 结构化写下的方法目标把完整名字写成一段。
        *text = match *text == id.name {
            true => next.name.clone(),
            false => last(&next.name).to_owned(),
        };
    }

    fn import(&self, item: &mut Use) {
        let functions = self
            .names
            .iter()
            .filter(|(old, _)| !self.forms.contains(*old));
        for (old, new) in functions {
            let owner = package(old);
            match &mut item.names {
                Imported::Some(names) if item.path == owner => {
                    for name in names.iter_mut().filter(|name| **name == old.name) {
                        name.clone_from(&new.name);
                    }
                }
                Imported::Itself if !self.submodules.contains(old) => {
                    if let Some((name, path)) = item.path.split_last_mut()
                        && path == owner.as_slice()
                        && *name == old.name
                    {
                        name.clone_from(&new.name);
                    }
                }
                _ => {}
            }
        }
    }

    /// 在 files 中换名。已被本批修订换掉的节点由作者自己写成新名字。
    pub(in crate::release) fn apply(&self, files: &mut [Syntax]) -> Check<()> {
        fn rename(tree: &mut Value, nodes: &BTreeMap<NodeId, String>) {
            match tree {
                Value::Object(fields) => {
                    let id = fields.get("id").and_then(Value::as_u64);
                    let id = id.and_then(|id| u32::try_from(id).ok()).map(NodeId);
                    if let Some(name) = id.and_then(|id| nodes.get(&id))
                        && let Some(kind) = fields.get_mut("kind").and_then(Value::as_object_mut)
                    {
                        if let Some(text) = kind.get_mut("Name") {
                            *text = json!(name);
                        } else if let Some(field) = kind.get_mut("Field") {
                            field["name"] = json!(name);
                        }
                    }
                    fields.values_mut().for_each(|item| rename(item, nodes));
                }
                Value::Array(items) => items.iter_mut().for_each(|item| rename(item, nodes)),
                _ => {}
            }
        }
        for (_, file) in files {
            let pkg = file.module.join(".");
            if let Some(nodes) = self.nodes.get(&pkg) {
                let nodes = nodes
                    .iter()
                    .map(|(&node, id)| (node, last(&self.names[id].name).to_owned()))
                    .collect();
                let mut tree = json!(file);
                rename(&mut tree, &nodes);
                *file = serde_json::from_value(tree).map_err(|e| e.to_string())?;
            }
            file.uses.iter_mut().for_each(|item| self.import(item));
            for decl in &mut file.decls {
                match &mut decl.kind {
                    DeclKind::Routine(routine) => {
                        let id = Id::named(pkg.clone(), routine.name.join("."));
                        if let Some(next) = self.names.get(&id) {
                            routine.name = next.name.split('.').map(str::to_owned).collect();
                            decl.was = None;
                        }
                    }
                    DeclKind::Patch(patch) => {
                        let id = Id::named(pkg.clone(), patch.name.clone());
                        let Some((target, selected)) = self.patches.get(&id) else {
                            continue;
                        };
                        if let Some(target) = target {
                            self.renamed(&mut patch.target, target);
                        }
                        match &mut patch.site {
                            Site::Call { callee, .. } => {
                                if let Some(id) = selected.values().next() {
                                    self.renamed(callee, id);
                                }
                            }
                            Site::Structure(steps) => {
                                for SelectorStep { name, .. } in steps {
                                    if let Some(id) = selected.get(name.as_str())
                                        && let Some((kind, path)) = name.split_once(' ')
                                    {
                                        let mut path = path.split('.').map(str::to_owned).collect();
                                        self.renamed(&mut path, id);
                                        *name = format!("{kind} {}", path.join("."));
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// 改名后各模块的声明在定义图中的位置。
    pub(in crate::release) fn arrangement(&self, base: &Release, at: usize) -> Added {
        let mut added = base.added_functions(at);
        let pkg = &base.modules()[at].pkg;
        for (old, new) in self.names.iter().filter(|(old, _)| old.pkg == *pkg) {
            for (_, name) in added
                .functions
                .iter_mut()
                .filter(|(_, name)| *name == old.name)
            {
                name.clone_from(&new.name);
            }
            added.renamed.extend(base.removable(old).ok());
        }
        added
    }
}

impl Release {
    fn has_renames(&self) -> bool {
        let mut introductions = self.archive.introductions.values();
        introductions.any(|intro| !intro.renamed.is_empty())
    }

    /// 声明引入时的地址。匿名函数换用写下它的声明引入时的名字。
    pub(super) fn introduced_id(&self, id: &Id) -> Option<Id> {
        rooted(id, &|id| {
            let intro = self.archive.introductions.get(&id.pkg)?;
            let mut names = intro.renamed();
            names
                .find(|(_, _, names)| names.last() == Some(&id.name))
                .map(|(_, introduced, _)| Id::named(id.pkg.clone(), introduced))
        })
    }

    /// 引入时叫这个名字、后来改过名的声明现在的地址。
    pub(super) fn current_id(&self, introduced: &Id) -> Option<Id> {
        rooted(introduced, &|id| {
            let intro = self.archive.introductions.get(&id.pkg)?;
            let mut names = intro.renamed();
            let (_, _, names) = names.find(|(_, introduced, _)| *introduced == id.name)?;
            Some(Id::named(id.pkg.clone(), names.last()?.clone()))
        })
    }

    /// id 现在所指的声明有没有从另一条已删除的声明接过这个名字。它引入时须另有名字，模块也须删过
    /// 能叫这个名字的声明：改名只换最后一段，删去的声明此前用过哪些名字没有留下记录。
    pub(super) fn took_released_name(&self, id: &Id) -> bool {
        let Some(intro) = self.archive.introductions.get(&id.pkg) else {
            return false;
        };
        let original = intro.removed.iter();
        let original = original.filter_map(|&at| plain_function(intro.file.decls.get(at)?));
        let appended = intro.additions.iter().filter_map(Addition::released_name);
        self.introduced_id(id).is_some_and(|first| first != *id)
            && original
                .chain(appended)
                .any(|name| same_owner(&name, &id.name))
    }

    /// 第 at 个模块引入时就写着 id 的名字，那处引用又一直保留着，现在指 id 所指的声明。改名不改
    /// 节点号，也不改引入时的语法，所以模块引入时这个名字已经归它，不归更早的声明。
    pub(super) fn named_at_introduction(
        &self,
        at: usize,
        (names, checked): &(Vec<BTreeMap<NodeId, String>>, faux::CheckedUses),
        intro: &Introduction,
        id: &Id,
    ) -> bool {
        let (name, tree) = (key(id), written::tree(&intro.file));
        // 按接收者类型选中的方法会随别处的修订改变，不能说明引入时的情况。
        let mut nodes = names[at].iter().filter(|(node, target)| {
            node.0 <= intro.file.nodes
                && **target == name
                && !self.member_calls.contains_key(&(at, **node))
        });
        let spelled = |node: NodeId| {
            let kind = &written::find(&tree, node)?["kind"];
            let text = kind.get("Name").or_else(|| kind.get("Field")?.get("name"));
            text?.as_str()
        };
        // 改过名或改选过目标的补丁另有记录，其余的仍按引入时的写法选中目标。
        let patches = self.patch_names(at, checked);
        let mut patches = patches.iter().filter(|(patch, used)| {
            let id = Id::named(self.modules()[at].pkg.clone(), (*patch).clone());
            used.contains(&name)
                && !intro.selectors.contains_key(*patch)
                && self.appended_of(&id).is_none()
        });
        nodes.any(|(node, _)| spelled(*node) == Some(last(&id.name))) || patches.next().is_some()
    }

    /// 本版的声明在 other 中改用的地址。只认同一次引入的声明，没有改名时返回 None。
    pub(in crate::release) fn renamed_in(&self, other: &Release, id: &Id) -> Option<Id> {
        if !self.has_renames() && !other.has_renames() {
            return None;
        }
        let introduced = self.introduced_id(id).unwrap_or_else(|| id.clone());
        let next = other.current_id(&introduced).unwrap_or(introduced);
        if next == *id {
            return None;
        }
        let old = self.origins.get(&key(id))?;
        let new = other.origins.get(&key(&next))?;
        // 改签名会换来源，但仍是同一个声明，改从首次引入比较。
        let resigned = |release: &Release, id: &Id| {
            let intro = release.archive.introductions.get(&id.pkg);
            intro.is_some_and(|intro| intro.resigned(&id.name).is_some())
        };
        let same = old == new
            || (resigned(self, id) || resigned(other, &next))
                && self
                    .first_source(id)
                    .is_some_and(|source| other.first_source(&next) == Some(source));
        same.then_some(next)
    }

    // 声明首次引入时的来源，不看以后改过的签名。
    fn first_source(&self, id: &Id) -> Option<Value> {
        let at = self
            .modules()
            .iter()
            .position(|module| module.pkg == id.pkg)?;
        let origin = self.origins.get(&key(id))?;
        let module = self.source_identities().ok()?.swap_remove(at);
        let appended = self.appended_identity(id).ok()?;
        Some(json!([module, origin["path"], origin["ordinal"], appended]))
    }

    /// 两版之间改过名的声明。
    pub(in crate::release) fn renames(&self, other: &Release) -> Renames {
        if !self.has_renames() && !other.has_renames() {
            return Renames::new();
        }
        let files = self.syntax().iter().map(|(_, file)| file);
        files
            .flat_map(|file| {
                let functions = file.decls.iter().filter_map(plain_function);
                functions.map(|name| Id::named(file.module.join("."), name))
            })
            .filter_map(|id| {
                let next = self.renamed_in(other, &id)?;
                Some((id, next))
            })
            .collect()
    }

    /// 每个能改名的函数现在的名字，以及它用过的全部名字。
    fn function_names(&self, at: usize) -> Vec<(String, BTreeSet<String>)> {
        let (_, file) = &self.syntax()[at];
        let intro = self.archive.introductions.get(&self.modules()[at].pkg);
        let decls = file.decls.iter().enumerate();
        decls
            .filter_map(|(index, decl)| {
                let name = plain_function(decl)?;
                let mut names = BTreeSet::from([name.clone()]);
                if let Some(intro) = intro
                    && let Some((_, introduced, history)) =
                        intro.renamed().find(|(slot, ..)| *slot == index)
                {
                    names.insert(introduced);
                    names.extend(history.iter().cloned());
                }
                Some((name, names))
            })
            .collect()
    }

    /// 草稿用 `was` 写明的改名。找不到旧声明、旧名还在用或对应不唯一时说明原因，不改按
    /// 删除和新增处理。
    pub(in crate::release) fn written_renames(&self, at: usize, draft: &File) -> Check<Renames> {
        let pkg = &self.modules()[at].pkg;
        let known = self.function_names(at);
        let written = draft
            .decls
            .iter()
            .filter_map(|decl| match &decl.kind {
                DeclKind::Routine(routine) => Some(routine.name.join(".")),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        let mut result = Renames::new();
        for decl in &draft.decls {
            let (Some(name), Some(was)) = (plain_function(decl), &decl.was) else {
                continue;
            };
            let path = was.join(".");
            // 旧名可以带上本模块的名字。方法名的第一段也可能恰好是模块名，先按原样查找。
            let short = path
                .strip_prefix(pkg.as_str())
                .and_then(|path| path.strip_prefix('.'));
            let mut spelled = std::iter::once(path.as_str()).chain(short).filter(|old| {
                same_owner(old, &name) && known.iter().any(|(_, names)| names.contains(*old))
            });
            let old = spelled.next().or(short).unwrap_or(&path);
            let fail = |why: &str| Err(format!("{pkg}::{name} 写明 `was {path}`，{why}"));
            // 已经改好的声明可以一直留着这个标记，也可以删去或再写回来。
            // 改回原名后，写在前面的旧名会与现名相同。
            if let Some((_, names)) = known.iter().find(|(current, _)| *current == name) {
                let unchanged = self.syntax()[at].1.decls.iter().any(|before| {
                    plain_function(before).as_ref() == Some(&name) && before.was == decl.was
                });
                if unchanged || names.contains(old) && names.len() > 1 {
                    continue;
                }
                return fail("但它已是另一个声明");
            }
            let Some((current, _)) = known.iter().find(|(_, names)| names.contains(old)) else {
                return fail("但基础版没有这个函数或方法");
            };
            if written.contains(current) {
                return fail("但旧名仍指原来的声明");
            }
            if !same_owner(current, &name) {
                return fail("但改名只能换最后一段名字");
            }
            let [from, to] = [current, &name].map(|name| Id::named(pkg.clone(), name.clone()));
            if result.insert(from, to).is_some() {
                return fail("但另一个声明也写明由它改名");
            }
        }
        Ok(result)
    }

    /// 核对改名并找出全部引用。没有改名时返回 None。
    pub(in crate::release) fn rename_plan(&self, names: Renames) -> Check<Option<Plan>> {
        if names.is_empty() {
            return Ok(None);
        }
        let mut targets = BTreeSet::new();
        for (old, new) in &names {
            let fail = |why: &str| Err(format!("不能把 {} 改名为 {}：{why}", key(old), key(new)));
            if let Err(why) = self.removable(old) {
                return fail(&why);
            }
            if old.pkg != new.pkg || !same_owner(&old.name, &new.name) {
                return fail("改名只能换最后一段名字");
            }
            if old == new || !identifier(&new.name) {
                return fail("新名字无效");
            }
            if !targets.insert(new) {
                return fail("两个声明改成了同一个名字");
            }
            // 即使同批删除了原来叫这个名字的声明，引用也分不清指哪一个。
            if self.syntax().iter().any(|(_, file)| {
                file.module.join(".") == new.pkg
                    && file.decls.iter().any(|decl| {
                        matches!(&decl.kind, DeclKind::Routine(r) if r.name.join(".") == new.name)
                    })
            }) {
                return fail("这个名字已是另一个声明");
            }
        }
        let (program, resolved) = faux::resolve_explicit_syntax(self.syntax().to_vec())
            .map_err(|errors| errors.join("\n"))?;
        let symbol = |id: SymId| {
            let symbol = &resolved.symbols[id.0];
            let id = Id::named(symbol.module.clone(), symbol.name.clone());
            names.contains_key(&id).then_some(id)
        };
        let mut nodes = BTreeMap::<_, BTreeMap<_, _>>::new();
        for (file, targets) in bindings::node_targets(self, &resolved)
            .into_iter()
            .enumerate()
        {
            for (node, target) in targets {
                if let Ok(id) = qualified(&target)
                    && names.contains_key(&id)
                {
                    let pkg = self.modules()[file].pkg.clone();
                    nodes.entry(pkg).or_default().insert(node, id);
                }
            }
        }
        let mut patches = BTreeMap::new();
        for (file, (_, syntax)) in program.files.iter().enumerate() {
            for (index, decl) in syntax.decls.iter().enumerate() {
                let DeclKind::Patch(patch) = &decl.kind else {
                    continue;
                };
                let place = (file, index);
                let target = resolved
                    .patch_targets
                    .get(&place)
                    .and_then(|id| symbol(*id));
                let chosen = |selector: &Selector| match selector {
                    Selector::Decl(id) => symbol(*id),
                    Selector::InterfaceMethod(..) => None,
                };
                let mut selected = BTreeMap::new();
                if let Some(id) = resolved.selectors.get(&place).and_then(chosen) {
                    selected.insert(String::new(), id);
                }
                for (step, selector) in resolved
                    .structural_selectors
                    .get(&place)
                    .into_iter()
                    .flatten()
                {
                    if let Some(id) = chosen(selector) {
                        selected.insert(step.clone(), id);
                    }
                }
                if target.is_some() || !selected.is_empty() {
                    let id = Id::named(syntax.module.join("."), patch.name.clone());
                    patches.insert(id, (target, selected));
                }
            }
        }
        let submodule = |id: &&Id| {
            let path = format!("{}.{}", id.pkg, id.name);
            self.modules().iter().any(|module| module.pkg == path)
        };
        let form = |id: &&Id| self.forms.declarations.contains_key(*id);
        let mut plan = Plan {
            submodules: names.keys().filter(submodule).cloned().collect(),
            forms: names.keys().filter(form).cloned().collect(),
            names,
            nodes,
            patches,
            imports: BTreeSet::new(),
        };
        for (_, file) in self.syntax() {
            let changed = file.uses.iter().any(|item| {
                let mut next = item.clone();
                plan.import(&mut next);
                json!(next) != json!(item)
            });
            if changed {
                plan.imports.insert(file.module.join("."));
            }
        }
        Ok(Some(plan))
    }

    /// 只改名的下一版。同批的其他编辑以它为基础继续，前后比较的两版因此用同样的名字。
    pub(in crate::release) fn with_renames(&self, names: Renames) -> Check<Release> {
        let Some(plan) = self.rename_plan(names)? else {
            return Ok(self.clone());
        };
        let (none, mut files) = (BTreeSet::new(), self.syntax().to_vec());
        let (mut introductions, _) =
            self.revise(&mut files, &none, &[], vec![], &[], &plan.packages())?;
        self.rename(&mut files, &mut introductions, &plan)?;
        self.check_renamed_names(&files, &plan)?;
        let next = Self::checked_with_additions(
            files,
            self.hosts(),
            introductions,
            &none,
            &BTreeSet::new(),
            &none,
        )?;
        self.check_lexical_bindings(&next, &none, Pairing::Derived, &|_, _| None)?;
        self.check_renamed(&next, &plan)?;
        // 节点号和绑定都没有变，补丁选中的须仍是原来那个节点。
        for (id, old) in self.selectors() {
            let decl = rooted(&old.decl, &|id| plan.names.get(id).cloned());
            let decl = decl.as_ref().unwrap_or(&old.decl);
            let mut selectors = next.selectors().filter(|(other, _)| *other == id);
            if !selectors.any(|(_, now)| now.decl == *decl && now.key == old.key) {
                return Err(format!(
                    "改名后补丁 {} 不再选中 {} @ {}",
                    key(id),
                    key(&old.decl),
                    old.key
                ));
            }
        }
        Ok(next)
    }

    /// 本版按 next 中已有的改名换好名字的样子，用来与 next 逐条比较。没有改名时就是本版。
    pub(in crate::release) fn renamed_as(&self, next: &Release) -> Check<Cow<'_, Release>> {
        let names = self.renames(next);
        Ok(match names.is_empty() {
            true => Cow::Borrowed(self),
            false => Cow::Owned(self.with_renames(names)?),
        })
    }

    /// 同批编辑按基础版的地址书写。去掉其中的改名，其余的地址换成改名后的。
    pub(in crate::release) fn after_renames(edits: &Value, names: &Renames) -> Value {
        let named = |text: &str| -> Option<String> {
            // 接口方法等写法不是声明的地址，原样保留。
            let id = batch::target(text).ok()?;
            Some(key(&rooted(&id, &|id| names.get(id).cloned())?))
        };
        let follow = |value: &mut Value| {
            if let Some(next) = value.as_str().and_then(named) {
                *value = json!(next);
            }
        };
        let edits = edits.as_array().into_iter().flatten();
        let edits = edits.filter(|edit| edit.get("rename").is_none()).cloned();
        let edits = edits.map(|mut edit| {
            if let Some(old) = edit["signature"]
                .as_str()
                .and_then(|name| qualified(name).ok())
                && let Some(next) = names.get(&old)
                && let Some(name) = edit.pointer_mut("/declaration/decl/kind/Routine/name")
                && *name == json!(old.name.split('.').collect::<Vec<_>>())
            {
                *name = json!(next.name.split('.').collect::<Vec<_>>());
            }
            for field in ["revise", "signature", "confirm", "target"] {
                if let Some(value) = edit.get_mut(field) {
                    follow(value);
                }
            }
            let callers = edit.get_mut("callers").and_then(Value::as_array_mut);
            callers.into_iter().flatten().for_each(follow);
            edit
        });
        Value::Array(edits.collect())
    }

    /// 换名并写入各模块的引入记录。
    fn rename(
        &self,
        files: &mut [Syntax],
        introductions: &mut Introductions,
        plan: &Plan,
    ) -> Check<()> {
        // 匿名函数的体里若有引用要换名，先按原文保存它们的来源。
        self.remember_renamed(&plan.nodes, introductions)?;
        // 同批已经改写的体不再含有原来的匿名函数。
        closures::prune(self, files, introductions);
        plan.apply(files)?;
        for (old, new) in &plan.names {
            let at = self.removable(old)?;
            let intro = introductions
                .get_mut(&old.pkg)
                .ok_or_else(|| format!("缺少引入记录：{}", old.pkg))?;
            intro.renamed.entry(at).or_default().push(new.name.clone());
            for source in &mut intro.closures {
                source.follow(|id| rooted(id, &|id| (id == old).then(|| new.clone())));
            }
        }
        // 选择器的写法变了，选中的仍是同一处。引入记录另存最初的目标供重开核对。
        self.remember_targets(introductions, true, |id| {
            plan.patches.contains_key(&condition::owner(id))
        })
    }

    /// 换过名的每处引用须仍指这个声明。同名的局部变量和更近的声明会先被找到，类型检查
    /// 只会说它不能调用，这里先按名字说明原因。
    fn check_renamed_names(&self, files: &[Syntax], plan: &Plan) -> Check<()> {
        // 有名字找不到时，由整批编译说明位置。
        let Ok((_, resolved)) = faux::resolve_explicit_syntax(files.to_vec()) else {
            return Ok(());
        };
        let targets = files.iter().enumerate().map(|(at, (_, file))| {
            let refs = resolved.refs.iter().filter(|((file, _), _)| *file == at);
            let targets = refs.map(|(&(_, node), target)| {
                use faux::resolve::Target::{Method, Sym};
                let id = match target {
                    Sym(id) | Method(id) => &resolved.symbols[id.0],
                    _ => return (node, String::new()),
                };
                (node, format!("{}::{}", id.module, id.name))
            });
            (file, targets.collect())
        });
        self.check_targets_renamed(targets, plan, false)
    }

    /// 与 check_renamed_names 相同，另核对按接收者类型选中的方法。
    fn check_renamed(&self, next: &Release, plan: &Plan) -> Check<()> {
        let targets = bindings::declared_targets(next)?;
        let files = next.syntax().iter().map(|(_, file)| file);
        self.check_targets_renamed(files.zip(targets), plan, true)
    }

    fn check_targets_renamed<'a>(
        &self,
        files: impl Iterator<Item = (&'a File, BTreeMap<NodeId, String>)>,
        plan: &Plan,
        checked: bool,
    ) -> Check<()> {
        for (file, targets) in files {
            let pkg = file.module.join(".");
            let Some(nodes) = plan.nodes.get(&pkg) else {
                continue;
            };
            let mut present = BTreeSet::new();
            syntax::nodes(&mut json!(file), &mut |id, _| {
                present.insert(id);
                Ok(id)
            })?;
            for (node, id) in nodes.iter().filter(|(node, _)| present.contains(*node)) {
                let new = &plan.names[id];
                let target = targets.get(node);
                if target != Some(&key(new)) && (checked || target.is_some()) {
                    return Err(format!(
                        "{} 改名为 {} 后，{pkg} 的{} 会指向另一个 {}，请先改掉同名的变量或声明",
                        key(id),
                        key(new),
                        self.describe_node(&pkg, *node, None),
                        last(&new.name)
                    ));
                }
            }
        }
        Ok(())
    }

    /// 引入清单中的名字换回引入时的写法，供核对声明头。
    pub(super) fn introduced_uses(&self, uses: &mut [Use]) {
        for (pkg, intro) in &self.archive.introductions {
            let owner = pkg.split('.').map(str::to_owned).collect::<Vec<_>>();
            for (_, introduced, names) in intro.renamed() {
                let restore = |name: &mut String| {
                    if names.contains(name) {
                        name.clone_from(&introduced);
                    }
                };
                for item in uses.iter_mut() {
                    match &mut item.names {
                        Imported::Some(items) if item.path == owner => {
                            items.iter_mut().for_each(restore);
                        }
                        Imported::Itself => {
                            if let Some((name, path)) = item.path.split_last_mut()
                                && path == owner.as_slice()
                            {
                                restore(name);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}
