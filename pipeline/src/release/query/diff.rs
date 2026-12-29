//! 从两个完整版本中找出变化的定义。沿两份绑定图回查，撤销也能找到原来的依赖。
use super::*;
use std::collections::VecDeque;

/// 仅记录发生变化的定义和字段。edges 的方向与查询相同，从使用者到依赖。
#[derive(Default)]
pub struct RevisionDiff {
    pub revisions: BTreeMap<String, Value>,
    edges: [BTreeMap<String, BTreeSet<String>>; 2],
}

impl RevisionDiff {
    /// 每个相关修订给出一条最短的静态依赖路径。间接调用不猜测目标。
    pub fn paths(&self, source: &str) -> Vec<Vec<String>> {
        // 同一条路径上的绑定必须同时存在于某一版，不能在两版之间拼接边。
        let mut result = BTreeMap::new();
        for edges in &self.edges {
            let mut parents = BTreeMap::from([(source, None::<&str>)]);
            let mut pending = VecDeque::from([source]);
            while let Some(id) = pending.pop_front() {
                if self.revisions.contains_key(id) {
                    let mut at = id;
                    let mut path = vec![at.to_owned()];
                    while let Some(previous) = parents[at] {
                        path.push(previous.to_owned());
                        at = previous;
                    }
                    path.reverse();
                    let existing = result.entry(id).or_insert_with(Vec::new);
                    if existing.is_empty() || path.len() < existing.len() {
                        *existing = path;
                    }
                }
                for dep in edges.get(id).into_iter().flatten() {
                    if let std::collections::btree_map::Entry::Vacant(slot) =
                        parents.entry(dep.as_str())
                    {
                        slot.insert(Some(id));
                        pending.push_back(dep);
                    }
                }
            }
        }
        result.into_values().collect()
    }
}

pub(super) fn revision(definition: &Value) -> Check<String> {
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
    pub(super) fn registration_revision(&self, decl: &faux::core::Decl) -> Option<Value> {
        let mut result;
        if let Some(registration) = self.entries.get(&decl.id) {
            if registration.value == decl.id {
                return None;
            }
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
        } else if self.entry_values.contains_key(&decl.id) {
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
    pub(super) fn patch_revision(&self, id: &Id, definition: &Value) -> Option<Value> {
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
        let mut diff = RevisionDiff::default();
        if self.version() == next.version() {
            return Ok(diff);
        }
        let items = |p: &Release| {
            let mut body = p.revision_definitions();
            body.extend(
                p.fields()
                    .into_iter()
                    .map(|(id, field)| (id, p.member_content(&field))),
            );
            body
        };
        let before = items(self);
        let after = items(next);
        let record = |p: &Release, name: &str, body: Option<&Value>| -> Check<Value> {
            match body {
                Some(item) => Ok(json!({"origin":p.origins.get(name),"revision":revision(item)?})),
                None => Ok(Value::Null),
            }
        };
        for name in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
            if before.get(name) == after.get(name)
                && self.origins.get(name) == next.origins.get(name)
            {
                continue;
            }
            let old = record(self, name, before.get(name))?;
            let new = record(next, name, after.get(name))?;
            if old != new {
                diff.revisions
                    .insert(name.clone(), json!({"before":old,"after":new}));
            }
        }
        for (edges, program) in diff.edges.iter_mut().zip([self, next]) {
            for (dep, users) in program.dependencies().0 {
                for user in users {
                    edges.entry(user).or_default().insert(dep.clone());
                }
            }
        }
        Ok(diff)
    }
}
