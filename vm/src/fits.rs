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
    Map(Id),
    RegistryMap(Id, Id),
    /// 分支按名字排序。
    Sum(Box<[(String, Id)]>),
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
                Layout::SaveTicket | Layout::Snapshot => Shape::Never,
                Layout::RegistryId(entries) => {
                    let mut entries = entries.clone();
                    entries.sort();
                    Shape::Registry(entries.into())
                }
                Layout::Array(item) => Shape::Array(id(item), None),
                Layout::FixedArray(item, len) => Shape::Array(id(item), Some(*len)),
                Layout::Record(fields) => Shape::Record(members(fields.iter().collect())),
                Layout::Map(item) => Shape::Map(id(item)),
                Layout::RegistryMap(key, item) => Shape::RegistryMap(id(key), id(item)),
                Layout::Sum(cases) => Shape::Sum(members(cases.iter().collect())),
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
            self.shape(&event.value, id)
        })
    }

    pub fn value(&self, value: &Value, layout: &String) -> bool {
        self.names.binary_search(layout).is_ok_and(|id| self.shape(value, id as Id))
    }

    fn shape(&self, value: &Value, id: Id) -> bool {
        match &self.shapes[id as usize] {
            Shape::I32 => value.as_i64().is_some_and(|number| i32::try_from(number).is_ok()),
            Shape::I64 => value.as_i64().is_some(),
            Shape::Entity => value.as_u64().is_some(),
            Shape::Number(number) => number.fits(value),
            Shape::Text => value.is_string(),
            Shape::Bool => value.is_boolean(),
            Shape::Never => false,
            Shape::Registry(entries) => value.as_str().is_some_and(|key| member(entries, key)),
            Shape::Array(item, len) => value.as_array().is_some_and(|rows| {
                len.is_none_or(|len| len == rows.len()) && rows.iter().all(|row| self.shape(row, *item))
            }),
            Shape::Record(fields) => value.as_object().is_some_and(|row| {
                // 对象的键通常也按名字排，逐个对上就不必查找。
                row.len() == fields.len()
                    && row.iter().zip(fields).all(|((key, cell), (name, ty))| {
                        let cell = if key == name { Some(cell) } else { row.get(name) };
                        cell.is_some_and(|cell| self.shape(cell, *ty))
                    })
            }),
            Shape::Map(item) => value.as_object().is_some_and(|rows| {
                rows.iter().all(|(key, row)| {
                    key.parse::<i32>().is_ok_and(|number| number.to_string() == *key) && self.shape(row, *item)
                })
            }),
            Shape::RegistryMap(key, item) => value.as_object().is_some_and(|rows| {
                matches!(&self.shapes[*key as usize], Shape::Registry(entries)
                    if rows.iter().all(|(key, row)| member(entries, key) && self.shape(row, *item)))
            }),
            Shape::Sum(cases) => value.as_object().is_some_and(|row| {
                row.len() == 1
                    && row.iter().all(|(key, cell)| {
                        cases
                            .binary_search_by(|(name, _)| name.as_str().cmp(key))
                            .is_ok_and(|at| self.shape(cell, cases[at].1))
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
            "map": {"Map": "bool"}, "table": {"RegistryMap": ["kind", "i64"]},
            "sum": {"Sum": {"hit": "pair", "miss": "text"}}, "broken": {"Array": "gone"}
        }))
        .unwrap();
        let fits = Fits::new(&layouts);
        let pair = json!({"b": 1, "a": "dirt"});
        let values = [
            json!(1), json!(-1), json!(3_000_000_000u64), json!(true), json!("dirt"), json!("lava"), json!(null), json!([]),
            pair.clone(), json!({"a": "lava", "b": 1}), json!({"a": "dirt"}), json!({"a": "dirt", "b": 1, "c": 2}),
            json!([pair]), json!([1, 2]), json!([1, 2, 3]), json!({"1": true}), json!({"01": true}), json!({"dirt": 5}),
            json!({"hit": pair}), json!({"miss": "x"}), json!({"none": "x"}), json!({"hit": pair, "miss": "x"}),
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
