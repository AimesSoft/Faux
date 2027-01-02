//! 一次整体替换会引入新的匿名函数。直接修改其中一个时，保留同批仍在的
//! 各匿名函数的首次语法和外部绑定。最后一个消失后即可丢弃该批记录。
use super::*;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::release) struct Source {
    owner: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parameter: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    condition: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    form_argument: Option<usize>,
    body: Option<syntax::EditableBody>,
    bindings: BTreeMap<String, String>,
    retained: BTreeSet<Id>,
}

impl Source {
    fn digest(&self, change: &str) -> Check<String> {
        let input = (change, &self.owner, &self.body, &self.bindings);
        let bytes = match &self.parameter {
            Some(parameter) => serde_json::to_vec(&(input, parameter)),
            None if self.condition => serde_json::to_vec(&("when", input)),
            None if self.form_argument.is_some() => {
                serde_json::to_vec(&("form", self.form_argument, input))
            }
            None => serde_json::to_vec(&input),
        }
        .map_err(|e| e.to_string())?;
        Ok(digest(&bytes))
    }

    /// 所在的声明改名后，匿名函数的地址跟着换。首次的 owner 参与来源摘要，不改。
    pub(super) fn follow(&mut self, find: impl Fn(&Id) -> Option<Id>) {
        let retained = std::mem::take(&mut self.retained).into_iter();
        self.retained = retained.map(|id| find(&id).unwrap_or(id)).collect();
    }

    fn introduced_body(&self, id: &Id) -> Option<syntax::EditableBody> {
        self.body.as_ref()?.nested(id)
    }
}

pub(super) fn validate(release: &Release, file: &File, sources: &[Source]) -> Check<()> {
    let mut seen = BTreeSet::new();
    for source in sources {
        if source.retained.is_empty()
            || source.bindings.iter().any(|(k, v)| {
                !k.contains("::") || v.len() != 64 || !v.bytes().all(|b| b.is_ascii_hexdigit())
            })
        {
            return Err("匿名函数的引入绑定无效".into());
        }
        for id in &source.retained {
            let owner = release.closure_owner(file, id);
            // 较早的发布物只存了未区分同名方法的字段名。仍需按匿名函数所在
            // 表达式核对它确实属于该成员，保留原始记录与整个发布物的版本。
            let same_owner = release.same_address(&key(&source.owner), &key(&owner));
            if id.pkg != file.module.join(".")
                || !seen.insert(id)
                || !same_owner
                || syntax::argument_lambda(file, id).map(|(p, _)| p) != source.parameter.as_deref()
                || syntax::condition_lambda(file, id).is_some() != source.condition
                || release.form_lambda(file, id).map(|(i, _)| i) != source.form_argument
                || release.body(file, id).is_none()
                || source.introduced_body(id).is_none()
            {
                return Err(format!("匿名函数的引入记录与声明不符：{}", key(id)));
            }
        }
    }
    Ok(())
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Owner {
    id: Id,
    parameter: Option<String>,
    condition: bool,
    form_argument: Option<usize>,
}

fn enclosing(release: &Release, file: &File, id: &Id) -> Owner {
    Owner {
        id: release.closure_owner(file, id),
        parameter: syntax::argument_lambda(file, id).map(|(p, _)| p.to_owned()),
        condition: syntax::condition_lambda(file, id).is_some(),
        form_argument: release.form_lambda(file, id).map(|(i, _)| i),
    }
}

// 新体可能引用原包引入时尚不存在的外部声明。
fn current(
    release: &Release,
    module: &Artifact,
    file: &File,
    packages: &BTreeMap<&str, &String>,
    saved: &[Source],
) -> Check<BTreeMap<Owner, Source>> {
    let mut owners = BTreeMap::new();
    let mut fields = None;
    for id in module
        .decls
        .iter()
        .map(|decl| &decl.id)
        .filter(|id| id.derivation().is_some())
    {
        if saved.iter().any(|source| source.retained.contains(id)) {
            continue;
        }
        let outer = enclosing(release, file, id);
        let Owner {
            id: owner,
            parameter,
            condition,
            form_argument,
        } = outer.clone();
        let entry = match owners.entry(outer) {
            std::collections::btree_map::Entry::Vacant(v) => v.insert(Source {
                body: match parameter.as_deref() {
                    Some(name) => Some(parameters::body(file, &owner, name)?),
                    None if condition => Some(condition::body(file, &owner)?),
                    None if let Some(index) = form_argument => {
                        Some(release.form_body(file, &owner, index)?)
                    }
                    None => match fields
                        .get_or_insert_with(|| release.fields())
                        .get(&key(&owner))
                    {
                        Some(field) => field.editable_body(file)?,
                        None => release.editable_body(file, &owner)?,
                    },
                },
                owner: qualified(&release.introduced_address(key(&owner)))?,
                parameter,
                condition,
                form_argument,
                bindings: BTreeMap::new(),
                retained: BTreeSet::new(),
            }),
            std::collections::btree_map::Entry::Occupied(o) => o.into_mut(),
        };
        entry.retained.insert(id.clone());
    }
    if owners.is_empty() {
        return Ok(owners);
    }
    // 原包的引入记录未必含有后来才引用的扩展。只记录本次匿名函数
    // 在其词法声明里实际使用的成员，不能让其他函数的依赖改变它的身份。
    let added_fields = release.added_fields()?;
    if release.extension_uses.contains_key(&module.pkg) || !added_fields.is_empty() {
        fields.get_or_insert_with(|| release.fields());
    }
    let mut record = |owner: &Owner, node: &Node, nodes: &[&Node]| -> Check<()> {
        let Some(source) = owners.get_mut(owner) else {
            return Ok(());
        };
        if let Some(fields) = &fields {
            for name in release.mentioned(node, nodes, fields) {
                let Some(field) = fields.get(&name) else {
                    continue;
                };
                let provider = &release.modules()[field.package].pkg;
                let change = packages[provider.as_str()];
                // 后来加入的字段各有来源，同一模块内也要记下。
                let change = match added_fields.get(&name) {
                    Some(added) => {
                        digest(&serde_json::to_vec(&(change, added)).map_err(|e| e.to_string())?)
                    }
                    None if field.extension && provider != &module.pkg => change.clone(),
                    None => continue,
                };
                source.bindings.insert(name, change);
            }
        }
        for name in query::references(node).0 {
            let Some((pkg, _)) = name.split_once("::") else {
                continue;
            };
            let Some(change) = packages.get(pkg) else {
                continue;
            };
            // 后来追加的方法各有来源，所在模块的来源区分不了不同分支的同名方法。普通函数在
            // 方法之前就能追加，已有工程的索引里存着按原来规则算出的来源，不能改变。类型与方法
            // 相同，追加类型的工程没有更早的规则。
            let added = match qualified(&name) {
                Ok(id) if id.name.contains('.') || release.is_added_type(&id) => {
                    release.appended_identity(&id)?
                }
                _ => None,
            };
            let change = match added {
                Some(added) => {
                    digest(&serde_json::to_vec(&(change, added)).map_err(|e| e.to_string())?)
                }
                None if pkg == module.pkg => continue,
                None => (*change).clone(),
            };
            source.bindings.insert(name, change);
        }
        Ok(())
    };
    for scope in faux::lineage::scopes(module) {
        let owner = enclosing(release, file, scope.id);
        if let Some(body) = scope.body {
            let nodes = body.nodes.iter().collect::<Vec<_>>();
            for node in &nodes {
                record(&owner, node, &nodes)?;
            }
        }
    }
    for decl in module.decls.iter().filter(|d| !d.default_nodes.is_empty()) {
        let locations = parameters::locations(decl);
        let nodes = decl.default_nodes.iter().collect::<Vec<_>>();
        for node in &nodes {
            if let Some(parameter) = locations.get(node.key.as_str()) {
                record(
                    &Owner {
                        id: decl.id.clone(),
                        parameter: Some(parameter.to_string()),
                        condition: false,
                        form_argument: None,
                    },
                    node,
                    &nodes,
                )?;
            }
        }
    }
    for field in fields.iter().flat_map(|fields| fields.values()) {
        if release.modules()[field.package].pkg != module.pkg {
            continue;
        }
        let owner = Owner {
            id: field.id(),
            parameter: None,
            condition: false,
            form_argument: None,
        };
        let nodes = release.member_nodes(field);
        for node in &nodes {
            record(&owner, node, &nodes)?;
        }
    }
    // 字段沿用引入时的地址，后来追加同名方法不改变摘要。体内若也用到那个方法，两者的
    // 来源都要留下，字段仍写作 #member。
    for source in owners.values_mut() {
        let bindings = std::mem::take(&mut source.bindings);
        for (name, change) in &bindings {
            let earlier = release.introduced_address(name.clone());
            let name = match earlier != *name && bindings.contains_key(&earlier) {
                true => name.clone(),
                false => earlier,
            };
            source.bindings.insert(name, change.clone());
        }
    }
    Ok(owners)
}

impl Release {
    pub(in crate::release) fn derived_bodies(
        &self,
        module: &Artifact,
        file: &File,
        packages: &BTreeMap<&str, &String>,
    ) -> Check<BTreeMap<Id, String>> {
        let saved = self
            .archive
            .introductions
            .get(&module.pkg)
            .map_or(&[][..], |intro| intro.closures.as_slice());
        let next = current(self, module, file, packages, saved)?;
        let fields = self.added_fields()?;
        let mut result = BTreeMap::new();
        for source in saved.iter().chain(next.values()) {
            let change = source.digest(packages[module.pkg.as_str()])?;
            // 记录里的地址可能已让给同名方法，函数也可能改过名，按匿名函数实际所在处查追加记录。
            let owner = match source.retained.first() {
                Some(id) => self.closure_owner(file, id),
                None => source.owner.clone(),
            };
            // 不同分支追加的同名子句，即使后来修订成同一个体，捕获的词法来源仍不同。
            let origin = match fields.get(&key(&owner)) {
                Some(origin) => Some(origin.clone()),
                None => self.addition_identity(&owner)?,
            };
            let change = if let Some(origin) = origin {
                digest(&serde_json::to_vec(&(&change, origin)).map_err(|e| e.to_string())?)
            } else {
                change
            };
            for id in &source.retained {
                result.insert(id.clone(), change.clone());
            }
        }
        Ok(result)
    }

    pub(in crate::release) fn introduced_body(&self, file: &File, id: &Id) -> Check<Value> {
        if let Some(initial) = self.archive.introductions.get(&id.pkg) {
            if id.derivation().is_none() {
                return self.published_body(&self.introduced_file(file, id), id);
            }
            if let Some(source) = initial.closures.iter().find(|s| s.retained.contains(id)) {
                return Ok(json!(source.introduced_body(id)));
            }
        }
        self.published_body(file, id)
    }

    /// 体里的引用将要换名时，保存其中匿名函数的首次语法和绑定。换名不是重写。
    pub(super) fn remember_renamed(
        &self,
        nodes: &BTreeMap<String, BTreeMap<ast::NodeId, Id>>,
        introductions: &mut Introductions,
    ) -> Check<()> {
        if nodes.is_empty() {
            return Ok(());
        }
        let sources = self.source_identities()?;
        let names = self.modules().iter().map(|m| m.pkg.as_str());
        let packages = names.zip(&sources).collect();
        for (module, (_, file)) in self.definitions_by_module().zip(self.syntax()) {
            let Some(nodes) = nodes.get(&module.pkg) else {
                continue;
            };
            let intro = introductions
                .get_mut(&module.pkg)
                .ok_or_else(|| format!("缺少引入记录：{}", module.pkg))?;
            for (_, source) in current(self, module, file, &packages, &intro.closures)? {
                let mut touched = false;
                syntax::nodes(&mut json!(source.body), &mut |id, _| {
                    touched |= nodes.contains_key(&id);
                    Ok(id)
                })?;
                if touched {
                    intro.closures.push(source);
                }
            }
        }
        Ok(())
    }

    pub(super) fn remember_closures(
        &self,
        changed: &BTreeSet<Id>,
        changed_parameters: &BTreeSet<(Id, String)>,
        changed_conditions: &BTreeSet<Id>,
        changed_arguments: &BTreeSet<(Id, usize)>,
        introductions: &mut Introductions,
    ) -> Check<()> {
        let mut roots = BTreeMap::<String, BTreeSet<Owner>>::new();
        for id in changed.iter().filter(|id| id.derivation().is_some()) {
            let file = &self
                .syntax()
                .iter()
                .find(|(_, f)| f.module.join(".") == id.pkg)
                .unwrap()
                .1;
            let root = enclosing(self, file, id);
            let mut current = id;
            while let Some(derived) = current.derivation() {
                current = &derived.owner;
                let overlap = if current.derivation().is_some() {
                    changed.contains(current)
                } else if let Some(name) = &root.parameter {
                    changed_parameters.contains(&(root.id.clone(), name.clone()))
                } else if let Some(position) = root.form_argument {
                    changed_arguments.contains(&(root.id.clone(), position))
                } else if root.condition {
                    changed_conditions.contains(&root.id)
                } else {
                    changed.contains(&root.id)
                };
                if overlap {
                    return Err(format!("匿名函数与外层的修订重叠：{}", key(id)));
                }
            }
            roots.entry(id.pkg.clone()).or_default().insert(root);
        }
        if roots.is_empty() {
            return Ok(());
        }
        let sources = self.source_identities()?;
        let packages = self
            .modules()
            .iter()
            .map(|m| m.pkg.as_str())
            .zip(&sources)
            .collect();
        for (module, (_, file)) in self.definitions_by_module().zip(self.syntax()) {
            let Some(owners) = roots.get(&module.pkg) else {
                continue;
            };
            let saved = &mut introductions.get_mut(&module.pkg).unwrap().closures;
            let added = current(self, module, file, &packages, saved)?;
            saved.extend(
                added
                    .into_iter()
                    .filter_map(|(owner, source)| owners.contains(&owner).then_some(source)),
            );
        }
        Ok(())
    }
}

pub(super) fn prune(release: &Release, files: &[Syntax], introductions: &mut Introductions) {
    for (_, file) in files {
        if let Some(initial) = introductions.get_mut(&file.module.join(".")) {
            initial.closures.retain_mut(|s| {
                s.retained.retain(|id| release.body(file, id).is_some());
                !s.retained.is_empty()
            });
        }
    }
}

// 整份文件通过节点唯一性检查。只替换该节点下的块，保留参数和匿名函数自己的编号。
pub(super) fn replace(release: &Release, file: &mut File, id: &Id, edit: &BodyEdit) -> Check<()> {
    fn find(tree: &mut Value, node: u32) -> Option<&mut Value> {
        match tree {
            Value::Object(map) => {
                if map.get("id").and_then(Value::as_u64) == Some(node.into()) {
                    return map.get_mut("kind")?.get_mut("Lambda")?.get_mut("body");
                }
                map.values_mut().find_map(|value| find(value, node))
            }
            Value::Array(items) => items.iter_mut().find_map(|value| find(value, node)),
            _ => None,
        }
    }
    let missing = || format!("没有可修订的匿名函数体：{}", edit.revise);
    let body = edit.body.insert(file, &edit.revise)?;
    let previous = release.body(file, id).ok_or_else(missing)?.clone();
    if same_body(&previous, &body, &file.state_args)? {
        return Err(format!("重复修订：{}", edit.revise));
    }
    discard_args(&previous, &mut file.state_args);
    let node = id
        .derivation()
        .unwrap()
        .node
        .strip_prefix('e')
        .and_then(|s| s.parse().ok())
        .ok_or_else(missing)?;
    let mut tree = serde_json::to_value(&*file).map_err(|e| e.to_string())?;
    *find(&mut tree, node).ok_or_else(missing)? =
        serde_json::to_value(body).map_err(|e| e.to_string())?;
    *file = serde_json::from_value(tree).map_err(|e| e.to_string())?;
    Ok(())
}
