//! 从两个完整版本中找出变化的定义。沿两份绑定图回查，撤销也能找到原来的依赖。
use super::*;
use std::collections::VecDeque;

/// 使用者到静态依赖。两版单独收集，禁止把两份程序的边拼成一条路径。
#[derive(Default)]
struct Bindings {
    edges: BTreeMap<String, BTreeSet<String>>,
    sites: BTreeMap<String, BTreeMap<String, Vec<Value>>>,
    owners: BTreeMap<String, String>,
}

impl Bindings {
    // 泛型实例名和层区域名不一定是声明名。每一侧都从自己的执行形取来源，
    // 不能裁掉字符串后缀猜声明，或把新版的展开位置充作旧版的位置。
    fn index_regions(&mut self, program: &Release, next: &Release) -> Check<()> {
        let loaded = program.analysis_program()?;
        for region in loaded.program.regions.keys() {
            if !program.origins.contains_key(region) {
                let decl = crate::premises::definition(&loaded.program, region);
                if program.origins.contains_key(&decl) {
                    let decl = program.reported_address(next, decl);
                    self.owners.insert(region.clone(), decl);
                }
            }
        }
        Ok(())
    }

    fn dispatch_sites(&mut self, program: &Release, next: &Release) {
        for choice in &program.dispatch {
            let owner = program.reported_address(next, key(&choice.site.decl));
            let Some(deps) = self.sites.get_mut(&owner) else {
                continue;
            };
            let location = program
                .nodes(&choice.site.decl)
                .into_iter()
                .find(|node| node.key == choice.site.key)
                .map(|node| &node.site);
            for target in [&choice.implementation, &choice.method] {
                let target = program.reported_address(next, key(target));
                if let Some(site) = deps.get_mut(&target).and_then(|sites| {
                    sites.iter_mut().find(|s| {
                        s["kind"] == "dispatch"
                            && s["key"] == choice.site.key
                            && s.get("dispatch").is_none()
                    })
                }) {
                    site["source"] = json!(location);
                    site["dispatch"] = json!(choice);
                }
            }
        }
    }

    fn paths(&self, source: &str, mut wanted: impl FnMut(&str) -> bool) -> Vec<Vec<String>> {
        let mut parents = BTreeMap::from([(source, None::<&str>)]);
        let mut pending = VecDeque::from([source]);
        let mut paths = vec![];
        while let Some(id) = pending.pop_front() {
            if wanted(id) {
                let mut at = id;
                let mut path = vec![at.to_owned()];
                while let Some(previous) = parents[at] {
                    path.push(previous.to_owned());
                    at = previous;
                }
                path.reverse();
                paths.push(path);
            }
            for dep in self.edges.get(id).into_iter().flatten() {
                if let std::collections::btree_map::Entry::Vacant(slot) =
                    parents.entry(dep.as_str())
                {
                    slot.insert(Some(id));
                    pending.push_back(dep);
                }
            }
        }
        paths
    }
}

#[derive(Default)]
pub struct RevisionDiff {
    pub revisions: BTreeMap<String, Value>,
    bindings: [Bindings; 2],
}

impl RevisionDiff {
    /// 每个相关修订给出一条最短的静态依赖路径。间接调用不猜测目标。
    pub fn paths(&self, source: &str) -> Vec<Vec<String>> {
        let mut result = BTreeMap::new();
        for bindings in &self.bindings {
            for path in bindings.paths(source, |id| self.revisions.contains_key(id)) {
                let existing = result
                    .entry(path.last().unwrap().clone())
                    .or_insert_with(Vec::new);
                if existing.is_empty() || path.len() < existing.len() {
                    *existing = path;
                }
            }
        }
        result.into_values().collect()
    }

    /// 从落选入口经失效前提追到修改。只列每一版中有完整静态依据的路径。
    /// 多处引用同一目标时保留全部位置，不推断实际执行了哪一处。
    pub fn traces(&self, entry: &str, via: &str) -> Vec<Value> {
        let mut traces = vec![];
        for (bindings, side) in self.bindings.iter().zip(["before", "after"]) {
            let owner = bindings.owners.get(entry).map_or(entry, String::as_str);
            let Some(prefix) = bindings.paths(owner, |id| id == via).pop() else {
                continue;
            };
            for mut path in bindings.paths(via, |id| self.revisions.contains_key(id)) {
                if self.revisions[path.last().unwrap()][side].is_null() {
                    continue;
                }
                path.splice(..1, prefix.iter().cloned());
                let links = path
                    .windows(2)
                    .map(|pair| {
                        let sites = bindings
                            .sites
                            .get(&pair[0])
                            .and_then(|deps| deps.get(&pair[1]));
                        json!({"owner":pair[0],"target":pair[1],"sites":sites})
                    })
                    .collect::<Vec<_>>();
                traces.push(json!({"side":side,"owner":owner,"revision":path.last().unwrap(),"links":links}));
            }
        }
        traces
    }
}

pub(in crate::release) fn revision(definition: &Value) -> Check<String> {
    // 兼容格式 1 的旧图。后补的外调摘要不会改变修订号。
    let mut original;
    let input = if definition["effects"].get("external").is_some() {
        original = definition.clone();
        original["effects"]
            .as_object_mut()
            .unwrap()
            .remove("external");
        &original
    } else {
        definition
    };
    Ok(digest(
        &serde_json::to_vec(input).map_err(|e| e.to_string())?,
    ))
}

impl Release {
    // 顶层具名登记会生成一个只调用取值函数的登记体，以及包住原表达式的块。
    // 合成节点编号分配在文件末尾，其他声明的编辑可能挪动它们。修订比较只
    // 消去这些编号，保留目标、类型、求值次序和用户表达式的全部位置信息。
    pub(in crate::release) fn registration_revision(&self, decl: &faux::core::Decl) -> Option<Value> {
        let mut result;
        let form = self.form_index(&decl.id);
        let registration = self.entries.get(&decl.id);
        if form.is_some() || registration.is_some_and(|r| r.value != decl.id) {
            result = decl.clone();
            let body = result.body.as_mut()?;
            let positions = body
                .nodes
                .iter()
                .enumerate()
                .map(|(index, node)| (node.key.clone(), index.to_string()))
                .collect::<BTreeMap<_, _>>();
            for node in &mut body.nodes {
                for edge in &mut node.edges {
                    edge.child = positions.get(&edge.child)?.clone();
                }
                node.key = positions.get(&node.key)?.clone();
            }
            body.root = positions.get(&body.root)?.clone();
            if let Some(index) = form {
                // 表达式、数组和登记路径也有展开时分配的节点。上面仅在
                // 比较时归一化。原始实参仍保留源码位置及被省去的可选项。
                let file = &self.syntax().iter()
                    .find(|(_, file)| file.module.join(".") == decl.id.pkg)?.1;
                let (_, app) = file.applications.get(index)?;
                let mut value = json!(result);
                value["formArguments"] = json!(app.clauses);
                return Some(value);
            }
        } else if registration.is_none() && self.entry_values.contains_key(&decl.id) {
            result = decl.clone();
            let body = result.body.as_mut()?;
            let root = body.nodes.iter_mut().find(|node| node.key == body.root)?;
            root.key = "$value".into();
            body.root = root.key.clone();
        } else {
            return None;
        }
        Some(json!(result))
    }

    // 平铺的 after 还包含别的包对本声明写下的 before。那是组合结果，
    // 不是这个声明的修订。可选约束的生效与否同样由当前版本决定。
    pub(in crate::release) fn patch_revision(&self, id: &Id, definition: &Value) -> Option<Value> {
        if definition.get("advice").is_none() {
            return None;
        }
        let constraints = self.patch_order(id);
        let mut after = constraints
            .iter()
            .filter(|edge| edge.after && !edge.optional)
            .map(|edge| &edge.target)
            .collect::<Vec<_>>();
        after.sort();
        let mut result = definition.clone();
        // 条件常量的修订使已有通知生效或失效。该通知的类型图没有变。
        if let Some(fields) = result.as_object_mut() {
            fields.remove("enabled");
            fields.remove("sourceAdvice");
        }
        if self.conditions.contains_key(id) {
            let (_, file) = self
                .syntax()
                .iter()
                .find(|(_, file)| file.module.join(".") == id.pkg)?;
            result["when"] = json!(syntax::condition(file, id)?);
        }
        result["after"] = json!(after);
        if let Some(origin) = self.rebound_origin(id) {
            result["targetOrigin"] = origin.clone();
        }
        if constraints.iter().any(|edge| !edge.after || edge.optional) {
            result["order"] = json!(constraints);
        }
        Some(result)
    }

    pub(super) fn revision_definitions(&self) -> BTreeMap<String, Value> {
        let mut definitions = self
            .definitions()
            .into_iter()
            .map(|(name, (id, definition))| {
                (
                    name,
                    self.patch_revision(id, &definition).unwrap_or(definition),
                )
            })
            .collect::<BTreeMap<_, _>>();
        for decl in self.modules().iter().flat_map(|module| &module.decls) {
            if let Some(item) = self.registration_revision(decl) {
                definitions.insert(key(&decl.id), item);
            }
        }
        definitions
    }

    /// 与 inspect 返回相同的修订号和引入身份。只比较前后两版，无需重放历史。
    pub fn revision_diff(&self, next: &Release) -> Check<RevisionDiff> {
        self.compare_revisions(next, false)
    }

    /// 对调试查询额外索引源位置。正常装载只需修订和静态依赖。
    pub fn revision_locations(&self, next: &Release) -> Check<RevisionDiff> {
        self.compare_revisions(next, true)
    }

    /// 只取声明和成员的变化，不收集静态依赖与源码位置。
    pub fn changed_revisions(&self, next: &Release) -> Check<BTreeMap<String, Value>> {
        let mut revisions = BTreeMap::new();
        if self.version() == next.version() {
            return Ok(revisions);
        }
        fn items(p: &Release) -> impl Iterator<Item = (String, (Value, Option<&Value>))> {
            let fields = p.fields();
            let members = fields
                .into_iter()
                .map(|(id, field)| (id, p.member_content(&field)));
            let mut body = p.revision_definitions();
            body.extend(members);
            body.into_iter().map(|(name, item)| {
                let origin = p.origins.get(&name);
                (name, (item, origin))
            })
        }
        let before = items(self)
            .map(|(name, item)| (self.reported_address(next, name), item))
            .collect::<BTreeMap<_, _>>();
        let after = items(next).collect::<BTreeMap<_, _>>();
        let record = |item: Option<&(Value, Option<&Value>)>| -> Check<Value> {
            match item {
                Some((item, origin)) => Ok(json!({"origin":origin,"revision":revision(item)?})),
                None => Ok(Value::Null),
            }
        };
        for name in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
            if before.get(name) == after.get(name) {
                continue;
            }
            let old = record(before.get(name))?;
            let new = record(after.get(name))?;
            if old != new {
                revisions.insert(name.clone(), json!({"before":old,"after":new}));
            }
        }
        Ok(revisions)
    }

    fn compare_revisions(&self, next: &Release, locations: bool) -> Check<RevisionDiff> {
        let mut diff = RevisionDiff::default();
        if self.version() == next.version() {
            return Ok(diff);
        }
        diff.revisions = self.changed_revisions(next)?;
        for (bindings, program) in diff.bindings.iter_mut().zip([self, next]) {
            let (users, _) = program.dependencies_at(locations, |owner, dep, kind, anchor, site, order| {
                if !locations {
                    return;
                }
                let mut location = json!({"kind":kind,"key":anchor,"source":site});
                // 登记是注册表对条目的依赖，执行节点在条目一侧。
                let source = match (kind, order) {
                    (_, Some(i)) => program.project_order(owner, i),
                    ("registration", _) => program.project_site(dep, anchor),
                    ("stateType", _) => None,
                    _ => program.project_site(owner, anchor),
                };
                if let Some(source) = source {
                    location["projectSource"] = source;
                    program.stamp(&mut location);
                }
                if kind == "condition" {
                    location["owner"] = json!(revision::clause(owner).0);
                }
                bindings
                    .sites
                    .entry(program.reported_address(next, owner.into()))
                    .or_default()
                    .entry(program.reported_address(next, dep.into()))
                    .or_default()
                    .push(location);
            });
            if locations {
                bindings.index_regions(program, next)?;
                bindings.dispatch_sites(program, next);
            }
            for (dep, users) in users {
                let dep = program.reported_address(next, dep);
                for user in users {
                    let user = program.reported_address(next, user);
                    bindings.edges.entry(user).or_default().insert(dep.clone());
                }
            }
        }
        Ok(diff)
    }
}
