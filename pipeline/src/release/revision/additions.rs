//! 给已有扩展追加子句时，不改变引入原模块的语法或互引组。
//! 每次追加另存首次子句与当时的绑定，之后只需要当前体和这份记录。
use super::*;
use std::borrow::Cow;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Addition {
    decl: ast::Decl,
    nodes: u32,
    pub(super) batch: String,
    pub(super) owner: String,
    pub(super) binding: String,
}

impl Addition {
    pub(super) fn file(&self, pkg: &str) -> File {
        let mut file = syntax::empty(pkg);
        file.nodes = self.nodes;
        file.decls.push(self.decl.clone());
        file
    }

    pub(super) fn patch(&self) -> Option<&ast::Patch> {
        match &self.decl.kind {
            DeclKind::Patch(patch) => Some(patch),
            _ => None,
        }
    }
}

impl Introduction {
    pub(super) fn addition(&self, name: &str) -> Option<&Addition> {
        self.additions
            .iter()
            .find(|entry| entry.patch().is_some_and(|patch| patch.name == name))
    }

    pub(super) fn with_additions(&self, release: &Release, pkg: &str) -> Check<Cow<'_, File>> {
        if self.additions.is_empty() {
            return Ok(Cow::Borrowed(&self.file));
        }
        let mut template = self.file.clone();
        let mut seen = BTreeSet::new();
        let valid = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        if self.group.is_none()
            || !release.modules()[release.hosts()..]
                .iter()
                .any(|m| m.pkg == pkg)
        {
            return Err(format!("追加子句缺少原扩展：{pkg}"));
        }
        for entry in &self.additions {
            let patch = entry.patch().ok_or("追加的声明不是子句")?;
            if patch.advice.len() != 1
                || patch.when.is_some()
                || !patch.order.is_empty()
                || !valid(&entry.batch)
                || !valid(&entry.binding)
                || !seen.insert(&patch.name)
                || entry.nodes < template.nodes
            {
                return Err(format!("追加子句引入记录无效：{pkg}::{}", patch.name));
            }
            template.nodes = entry.nodes;
            template.decls.push(entry.decl.clone());
        }
        syntax::validate(&template)?;
        Ok(Cow::Owned(template))
    }
}

impl Release {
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
                .all(|i| i.additions.is_empty())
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
            for pkg in appending {
                let initial = self
                    .archive
                    .introductions
                    .get(pkg)
                    .ok_or("追加子句缺少引入记录")?;
                let (_, file) = self
                    .syntax()
                    .iter()
                    .find(|(_, f)| f.module.join(".") == *pkg)
                    .ok_or("追加子句缺少模块")?;
                let start = initial.file.decls.len() + initial.additions.len();
                for decl in file.decls.get(start..).ok_or("追加子句缺少原始声明")? {
                    let DeclKind::Patch(patch) = &decl.kind else {
                        return Err("追加的声明不是子句".into());
                    };
                    pending.insert(Id::named(pkg.clone(), patch.name.clone()), batch.clone());
                    appended.push((pkg, file, decl, patch, batch.clone()));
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
                let patch = entry.patch().ok_or("追加的声明不是子句")?;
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
                    if owner != entry.owner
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
        for (pkg, file, decl, patch, batch) in appended {
            let (owner, binding, _) = binding(pkg, patch)?;
            records.push((
                pkg,
                Addition {
                    decl: decl.clone(),
                    nodes: file.nodes,
                    batch,
                    owner,
                    binding,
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
        self.archive
            .introductions
            .get(&id.pkg)
            .and_then(|intro| intro.addition(&id.name))
            .map(|entry| {
                serde_json::to_vec(entry)
                    .map(|value| digest(&value))
                    .map_err(|e| e.to_string())
            })
            .transpose()
    }
}
