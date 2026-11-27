use crate::link::*;
use faux::core::*;
use faux_exec::abi::{Change, Fact, Names};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub type Tables = Names<Names<Value>>;
pub fn graph(linked: &Linked, kind: Kind) -> Vec<(String, Vec<String>)> {
    linked
        .order
        .iter()
        .filter(|id| linked.decls[*id].kind == kind)
        .map(|id| (id.clone(), linked.decls[id].after.iter().map(key).collect()))
        .collect()
}
fn ancestors(graph: &[(String, Vec<String>)], id: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut todo = vec![id.to_owned()];
    while let Some(id) = todo.pop() {
        if let Some((_, after)) = graph.iter().find(|(k, _)| k == &id) {
            for dep in after {
                if found.insert(dep.clone()) {
                    todo.push(dep.clone())
                }
            }
        }
    }
    found
}
pub fn node<'a>(nodes: &'a [Node], id: &str) -> Check<&'a Node> {
    nodes
        .iter()
        .find(|n| n.key == id)
        .ok_or_else(|| format!("节点不存在：{id}"))
}
fn evaluate(
    linked: &Linked,
    decl: &Decl,
    body: &Body,
    id: &str,
    tables: &Tables,
    rows: &mut Tables,
    path: &mut BTreeSet<String>,
) -> Check<Value> {
    if !path.insert(id.into()) {
        return Err("阶段节点树有环".into());
    }
    let n = node(&body.nodes, id)?;
    let mut values = vec![];
    for edge in &n.edges {
        values.push(evaluate(
            linked,
            decl,
            body,
            &edge.child,
            tables,
            rows,
            path,
        )?)
    }
    path.remove(id);
    match (&n.op, values.as_slice()) {
        (Op::Lit { v }, []) => Ok(v.clone()),
        (Op::Constant { id }, []) => Ok(linked
            .decls
            .get(&key(id))
            .and_then(|d| d.initial.as_ref())
            .ok_or("常量缺初值")?
            .value
            .clone()),
        (Op::Construct { form, names }, args) if form == "record" && names.len() == args.len() => {
            let Ty::Named { id } = &n.ty else {
                return Err("记录构造缺类型".into());
            };
            let mut object = serde_json::Map::new();
            for member in &linked.decls.get(&key(id)).ok_or("记录类型不存在")?.members {
                let value = names
                    .iter()
                    .position(|k| k == &member.name)
                    .map(|i| &args[i])
                    .or_else(|| member.initial.as_ref().map(|v| &v.value))
                    .ok_or("构造缺字段")?;
                object.insert(member.name.clone(), value.clone());
            }
            Ok(Value::Object(object))
        }
        (Op::RegistryGet { id }, [Value::String(k)]) => tables
            .get(&key(id))
            .and_then(|t| t.get(k))
            .cloned()
            .ok_or_else(|| format!("阶段不可见条目：{k}")),
        (
            Op::Register {
                registry,
                key: entry,
            },
            [v],
        ) => {
            let reg = key(registry);
            if linked
                .decls
                .get(&reg)
                .is_none_or(|d| d.kind != Kind::Registry)
            {
                return Err("登记目标不是注册表".into());
            }
            if tables.get(&reg).is_some_and(|t| t.contains_key(entry))
                || rows
                    .entry(reg)
                    .or_default()
                    .insert(entry.clone(), v.clone())
                    .is_some()
            {
                return Err(format!("重复登记：{entry}"));
            }
            Ok(Value::Null)
        }
        (Op::Block, items) => Ok(items.last().cloned().unwrap_or(Value::Null)),
        _ => Err(format!("未支持阶段操作：{} / {:?}", key(&decl.id), n.op)),
    }
}
pub fn freeze(linked: &mut Linked) -> Check<Tables> {
    let stages = graph(linked, Kind::Stage);
    let mut frozen = Tables::new();
    for d in linked.decls.values() {
        if d.kind == Kind::Registry {
            frozen.insert(key(&d.id), Names::new());
        }
        if matches!(d.kind, Kind::Entry | Kind::Generator)
            && !stages
                .iter()
                .any(|(id, _)| Some(id) == d.stage.as_ref().map(key).as_ref())
        {
            return Err("生成器阶段不存在".into());
        }
    }
    let mut history = vec![];
    for stage in topo(&stages, &BTreeSet::new())? {
        let generators: Vec<_> = linked
            .order
            .iter()
            .filter(|id| {
                let d = &linked.decls[*id];
                matches!(d.kind, Kind::Entry | Kind::Generator)
                    && d.stage.as_ref().map(key).as_ref() == Some(&stage)
            })
            .map(|id| (id.clone(), linked.decls[id].after.iter().map(key).collect()))
            .collect();
        let prior = ancestors(&stages, &stage);
        let mut batch = vec![];
        for id in topo(&generators, &BTreeSet::new())? {
            let pred = ancestors(&generators, &id);
            let mut visible = Tables::new();
            for (source, rows) in history
                .iter()
                .filter(|(s, _)| prior.contains(s))
                .chain(batch.iter().filter(|(g, _)| pred.contains(g)))
            {
                let _: &String = source;
                for (reg, items) in rows as &Tables {
                    visible
                        .entry(reg.clone())
                        .or_default()
                        .extend(items.clone());
                }
            }
            let d = &linked.decls[&id];
            let body = d.body.as_ref().ok_or("生成器没有函数体")?;
            let mut rows = Tables::new();
            let mut bodies = vec![body];
            for patch in linked
                .patches
                .iter()
                .rev()
                .filter(|patch| key(&patch.target.decl) == id)
            {
                if patch.target.key != "$entry" {
                    return Err("未支持阶段节点内通知".into());
                }
                let advice = patch.body.as_ref().ok_or("阶段通知缺体")?;
                match patch.advice {
                    Advice::Replace => bodies = vec![advice],
                    Advice::Before => bodies.insert(0, advice),
                    Advice::After => bodies.push(advice),
                    _ => return Err("未支持阶段下层窗口或映射".into()),
                }
            }
            for body in bodies {
                evaluate(
                    linked,
                    d,
                    body,
                    &body.root,
                    &visible,
                    &mut rows,
                    &mut BTreeSet::new(),
                )?;
            }
            batch.push((id, rows));
        }
        let mut next = frozen.clone();
        for (_, rows) in &batch {
            for (reg, items) in rows {
                for (k, v) in items {
                    if next
                        .get_mut(reg)
                        .ok_or("未知注册表")?
                        .insert(k.clone(), v.clone())
                        .is_some()
                    {
                        return Err(format!("阶段冻结重名：{reg}/{k}"));
                    }
                }
            }
        }
        for (reg, items) in &next {
            if items != &frozen[reg] {
                linked.changes.push(Change {
                    key: Fact::Registry(reg.clone()),
                    before: json!(frozen[reg]).to_string(),
                    after: json!(items).to_string(),
                    patch: stage.clone(),
                })
            }
        }
        frozen = next;
        history.extend(batch.into_iter().map(|(_, rows)| (stage.clone(), rows)));
    }
    Ok(frozen)
}
