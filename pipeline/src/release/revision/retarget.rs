//! 显式移动一个选择器和共用它的所有通知。原有包、词法环境和下游子句
//! 均留在原处。新目标必须在整批编译后精确命中，不能按同名回退。
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::release) struct Retarget {
    pub(super) retarget: String,
    target: String,
    key: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Original {
    owner: String,
    key: Option<String>,
    origin: Value,
    // 若原目标本身是包装匿名函数的子句，目标来源还包括那次匿名函数的引入。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    derived_target: Option<Value>,
}

fn selector<'a>(file: &'a File, name: &str) -> Option<&'a ast::Patch> {
    file.decls.iter().find_map(|decl| match &decl.kind {
        DeclKind::Patch(patch) if patch.name == name => Some(patch),
        _ => None,
    })
}

pub(super) fn validate(release: &Release, pkg: &str, introduction: &Introduction) -> Check<()> {
    for (name, original) in &introduction.selectors {
        let id = Id::named(pkg.to_owned(), name.clone());
        let Some(target) = original.origin.get("module").and_then(Value::as_str) else {
            return Err(format!("原选择器缺少来源：{}", key(&id)));
        };
        let Some(change) = original.origin.get("change").and_then(Value::as_str) else {
            return Err(format!("原选择器缺少绑定：{}", key(&id)));
        };
        let owner = batch::target(&original.owner)?;
        let bound = introduction
            .group
            .as_ref()
            .ok_or("原选择器缺少引入绑定")?
            .binding(pkg, target)?;
        let same_change = if let Some(derived) = owner.derivation() {
            original.origin["ordinal"] == derived.node && original.derived_target.is_none()
        } else if let Some(parent) = &original.derived_target {
            digest(&serde_json::to_vec(&(bound, parent)).map_err(|e| e.to_string())?) == change
        } else {
            change == bound
        };
        let patch = selector(&introduction.file, name).ok_or("原选择器没有对应的子句")?;
        let site_ok = match &patch.site {
            Site::Boundary | Site::Clause(_) => original.key.as_deref() == Some("$entry"),
            Site::Anchor { name, whole } => original.key.as_deref().is_none_or(|key| {
                key == name || (*whole && key.strip_suffix("$expr") == Some(name))
            }),
            _ => !matches!(original.key.as_deref(), Some("" | "$entry")),
        };
        if !site_ok
            || !same_change
            || !release.selectors().any(|(p, _)| p == &id)
            || clause(name).1 != 0
            || change.len() != 64
            || !change.bytes().all(|c| c.is_ascii_hexdigit())
            || (target != pkg && !introduction.dependencies.contains(target))
            || (original.origin.get("extension").is_none() && owner.pkg != target)
        {
            return Err(format!("原选择器与引入记录不符：{}", key(&id)));
        }
    }
    Ok(())
}

impl Release {
    // 较早的格式只保留了最初的选择器语法。已换过位置时，不能把现有的
    // 执行键冒充为最初的键。此时仍可按原语法和原目标来源追溯。
    fn first_selector<'a>(&'a self, id: &Id) -> Option<(&'a ast::Patch, bool)> {
        let name = clause(&id.name).0;
        let (_, file) = self
            .syntax()
            .iter()
            .find(|(_, f)| f.module.join(".") == id.pkg)?;
        let current = selector(file, name)?;
        let Some(initial) = self.archive.introductions.get(&id.pkg) else {
            return Some((current, true));
        };
        let first = selector(&initial.file, name)?;
        Some((first, json!(current.site) == json!(first.site)))
    }

    fn original_selector(&self, id: &Id) -> Option<&Original> {
        self.archive
            .introductions
            .get(&id.pkg)?
            .selectors
            .get(clause(&id.name).0)
    }

    pub(in crate::release) fn explicitly_retargeted(&self, id: &Id) -> bool {
        self.original_selector(id).is_some()
    }

    pub(in crate::release) fn introduced_target(&self, id: &Id, info: &mut Value) {
        let Some((first, unchanged)) = self.first_selector(id) else {
            return;
        };
        info["introducedSelector"] = json!({"target":first.target,"site":first.site});
        if let Some(owner) = info["editableTarget"]["owner"].as_str()
            && let Some(origin) = self.origins.get(owner)
        {
            info["editableTargetOrigin"] = origin.clone();
        }
        info["introducedTarget"] = Value::Null;
        if let Some(source) = self.original_selector(id) {
            if let Some(key) = &source.key {
                info["introducedTarget"] = json!({"owner":source.owner,"key":key});
            }
            info["introducedTargetOrigin"] = source.origin.clone();
        } else {
            if unchanged {
                info["introducedTarget"] = info["editableTarget"].clone();
            }
            info["introducedTargetOrigin"] = info["editableTargetOrigin"].clone();
        }
    }

    // 选择器显示名、键和通知体可能都没变，但目标已重交。修订必须能区分它。
    pub(in crate::release) fn rebound_origin(&self, id: &Id) -> Option<&Value> {
        let original = self.original_selector(id)?;
        let (_, now) = self.selectors().find(|(peer, _)| *peer == id)?;
        let raw = key(&now.decl);
        let current = self.origins.get(&raw).or_else(|| {
            let names = fields::member_names(&self.fields());
            self.origins.get(names.get(&raw)?)
        })?;
        (original.origin["change"] != current["change"]).then_some(current)
    }

    pub(in crate::release) fn check_retargets(
        &self,
        next: &Release,
        moves: &[Retarget],
    ) -> Check<()> {
        if moves.is_empty() {
            return Ok(());
        }
        let names = fields::member_names(&self.fields());
        for edit in moves {
            let id = qualified(&edit.retarget)?;
            let (_, old) = self
                .selectors()
                .find(|(peer, _)| **peer == id)
                .ok_or_else(|| format!("没有可改目标的子句：{}", key(&id)))?;
            if fields::editable_target(old, &names) == json!({"owner":edit.target,"key":edit.key})
                && self.origins.get(&edit.target) == next.origins.get(&edit.target)
            {
                return Err(format!("目标未改变：{}", key(&id)));
            }
        }
        Ok(())
    }

    // 子句若初次引入时指向一个派生体，其身份仍须携带那个派生体的来源。
    pub(in crate::release) fn original_derived_origin(
        &self,
        id: &Id,
        target: &Id,
        origins: &BTreeMap<String, Value>,
    ) -> Check<Option<Value>> {
        if let Some(old) = self.original_selector(id) {
            return Ok(batch::target(&old.owner)?
                .derivation()
                .map(|_| old.origin.clone()));
        }
        if target.derivation().is_none() {
            return Ok(None);
        }
        origins
            .get(&key(target))
            .cloned()
            .map(Some)
            .ok_or_else(|| format!("子句目标缺少来源：{}", key(id)))
    }

    pub(in crate::release) fn retarget(
        &self,
        files: &mut [Syntax],
        introductions: &mut Introductions,
        supplied: &Targets,
        moves: &[Retarget],
    ) -> Check<Vec<(Id, Id, String)>> {
        if moves.is_empty() && supplied.is_empty() {
            return Ok(vec![]);
        }
        let names = fields::member_names(&self.fields());
        let mut remember = |id: &Id, old: &Anchor| -> Check<()> {
            let source = introductions
                .get_mut(&id.pkg)
                .ok_or_else(|| format!("子句来源丢失：{}", key(id)))?;
            let name = clause(&id.name).0;
            if source.selectors.contains_key(name) {
                return Ok(());
            }
            let raw = key(&old.decl);
            let owner = names.get(&raw).cloned().unwrap_or(raw);
            let origin = self
                .origins
                .get(&owner)
                .ok_or_else(|| format!("原目标没有来源：{owner}"))?;
            let derived_target =
                if let Some((id, target)) = self.selectors().find(|(id, _)| **id == old.decl) {
                    self.original_derived_origin(id, &target.decl, &self.origins)?
                } else {
                    None
                };
            source.selectors.insert(
                name.to_owned(),
                Original {
                    owner,
                    key: self
                        .first_selector(id)
                        .and_then(|(_, unchanged)| unchanged.then(|| old.key.clone())),
                    origin: origin.clone(),
                    derived_target,
                },
            );
            Ok(())
        };
        for (id, old) in self
            .selectors()
            .filter(|(id, _)| supplied.contains_key(*id))
        {
            remember(id, old)?;
        }
        let mut seen = BTreeSet::new();
        let mut anchors = vec![];
        for edit in moves {
            let id = qualified(&edit.retarget)?;
            let (_, old) = self
                .selectors()
                .find(|(peer, _)| **peer == id)
                .ok_or_else(|| format!("没有可改目标的子句：{}", key(&id)))?;
            let group = condition::owner(&id);
            if !seen.insert(group.clone()) || supplied.contains_key(&id) {
                return Err(format!("子句组重复指定目标：{}", key(&group)));
            }
            if edit.key.is_empty() {
                return Err(format!("目标为空：{}", key(&id)));
            }
            let target = batch::target(&edit.target)?;
            let member = batch::lexical_member(self, &target);
            let lexical = member.as_ref().unwrap_or(&target);
            let site = batch::site(self, files, lexical, &edit.key);
            let path = batch::path(files, lexical);
            let patch = files
                .iter_mut()
                .find(|(_, f)| f.module.join(".") == id.pkg)
                .and_then(|(_, f)| {
                    f.decls.iter_mut().find_map(|d| match &mut d.kind {
                        DeclKind::Patch(p) if p.name == group.name => Some(p),
                        _ => None,
                    })
                })
                .ok_or_else(|| format!("子句来源丢失：{}", key(&id)))?;
            remember(&id, old)?;
            patch.target = path;
            patch.site = site;
            for (peer, _) in self
                .selectors()
                .filter(|(p, _)| condition::owner(p) == group)
            {
                anchors.push((peer.clone(), target.clone(), edit.key.clone()));
            }
        }
        Ok(anchors)
    }
}
