use faux_exec::{abi::*, key::{self, Keys}};
use serde_json::{Value, json};

fn layouts() -> (Names<Layout>, Names<Vec<Id>>) {
    let layouts = serde_json::from_value(json!({
        "i32": "I32", "i64": "I64", "bool": "Bool", "text": "Text", "entity": "Entity", "unit": {"Record": {}},
        "u8": {"Number": {"Integer": {"bits": 8, "signed": false, "overflow": "Check"}}},
        "u64": {"Number": {"Integer": {"bits": 64, "signed": false, "overflow": "Check"}}},
        "fix": {"Number": "Fix"}, "f32": {"Number": "F32"}, "f64": {"Number": "F64"},
        "item": {"RegistryId": ["zinc", "apple"]},
        "pair": {"Record": {"0": "text", "1": "i32"}},
        "opt": {"Sum": {"none": "unit", "some": "i32"}},
        "enum": {"Sum": {"zeta": "unit", "alpha": "text"}},
        "list": {"Array": "text"}, "grid": {"FixedArray": ["i32", 2]},
        "old": {"Map": "i32"}, "stock": {"RegistryMap": ["item", "i32"]}, "map": {"Map": ["text", "i32"]},
        "deep": {"Record": {"a": "list", "b": "opt", "c": "map"}},
        "ticket": "SaveTicket", "bad": {"Array": "ticket"}, "loop": {"Array": "loop"}
    })).unwrap();
    (layouts, Names::from([("enum".into(), vec!["zeta".into(), "alpha".into()])]))
}

/// 每种键按语言规定的次序列出。
fn ascending() -> Vec<(&'static str, Vec<Value>)> {
    let f32 = |value: f32| json!(value.to_bits());
    let f64 = |value: f64| json!(value.to_bits());
    vec![
        ("i32", vec![json!(i32::MIN), json!(-2), json!(-1), json!(0), json!(9), json!(10), json!(i32::MAX)]),
        ("i64", vec![json!(i64::MIN), json!(-1), json!(0), json!(i64::MAX)]),
        ("u8", vec![json!(0), json!(9), json!(10), json!(255)]),
        ("u64", vec![json!(0), json!(1), json!(1u64 << 63), json!(u64::MAX)]),
        ("fix", vec![json!(-1i64 << 32), json!(-1), json!(0), json!(1i64 << 40)]),
        ("f32", vec![f32(f32::NEG_INFINITY), f32(-1.5), f32(-0.0), f32(0.0), f32(1e-40), f32(2.0), f32(f32::INFINITY), f32(f32::NAN)]),
        ("f64", vec![f64(-f64::NAN), f64(-1.5), f64(-0.0), f64(0.0), f64(2.0), f64(f64::NAN)]),
        ("bool", vec![json!(false), json!(true)]),
        ("entity", vec![json!(1), json!(2), json!(300)]),
        ("text", vec![json!(""), json!("\0"), json!("\0a"), json!("\u{1}"), json!("a"), json!("a\0"), json!("a\0b"), json!("a\u{1}"), json!("ab"), json!("b"), json!("é"), json!("键")]),
        ("item", vec![json!("zinc"), json!("apple")]),
        ("pair", vec![json!({"0": "", "1": 5}), json!({"0": "a", "1": -1}), json!({"0": "a", "1": 1}), json!({"0": "ab", "1": -9})]),
        ("opt", vec![json!({"none": {}}), json!({"some": -1}), json!({"some": 1})]),
        ("enum", vec![json!({"zeta": {}}), json!({"alpha": ""}), json!({"alpha": "b"})]),
        ("list", vec![json!([]), json!([""]), json!(["", "a"]), json!(["a"]), json!(["a", "a"]), json!(["ab"])]),
        ("grid", vec![json!([-1, 5]), json!([0, 0]), json!([0, 1])]),
        ("map", vec![json!({}), json!({"a": 1}), json!({"a": 1, "b": 0}), json!({"a": 2}), json!({"b": 0})]),
        ("deep", vec![
            json!({"a": [], "b": {"none": {}}, "c": {"q": 1}}), json!({"a": [], "b": {"some": 0}, "c": {}}),
            json!({"a": ["x"], "b": {"none": {}}, "c": {}}),
        ]),
    ]
}

#[test]
fn encoding_keeps_order_and_can_be_undone() {
    let (layouts, order) = layouts();
    let keys = Keys::new(&layouts, &order);
    for (ty, values) in ascending() {
        let codes: Vec<_> = values.iter().map(|value| keys.encode(ty, value)).collect();
        for (index, pair) in codes.windows(2).enumerate() {
            assert!(pair[0] < pair[1], "{ty}：{} 应排在 {} 前面", values[index], values[index + 1]);
        }
        for (value, code) in values.iter().zip(&codes) {
            assert_eq!(keys.decode(ty, code).as_ref(), Some(value));
            assert_eq!(keys.parse(ty, &key::name(value)).as_ref(), Some(value));
            assert_eq!(keys.decode(ty, &code[..code.len() - 1]), None);
        }
    }
}

#[test]
fn names_are_canonical() {
    let (layouts, order) = layouts();
    let keys = Keys::new(&layouts, &order);
    assert_eq!(keys.parse("i32", "05"), None);
    assert_eq!(keys.parse("i32", "3000000000"), None);
    assert_eq!(keys.parse("item", "iron"), None);
    assert_eq!(keys.parse("opt", "{ \"some\":1}"), None);
    assert_eq!(key::name(&json!("a b")), "a b");
    assert_eq!(key::name(&json!(-3)), "-3");
}

#[test]
fn only_plain_data_can_be_a_key() {
    let (layouts, order) = layouts();
    let keys = Keys::new(&layouts, &order);
    for ty in ["i32", "deep", "stock", "loop"] { assert!(keys.sortable(ty), "{ty}"); }
    for ty in ["ticket", "bad", "nowhere"] { assert!(!keys.sortable(ty), "{ty}"); }
}

#[test]
fn older_table_layouts_still_read() {
    let (layouts, _) = layouts();
    assert_eq!(layouts["old"], Layout::Map("i32".into(), "i32".into()));
    assert_eq!(layouts["stock"], Layout::Map("item".into(), "i32".into()));
}
