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
    /// 与 inspect 返回相同的修订号和引入身份。只比较前后两版，无需重放历史。
    pub fn revision_diff(&self, next: &Release) -> Check<RevisionDiff> {
        let mut diff = RevisionDiff::default();
        if self.version() == next.version() {
            return Ok(diff);
        }
        let items = |p: &Release| {
            let mut body: BTreeMap<_, _> = p
                .definitions()
                .into_iter()
                .map(|(id, (_, definition))| (id, definition))
                .collect();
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
