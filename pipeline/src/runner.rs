//! 兼容运行器的系统顺序和输入。冻结注册表时已排好阶段顺序并检查环。
use crate::link::{Check, Linked, key, topo};
use crate::{Loaded, Script};
use faux::core::{Domain, Kind};
use faux_exec::{
    abi::{Layout, Names},
    number::Number,
    reference::Event,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn schedule(linked: &Linked, stages: Vec<String>) -> Check<(Vec<String>, Vec<String>)> {
    let mut groups = BTreeMap::new();
    for id in &linked.order {
        let decl = &linked.decls[id];
        if decl.kind == Kind::System {
            groups
                .entry(decl.stage.as_ref().map(key))
                .or_insert_with(Vec::new)
                .push((id.clone(), decl.after.iter().map(key).collect()));
        }
    }
    if groups.is_empty() {
        return Ok(Default::default());
    }

    // 组内保留声明先后，跨组的前驱必须在更早的阶段已经执行。
    let mut systems = vec![];
    let mut views = vec![];
    let mut done = BTreeSet::new();
    for stage in std::iter::once(None).chain(stages.into_iter().map(Some)) {
        let Some(group) = groups.remove(&stage) else {
            continue;
        };
        for id in topo(&group, &done)? {
            done.insert(id.clone());
            if linked.domains[&linked.decls[&id].id.pkg] == Domain::View {
                views.push(id);
            } else {
                systems.push(id);
            }
        }
    }
    if !groups.is_empty() {
        return Err("系统阶段缺失".into());
    }
    Ok((systems, views))
}

impl Loaded {
    /// 参考、全量原生和两种增量配置从同一份已装载程序解释宿主输入。
    pub fn script_inputs(&self, script: &Script) -> Check<Vec<Vec<Event>>> {
        script
            .inputs
            .iter()
            .map(|items| self.frame_inputs(items))
            .collect()
    }

    pub(super) fn frame_inputs(&self, items: &[Value]) -> Check<Vec<Event>> {
        let mut events = vec![];
        for item in items {
            let (Some(name), Some(data)) =
                (item.get("type").and_then(Value::as_str), item.get("data"))
            else {
                continue;
            };
            let candidates = self.linked.decls.iter().filter_map(|(id, decl)| {
                matches!(
                    decl.kind,
                    Kind::Record | Kind::UniqueRecord | Kind::Component | Kind::Variant
                )
                .then_some((decl.id.pkg.as_str(), decl.id.name.as_str(), id))
            });
            // 与旧脚本一样跳过不存在的类型和非法值。多个候选不能交给装载次序决定。
            if let Some(layout) = faux::run::resolve_input(name, candidates)?
                && let Some(value) = input_value(&self.program.config.layouts, layout, data)
            {
                events.push(Event {
                    layout: layout.clone(),
                    value,
                });
            }
        }
        Ok(events)
    }
}

/// 外壳按源码名写变体，也接受旧脚本的 tag、args 对。
fn variant(value: &Value) -> Option<(&str, &[Value])> {
    if let Some(tag) = value.as_str() {
        return Some((tag, &[]));
    }
    let fields = value.as_object()?;
    if fields.len() == 1 {
        let (tag, args) = fields.iter().next()?;
        if let Some(args) = args.as_array() {
            return Some((tag, args));
        }
        if tag == "tag" {
            return Some((args.as_str()?, &[]));
        }
    }
    (fields.len() == 2).then_some((
        fields.get("tag")?.as_str()?,
        fields.get("args")?.as_array()?,
    ))
}

/// 外部输入必须完整符合布局。装载初值的默认字段补全和闭包捕获重建不适用于消息。
fn input_value(layouts: &Names<Layout>, layout: &str, value: &Value) -> Option<Value> {
    if layout.starts_with("$fn:") {
        return None;
    }
    let shape = layouts.get(layout)?;
    let decode = |layout: &str, value| input_value(layouts, layout, value);
    Some(match shape {
        Layout::Record(fields) if fields.variants().is_some() => {
            let (tag, []) = variant(value)? else {
                return None;
            };
            let ordinal = fields.variants()?.iter().position(|name| name == tag)?;
            json!({"$tag":ordinal})
        }
        Layout::Record(fields) if layout.starts_with("tuple<") => {
            let items = value
                .as_array()
                .filter(|items| items.len() == fields.len())?;
            Value::Object(
                items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| {
                        let key = index.to_string();
                        let value = decode(fields.get(&key)?, item)?;
                        Some((key, value))
                    })
                    .collect::<Option<_>>()?,
            )
        }
        Layout::Record(fields) => {
            let record = value
                .as_object()
                .filter(|record| record.len() == fields.len())?;
            Value::Object(
                record
                    .iter()
                    .map(|(name, item)| Some((name.clone(), decode(fields.get(name)?, item)?)))
                    .collect::<Option<_>>()?,
            )
        }
        Layout::Array(item) | Layout::FixedArray(item, _) => {
            let items = value.as_array()?;
            if matches!(shape, Layout::FixedArray(_, size) if items.len() != *size) {
                return None;
            }
            Value::Array(
                items
                    .iter()
                    .map(|value| decode(item, value))
                    .collect::<Option<_>>()?,
            )
        }
        Layout::Sum(tags) if layout.starts_with("optional<") => {
            if value.is_null() {
                json!({"none":{}})
            } else {
                let ty = tags.get("some")?;
                let inner = decode(ty, value).or_else(|| {
                    let fields = value.as_object().filter(|fields| fields.len() == 1)?;
                    decode(ty, fields.get("some")?)
                })?;
                json!({"some":inner})
            }
        }
        Layout::Sum(tags) => {
            let (tag, args) = variant(value)?;
            let ty = tags.get(tag)?;
            let data = match args {
                [] if ty == "unit" => json!({}),
                _ if ty.starts_with("tuple<") => decode(ty, &Value::Array(args.to_vec()))?,
                [inner] => decode(ty, inner)?,
                _ => return None,
            };
            json!({tag:data})
        }
        Layout::Map(key_ty, item) => {
            let mut output = serde_json::Map::new();
            for row in value.as_array()? {
                let (key, data) = if layout.starts_with("set<") {
                    (row, json!({}))
                } else {
                    let [key, data] = row.as_array()?.as_slice() else {
                        return None;
                    };
                    (key, decode(item, data)?)
                };
                let key = decode(key_ty, key)?;
                if output.insert(faux_exec::key::name(&key), data).is_some() {
                    return None;
                }
            }
            Value::Object(output)
        }
        Layout::SaveTicket | Layout::Snapshot => return None,
        Layout::Bool | Layout::Text | Layout::Entity | Layout::RegistryId(_) => {
            faux_exec::check::fits(value, layout, layouts).then(|| value.clone())?
        }
        _ => Number::of(shape)?.from_literal(value)?,
    })
}
