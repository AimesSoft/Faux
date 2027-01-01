//! 给已有扩展追加子句、给已有模块追加函数、方法或类型时，不改变引入原模块的语法或互引组。
//! 每次追加另存首次声明与当时的绑定，之后只需要当前体和这份记录。
use super::*;
use ast::{Decl, NodeId, RoutineKind, Type};
use std::borrow::Cow;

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
}

impl Addition {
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
}

/// 可以独立追加的函数和类型上的方法，返回声明上的完整名字。方法会参与按类型的
/// 查找，旧调用是否改选了它由词法绑定检查核对。登记、系统、接口实现和外部
/// 声明还会影响调度、实现选择或宿主接口，仍随模块一起重新引入。
pub(in crate::release) fn plain_function(decl: &Decl) -> Option<String> {
    let DeclKind::Routine(routine) = &decl.kind else {
        return None;
    };
    (!decl.external
        && decl.was.is_none()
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

/// 草稿中新写的函数或类型，沿用草稿文件的节点号。加入定义图时重新分配。
pub(in crate::release) struct Function {
    decl: Decl,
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
        let (mut decl, state_args): (Decl, Vec<(NodeId, Type)>) =
            serde_json::from_value(tree).map_err(|e| e.to_string())?;
        for (id, ty) in state_args {
            let id = *mapped.get(&id).ok_or("状态实参引用不存在的节点")?;
            file.state_args.insert(id, ty);
        }
        separate(file, &mut decl);
        file.decls.push(decl);
        Ok(())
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
    pub(super) fn addition(&self, name: &str) -> Option<&Addition> {
        self.additions
            .iter()
            .find(|entry| entry.name().as_deref() == Some(name))
    }

    /// 追加的函数和类型在定义图中的下标。原有声明在前，各次追加按先后排列。
    pub(in crate::release) fn functions(&self) -> Vec<(usize, String)> {
        self.additions
            .iter()
            .enumerate()
            .filter_map(|(offset, entry)| {
                let name = plain_declaration(&entry.decl)?;
                Some((self.file.decls.len() + offset, name))
            })
            .collect()
    }

    pub(super) fn with_additions(&self, release: &Release, pkg: &str) -> Check<Cow<'_, File>> {
        if self.additions.is_empty() && self.fields.is_empty() {
            return Ok(Cow::Borrowed(&self.file));
        }
        let mut template = self.file.clone();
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
            let name = entry.name().ok_or("追加的声明不是子句、普通函数、方法或类型")?;
            let shape = match entry.patch() {
                Some(patch) => {
                    patch.advice.len() == 1
                        && patch.when.is_none()
                        && patch.order.is_empty()
                        && valid(&entry.binding)
                        && entry.state_args.is_empty()
                }
                None => entry.owner.is_empty() && entry.binding.is_empty(),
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
    /// 来源记录里的成员地址。后来追加的同名方法只改变查询时的写法，不改变成员
    /// 引入时的身份。与方法同时引入的成员一直带 #member，包括同一批追加的类型和方法。
    pub(crate) fn introduced_address(&self, name: String) -> String {
        self.address_before(name, |method| {
            let batch = |id: &Id| {
                let intro = self.archive.introductions.get(&id.pkg)?;
                Some(&intro.addition(&id.name)?.batch)
            };
            let added = batch(method);
            added.is_some() && types::method_owner(method).and_then(|ty| batch(&ty)) != added
        })
    }

    fn address_before(&self, name: String, appended: impl Fn(&Id) -> bool) -> String {
        let Some((owner, member)) = name.split_once(".#member.") else {
            return name;
        };
        let raw = format!("{owner}.{member}");
        if qualified(&raw).is_ok_and(|id| appended(&id)) {
            raw
        } else {
            name
        }
    }

    /// 首次写下这条声明时的语法。追加的声明不在模块最初的语法里。
    pub(super) fn introduced_file<'a>(&'a self, file: &'a File, id: &Id) -> Cow<'a, File> {
        let Some(intro) = self.archive.introductions.get(&id.pkg) else {
            return Cow::Borrowed(file);
        };
        match intro.addition(&id.name) {
            Some(entry) => Cow::Owned(entry.file(&id.pkg)),
            None => Cow::Borrowed(&intro.file),
        }
    }

    fn function_additions(&self, pkg: &str) -> Vec<(usize, String)> {
        self.archive
            .introductions
            .get(pkg)
            .map(Introduction::functions)
            .unwrap_or_default()
    }

    pub(in crate::release) fn added_functions(&self, at: usize) -> Vec<(usize, String)> {
        self.function_additions(&self.modules()[at].pkg)
    }

    /// 追加的函数和类型不占用原有声明和子句的序号，它们仍与引入时相同。
    pub(in crate::release) fn definition_ordinals(
        &self,
        module: &Artifact,
        file: &File,
    ) -> Vec<(usize, Id)> {
        let functions = self.function_additions(&module.pkg);
        let mut next = 0;
        definition_order(module, file)
            .map(|id| {
                let added = id.derivation().is_none().then(|| {
                    functions
                        .iter()
                        .find_map(|(at, name)| (*name == id.name).then_some(*at))
                });
                let ordinal = added.flatten().unwrap_or_else(|| {
                    next += 1;
                    next - 1
                });
                (ordinal, id)
            })
            .collect()
    }

    pub(in crate::release) fn record_additions(
        &mut self,
        appending: &BTreeSet<String>,
        introduced: &BTreeSet<String>,
    ) -> Check<()> {
        if appending.is_empty()
            && self
                .archive
                .introductions
                .values()
                .all(|i| i.additions.is_empty() && i.fields.is_empty())
        {
            return Ok(());
        }
        // 先按有序语法及已有来源编号，同一批的新模块也可以选择或排序这些
        // 追加子句。目标包的完整来源可能反过来依赖本批，须等编号齐备后再取。
        let mut pending = BTreeMap::new();
        let mut appended = vec![];
        if !appending.is_empty() {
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
        if appending.is_empty() && new_groups.is_empty() {
            return Ok(());
        }
        let mut records = vec![];
        for (pkg, file, decl, batch) in appended {
            let (owner, binding, state_args) = if let DeclKind::Patch(patch) = &decl.kind {
                let (owner, source, _) = binding(pkg, patch)?;
                // 同批的方法还没有写入引入记录，也算后来追加的。
                let owner = self.introduced_address(owner);
                let owner = self.address_before(owner, |id| {
                    let owner = types::method_owner(id);
                    pending.contains_key(id) && !owner.is_some_and(|ty| pending.contains_key(&ty))
                });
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
        Ok(())
    }

    pub(in crate::release) fn addition_identity(&self, id: &Id) -> Check<Option<String>> {
        if id.derivation().is_some() {
            return Ok(None);
        }
        self.addition_of(id).map(Addition::identity).transpose()
    }
}
