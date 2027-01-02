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
    // 原目标本身若包装后来引入的匿名函数或子句，另存其初次绑定。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    derived_target: Option<Value>,
    // 只因引用的函数改名而换了写法，作者没有改选目标。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    followed: bool,
}

fn selector<'a>(file: &'a File, name: &str) -> Option<&'a ast::Patch> {
    file.decls.iter().find_map(|decl| match &decl.kind {
        DeclKind::Patch(patch) if patch.name == name => Some(patch),
        _ => None,
    })
}

impl Introduction {
    fn selector(&self, name: &str) -> Option<&ast::Patch> {
        selector(&self.file, name).or_else(|| self.appended(name)?.patch())
    }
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
        let mut bound = if let Some(entry) = introduction.appended(name) {
            if entry.owner != original.owner {
                return Err(format!("原选择器与追加子句的目标不符：{}", key(&id)));
            }
            entry.binding.clone()
        } else {
            introduction
                .group
                .as_ref()
                .ok_or("原选择器缺少引入绑定")?
                .binding(pkg, target)?
        };
        if let Some(addition) = original.origin.get("addition") {
            bound = digest(&serde_json::to_vec(&(bound, addition)).map_err(|e| e.to_string())?);
        }
        let same_change = if let Some(derived) = owner.derivation() {
            original.origin["ordinal"] == derived.node && original.derived_target.is_none()
        } else if let Some(parent) = &original.derived_target {
            digest(&serde_json::to_vec(&(bound, parent)).map_err(|e| e.to_string())?) == change
        } else {
            change == bound
        };
        let patch = introduction
            .selector(name)
            .ok_or("原选择器没有对应的子句")?;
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
        let first = initial.selector(name)?;
        Some((first, json!(current.site) == json!(first.site)))
    }

    /// 补丁目标现在的写法是否带 #member。这种写法不会改指同名方法。
    pub(super) fn names_member(&self, id: &Id) -> bool {
        self.syntax()
            .iter()
            .find(|(_, f)| f.module.join(".") == id.pkg)
            .and_then(|(_, file)| selector(file, clause(&id.name).0))
            .is_some_and(|patch| patch.target.iter().any(|part| part == "#member"))
    }

    fn original_selector(&self, id: &Id) -> Option<&Original> {
        self.archive
            .introductions
            .get(&id.pkg)?
            .selectors
            .get(clause(&id.name).0)
    }

    pub(in crate::release) fn explicitly_retargeted(&self, id: &Id) -> bool {
        self.original_selector(id).is_some_and(|original| !original.followed)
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
                // 它的地址可能已让给后来追加的同名方法。重交的同名字段来源不同，
                // 不是原来的目标，仍按记录列出。
                let current = self.current_address(&source.owner);
                let owner = if self.origins.get(&current) == Some(&source.origin) {
                    current
                } else {
                    source.owner.clone()
                };
                info["introducedTarget"] = json!({"owner":owner,"key":key});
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
        let fields = self.fields();
        let names = fields::member_names(&fields);
        // 同批新增了同名方法时，补丁原来的写法会改指方法。此时重选同一个字段，
        // 是把目标写成明确的地址，不算重复。
        let methods = std::cell::OnceCell::new();
        let shadowed = |target: &Id, from: &str| {
            let member = self.target_member(target);
            member
                .and_then(|name| fields.get(&name))
                .is_some_and(|field| {
                    let methods = methods.get_or_init(|| self.added_methods(next.syntax()));
                    field.shadowed_by(methods, from).is_some()
                })
        };
        for edit in moves {
            let id = qualified(&edit.retarget)?;
            let (_, old) = self
                .selectors()
                .find(|(peer, _)| **peer == id)
                .ok_or_else(|| format!("没有可改目标的子句：{}", key(&id)))?;
            // 编辑中的地址按候选版书写，原目标要换算后才能比较。
            let raw = key(&old.decl);
            let owner = names.get(&raw).unwrap_or(&raw);
            let current = self.address_in(next, owner);
            if current.as_deref() == Some(edit.target.as_str())
                && old.key == edit.key
                && self.origins.get(owner) == next.origins.get(&edit.target)
                && (self.names_member(&id) || !shadowed(&old.decl, &id.pkg))
                && !self.target_changed(next, old)
            {
                return Err(format!("目标未改变：{}", key(&id)));
            }
        }
        Ok(())
    }

    // 目标可能排在使用者之后。沿着首次选择器关系从内向外绑定，
    // 让每层子句分别记住追加目标的来源，重绑不改变这个来源。
    pub(in crate::release) fn bind_clause_origins(
        &self,
        origins: &mut BTreeMap<String, Value>,
    ) -> Check<()> {
        let selectors = self
            .selectors()
            .map(|(id, target)| (id, &target.decl))
            .collect::<BTreeMap<_, _>>();
        let mut pending = vec![];
        let mut children = BTreeMap::<_, Vec<_>>::new();
        for (&id, &target) in &selectors {
            if self.original_selector(id).is_none() && selectors.contains_key(target) {
                children.entry(target).or_default().push(id);
            } else {
                pending.push(id);
            }
        }
        while let Some(id) = pending.pop() {
            if let Some(target) = self.original_extra_origin(id, selectors[id], origins)? {
                let origin = origins.get_mut(&key(id)).ok_or("找不到子句的引入身份")?;
                if target.is_string() {
                    origin["viaAddition"] = json!(true);
                }
                origin["change"] = json!(digest(
                    &serde_json::to_vec(&(&origin["change"], target)).map_err(|e| e.to_string())?
                ));
            }
            if let Some(users) = children.remove(id) {
                pending.extend(users);
            }
        }
        Ok(())
    }

    // 直接目标在包之后引入时，包的来源无法区分派生体或追加子句的不同分支。
    fn original_extra_origin(
        &self,
        id: &Id,
        target: &Id,
        origins: &BTreeMap<String, Value>,
    ) -> Check<Option<Value>> {
        let addition = |origin: &Value| {
            (origin.get("addition").is_some() || origin["viaAddition"] == true)
                .then(|| origin["change"].clone())
        };
        if let Some(old) = self.original_selector(id) {
            return Ok(if batch::target(&old.owner)?.derivation().is_some() {
                Some(old.origin.clone())
            } else {
                addition(&old.origin)
            });
        }
        if target.derivation().is_none() {
            // 变体回退没有独立的声明来源，以它所属的变体为准。
            let origin = origins
                .get(&key(target))
                .or_else(|| origins.get(&self.target_address(target)));
            return Ok(origin.and_then(addition));
        }
        origins
            .get(&key(target))
            .cloned()
            .map(Some)
            .ok_or_else(|| format!("子句目标缺少来源：{}", key(id)))
    }

    /// 目标的写法改变前，记下选择器最初的目标。followed 表示只是跟随改名。
    pub(super) fn remember_targets(
        &self,
        introductions: &mut Introductions,
        followed: bool,
        wanted: impl Fn(&Id) -> bool,
    ) -> Check<()> {
        let names = fields::member_names(&self.fields());
        for (id, old) in self.selectors().filter(|(id, _)| wanted(id)) {
            let source = introductions
                .get_mut(&id.pkg)
                .ok_or_else(|| format!("子句来源丢失：{}", key(id)))?;
            let name = clause(&id.name).0;
            if let Some(original) = source.selectors.get_mut(name) {
                original.followed &= followed;
                continue;
            }
            let raw = key(&old.decl);
            let owner = names.get(&raw).cloned().unwrap_or(raw);
            let origin = self
                .origins
                .get(&owner)
                .ok_or_else(|| format!("原目标没有来源：{owner}"))?;
            // 原目标所在的模块以后可以撤下，记录不能依赖那时的同名方法。
            let owner = self.introduced_address(owner);
            let derived_target =
                if let Some((id, target)) = self.selectors().find(|(id, _)| **id == old.decl) {
                    self.original_extra_origin(id, &target.decl, &self.origins)?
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
                    followed,
                },
            );
        }
        Ok(())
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
        self.remember_targets(introductions, false, |id| supplied.contains_key(id))?;
        let mut seen = BTreeSet::new();
        let mut anchors = vec![];
        for edit in moves {
            let id = qualified(&edit.retarget)?;
            if !self.selectors().any(|(peer, _)| *peer == id) {
                return Err(format!("没有可改目标的子句：{}", key(&id)));
            }
            let group = condition::owner(&id);
            if !seen.insert(group.clone()) || supplied.contains_key(&id) {
                return Err(format!("子句组重复指定目标：{}", key(&group)));
            }
            if edit.key.is_empty() {
                return Err(format!("目标为空：{}", key(&id)));
            }
            let target = batch::target(&edit.target)?;
            let member = batch::lexical_member(self, &target).map(batch::explicit_member);
            let lexical = member.as_ref().unwrap_or(&target);
            let site = batch::site(self, files, lexical, &edit.key);
            let path = match &member {
                Some(member) => batch::member_path(member),
                None => batch::path(files, lexical),
            };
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
            self.remember_targets(introductions, false, |peer| *peer == id)?;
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
