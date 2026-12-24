use crate::link::*;
use faux::core::*;
use faux_exec::abi::{Change, Fact, Names};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub type Tables = Names<Rows>;

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct Rows(Vec<(String, Value)>);
impl Rows {
    pub fn iter(&self) -> impl Iterator<Item = (&String, &Value)> {
        self.0.iter().map(|(name, value)| (name, value))
    }
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value)
    }
    fn insert(&mut self, name: String, value: Value) -> Option<Value> {
        if let Some((_, previous)) = self.0.iter_mut().find(|(key, _)| *key == name) {
            return Some(std::mem::replace(previous, value));
        }
        self.0.push((name, value));
        None
    }
}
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
#[derive(Clone)]
enum Slot {
    Data(usize),
    Cursor(Vec<(String, Value)>),
}
#[derive(Default)]
struct Locals {
    slots: Names<Slot>,
    values: Vec<Value>,
    continuing: bool,
}
impl Locals {
    fn data(&mut self, value: Value) -> Slot {
        let index = self.values.len();
        self.values.push(value);
        Slot::Data(index)
    }
    fn position(&self, nodes: &[Node], id: &str) -> Check<(usize, Vec<String>)> {
        let node = node(nodes, id)?;
        match &node.op {
            Op::LocalPos { slot } => match self.slots.get(slot) {
                Some(Slot::Data(index)) => Ok((*index, vec![])),
                _ => Err("阶段局部位置不存在".into()),
            },
            Op::Field { name } => {
                let (index, mut path) =
                    self.position(nodes, &node.edges.first().ok_or("阶段字段缺位置")?.child)?;
                path.push(name.clone());
                Ok((index, path))
            }
            _ => Err("未支持阶段位置投影".into()),
        }
    }
}
type StageAction<'a> = dyn Fn(&mut Tables, &mut Locals) -> Check<Value> + 'a;

fn layered(linked: &Linked, decl: &Decl, tables: &Tables, layers: &[&Patch],
    rows: &mut Tables, locals: &mut Locals, original: &StageAction<'_>) -> Check<Value> {
    if layers.is_empty() { return original(rows, locals); }
    let Some(index) = layers.iter().position(|patch| patch.body.is_some()) else {
        let (delta, scale, floor, cap) = crate::lower::adjustments(layers)?;
        let number = crate::lower::number(&layers[0].api.result).ok_or("阶段调整需要数值")?;
        return adjust_literal(number, &original(rows, locals)?, &delta, &scale, floor, cap)
            .map_err(|fault| format!("阶段调整失败：{fault:?}"));
    };
    let patch = layers[index];
    let tail = layers[..index].iter().chain(&layers[index+1..]).copied().collect::<Vec<_>>();
    let body = patch.body.as_ref().unwrap();
    let host = locals.slots.clone();
    let downstream = |rows: &mut Tables, locals: &mut Locals| {
        let scope = std::mem::replace(&mut locals.slots, host.clone());
        let result = layered(linked, decl, tables, &tail, rows, locals, original);
        locals.slots = scope;
        result
    };
    let advice = |rows: &mut Tables, locals: &mut Locals, result: Option<&Value>| {
        let scope = host.iter().map(|(name, slot)| (format!("host.{name}"), slot.clone())).collect();
        let prior = std::mem::replace(&mut locals.slots, scope);
        if let Some(value) = result {
            let slot = locals.data(value.clone());
            locals.slots.insert("$result".into(), slot);
        }
        let value = evaluate(linked, decl, body, &body.root, tables, rows, &mut BTreeSet::new(), locals, Some(&downstream));
        locals.slots = prior;
        value
    };
    match patch.advice {
        Advice::Around | Advice::Replace => advice(rows, locals, None),
        Advice::Before => { advice(rows, locals, None)?; downstream(rows, locals) }
        Advice::After | Advice::Map => {
            let value = downstream(rows, locals)?;
            let mapped = advice(rows, locals, Some(&value))?;
            Ok(if patch.advice == Advice::Map { mapped } else { value })
        }
        _ => Err("阶段节点通知种类不符".into()),
    }
}
fn evaluate(
    linked: &Linked,
    decl: &Decl,
    body: &Body,
    id: &str,
    tables: &Tables,
    rows: &mut Tables,
    path: &mut BTreeSet<String>,
    locals: &mut Locals,
    next: Option<&StageAction<'_>>,
) -> Check<Value> {
    if !path.insert(id.into()) {
        return Err("阶段节点树有环".into());
    }
    let layers: Vec<_> = linked.patches.iter().filter(|patch| patch.target.decl == decl.id
        && patch.target.key == id && decl.body.as_ref().is_some_and(|source| std::ptr::eq(source, body))).collect();
    let result = if layers.is_empty() {
        evaluate_node(linked, decl, body, id, tables, rows, path, locals, next)
    } else {
        layered(linked, decl, tables, &layers, rows, locals, &|rows, locals|
            evaluate_node(linked, decl, body, id, tables, rows, &mut path.clone(), locals, next))
    };
    path.remove(id);
    result
}
fn evaluate_node(
    linked: &Linked,
    decl: &Decl,
    body: &Body,
    id: &str,
    tables: &Tables,
    rows: &mut Tables,
    path: &mut BTreeSet<String>,
    locals: &mut Locals,
    next: Option<&StageAction<'_>>,
) -> Check<Value> {
    let n = node(&body.nodes, id)?;
    if let Op::Next { replace } = &n.op {
        if !replace.is_empty() || !n.edges.is_empty() { return Err("阶段下层入口没有参数".into()); }
        return next.ok_or("阶段下层入口不存在")?(rows, locals);
    }
    let child = |index: usize| {
        n.edges
            .get(index)
            .map(|edge| edge.child.as_str())
            .ok_or("阶段节点缺子项")
    };
    let mut eval =
        |id, locals: &mut Locals| evaluate(linked, decl, body, id, tables, rows, path, locals, next);
    match &n.op {
        Op::Bind { slot } | Op::Alias { slot } => {
            let init = node(&body.nodes, child(0)?)?;
            let val = if let Op::OpenCursor {
                source: CursorSource::Registry { id },
            } = &init.op
            {
                Slot::Cursor(
                    tables
                        .get(&key(id))
                        .into_iter()
                        .flat_map(|rows| rows.iter().map(|(id, value)| (id.clone(), value.clone())))
                        .collect(),
                )
            } else if matches!(n.op, Op::Alias { .. }) {
                let (index, fields) = locals.position(&body.nodes, &init.key)?;
                if !fields.is_empty() {
                    return Err("未支持阶段字段别名".into());
                }
                Slot::Data(index)
            } else {
                let value = eval(&init.key, locals)?;
                locals.data(value)
            };
            let prior = locals.slots.insert(slot.key.clone(), val);
            let result = eval(child(1)?, locals);
            locals.slots.remove(&slot.key);
            if let Some(prior) = prior {
                locals.slots.insert(slot.key.clone(), prior);
            }
            return result;
        }
        Op::Loop => {
            let advance = node(&body.nodes, child(0)?)?;
            let Op::AdvanceRow { pattern, .. } = &advance.op else {
                return Err("未支持阶段非注册表循环".into());
            };
            let [source, each, end] = advance.edges.as_slice() else {
                return Err("阶段取行子项不符".into());
            };
            if !matches!(node(&body.nodes, &end.child)?.op, Op::Brk { depth: 0 }) {
                return Err("未支持阶段取行结束分支".into());
            }
            let Op::Local { slot } = &node(&body.nodes, &source.child)?.op else {
                return Err("阶段游标不是局部槽".into());
            };
            let Some(Slot::Cursor(entries)) = locals.slots.get(slot).cloned() else {
                return Err("阶段游标不存在".into());
            };
            fn bind(pattern: &Pattern, value: Value, locals: &mut Locals) -> Check<bool> {
                match pattern {
                    Pattern::Any => (),
                    Pattern::Bind { slot } => {
                        let value = locals.data(value);
                        locals.slots.insert(slot.clone(), value);
                    }
                    Pattern::Tuple { items } => {
                        let values = value
                            .as_array()
                            .filter(|values| values.len() == items.len())
                            .ok_or("阶段行模式宽度不符")?;
                        for (pattern, value) in items.iter().zip(values) {
                            if !bind(pattern, value.clone(), locals)? { return Ok(false); }
                        }
                    }
                    Pattern::Literal { value: expected } => return Ok(expected == &value),
                    Pattern::Tag { name, payload } => {
                        if value.get("tag").and_then(Value::as_str) != Some(name) { return Ok(false); }
                        let args = value.get("args").and_then(Value::as_array).filter(|args| args.len() == payload.len()).ok_or("阶段变体负载宽度不符")?;
                        for (pattern, item) in payload.iter().zip(args) {
                            if !bind(pattern, item.clone(), locals)? { return Ok(false); }
                        }
                    }
                }
                Ok(true)
            }
            for (entry, value) in entries {
                let saved = locals.slots.clone();
                let size = locals.values.len();
                if bind(pattern, json!([entry, value]), locals)? { eval(&each.child, locals)?; }
                locals.slots = saved;
                locals.values.truncate(size);
                locals.continuing = false;
            }
            return Ok(Value::Null);
        }
        Op::Branch => {
            let test = eval(child(0)?, locals)?
                .as_bool()
                .ok_or("阶段条件不是布尔值")?;
            return eval(child(if test { 1 } else { 2 })?, locals);
        }
        Op::Cont { depth: 0 } => {
            locals.continuing = true;
            return Ok(Value::Null);
        }
        Op::Store => {
            let (index, fields) = locals.position(&body.nodes, child(0)?)?;
            let value = eval(child(1)?, locals)?;
            let mut target = &mut locals.values[index];
            for key in fields {
                target = target.get_mut(key).ok_or("阶段字段不存在")?;
            }
            *target = value;
            return Ok(Value::Null);
        }
        Op::Load => {
            let (index, fields) = locals.position(&body.nodes, child(0)?)?;
            let mut value = &locals.values[index];
            for key in fields {
                value = value.get(key).ok_or("阶段字段不存在")?;
            }
            return Ok(value.clone());
        }
        Op::Local { slot } => {
            let Some(Slot::Data(index)) = locals.slots.get(slot) else {
                return Err("阶段值槽不存在".into());
            };
            return Ok(locals.values[*index].clone());
        }
        _ => (),
    }
    let mut values = vec![];
    for edge in &n.edges {
        values.push(eval(&edge.child, locals)?);
        if locals.continuing {
            return Ok(Value::Null);
        }
    }
    match (&n.op, values.as_slice()) {
        (Op::Lit { v }, []) => Ok(v.clone()),
        (Op::EntryId { key, .. }, []) => Ok(json!(key)),
        (Op::MakeFn { target }, []) => Ok(json!({"target":target.function_target(&[]),"captures":{}})),
        (Op::EntryName, [Value::String(name)]) => Ok(json!(name)),
        (Op::Binary { name }, [Value::String(left), Value::String(right)]) if name == "add" => {
            Ok(json!(format!("{left}{right}")))
        }
        (Op::Binary { name }, [left, right]) if name == "eq" => Ok(json!(left == right)),
        (Op::Binary { name }, [left, right]) if matches!(name.as_str(), "add" | "mul" | "le") => {
            let int = |value: &Value| {
                value
                    .as_i64()
                    .and_then(|val| i32::try_from(val).ok())
                    .ok_or("阶段加法需要 i32")
            };
            let (left, right) = (int(left)?, int(right)?);
            Ok(match name.as_str() {
                "add" => json!(left.checked_add(right).ok_or("阶段加法溢出")?),
                "mul" => json!(left.checked_mul(right).ok_or("阶段乘法溢出")?),
                _ => json!(left <= right),
            })
        }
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
        (Op::Construct { form, names }, args) if form == "variant" && names.len() == 1 => {
            Ok(json!({"tag": names[0], "args":args}))
        }
        (Op::Construct { form, .. }, args) if matches!(form.as_str(), "tuple" | "array") => {
            Ok(json!(args))
        }
        (Op::Construct { form, .. }, []) if form == "none" => Ok(Value::Null),
        (Op::Lift, [value]) => Ok(json!({"some":value})),
        (Op::RegistryGet { id }, [Value::String(k)]) => tables
            .get(&key(id))
            .and_then(|t| t.get(k))
            .cloned()
            .ok_or_else(|| format!("阶段不可见条目：{k}")),
        (Op::Register { registry, .. }, [_])
        | (Op::RegisterValue { registry }, [Value::String(_), _]) => {
            let (entry, value, result) = match (&n.op, values.as_slice()) {
                (Op::Register { key, .. }, [value]) => (key, value, Value::Null),
                (_, [Value::String(entry), value]) => (entry, value, json!(entry)),
                _ => unreachable!(),
            };
            let reg = key(registry);
            if linked
                .decls
                .get(&reg)
                .is_none_or(|d| d.kind != Kind::Registry)
            {
                return Err("登记目标不是注册表".into());
            }
            if tables.get(&reg).is_some_and(|t| t.get(entry).is_some())
                || rows
                    .entry(reg)
                    .or_default()
                    .insert(entry.clone(), value.clone())
                    .is_some()
            {
                return Err(format!("重复登记：{entry}"));
            }
            Ok(result)
        }
        (Op::Block | Op::Mark { .. }, items) => Ok(items.last().cloned().unwrap_or(Value::Null)),
        _ => Err(format!("未支持阶段操作：{} / {:?}", key(&decl.id), n.op)),
    }
}
use faux_exec::number::{Number, Coefficient};
fn adjust_literal(number: Number, original: &Value, delta: &Coefficient, scale: &Coefficient,
    floor: Option<Coefficient>, cap: Option<Coefficient>) -> faux_exec::model::Outcome<Value> {
    let input = number.from_literal(original).ok_or(faux_exec::model::Fault::Overflow)?;
    let raw = number.adjust_integer(&input, delta, scale, floor, cap)?;
    Ok(match number {
        Number::Fix => faux_exec::exact::Exact::fixed_literal(raw.as_i64().unwrap()).parse().unwrap(),
        Number::F32 | Number::F64 => json!({"bits":raw}),
        Number::Integer { .. } => raw,
    })
}
pub(crate) fn compose_constants(linked: &mut Linked) -> Check<()> {
    for decl in linked.decls.values_mut().filter(|decl| matches!(decl.kind, Kind::Constant | Kind::Resource)) {
        let patches = linked.patches.iter().filter(|patch| patch.target.decl == decl.id).collect::<Vec<_>>();
        if patches.is_empty() { continue; }
        let number = crate::lower::number(&decl.api.result).ok_or("常量调整需要数值")?;
        let initial = decl.initial.as_mut().ok_or("常量缺初值")?;
        let evaluate = |group: &[&Patch]| {
            let (delta, scale, floor, cap) = crate::lower::adjustments(group)?;
            Ok::<_, String>(adjust_literal(number, &initial.value, &delta, &scale, floor, cap))
        };
        let next = match evaluate(&patches)? {
            Ok(value) => value,
            Err(fault) => {
                let mut cause = patches.len() - 1;
                while cause > 0 && evaluate(&patches[..cause])?.is_err() { cause -= 1; }
                return Err(format!("常量 {} 调整越界，补丁 {}：{fault:?}", key(&decl.id), key(&patches[cause].id)));
            }
        };
        if next != initial.value {
            linked.changes.push(Change {
                key: Fact::Constant(key(&decl.id)),
                before: initial.value.to_string(),
                after: next.to_string(),
                patch: patches.iter().map(|patch| key(&patch.id)).collect::<Vec<_>>().join(","),
            });
            initial.value = next;
        }
    }
    Ok(())
}
pub fn freeze(linked: &mut Linked) -> Check<Tables> {
    let stages = graph(linked, Kind::Stage);
    let mut frozen = Tables::new();
    for d in linked.decls.values() {
        if d.kind == Kind::Registry {
            frozen.insert(key(&d.id), Rows::default());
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
                    let target = visible.entry(reg.clone()).or_default();
                    for (name, value) in items.iter() {
                        target.insert(name.clone(), value.clone());
                    }
                }
            }
            let d = &linked.decls[&id];
            let body = d.body.as_ref().ok_or("生成器没有函数体")?;
            let mut rows = Tables::new();
            let layers: Vec<_> = linked.patches.iter().filter(|patch|
                patch.target.decl == d.id && patch.target.key == "$entry").collect();
            layered(linked, d, &visible, &layers, &mut rows, &mut Locals::default(), &|rows, locals|
                evaluate(linked, d, body, &body.root, &visible, rows, &mut BTreeSet::new(), locals, None))?;
            batch.push((id, rows));
        }
        let mut next = frozen.clone();
        for (_, rows) in &batch {
            for (reg, items) in rows {
                for (k, v) in items.iter() {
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
                // 归因到本阶段里给这张表写了条目的生成器，而不是阶段本身：模组的生成器
                // 可以挂在本体的阶段里。
                let sources = batch
                    .iter()
                    .filter(|(_, rows)| rows.get(reg).is_some_and(|rows| rows.iter().next().is_some()))
                    .map(|(id, _)| id.clone())
                    .collect::<Vec<_>>();
                linked.changes.push(Change {
                    key: Fact::Registry(reg.clone()),
                    before: json!(frozen[reg]).to_string(),
                    after: json!(items).to_string(),
                    patch: sources.join(","),
                })
            }
        }
        frozen = next;
        history.extend(batch.into_iter().map(|(_, rows)| (stage.clone(), rows)));
    }
    Ok(frozen)
}
