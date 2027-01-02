//! 给已有扩展追加子句、给已有模块追加函数、方法或类型时，不改变引入原模块的语法或互引组。
//! 每次追加另存首次声明与当时的绑定，之后只需要当前体和这份记录。
use super::*;
use ast::{Decl, NodeId, RoutineKind, Type};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Addition {
    decl: Decl,
    nodes: u32,
    pub(super) batch: String,
    // 子句的原目标及其来源。函数和类型没有选择器，不写这两项。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) owner: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) binding: String,
    // 函数体中状态根的类型实参不在声明树里。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    state_args: Vec<(NodeId, Type)>,
    // 声明已删除时，它引入时的名字。同批写下的同名成员以此辨认当时的地址。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    gone: String,
}

impl Addition {
    pub(super) fn function(
        decl: Decl,
        nodes: u32,
        batch: String,
        state_args: Vec<(NodeId, Type)>,
    ) -> Self {
        Self {
            decl,
            nodes,
            batch,
            owner: String::new(),
            binding: String::new(),
            state_args,
            gone: String::new(),
        }
    }

    pub(super) fn file(&self, pkg: &str) -> File {
        let mut file = syntax::empty(pkg);
        file.nodes = self.nodes;
        file.decls.push(self.decl.clone());
        file.state_args = self.state_args.iter().cloned().collect();
        file
    }

    pub(super) fn patch(&self) -> Option<&ast::Patch> {
        match &self.decl.kind {
            DeclKind::Patch(patch) => Some(patch),
            _ => None,
        }
    }

    pub(super) fn is_type(&self) -> bool {
        types::plain_type(&self.decl).is_some()
    }

    pub(super) fn identity(&self) -> Check<String> {
        let value = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        Ok(digest(&value))
    }

    fn name(&self) -> Option<String> {
        appended_name(&self.decl)
    }

    /// 追加的函数或方法引入时的名字。
    pub(super) fn introduced_name(&self) -> Option<String> {
        plain_function(&self.decl)
    }

    pub(super) fn is_removed(&self) -> bool {
        matches!(self.decl.kind, DeclKind::Removed)
    }

    /// 这次追加的声明已删除时，它引入时的名字。
    pub(super) fn released_name(&self) -> Option<String> {
        self.is_removed().then(|| self.gone.clone())
    }

    // 这次追加写下的是不是这个函数或方法，已删除的也算。
    fn wrote(&self, name: &str) -> bool {
        self.gone == name || self.introduced_name().as_deref() == Some(name)
    }

    /// 删除后只占住下标和节点号，以后各次追加的记录不变。
    pub(super) fn remove(&mut self) {
        self.gone = self.introduced_name().unwrap_or_default();
        self.decl = syntax::removed();
        self.state_args.clear();
    }
}

/// 可以独立追加的函数和类型上的方法，返回声明上的完整名字。方法会参与按类型的
/// 查找，旧调用是否改选了它由词法绑定检查核对。登记、系统、接口实现和外部
/// 声明还会影响调度、实现选择或宿主接口，仍随模块一起重新引入。
pub(in crate::release) fn plain_function(decl: &Decl) -> Option<String> {
    let DeclKind::Routine(routine) = &decl.kind else {
        return None;
    };
    (!decl.external
        && routine.implementation.is_none()
        && routine.phase.is_none()
        && routine.order.is_empty()
        && routine.body.is_some()
        && matches!(routine.flavor, RoutineKind::Fn | RoutineKind::Task))
    .then(|| routine.name.join("."))
}

fn appended_name(decl: &Decl) -> Option<String> {
    match &decl.kind {
        DeclKind::Patch(patch) => Some(patch.name.clone()),
        _ if types::appendable(decl) => plain_declaration(decl),
        _ => None,
    }
}

// 实参里的数组长度还可以引用带实参的状态根，沿节点继续取齐。
pub(super) fn state_arguments(file: &File, item: &impl Serialize) -> Check<Vec<(NodeId, Type)>> {
    if file.state_args.is_empty() {
        return Ok(vec![]);
    }
    let mut result = BTreeMap::new();
    let mut pending = vec![json!(item)];
    while let Some(mut tree) = pending.pop() {
        syntax::nodes(&mut tree, &mut |id, _| {
            if let Some(ty) = file.state_args.get(&id)
                && result.insert(id, ty.clone()).is_none()
            {
                pending.push(json!(ty));
            }
            Ok(id)
        })?;
    }
    Ok(result.into_iter().collect())
}

/// 草稿中新写的函数、类型或声明头，沿用草稿文件的节点号。加入定义图时重新分配。
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::release) struct Function {
    pub(super) decl: Decl,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    state_args: Vec<(NodeId, Type)>,
}

impl Function {
    /// 从草稿文件中取出声明和它的状态实参。
    pub(in crate::release) fn detach(file: &mut File, decl: Decl) -> Check<Self> {
        let state_args = state_arguments(file, &decl)?;
        for (id, _) in &state_args {
            file.state_args.remove(id);
        }
        Ok(Self { decl, state_args })
    }

    pub(in crate::release) fn append(&self, file: &mut File) -> Check<()> {
        let mut decl = self.adopt(file)?;
        separate(file, &mut decl);
        file.decls.push(decl);
        Ok(())
    }

    /// 换成 file 中未用过的节点号，状态实参写入 file。声明由调用方放置。
    pub(super) fn adopt(&self, file: &mut File) -> Check<Decl> {
        let mut tree = json!((&self.decl, &self.state_args));
        let mut mapped = BTreeMap::new();
        syntax::nodes(&mut tree, &mut |old, _| {
            let next = file.nodes.checked_add(1).filter(|n| *n < u32::MAX);
            file.nodes = next.ok_or("节点号耗尽")?;
            let new = NodeId(file.nodes);
            if mapped.insert(old, new).is_some() {
                return Err(format!("节点号重复：{}", old.0));
            }
            Ok(new)
        })?;
        let (decl, state_args): (Decl, Vec<(NodeId, Type)>) =
            serde_json::from_value(tree).map_err(|e| e.to_string())?;
        for (id, ty) in state_args {
            let id = *mapped.get(&id).ok_or("状态实参引用不存在的节点")?;
            file.state_args.insert(id, ty);
        }
        Ok(decl)
    }
}

// 类型约束按声明的行列登记。原有声明保留引入时的坐标，新函数的坐标取自当前
// 草稿，插在旧声明之前时常会相同，两者的约束不能记到一起。原文区间另行保存，
// 这里只在冲突时换用同一行上空闲的列。
fn separate(file: &File, decl: &mut Decl) {
    let DeclKind::Routine(routine) = &mut decl.kind else {
        return;
    };
    let used = file
        .decls
        .iter()
        .flat_map(|decl| {
            let name = match &decl.kind {
                DeclKind::Routine(routine) => Some(routine.name_pos),
                _ => None,
            };
            [Some(decl.pos), name]
        })
        .flatten()
        .filter(|pos| pos.line == routine.name_pos.line)
        .map(|pos| pos.col)
        .collect::<BTreeSet<_>>();
    while used.contains(&routine.name_pos.col) {
        routine.name_pos.col = routine.name_pos.col.wrapping_add(1);
    }
}

impl Introduction {
    /// 声明最近一次单独引入的记录，包括后来的追加和改签名。
    pub(super) fn addition(&self, name: &str) -> Option<&Addition> {
        self.resigned(name).or_else(|| self.appended(name))
    }

    /// 改签名时留下的记录。改签名以后可以再改名，记录仍用当时的名字。
    pub(super) fn resigned(&self, name: &str) -> Option<&Addition> {
        let names = self.names_of(name)?;
        names.into_iter().rev().find_map(|name| self.signatures.get(&name))
    }

    /// 后来追加这条声明时的记录，不看以后改过的签名。
    pub(super) fn appended(&self, name: &str) -> Option<&Addition> {
        let count = self.file.decls.len();
        let mut entries = self.additions.iter().enumerate();
        let found = entries.find(|(offset, entry)| match self.current_name(count + offset) {
            Some(current) => current == name,
            None => entry.name().as_deref() == Some(name),
        });
        found.map(|(_, entry)| entry)
    }

    /// 追加的函数和类型在定义图中的下标。原有声明在前，各次追加按先后排列。
    pub(super) fn functions(&self) -> Vec<(usize, String)> {
        self.additions
            .iter()
            .enumerate()
            .filter_map(|(offset, entry)| {
                let at = self.file.decls.len() + offset;
                let name = plain_declaration(&entry.decl)?;
                Some((at, self.current_name(at).cloned().unwrap_or(name)))
            })
            .collect()
    }

    pub(super) fn with_additions(&self, release: &Release, pkg: &str) -> Check<Cow<'_, File>> {
        let changed = !self.additions.is_empty() || !self.fields.is_empty() || !self.signatures.is_empty();
        if !changed && self.removed.is_empty() && self.renamed.is_empty() {
            return Ok(Cow::Borrowed(&self.file));
        }
        let mut template = self.retained()?;
        let mut seen = BTreeSet::new();
        let valid = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        let extension = release.modules()[release.hosts()..]
            .iter()
            .any(|m| m.pkg == pkg);
        if self.group.is_none()
            || !extension && self.additions.iter().any(|entry| entry.patch().is_some())
        {
            return Err(format!("追加子句缺少原扩展：{pkg}"));
        }
        for entry in &self.additions {
            if entry.is_removed() {
                if !valid(&entry.batch)
                    || entry.gone.is_empty()
                    || !entry.owner.is_empty()
                    || !entry.binding.is_empty()
                    || !entry.state_args.is_empty()
                    || entry.nodes < template.nodes
                {
                    return Err(format!("已删除声明的引入记录无效：{pkg}"));
                }
                template.nodes = entry.nodes;
                template.decls.push(entry.decl.clone());
                continue;
            }
            let name = entry.name().ok_or("追加的声明不是子句、普通函数、方法或类型")?;
            let shape = match entry.patch() {
                Some(patch) => {
                    patch.advice.len() == 1
                        && patch.when.is_none()
                        && patch.order.is_empty()
                        && valid(&entry.binding)
                        && entry.state_args.is_empty()
                }
                None => {
                    entry.owner.is_empty() && entry.binding.is_empty() && entry.decl.was.is_none()
                }
            };
            if !shape
                || !valid(&entry.batch)
                || !seen.insert(name.clone())
                || entry.nodes < template.nodes
            {
                return Err(format!("追加声明的引入记录无效：{pkg}::{name}"));
            }
            template.nodes = entry.nodes;
            template.decls.push(entry.decl.clone());
            for (id, ty) in &entry.state_args {
                if template.state_args.insert(*id, ty.clone()).is_some() {
                    return Err(format!("追加声明的状态实参重复：{pkg}::{name}"));
                }
            }
        }
        if !self.fields.is_empty() {
            // 字段和函数可以交替加入，节点号上限以当前语法为准。
            let current = release
                .syntax()
                .iter()
                .find(|(_, file)| file.module.join(".") == pkg);
            template.nodes = current.map_or(template.nodes, |(_, file)| file.nodes);
            self.with_fields(&mut template, pkg)?;
        }
        self.apply_renames(&mut template)?;
        self.with_signatures(&mut template, pkg)?;
        syntax::validate(&template)?;
        Ok(Cow::Owned(template))
    }

    /// 模块引入时的声明和后来追加的声明，不含单独增删的字段。
    pub(super) fn declarations(&self) -> File {
        let mut file = self.file.clone();
        let added = self.additions.iter().map(|entry| entry.decl.clone());
        file.decls.extend(added);
        file
    }
}

impl Release {
    /// 来源记录里的成员地址。后来追加、删除或改名的同名方法只改变查询时的写法，不改变成员
    /// 引入时的身份。与方法同时引入的成员一直带 #member，包括同一批追加的类型和方法。
    pub(crate) fn introduced_address(&self, name: String) -> String {
        if let Some((owner, member)) = name.split_once(".#member.") {
            let raw = format!("{owner}.{member}");
            return match qualified(&raw).is_ok_and(|id| self.introduced_method(&id)) {
                true => name,
                false => raw,
            };
        }
        if let Ok(id) = batch::target(&name)
            && let Some(introduced) = self.introduced_id(&id)
        {
            return key(&introduced);
        }
        // 现在没有同名方法，这个地址只能指成员。
        match qualified(&name) {
            Ok(id) if !self.member_aliases.contains_key(&name) && self.introduced_method(&id) => {
                key(&batch::explicit_member(id))
            }
            _ => name,
        }
    }

    // 所属类型首次写下时是否已有这个方法，不看它后来有没有删除或改名。追加的类型以那次追加
    // 为准。只有 `类型.方法` 的地址会和成员相同，写法范围与 fields::aliases 一致。
    fn introduced_method(&self, id: &Id) -> bool {
        let member = id.name.split_once('.');
        if !member.is_some_and(|(owner, name)| !owner.starts_with('$') && !name.contains('.')) {
            return false;
        }
        let intro = self.archive.introductions.get(&id.pkg);
        let ty = types::method_owner(id);
        if let Some(ty) = intro.and_then(|intro| intro.appended(&ty?.name)) {
            let mut entries = intro.into_iter().flat_map(|intro| &intro.additions);
            return entries.any(|entry| entry.batch == ty.batch && entry.wrote(&id.name));
        }
        let file = intro.map(|intro| &intro.file).or_else(|| {
            let mut files = self.syntax().iter().map(|(_, file)| file);
            files.find(|file| file.module.join(".") == id.pkg)
        });
        file.is_some_and(|file| {
            file.decls.iter().any(|decl| {
                matches!(&decl.kind, DeclKind::Routine(r) if r.name.join(".") == id.name)
            })
        })
    }

    /// 来源记录里的地址现在怎样写。
    pub(super) fn current_address(&self, recorded: &str) -> String {
        let renamed = batch::target(recorded).ok().and_then(|id| self.current_id(&id));
        renamed.map_or_else(
            || self.member_address(recorded.replacen(".#member.", ".", 1)),
            |id| key(&id),
        )
    }

    /// 首次写下这条声明时的语法。追加的声明不在模块最初的语法里。改过名的声明用
    /// 现在的名字查找。
    pub(super) fn introduced_file<'a>(&'a self, file: &'a File, id: &Id) -> Cow<'a, File> {
        let Some(intro) = self.archive.introductions.get(&id.pkg) else {
            return Cow::Borrowed(file);
        };
        let mut initial = match intro.addition(&id.name) {
            // 登记的回调连同登记的子句一起查，仍放回最初的文件。
            Some(entry) if syntax::application(&intro.file, id).is_some() => {
                let mut file = intro.file.clone();
                match signatures::replace(&mut file, &entry.file(&id.pkg), &id.name) {
                    Ok(()) => Cow::Owned(file),
                    Err(_) => Cow::Owned(entry.file(&id.pkg)),
                }
            }
            Some(entry) => Cow::Owned(entry.file(&id.pkg)),
            None if intro.removed.is_empty() => Cow::Borrowed(&intro.file),
            // 已删除的声明可能叫过现在这个名字。
            None => intro.retained().map_or(Cow::Borrowed(&intro.file), Cow::Owned),
        };
        if self.introduced_id(id).is_some() {
            let names = intro.names_of(&id.name).unwrap_or_default();
            for decl in &mut initial.to_mut().decls {
                if plain_function(decl).is_some_and(|name| names.contains(&name))
                    && let DeclKind::Routine(routine) = &mut decl.kind
                {
                    routine.name = id.name.split('.').map(str::to_owned).collect();
                }
            }
        }
        initial
    }

    fn function_additions(&self, pkg: &str) -> Vec<(usize, String)> {
        self.archive
            .introductions
            .get(pkg)
            .map(Introduction::functions)
            .unwrap_or_default()
    }

    /// 模块后来追加和删除的声明在定义图中的位置，供原文排成同样的次序。
    pub(in crate::release) fn added_functions(&self, at: usize) -> Added {
        let intro = self.archive.introductions.get(&self.modules()[at].pkg);
        intro.map(Introduction::arrangement).unwrap_or_default()
    }

    /// 追加的函数和类型不占用原有声明和子句的序号，删除的原有声明仍占着自己的序号，其余
    /// 声明的序号都与引入时相同。
    pub(in crate::release) fn definition_ordinals(
        &self,
        module: &Artifact,
        file: &File,
    ) -> Vec<(usize, Id)> {
        let functions = self.function_additions(&module.pkg);
        let removed = self.removed_ordinals(module);
        let mut next = 0;
        definition_order(module, file)
            .map(|id| {
                let added = id.derivation().is_none().then(|| {
                    functions
                        .iter()
                        .find_map(|(at, name)| (*name == id.name).then_some(*at))
                });
                let ordinal = added.flatten().unwrap_or_else(|| {
                    let gaps = removed.iter().filter(|before| **before <= next).count();
                    next += 1;
                    next - 1 + gaps
                });
                (ordinal, id)
            })
            .collect()
    }

    pub(in crate::release) fn record_additions(
        &mut self,
        appending: &BTreeSet<String>,
        resigned: &BTreeSet<Id>,
        introduced: &BTreeSet<String>,
    ) -> Check<()> {
        if appending.is_empty()
            && resigned.is_empty()
            && self
                .archive
                .introductions
                .values()
                .all(|i| i.additions.is_empty() && i.fields.is_empty() && i.signatures.is_empty())
        {
            return Ok(());
        }
        // 先按有序语法及已有来源编号，同一批的新模块也可以选择或排序这些
        // 追加子句。目标包的完整来源可能反过来依赖本批，须等编号齐备后再取。
        let mut pending = BTreeMap::new();
        let mut appended = vec![];
        let mut signed = vec![];
        if !appending.is_empty() || !resigned.is_empty() {
            let batch = digest(
                &serde_json::to_vec(&(self.syntax(), &self.archive.introductions))
                    .map_err(|e| e.to_string())?,
            );
            self.record_fields(appending, &batch)?;
            for pkg in appending {
                let initial = self
                    .archive
                    .introductions
                    .get(pkg)
                    .ok_or("追加声明缺少引入记录")?;
                let (_, file) = self
                    .syntax()
                    .iter()
                    .find(|(_, f)| f.module.join(".") == *pkg)
                    .ok_or("追加声明缺少模块")?;
                let start = initial.file.decls.len() + initial.additions.len();
                for decl in file.decls.get(start..).ok_or("追加声明缺少原始语法")? {
                    let name = appended_name(decl).ok_or("追加的声明不是子句、普通函数、方法或类型")?;
                    pending.insert(Id::named(pkg.clone(), name), batch.clone());
                    appended.push((pkg, file, decl, batch.clone()));
                }
            }
            for id in resigned {
                let file = self.syntax().iter().map(|(_, file)| file);
                let mut file = file.filter(|file| file.module.join(".") == id.pkg);
                let file = file.next().ok_or("改签名的函数缺少模块")?;
                let decl = signatures::declaration(file, &id.name).ok_or("改签名的函数缺少声明")?;
                pending.insert(id.clone(), batch.clone());
                signed.push((id.clone(), Addition::signed(file, &decl, batch.clone())?));
            }
        }
        let (changes, new_groups) = self.bind_addition_users(&pending, introduced)?;
        let fields = self.fields();
        let names = fields::member_names(&fields);
        let binding = |pkg: &str, patch: &ast::Patch| -> Check<(String, String, &Anchor)> {
            let (_, anchor) = self
                .selectors()
                .find(|(id, _)| id.pkg == pkg && id.name == patch.name)
                .ok_or_else(|| format!("追加子句未绑定：{pkg}::{}", patch.name))?;
            let raw = key(&anchor.decl);
            let owner = names.get(&raw).cloned().unwrap_or(raw);
            let at = fields
                .get(&owner)
                .map(|f| f.package)
                .or_else(|| self.modules().iter().position(|m| m.pkg == anchor.decl.pkg))
                .ok_or("追加子句缺少目标包")?;
            Ok((owner, changes[at].clone(), anchor))
        };
        // 明确移过的目标另由 retarget 核对最初绑定。其余在重开时必须仍命中原来源。
        for (pkg, intro) in &self.archive.introductions {
            for (offset, entry) in intro.additions.iter().enumerate() {
                // 函数和类型没有选择器。它们的声明由引入记录的签名核对。
                let Some(patch) = entry.patch() else {
                    continue;
                };
                if !intro.selectors.contains_key(&patch.name) {
                    let (owner, source, anchor) = binding(pkg, patch)?;
                    let at = intro.file.decls.len() + offset;
                    let current = self
                        .syntax()
                        .iter()
                        .find(|(_, f)| f.module.join(".") == *pkg)
                        .and_then(|(_, f)| f.decls.get(at))
                        .ok_or("追加子句的声明位置丢失")?;
                    let DeclKind::Patch(now) = &current.kind else {
                        return Err("追加子句的声明位置不符".into());
                    };
                    // 只有登记展开产生的节点会因同一文件新增无关语法而自动重编号。
                    let relocated = matches!((&patch.site, &now.site),
                        (Site::Node { whole: a, .. }, Site::Node { whole: b, .. }) if a == b)
                        && self.entry_values.contains_key(&anchor.decl)
                        && self
                            .position_sites
                            .get(&Id::named(pkg.clone(), patch.name.clone()))
                            .is_some_and(|&(host, id)| id.0 > self.syntax()[host].1.nodes);
                    if !self.same_address(&entry.owner, &owner)
                        || source != entry.binding
                        || !relocated && json!(patch.site) != json!(now.site)
                    {
                        return Err(format!("追加子句的原始绑定不符：{pkg}::{}", patch.name));
                    }
                }
            }
        }
        if appending.is_empty() && signed.is_empty() && new_groups.is_empty() {
            return Ok(());
        }
        let mut records = vec![];
        for (pkg, file, decl, batch) in appended {
            let (owner, binding, state_args) = if let DeclKind::Patch(patch) = &decl.kind {
                let (owner, source, _) = binding(pkg, patch)?;
                // 同批的方法和类型还没有写入引入记录。两者同时写下时，成员也算与方法一起引入。
                let raw = owner.split_once(".#member.");
                let raw = raw.and_then(|(ty, member)| qualified(&format!("{ty}.{member}")).ok());
                let together = raw.is_some_and(|id| {
                    let ty = types::method_owner(&id);
                    pending.contains_key(&id) && ty.is_some_and(|ty| pending.contains_key(&ty))
                });
                let owner = match together {
                    true => owner,
                    false => self.introduced_address(owner),
                };
                (owner, source, vec![])
            } else {
                (String::new(), String::new(), state_arguments(file, decl)?)
            };
            records.push((
                pkg,
                Addition {
                    decl: decl.clone(),
                    nodes: file.nodes,
                    batch,
                    owner,
                    binding,
                    state_args,
                    gone: String::new(),
                },
            ));
        }
        let archive = Arc::make_mut(&mut self.archive);
        archive.introductions.extend(new_groups);
        for (pkg, entry) in records {
            archive
                .introductions
                .get_mut(pkg)
                .unwrap()
                .additions
                .push(entry);
        }
        for (id, entry) in signed {
            let intro = archive.introductions.get_mut(&id.pkg);
            let intro = intro.ok_or("改签名的函数缺少引入记录")?;
            // 改名以前留下的记录由这一份代替。
            intro.forget_signature(&id.name);
            intro.signatures.insert(id.name, entry);
        }
        Ok(())
    }

    /// 首次追加这条声明时的来源。匿名函数的绑定以它为准：引用的函数改了签名而引用处仍可沿用时，
    /// 没有改写的匿名函数不能跟着换来源。
    pub(super) fn appended_identity(&self, id: &Id) -> Check<Option<String>> {
        self.appended_of(id).map(Addition::identity).transpose()
    }

    pub(in crate::release) fn addition_identity(&self, id: &Id) -> Check<Option<String>> {
        if id.derivation().is_some() {
            return Ok(None);
        }
        self.addition_of(id).map(Addition::identity).transpose()
    }
}
