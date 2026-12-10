use faux_exec::{ir::Config, model::{Fault, Place, Projection, Root, World}};
use serde_json::json;

fn config() -> Config {
    serde_json::from_value(json!({
        "session": "write-layout",
        "entry": "main",
        "layouts": {
            "Ints": {"Array": "i32"},
            "Table": {"Map": "Ints"},
            "Stock": {"RegistryMap": ["Kind", "Ints"]},
            "Pair": {"Record": {"left": "Ints", "right": "i32"}},
            "Choice": {"Sum": {"nums": "Ints", "one": "i32"}},
            "BadChoice": {"Sum": {"nums": "i32", "one": "i32"}},
            "Kind": {"RegistryId": ["iron"]},
            "i32": "I32",
            "unit": {"Record": {}}
        },
        "resources": {
            "nums": ["Ints", [10]],
            "table": ["Table", {"1": [20]}],
            "stock": ["Stock", {"iron": [30]}],
            "pair": ["Pair", {"left": [1], "right": 2}],
            "choice": ["Choice", {"nums": [3]}]
        },
        "components": {},
        "installed": [],
        "before_resume": null,
        "budget": 0,
        "fuel": 0
    })).unwrap()
}

fn place(root: &str) -> Place {
    Place { root: Root::Resource(root.into()), path: vec![] }
}

#[test]
fn write_rejects_array_to_scalar_without_changing_world() {
    let cfg = config();
    let mut world = World::new(&cfg);
    let before = world.clone();
    let site = place("nums");
    assert_eq!(world.write(&site, "i32", &json!(42), &cfg), Err(Fault::InvalidLocation));
    assert_eq!(world, before);
}

#[test]
fn put_rejects_array_value_to_scalar_without_changing_world() {
    let cfg = config();
    let mut world = World::new(&cfg);
    let before = world.clone();
    let site = place("table");
    assert_eq!(world.put(&site, 1, "i32", &json!(42), &cfg), Err(Fault::InvalidLocation));
    assert_eq!(world, before);
}

#[test]
fn put_registry_rejects_array_value_to_scalar_without_changing_world() {
    let cfg = config();
    let mut world = World::new(&cfg);
    let before = world.clone();
    let site = place("stock");
    assert_eq!(world.put_registry_key(&site, "iron".into(), "i32", &json!(42), &cfg),
        Err(Fault::InvalidLocation));
    assert_eq!(world, before);
}

#[test]
fn write_rejects_record_member_layout_mismatch_without_changing_world() {
    let cfg = config();
    let mut world = World::new(&cfg);
    let before = world.clone();
    let site = world.project(place("pair"), Projection::Field("left".into())).unwrap();
    assert_eq!(world.write(&site, "i32", &json!(42), &cfg), Err(Fault::InvalidLocation));
    assert_eq!(world, before);
}

#[test]
fn write_rejects_sum_branch_payload_mismatch_without_changing_world() {
    let cfg = config();
    let mut world = World::new(&cfg);
    let before = world.clone();
    assert_eq!(world.write(&place("choice"), "BadChoice", &json!({"nums": 42}), &cfg),
        Err(Fault::InvalidLocation));
    assert_eq!(world, before);
}

#[test]
fn matching_writes_still_succeed() {
    let cfg = config();
    let mut world = World::new(&cfg);
    let root = place("nums");
    let site = world.project(root, Projection::Index(0)).unwrap();
    assert_eq!(world.write(&site, "i32", &json!(42), &cfg), Ok(()));
    assert_eq!(world.read(&site), Ok(json!(42)));
    assert_eq!(world.write(&site, "i32", &json!(43), &cfg), Ok(()));
    let root = place("table");
    assert_eq!(world.put(&root, 1, "Ints", &json!([44]), &cfg), Ok(()));
    let root = place("stock");
    assert_eq!(world.put_registry_key(&root, "iron".into(), "Ints", &json!([45]), &cfg), Ok(()));
    let root = place("pair");
    let site = world.project(root, Projection::Field("left".into())).unwrap();
    assert_eq!(world.write(&site, "Ints", &json!([46]), &cfg), Ok(()));
    assert_eq!(world.write(&place("choice"), "Choice", &json!({"one": 47}), &cfg), Ok(()));
    assert_eq!(world.read(&place("choice")), Ok(json!({"one": 47})));
}
