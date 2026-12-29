use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::{Value, json};

const RULES: &str = include_str!("../../examples/evolving/rules/registry.fx");
const ACTIONS: &str = include_str!("../../examples/evolving/rules/choices.fx");
const MORE: &str = include_str!("../../examples/evolving/rules/bonus.fx");

fn restore(program: Release) -> Release {
    let encoded = program.encode().unwrap();
    drop(program);
    let result = Release::decode(&encoded).unwrap();
    assert_eq!(result.encode().unwrap(), encoded);
    result
}
fn base() -> Release {
    let base = Release::compile(&[SourceFile {
        path: "absent/rules.fx".into(),
        text: RULES.into(),
        is_mod: false,
    }])
    .unwrap();
    restore(base.edit(&json!([{"add":ACTIONS}])).unwrap())
}
fn run(program: &Release, name: &str, args: &[Value]) -> Value {
    serde_json::to_value(program.observe(name, args).unwrap()).unwrap()["result"].clone()
}

#[test]
fn an_application_body_has_the_same_editing_rules_as_an_ordinary_function() {
    let base = base();
    assert_eq!(run(&base, "actions::apply", &[json!(3)]), 6);
    let name = "actions::repeat";
    let origin = base.inspect(name).unwrap();
    assert!(!origin["editableBody"].is_null());
    assert_eq!(origin["declarationForm"], "rule");
    let patched = restore(
        base.edit(&json!([{"patch":"tip::raise","target":name,"key":"seed","op":"add","value":1}]))
            .unwrap(),
    );
    let next=restore(patched.edit(&json!([{"revise":name,"body":"{ #new count(n+1) }","targets":{"tip::raise":"new"}}])).unwrap());
    assert_eq!(run(&next, "actions::apply", &[json!(3)]), 9);
    let revised = next.inspect(name).unwrap();
    assert_eq!(origin["origin"], revised["origin"]);
    assert_eq!(origin["editableBody"], revised["introducedBody"]);
    let reverted=restore(next.edit(&json!([{"revise":name,"body":revised["introducedBody"],"targets":{"tip::raise":"seed"}}])).unwrap());
    assert_eq!(run(&reverted, "actions::apply", &[json!(3)]), 7);
    assert!(
        next.edit(&json!([{"revise":name,"body":"{ #new count(n) == 1 }"}]))
            .is_err()
    );
}

#[test]
fn optional_registry_reference_is_rechecked_after_a_later_author_adds_or_retracts_a_rule() {
    let original = base();
    let added = restore(original.edit(&json!([{"add":MORE}])).unwrap());
    let removed = restore(added.remove(&["more"]).unwrap());
    let name = "actions::present";
    assert_eq!(run(&original, name, &[]), 0);
    assert_eq!(run(&added, name, &[]), 1);
    assert_eq!(run(&removed, name, &[]), 0);
    assert_eq!(original.version(), removed.version());
    for (program, expect) in [(&original, 6), (&added, 13), (&removed, 6)] {
        assert_eq!(run(program, "actions::dispatch", &[json!(3)]), expect);
    }
    assert_eq!(
        original.inspect(name).unwrap()["origin"],
        added.inspect(name).unwrap()["origin"]
    );
    assert!(
        original.impact(&added)["affected"]
            .as_array()
            .unwrap()
            .contains(&json!(name))
    );
}

#[test]
fn a_named_optional_lookup_can_change_presence_but_cannot_change_its_target_silently() {
    let base = base();
    let watched = restore(base.edit(&json!([{"add":"module note : sim\npatch keep on actions.present at #choice { around() { next() } }"}])).unwrap());
    let added = restore(watched.edit(&json!([{"add":MORE}])).unwrap());
    let removed = restore(added.remove(&["more"]).unwrap());
    for (program, present) in [(&watched, false), (&added, true), (&removed, false)] {
        let query = program.inspect("actions::present").unwrap();
        let item = &query["registryChecks"][0];
        assert_eq!(item["key"], "choice");
        assert_eq!(item["registry"], "rules::Rules");
        assert_eq!(item["entry"], "bonus");
        assert_eq!(item["present"], present);
        let registry = program.inspect("rules::Rules").unwrap();
        assert!(
            registry["registryChecks"]
                .as_array()
                .unwrap()
                .contains(item)
        );
        assert_eq!(run(program, "actions::present", &[]), i32::from(present));
    }
    let mut edit = json!([{"revise":"actions::present","body":"{ if let key = #choice rules.Rules.other? { 1 } else { 0 } }"}]);
    assert!(watched.edit(&edit).err().unwrap().contains("对应未确认"));
    edit[0]["targets"] = json!({"note::keep":"choice"});
    let explicit = watched.edit(&edit).unwrap();
    assert_eq!(
        explicit.inspect("actions::present").unwrap()["registryChecks"][0]["entry"],
        "other"
    );
}

#[test]
fn registry_producers_and_consumers_are_queryable_without_guessing_an_indirect_call_target() {
    let before = base().edit(&json!([{"add":MORE}])).unwrap();
    let after = restore(
        before
            .edit(&json!([{"revise":"more::bonus","body":"{ n * 3 }"}]))
            .unwrap(),
    );
    let table = after.inspect("rules::Rules").unwrap();
    let bonus = table["registrations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["entry"] == "bonus")
        .unwrap();
    assert_eq!(bonus["origin"]["module"], "more");
    let owner = after.inspect(bonus["owner"].as_str().unwrap()).unwrap();
    assert!(owner["registrations"].as_array().unwrap().contains(bonus));
    let impact = before.impact(&after);
    for name in ["more::bonus", "rules::Rules", "actions::dispatch"] {
        assert!(
            impact["affected"]
                .as_array()
                .unwrap()
                .contains(&json!(name)),
            "{impact}"
        );
    }
    assert!(
        impact["unknown"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["kind"] == "indirect" && item["owner"] == "actions::dispatch")
    );
    assert_eq!(run(&after, "actions::dispatch", &[json!(3)]), 9);
}

#[test]
fn a_module_query_exports_reusable_syntax_and_explains_current_bindings_and_origin() {
    let first = base();
    let added = first.edit(&json!([{"add":MORE}])).unwrap();
    let revised = restore(
        added
            .edit(&json!([{"revise":"more::bonus","body":"{ n * 3 }"}]))
            .unwrap(),
    );
    let catalog = revised.inspect("").unwrap();
    assert_eq!(
        catalog["packages"],
        json!(["rules::*", "actions::*", "more::*"])
    );
    let exported = revised.inspect("more::*").unwrap();
    assert_eq!(exported["host"], false);
    assert_eq!(exported["index"], 2);
    assert_eq!(
        exported["bindings"]["rules"],
        first.inspect("rules::*").unwrap()["origin"]
    );
    assert_eq!(
        exported["origin"],
        revised.inspect("more::bonus").unwrap()["origin"]["change"]
    );
    assert!(
        exported["definitions"]
            .as_array()
            .unwrap()
            .contains(&json!("more::bonus"))
    );
    let installed = restore(first.edit(&exported["moduleEdits"]).unwrap());
    assert_eq!(run(&installed, "actions::dispatch", &[json!(3)]), 9);
    assert_ne!(
        exported["origin"],
        installed.inspect("more::*").unwrap()["origin"]
    );
    let original = restore(first.edit(&exported["introducedEdits"]).unwrap());
    assert_eq!(original.version(), added.version());
    assert_eq!(run(&original, "actions::dispatch", &[json!(3)]), 13);
    assert!(installed.edit(&exported["moduleEdits"]).is_err());
    assert!(first.inspect("more::*").is_err());
}
