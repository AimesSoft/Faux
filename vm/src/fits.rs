//! 外壳值是否合布局。装载时把布局表连成按编号相互引用的形状，每帧核对输入时不再按名字查布局。

use faux_exec::{
    abi::{Layout, Names},
    number::Number,
    reference::Event,
};
use serde_json::Value;

type Id = u32;

enum Shape {
    I32,
    I64,
    Entity,
    Number(Number),
    Text,
    Bool,
    /// 条目名，已排序。
    Registry(Box<[String]>),
    Array(Id, Option<usize>),
    /// 成员按名字排序。
    Record(Box<[(String, Id)]>),
    UnitEnum(usize),
    /// 键和值。
    Map(Id, Id),
    /// 分支按名字排序，闭包环境分支还要核对捕获记录数。
    Sum(Box<[(String, Id, bool)]>),
    Snapshot,
    /// 外壳不能构造的值，或会话里没有的布局。
    Never,
}

pub(crate) struct Fits {
    /// 布局名，已排序；下标即编号。
    names: Box<[String]>,
    shapes: Box<[Shape]>,
}

impl Fits {
    pub fn new(layouts: &Names<Layout>) -> Self {
        let names: Box<[String]> = layouts.keys().cloned().collect();
        // 不存在的布局指到末尾多出的一项。
        let id = |name: &String| names.binary_search(name).unwrap_or(names.len()) as Id;
        let members = |items: Vec<(&String, &String)>| {
            let mut items: Vec<_> = items.into_iter().map(|(name, ty)| (name.clone(), id(ty))).collect();
            items.sort();
            items.into_boxed_slice()
        };
        let shapes = layouts
            .values()
            .map(|layout| match layout {
                Layout::I32 => Shape::I32,
                Layout::I64 => Shape::I64,
                Layout::Entity => Shape::Entity,
                Layout::Number(number) => Shape::Number(*number),
                Layout::Text => Shape::Text,
                Layout::Bool => Shape::Bool,
                Layout::SaveTicket => Shape::Never,
                Layout::Snapshot => Shape::Snapshot,
                Layout::RegistryId(entries) => {
                    let mut entries = entries.clone();
                    entries.sort();
                    Shape::Registry(entries.into())
                }
                Layout::Array(item) => Shape::Array(id(item), None),
                Layout::FixedArray(item, len) => Shape::Array(id(item), Some(*len)),
                Layout::Record(fields) => match fields.variants() {
                    Some(variants) => Shape::UnitEnum(variants.len()),
                    None => Shape::Record(members(fields.iter().collect())),
                },
                Layout::Map(key, item) => Shape::Map(id(key), id(item)),
                Layout::Sum(cases) => Shape::Sum(cases.iter().map(|(name, ty)| {
                    let environment = faux_exec::abi::closure_environment(layouts, ty).is_some();
                    (name.clone(), id(ty), environment)
                }).collect()),
            })
            .chain([Shape::Never])
            .collect();
        Self { names, shapes }
    }

    /// 一批事件都合各自的布局；同布局的事件通常相邻，名字只查一次。
    pub fn events(&self, events: &[Event]) -> bool {
        let mut last: Option<(&String, Id)> = None;
        events.iter().all(|event| {
            let id = match last {
                Some((name, id)) if *name == event.layout => id,
                _ => {
                    let Ok(id) = self.names.binary_search(&event.layout) else { return false };
                    last = Some((&event.layout, id as Id));
                    id as Id
                }
            };
            self.shape(&event.value, id, 0)
        })
    }

    pub fn value(&self, value: &Value, layout: &str) -> bool {
        self.internal(value, layout, 0)
    }

    // 同步调用可以携带本次执行已签发的快照，含记录和变体中的快照。
    // 外壳输入、事件和排队实参不带快照表，任何编号都不成立。
    pub fn internal(&self, value: &Value, layout: &str, snapshots: usize) -> bool {
        self.names.binary_search_by(|name| name.as_str().cmp(layout))
            .is_ok_and(|id| self.shape(value, id as Id, snapshots))
    }

    /// 表键的名字，见 [`faux_exec::key::name`]。
    fn key(&self, name: &str, id: Id) -> bool {
        match &self.shapes[id as usize] {
            Shape::Registry(entries) => member(entries, name),
            Shape::Text => true,
            _ => serde_json::from_str(name).is_ok_and(|key: Value| self.shape(&key, id, 0) && faux_exec::key::name(&key) == name),
        }
    }

    fn shape(&self, value: &Value, id: Id, snapshots: usize) -> bool {
        match &self.shapes[id as usize] {
            Shape::I32 => value.as_i64().is_some_and(|number| i32::try_from(number).is_ok()),
            Shape::I64 => value.as_i64().is_some(),
            Shape::Entity => value.as_u64().is_some(),
            Shape::Number(number) => number.fits(value),
            Shape::Text => value.is_string(),
            Shape::Bool => value.is_boolean(),
            Shape::Snapshot => value.as_u64().is_some_and(|handle| handle < snapshots as u64),
            Shape::Never => false,
            Shape::Registry(entries) => value.as_str().is_some_and(|key| member(entries, key)),
            Shape::Array(item, len) => value.as_array().is_some_and(|rows| {
                len.is_none_or(|len| len == rows.len()) && rows.iter().all(|row| self.shape(row, *item, snapshots))
            }),
            Shape::UnitEnum(n) => value.as_object().is_some_and(|row| {
                row.len() == 1 && row.get("$tag").and_then(Value::as_u64).is_some_and(|tag| tag < *n as u64)
            }),
            Shape::Record(fields) => value.as_object().is_some_and(|row| {
                // 对象的键通常也按名字排，逐个对上就不必查找。
                row.len() == fields.len()
                    && row.iter().zip(fields).all(|((key, cell), (name, ty))| {
                        let cell = if key == name { Some(cell) } else { row.get(name) };
                        cell.is_some_and(|cell| self.shape(cell, *ty, snapshots))
                    })
            }),
            Shape::Map(key, item) => value.as_object().is_some_and(|rows| {
                rows.iter().all(|(name, row)| self.key(name, *key) && self.shape(row, *item, snapshots))
            }),
            Shape::Sum(cases) => value.as_object().is_some_and(|row| {
                row.len() == 1
                    && row.iter().all(|(key, cell)| {
                        cases
                            .binary_search_by(|(name, ..)| name.as_str().cmp(key))
                            .is_ok_and(|at| {
                                let (_, ty, environment) = cases[at];
                                (!environment || cell.as_array().is_some_and(|items| items.len() == 1))
                                    && self.shape(cell, ty, snapshots)
                            })
                    })
            }),
        }
    }
}

fn member(sorted: &[String], key: &str) -> bool {
    sorted.binary_search_by(|entry| entry.as_str().cmp(key)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 与参考执行器的核对逐项一致，包括键的次序不同、缺键、多键、未知分支与未知布局。
    #[test]
    fn agrees_with_the_reference_check() {
        let layouts: Names<Layout> = serde_json::from_value(json!({
            "i32": "I32", "i64": "I64", "bool": "Bool", "text": "Text", "who": "Entity", "ticket": "SaveTicket",
            "kind": {"RegistryId": ["stone", "dirt", "air"]},
            "pair": {"Record": {"b": "i32", "a": "kind"}},
            "list": {"Array": "pair"}, "two": {"FixedArray": ["i32", 2]},
            "map": {"Map": "bool"}, "named": {"Map": ["text", "bool"]}, "paired": {"Map": ["two", "i32"]}, "table": {"RegistryMap": ["kind", "i64"]},
            "sum": {"Sum": {"hit": "pair", "miss": "text"}}, "broken": {"Array": "gone"},
            "$fn:step": {"Sum":{"wrap":"$environment:wrap","base":"i32"}},
            "$environment:wrap": {"Array":"$captures:wrap"},
            "$captures:wrap": {"Record":{"next":"$fn:step"}},
            "grade": {"Record":{"$tag":["Base","Plus"]}}
        }))
        .unwrap();
        let fits = Fits::new(&layouts);
        let pair = json!({"b": 1, "a": "dirt"});
        let values = [
            json!(1), json!(-1), json!(3_000_000_000u64), json!(true), json!("dirt"), json!("lava"), json!(null), json!([]),
            pair.clone(), json!({"a": "lava", "b": 1}), json!({"a": "dirt"}), json!({"a": "dirt", "b": 1, "c": 2}),
            json!([pair]), json!([1, 2]), json!([1, 2, 3]), json!({"1": true}), json!({"01": true}), json!({"dirt": 5}),
            json!({"[1,2]": 5}), json!({"[1, 2]": 5}), json!({"[1]": 5}),
            json!({"hit": pair}), json!({"miss": "x"}), json!({"none": "x"}), json!({"hit": pair, "miss": "x"}),
            json!({"wrap":[]}), json!({"wrap":[{"next":{"base":2}}]}),
            json!({"wrap":[{"next":{"base":2}},{"next":{"base":3}}]}),
            json!({"$tag":-1}), json!({"$tag":0}), json!({"$tag":1}), json!({"$tag":2}),
        ];
        for layout in layouts.keys().cloned().chain(["gone".to_owned()]) {
            for value in &values {
                let expected = crate::verify::fits(value, &layout, &layouts);
                assert_eq!(fits.value(value, &layout), expected, "{layout} {value}");
                let event = Event { layout: layout.clone(), value: value.clone() };
                assert_eq!(fits.events(&[event.clone(), event]), expected, "{layout} {value}");
            }
        }
    }
}

#[cfg(test)]
#[test]
fn only_current_snapshots_cross_synchronous_boundaries_including_nested_values() {
    use serde_json::json;
    let layouts = serde_json::from_value(json!({
        "snap":"Snapshot", "row":{"Record":{"old":"snap"}},
        "item":{"Sum":{"captured":"row"}}, "list":{"Array":"item"},
        "group":{"Map":["text","list"]}, "text":"Text"
    })).unwrap();
    let fits = Fits::new(&layouts);
    let group = |id: Value| json!({"set":[{"captured":{"old":id}}]});
    for saved in [json!(0), json!(1)] {
        let value = group(saved);
        assert!(fits.internal(&value, "group", 2));
        assert!(!fits.value(&value, "group"));
        assert!(!fits.events(&[Event { layout:"group".into(), value }]));
    }
    for bad in [json!(2), json!(-1), json!("1"), json!(u64::MAX)] {
        assert!(!fits.internal(&group(bad), "group", 2));
    }
}
