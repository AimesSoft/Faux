use faux::SourceFile;
use faux_pipeline::{evolution::Migration, release::Release};
use serde_json::{Value, json};

const HOST: &str = "module inventory : sim
struct Item { cost:i32 = 2, key:i32 }
var saved:Item=Item{ key:1 }
fn fresh()->Item { Item{ key:2 } }
fn rate()->i32 { 4 }
enum Grade { Base, Plus(i32) }
fn show(g:Grade)->i32 { match g { Grade.Base => 0, Grade.Plus(n) => n } }
fn get(n:i32)->Grade { Grade.Plus(n) }
fn sample(n:i32)->i32 { show(get(n)) }";
const EXT: &str = "module extras : sim
use inventory.*
extend Item { margin:i32 = 7 }
extend Grade { Beta(x:i32) else Grade.Plus(x+3) }
patch supply on get { replace(n) { Grade.Beta(n) } }
fn read()->i32 { fresh().margin }";

fn restore(release: Release) -> Release {
    let encoded = release.encode().unwrap();
    drop(release);
    let recovered = Release::decode(&encoded).unwrap();
    assert_eq!(encoded, recovered.encode().unwrap());
    recovered
}
fn initial() -> Release {
    let base = Release::compile(&[SourceFile {
        path: "absent/inventory.fx".into(),
        text: HOST.into(),
        is_mod: false,
    }])
    .unwrap();
    restore(base.edit(&json!([{"add":EXT}])).unwrap())
}
fn value(program: &Release, name: &str, args: &[Value]) -> Value {
    serde_json::to_value(program.observe(name, args).unwrap()).unwrap()["result"].clone()
}

#[test]
fn declared_and_extension_defaults_have_revisable_bodies_without_reintroducing_their_owners() {
    let program = initial();
    assert_eq!(
        value(&program, "inventory::fresh", &[]),
        json!({"key":2,"cost":2,"margin":7})
    );
    let cost = program.inspect("inventory::Item.cost").unwrap();
    assert!(!cost["editableBody"].is_null());
    let edits = json!([
        {"revise":"inventory::Item.cost","body":"{ rate() + 6 }"},
        {"revise":"inventory::Item.margin","body":cost["editableBody"]}
    ]);
    let next = restore(program.derive(&program.change(&edits).unwrap()).unwrap());
    assert_eq!(
        value(&next, "inventory::fresh", &[]),
        json!({"key":2,"cost":10,"margin":2})
    );
    Migration::default()
        .validate_origins(&program, &next)
        .unwrap();
    for name in [
        "inventory::Item",
        "inventory::Item.cost",
        "inventory::Item.margin",
        "inventory::saved",
        "extras::supply",
    ] {
        let old = program.inspect(name).unwrap();
        let new = next.inspect(name).unwrap();
        assert_eq!(old["origin"], new["origin"], "{name}");
        assert_eq!(old["editableBody"], new["introducedBody"], "{name}");
    }
    assert!(
        next.inspect("inventory::rate").unwrap()["uses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["owner"] == "inventory::Item.cost")
    );
    let info = next.inspect("inventory::Item.cost").unwrap();
    assert!(info["sites"].as_array().unwrap().iter().any(|site| {
        site["references"]
            .as_array()
            .unwrap()
            .contains(&json!("inventory::rate"))
    }));
    let again = restore(
        next.edit(&json!([{"revise":"inventory::Item.cost","body":"{ rate() * 5 }"}]))
            .unwrap(),
    );
    assert_ne!(
        again.inspect("inventory::Item.cost").unwrap()["revision"],
        info["revision"]
    );
    let impact = next.impact(&again);
    assert_eq!(
        impact["members"]["changed"],
        json!(["inventory::Item.cost"])
    );
    assert!(
        impact["affected"]
            .as_array()
            .unwrap()
            .contains(&json!("inventory::fresh"))
    );
    assert_eq!(value(&again, "inventory::fresh", &[])["cost"], 20);
    assert!(
        again
            .edit(&json!([{"revise":"inventory::Item.cost","body":"{ rate() * 5 }"}]))
            .is_err()
    );
    for (name, body) in [
        ("inventory::Item.margin", "{ true }"),
        ("inventory::Item.cost", "{ saved.cost }"),
        ("inventory::Item.key", "{ 1 }"),
        ("inventory::Item.cost", "{ yield; 12 }"),
    ] {
        assert!(
            program.edit(&json!([{"revise":name,"body":body}])).is_err(),
            "{name}: {body}"
        );
    }
}

#[test]
fn revising_a_variant_fallback_rebinds_payload_rechecks_exits_and_republishes() {
    let program = initial();
    let name = "inventory::Grade.Beta";
    assert_eq!(value(&program, "inventory::sample", &[json!(5)]), 8);
    let old = program.inspect(name).unwrap();
    let next=restore(program.edit(&json!([{"revise":name,"body":"{ if x == 0 { Grade.Base } else { Grade.Plus(x * 2) } }"}])).unwrap());
    assert_eq!(value(&next, "inventory::sample", &[json!(5)]), 10);
    assert_eq!(value(&next, "inventory::sample", &[json!(0)]), 0);
    assert!(
        next.inspect("inventory::Grade.Plus").unwrap()["uses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["owner"] == name)
    );
    let new = next.inspect(name).unwrap();
    assert_eq!(new["origin"], old["origin"]);
    assert_eq!(new["introducedBody"], old["editableBody"]);
    assert_ne!(new["revision"], old["revision"]);
    assert!(new["sites"].as_array().unwrap().iter().any(|site| {
        site["references"]
            .as_array()
            .unwrap()
            .contains(&json!("inventory::Grade.Plus"))
    }));
    for body in [
        "{ Grade.Beta(x) }",
        "{ Grade.Plus(y) }",
        "{ Grade.Plus(saved.cost) }",
        "{ if x==0 { Grade.Base } else { get(x) } }",
    ] {
        assert!(
            next.edit(&json!([{"revise":name,"body":body}])).is_err(),
            "{body}"
        );
    }
    let restored = restore(
        next.edit(&json!([{"revise":name,"body":new["introducedBody"]}]))
            .unwrap(),
    );
    assert_eq!(value(&restored, "inventory::sample", &[json!(5)]), 8);
}

#[test]
fn a_default_or_fallback_can_retain_and_edit_its_own_nested_closure() {
    let host = format!("{HOST}\nfn eval(f:fn(i32)->i32)->i32 {{ f(4) }}");
    let initial = Release::compile(&[SourceFile {
        path: "absent/item.fx".into(),
        text: host,
        is_mod: false,
    }])
    .unwrap();
    let original = restore(initial.edit(&json!([{"add":EXT}])).unwrap());
    for (member, source, entry, result, changed) in [
        (
            "inventory::Item.cost",
            "{ eval(fn(n:i32){ n+1 }) }",
            "inventory::fresh",
            5,
            8,
        ),
        (
            "inventory::Item.margin",
            "{ eval(fn(n:i32){ n+1 }) }",
            "inventory::fresh",
            5,
            8,
        ),
        (
            "inventory::Grade.Beta",
            "{ Grade.Plus(eval(fn(n:i32){ n+x+1 })) }",
            "inventory::sample",
            9,
            8,
        ),
    ] {
        let release = restore(
            original
                .edit(&json!([{"revise":member,"body":source}]))
                .unwrap(),
        );
        let current = release.inspect(member).unwrap();
        let nested = current["anonymous"][0]
            .as_str()
            .unwrap_or_else(|| panic!("{member} has no editable closure: {current}"));
        let query = release.inspect(nested).unwrap();
        assert_eq!(query["origin"]["owner"], member);
        assert!(query["editableBody"].is_object());
        let update = json!({"revise":nested,"body":"{ n*2 }"});
        assert!(
            release
                .edit(&json!([update,{"revise":member,"body":current["introducedBody"]}]))
                .is_err()
        );
        let next = restore(release.edit(&json!([update])).unwrap());
        let read = |program: &Release| {
            if member.ends_with(".Beta") {
                value(program, entry, &[json!(4)])
            } else {
                value(program, entry, &[])[member.rsplit_once('.').unwrap().1].clone()
            }
        };
        assert_eq!(read(&release), result);
        assert_eq!(read(&next), changed);
        let revised = next.inspect(nested).unwrap();
        assert_eq!(query["origin"], revised["origin"]);
        assert_eq!(query["editableBody"], revised["introducedBody"]);
        let back = restore(
            next.edit(&json!([{"revise":nested,"body":revised["introducedBody"]}]))
                .unwrap(),
        );
        assert_eq!(read(&back), result);
    }
}
