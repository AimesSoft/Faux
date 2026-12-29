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

#[test]
fn registry_values_retain_their_own_body_across_compiler_generated_forms() {
    let root = base();
    let setup = r#"module catalog : sim
use rules.rule
struct Item { value:i32 }
registry Items: Item
fn cost(n:i32)->i32 { n+1 }
rule first(n:i32)->i32 { n }
define Items.primary = Item { value: #price cost(1) }
rule second(n:i32)->i32 { n+1 }
define Items["special"] = Item { value: 7 }
fn total()->i32 {
    var out=0
    for (_,item) in Items { out+=item.value }
    out
}"#;
    let first = restore(root.edit(&json!([{"add":setup}])).unwrap());
    let registry = first.inspect("catalog::Items").unwrap();
    let owner = |name: &str| {
        registry["registrations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|value| value["entry"] == name)
            .unwrap()["valueOwner"]
            .as_str()
            .unwrap()
    };
    let name = owner("primary");
    let indexed = owner("special");
    assert_ne!(name, indexed);
    let original = first.inspect(name).unwrap();
    assert!(original["editableBody"]["block"].is_object());
    assert_eq!(original["registrations"][0]["entry"], "primary");
    assert_eq!(run(&first, "catalog::total", &[]), 9);
    let second = restore(
        first
            .edit(&json!([
                {"revise":name,"body":"{ Item { value: #price cost(3) } }"},
                {"revise":indexed,"body":"{ Item { value: cost(8) } }"},
                {"patch":"tax::more","target":name,"key":"price","op":"add","value":5}
            ]))
            .unwrap(),
    );
    let now = second.inspect(name).unwrap();
    assert_eq!(now["origin"], original["origin"]);
    assert_eq!(now["introducedBody"], original["editableBody"]);
    assert_ne!(now["revision"], original["revision"]);
    assert_eq!(run(&second, "catalog::total", &[]), 18);
    let revised = json!([{"revise":name,"body":"{ Item { value: #unit cost(5) } }"}]);
    let report = second.preview_with_conflicts(&revised).err().unwrap();
    assert!(
        report["selectors"][0]["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["key"] == "unit" && c["valid"] == true)
    );
    let mut rebound = revised;
    rebound[0]["targets"] = json!({"tax::more":"unit"});
    let third = restore(second.edit(&rebound).unwrap());
    assert_eq!(run(&third, "catalog::total", &[]), 20);
    let restored = restore(
        third
            .edit(&json!([
                {"remove":"tax"},
                {"revise":name,"body":now["introducedBody"]},
                {"revise":indexed,"body":third.inspect(indexed).unwrap()["introducedBody"]}
            ]))
            .unwrap(),
    );
    assert_eq!(run(&restored, "catalog::total", &[]), 9);
    assert!(
        first
            .edit(&json!([{"revise":name,"body":"{ true }"}]))
            .is_err()
    );
}

#[test]
fn each_published_registry_value_binds_to_its_actual_declaration() {
    let first = restore(
        base()
            .edit(&json!([
                {"add":"module alpha : sim\nregistry Stock:i32"},
                {"add":"module beta : sim\nregistry Stock:i32"},
                {"add":"module quantities : sim
define alpha.Stock.item=1
define beta.Stock.item=4
fn total()->i32 {
    var out=0
    for (_,item) in alpha.Stock { out+=item*10 }
    for (_,item) in beta.Stock { out+=item }
    out
}"}
            ]))
            .unwrap(),
    );
    let value = |catalog: &str| {
        first.inspect(catalog).unwrap()["registrations"][0]["valueOwner"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let left = value("alpha::Stock");
    let right = value("beta::Stock");
    assert_ne!(left, right);
    let initial = first.inspect(&left).unwrap();
    let second = restore(
        first
            .edit(&json!([{"revise":right,"body":initial["editableBody"]}]))
            .unwrap(),
    );
    assert_eq!(run(&first, "quantities::total", &[]), 14);
    assert_eq!(run(&second, "quantities::total", &[]), 11);
    let changes = first.impact(&second);
    assert!(
        !changes["affected"]
            .as_array()
            .unwrap()
            .contains(&json!("alpha::Stock")),
        "{changes}"
    );
    let diff = first.revision_diff(&second).unwrap();
    assert!(!diff.revisions.contains_key(&left));
    assert_eq!(
        diff.revisions[&right]["after"]["revision"],
        second.inspect(&right).unwrap()["revision"]
    );
    for field in ["origin", "revision", "editableBody"] {
        assert_eq!(initial[field], second.inspect(&left).unwrap()[field]);
    }
}

#[test]
fn anonymous_functions_inside_registry_values_keep_their_own_source() {
    let first = restore(
        base()
            .edit(&json!([
                {"add":"module addition : sim
use rules.*
define Rules.bonus = Rule { run: fn(x:i32) { x+1 } }"}
            ]))
            .unwrap(),
    );
    let registry = first.inspect("rules::Rules").unwrap();
    let reg = registry["registrations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["entry"] == "bonus")
        .unwrap();
    let name = reg["valueOwner"].as_str().unwrap();
    let entry = first.inspect(name).unwrap();
    let nested = entry["anonymous"][0].as_str().unwrap();
    let source = first.inspect(nested).unwrap();
    assert!(source["editableBody"]["block"].is_object());
    let second = restore(
        first
            .edit(&json!([{"revise":nested,"body":"{ x*3 }"}]))
            .unwrap(),
    );
    assert_eq!(run(&first, "actions::dispatch", &[json!(3)]), 4);
    assert_eq!(run(&second, "actions::dispatch", &[json!(3)]), 9);
    let revised = second.inspect(nested).unwrap();
    assert_eq!(source["origin"], revised["origin"]);
    assert_eq!(source["editableBody"], revised["introducedBody"]);
    assert!(second.edit(&json!([{"revise":nested,"body":"{ 3 }"},{"revise":name,"body":entry["editableBody"]}])).is_err());
}

#[test]
fn a_form_dependency_tracks_imported_definitions_across_republication() {
    let base = restore(Release::compile(&[SourceFile {
        path: "menu.fx".into(),
        is_mod: false,
        text: "module menu : sim
            struct Item { needs:[Id<Items>] }
            registry Items:Item
            form item for Items { after:needs }
            item checkout after optional login
            fn count()->i32 {
                var n = 0
                for dep in Items[Items.checkout].needs { n += 1 }
                n
            }"
            .into(),
    }]).unwrap());
    let other = restore(base.edit(&json!([{"add":"module unrelated : sim
        use menu.*
        registry Items:menu.Item
        define Items.login = menu.Item { needs:[] }"}])).unwrap());
    let installed = restore(other.edit(&json!([{"add":"module access : sim
        use menu.Items
        define Items.login = menu.Item { needs:[] }"}])).unwrap());
    let withdrawn = restore(installed.remove(&["access"]).unwrap());
    for (program, expected) in [(&base, 0), (&other, 0), (&installed, 1), (&withdrawn, 0)] {
        assert_eq!(run(program, "menu::count", &[]), expected);
    }
    assert_eq!(withdrawn.version(), other.version());
}
