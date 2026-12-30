use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::{Value, json};

const RULES: &str = include_str!("../../examples/evolving/rules/registry.fox");
const ACTIONS: &str = include_str!("../../examples/evolving/rules/choices.fox");
const MORE: &str = include_str!("../../examples/evolving/rules/bonus.fox");

fn restore(program: Release) -> Release {
    let encoded = program.encode().unwrap();
    drop(program);
    let result = Release::decode(&encoded).unwrap();
    assert_eq!(result.encode().unwrap(), encoded);
    result
}
fn base() -> Release {
    let base = Release::compile(&[SourceFile {
        path: "absent/rules.fox".into(),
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
        path: "menu.fox".into(),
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
        let table = program.inspect("menu::Items").unwrap();
        let item = &table["registryChecks"][0];
        assert_eq!(item["form"], "menu::item");
        assert_eq!(item["clause"], "after");
        assert_eq!(item["field"], "needs");
        assert_eq!(item["registry"], "menu::Items");
        assert_eq!(item["entry"], "login");
        assert_eq!(item["present"], expected == 1);
        assert_eq!(item["site"]["line"], 5);
        let entry = &table["registrations"][0];
        for identity in ["owner", "valueOwner"] {
            assert_eq!(item[identity], entry[identity]);
            let query = program.inspect(item[identity].as_str().unwrap()).unwrap();
            assert_eq!(query["registryChecks"], table["registryChecks"]);
        }
        assert_eq!(item["origin"], entry["origin"]);
        if expected != 0 {
            assert_eq!(program.inspect("unrelated::Items").unwrap()["registryChecks"], json!([]));
        }
    }
    assert_eq!(withdrawn.version(), other.version());
    let owner = base.inspect("menu::Items").unwrap()["registrations"][0]["valueOwner"].clone();
    let alternate = restore(base.edit(&json!([
        {"revise":owner,"formArgument":0,"body":"{ logout }"}
    ])).unwrap());
    assert_eq!(run(&alternate, "menu::count", &[]), 0);
    let query = alternate.inspect(owner.as_str().unwrap()).unwrap();
    assert_eq!(query["registryChecks"][0]["entry"], "logout");
    assert_eq!(query["registryChecks"][0]["present"], false);
    assert!(base.impact(&alternate)["changed"].as_array().unwrap().contains(&owner));
}

#[test]
fn imported_form_dependencies_are_bound_to_each_source_argument() {
    let sources = [
        ("routes", "struct Entry {}\nregistry Routes:Entry\ndefine Routes.top = Entry {}"),
        ("data", "use routes.Routes
            struct Work { run:sim fn(), deps:[Id<Routes>] }
            registry Commands: Work"),
        ("syntax", "use data.Commands\nform command for Commands { body:run, after:deps }"),
        ("client", "use syntax.command
            command run after optional top, optional stop, optional routes.Routes.top {}"),
    ].map(|(name, body)| SourceFile {
        path: format!("{name}.fox"),
        text: format!("module {name} : sim\n{body}"),
        is_mod: false,
    });
    let program = restore(Release::compile(&sources).unwrap());
    let table = &program.inspect("routes::Routes").unwrap()["registryChecks"];
    assert_eq!(table.as_array().unwrap().len(), 3);
    for (n, entry) in ["top", "stop", "top"].into_iter().enumerate() {
        let item = &table[n];
        assert_eq!(item["callback"], "client::run");
        assert_eq!(item["form"], "syntax::command");
        assert_eq!(item["registration"], json!({"registry":"data::Commands","entry":"run"}));
        assert_eq!(item["registry"], "routes::Routes");
        assert_eq!(item["entry"], entry);
        assert_eq!(item["present"], n != 1);
    }
    assert_eq!(table[0]["reference"], "top");
    assert_eq!(table[2]["reference"], "routes.Routes.top");
    assert_ne!(table[0]["argument"], table[2]["argument"]);
    assert_ne!(table[0]["key"], table[2]["key"]);
    assert_ne!(table[0]["site"], table[2]["site"]);
    for name in ["data::Commands", "client::run"] {
        assert_eq!(&program.inspect(name).unwrap()["registryChecks"], table);
    }
}

#[test]
fn lowered_callbacks_keep_their_optional_order_checks() {
    let source = SourceFile {
        path: "timer.fox".into(),
        is_mod: false,
        text: "module std.game : sim
            struct Phase { before:[Id<Phases>], after:[Id<Phases>] }
            registry Phases:Phase
            form phase for Phases { before:before, after:after }
            struct System { run:sim fn(), phase:Id<Phases>, before:[Id<Systems>], after:[Id<Systems>] }
            registry Systems:System
            form system for Systems { body:run, in:phase, before:before, after:after }
            phase tick after optional absent
            system second in tick after optional first {}
            fn first() {}
            define Systems.first = System { phase:Phases.tick, run:first, before:[], after:[] }".into(),
    };
    let program = restore(Release::compile(&[source]).unwrap());
    for (registry, owner, target, present) in [
        ("Phases", "tick", "absent", false),
        ("Systems", "second", "first", true),
    ] {
        let query = program.inspect(&format!("std.game::{registry}")).unwrap();
        let check = &query["registryChecks"][0];
        let name = format!("std.game::{owner}");
        assert_eq!(check["owner"], name);
        assert_eq!(program.inspect(&name).unwrap()["declarationForm"],
                   if registry == "Phases" { "phase" } else { "system" });
        assert_eq!(check["entry"], target);
        assert_eq!(check["present"], present);
        assert_eq!(&program.inspect(&name).unwrap()["registryChecks"][0], check);
    }
}

const STOCK: &str = "module catalog : sim
    struct Item { stock:i32=0, reserved:i32=0 }
    registry Items:Item
    fn read()->i32 {
        var n=0
        for (_, row) in Items { n += row.stock*10+row.reserved }
        n
    }";
const FORM: &str = "module syntax : sim
    use catalog.Items
    form item for Items { count:stock }";
const CLIENT: &str = "module client : sim
    use syntax.item
    item regular count 7";

fn stock() -> Release {
    restore(Release::compile(&[SourceFile {
        path: "catalog.fox".into(), is_mod: false, text: STOCK.into(),
    }]).unwrap())
}

#[test]
fn changing_a_form_requires_the_application_to_confirm_its_new_binding() {
    let definitions = stock().edit(&json!([{"add":FORM}])).unwrap();
    let original = restore(definitions.edit(&json!([{"add":CLIENT}])).unwrap());
    let syntax = original.inspect("syntax::*").unwrap();
    let client = original.inspect("client::*").unwrap();
    assert_eq!(client["bindings"]["syntax"], syntax["origin"]);
    assert_eq!(syntax["bindings"]["catalog"], original.inspect("catalog::*").unwrap()["origin"]);
    let form = &syntax["forms"][0];
    assert_eq!(form["id"], "syntax::item");
    assert_eq!(form["registry"], "catalog::Items");
    assert_eq!(form["record"], "catalog::Item");
    assert_eq!(form["fields"][0]["clause"], "count");
    assert_eq!(form["fields"][0]["field"], "stock");
    assert_eq!(form["uses"], client["formApplications"]);
    let application = &form["uses"][0];
    assert_eq!(application["form"], "syntax::item");
    assert_eq!(application["entry"], "regular");
    let owner = application["owner"].as_str().unwrap();
    let reg = &original.inspect(owner).unwrap()["registrations"][0];
    assert_eq!(reg["valueOwner"], application["valueOwner"]);
    let mut change = json!([{"remove":"syntax"},{"add":FORM.replace("stock","reserved")}]);
    assert!(original.edit(&change).err().unwrap().contains("client 仍依赖已撤销的 syntax"));
    assert_eq!(run(&original, "catalog::read", &[]), 70);
    let a = definitions.change(&change).unwrap();
    let b = definitions.change(&client["moduleEdits"]).unwrap();
    for batch in [[a.clone(), b.clone()], [b, a]] {
        assert!(definitions.derive_batch(&batch).err().unwrap().contains("client 仍依赖"));
    }
    change.as_array_mut().unwrap().extend([json!({"remove":"client"}), client["moduleEdits"][0].clone()]);
    let updated = restore(original.edit(&change).unwrap());
    assert_eq!(run(&updated, "catalog::read", &[]), 7);
    let rebound = updated.inspect("client::*").unwrap();
    assert_eq!(client["moduleEdits"], rebound["moduleEdits"]);
    assert_ne!(client["origin"], rebound["origin"]);
    assert_eq!(rebound["bindings"]["syntax"], updated.inspect("syntax::*").unwrap()["origin"]);
}

#[test]
fn an_unused_form_still_binds_its_registry_and_cannot_move_to_another_import() {
    let definitions = stock().edit(&json!([{"add":FORM}])).unwrap();
    let change = json!([{"remove":"catalog"},{"add":format!("{STOCK}\nfn another() {{}}")}]);
    assert!(definitions.edit(&change).err().unwrap().contains("syntax 仍依赖已撤销的 catalog"));

    let selected = restore(stock().edit(&json!([
        {"add":FORM},
        {"add":"module other : sim\nfn unrelated() {}"},
        {"add":"module client : sim\nuse syntax.*\nuse other.*\nitem regular count 7"}
    ])).unwrap());
    let moved = json!([
        {"remove":"syntax"},{"remove":"other"},
        {"add":"module syntax : sim\nfn unrelated() {}"},
        {"add":FORM.replace("syntax","other").replace("stock","reserved")}
    ]);
    assert!(selected.edit(&moved).err().unwrap().contains("client 的声明形式绑定已变化"));
    assert_eq!(run(&selected, "catalog::read", &[]), 70);
}

#[test]
fn a_registry_key_does_not_hide_a_callback_body_or_its_defaults() {
    let input = SourceFile {
        path: "bookings.fox".into(),
        text: "module bookings : sim
            struct Slot { n:i32 }
            registry Slots:Slot
            form slot for Slots { count:n }
            struct Action { apply:sim fn(i32)->i32 }
            registry Actions:Action
            form actionrow for Actions { body:apply }
            slot record count 7
            actionrow record(n:i32=2)->i32 { n + 1 }
            slot read count 11
            fn read()->i32 { Actions[Actions.record].apply(Slots[Slots.record].n) }
            fn sample()->i32 { record() }".into(),
        is_mod: false,
    };
    let original = restore(Release::compile(&[input]).unwrap());
    let first = original.inspect("bookings::record").unwrap();
    assert!(first["editableBody"]["block"].is_object());
    assert_eq!(first["declarationForm"], "actionrow");
    assert!(original.inspect("bookings::read").unwrap()["declarationForm"].is_null());
    assert_eq!(run(&original, "bookings::read", &[]), 8);
    assert_eq!(run(&original, "bookings::sample", &[]), 3);
    let updated = restore(original.edit(&json!([
        {"revise":"bookings::record","body":"{ n + 9 }"},
        {"revise":"bookings::record","parameter":"n","body":"{ 4 }"}
    ])).unwrap());
    let latest = updated.inspect("bookings::record").unwrap();
    assert_eq!(latest["origin"], first["origin"]);
    assert_eq!(latest["introducedBody"], first["editableBody"]);
    assert_eq!(latest["defaultArguments"]["n"]["introducedBody"],
               first["defaultArguments"]["n"]["editableBody"]);
    assert_eq!(run(&updated, "bookings::read", &[]), 16);
    assert_eq!(run(&updated, "bookings::sample", &[]), 13);
}

#[test]
fn anonymous_functions_in_separate_form_arguments_keep_their_source_when_revised() {
    let base = restore(Release::compile(&[SourceFile {
        path: "flow.fox".into(),
        is_mod: false,
        text: "module flow : sim
            struct Pipeline { step:sim fn(i32)->i32, plus:sim fn(i32)->i32 }
            registry Pipelines:Pipeline
            form plan for Pipelines { using:step, add:plus }
            plan square add fn(n:i32){ n + 2 } using fn(n:i32){ n*n }
            fn read(n:i32)->i32 {
                let active=Pipelines[Pipelines.square]
                active.plus(active.step(n))
            }".into(),
    }]).unwrap());
    let owner = base.inspect("flow::Pipelines").unwrap()["registrations"][0]["valueOwner"].clone();
    let values = base.inspect(owner.as_str().unwrap()).unwrap();
    let mut ids = [String::new(),String::new()];
    for name in values["anonymous"].as_array().unwrap() {
        let id = name.as_str().unwrap();
        let source = base.inspect(id).unwrap();
        let index = source["origin"]["formArgument"].as_u64().unwrap() as usize;
        assert_eq!(source["origin"]["owner"], owner);
        assert!(source["editableBody"]["block"].is_object());
        ids[index]=id.to_owned();
    }
    let [plus, step] = ids;
    assert!(base.edit(&json!([
        {"revise":owner,"formArgument":1,"body":"{ fn(n:i32){ n+3 } }"},
        {"revise":step,"body":"{ n+1 }"}
    ])).err().unwrap().contains("重叠"));
    let partial = restore(base.edit(&json!([
        {"revise":owner,"formArgument":0,"body":"{ fn(n:i32){ n*4 } }"},
        {"revise":step,"body":"{ n+1 }"}
    ])).unwrap());
    assert!(partial.inspect(&plus).is_err());
    assert_eq!(run(&partial,"flow::read",&[json!(3)]),16);
    assert_eq!(partial.inspect(&step).unwrap()["origin"],base.inspect(&step).unwrap()["origin"]);
    let revised = restore(base.edit(&json!([{"revise":step,"body":"{ n+7 }"}])).unwrap());
    let updated = restore(revised.edit(&json!([{"revise":plus,"body":"{ n*5 }"}])).unwrap());
    for id in [&plus, &step] {
        let before = base.inspect(id).unwrap();
        let after = updated.inspect(id).unwrap();
        assert_eq!(before["origin"], after["origin"]);
        assert_eq!(before["editableBody"], after["introducedBody"]);
        assert_ne!(after["editableBody"], after["introducedBody"]);
    }
    for (program, expected) in [(&base, 11), (&revised, 12), (&updated, 50)] {
        assert_eq!(run(program, "flow::read", &[json!(3)]), expected);
    }
}

#[test]
fn editing_form_arguments_tracks_the_original_position_and_requires_explicit_moves() {
    let base = restore(Release::compile(&[SourceFile {
        path: "tax.fox".into(),
        is_mod: false,
        text: "module tax : sim
            struct Invoice { rates:[i32], charge:i32 }
            registry Invoices:Invoice
            fn one(n:i32)->i32 { n+1 }
            form bill for Invoices { prices:rates, fee:charge }
            bill regular fee #f one(7) prices #r1 one(8), #r2 one(9)
            fn value()->i32 {
                let invoice=Invoices[Invoices.regular]
                invoice.charge*10000+invoice.rates[0]*100+invoice.rates[1]
            }".into(),
    }]).unwrap());
    let raw = base.inspect("tax::Invoices").unwrap();
    let name = raw["registrations"][0]["valueOwner"].as_str().unwrap();
    let values = base.inspect(name).unwrap();
    let args = &values["formArguments"];
    for (i, (clause, label)) in [("fee", "f"), ("prices", "r1"), ("prices", "r2")].into_iter().enumerate() {
        assert_eq!(args[i]["clause"], clause);
        assert_eq!(args[i]["index"], i);
        assert_eq!(args[i]["editableBody"], args[i]["introducedBody"]);
        let site = values["sites"].as_array().unwrap().iter().find(|s| s["key"] == label).unwrap();
        assert_eq!(site["formArgument"], i);
    }
    assert_eq!(run(&base, "tax::value", &[]), 80910);
    let unrelated = restore(base.edit(&json!([{"revise":"tax::value","body":"{ 9 }"}])).unwrap());
    assert_eq!(base.impact(&unrelated)["changed"],json!(["tax::value"]));
    assert_eq!(unrelated.inspect(name).unwrap()["revision"], values["revision"]);
    let first = restore(base.edit(&json!([
        {"patch":"delivery::first","target":name,"key":"r2","op":"add","value":3}
    ])).unwrap());
    assert_eq!(run(&first, "tax::value", &[]), 80913);
    let mut batch = json!([
        {"revise":name,"formArgument":1,"body":"{ #r2 one(13) }"},
        {"revise":name,"formArgument":2,"body":"{ #left one(10) + #right one(12) }"}
    ]);
    let report = first.preview_with_conflicts(&batch).err().unwrap();
    let choice = &report["selectors"][0];
    assert_eq!(choice["formArgument"], 2);
    assert_eq!(choice["edit"], 1);
    for (key, index, expected) in [("r2",1,81724), ("left",2,81427), ("right",2,81427)] {
        let pick = choice["candidates"].as_array().unwrap().iter()
            .find(|item| item["key"] == key).unwrap();
        assert_eq!(pick["valid"], true);
        assert_eq!(pick["formArgument"], index);
        batch[1]["targets"] = pick["targets"].clone();
        let edited = restore(first.edit(&batch).unwrap());
        assert_eq!(run(&edited, "tax::value", &[]), expected);
        let current = edited.inspect(name).unwrap();
        assert_eq!(values["origin"], current["origin"]);
        assert_eq!(current["formArguments"][2]["introducedBody"], args[2]["editableBody"]);
        assert_eq!(current["formArguments"][0], args[0]);
    }
    for bad in [
        json!([{"revise":name,"formArgument":3,"body":"{ 6 }"}]),
        json!([{"revise":name,"formArgument":2,"body":"{ true }"}]),
        json!([{"revise":name,"formArgument":1,"condition":true,"body":"{ 7 }"}]),
        json!([{"revise":name,"formArgument":2,"body":"{ 4 }"},
               {"revise":name,"formArgument":2,"body":"{ 5 }"}]),
        json!([{"revise":name,"formArgument":1,"body":"{ 4 }","targets":{"delivery::first":"r2"}}]),
    ] {
        assert!(first.edit(&bad).is_err(),"{bad}");
    }
    assert_eq!(run(&first, "tax::value", &[]), 80913);
}

#[test]
fn optional_form_edits_cannot_hide_invalid_paths_or_lose_the_contributor() {
    let base = restore(Release::compile(&[SourceFile {
        path: "rules.fox".into(),
        is_mod: false,
        text: "module rules : sim
            struct Item { needs:[Id<Items>] }
            registry Items:Item
            registry Other:Item
            form item for Items { after:needs }
            item first
            fn get()->Id<Items>{ Items.first }
            item second after optional route.source.other
            fn count()->i32 {
                var n=0
                for dep in Items[Items.second].needs { n+=1 }
                n
            }".into(),
    }]).unwrap());
    let table = base.inspect("rules::Items").unwrap();
    let check = &table["registryChecks"][0];
    assert_eq!(check["reference"], "route.source.other");
    assert_eq!(check["present"], false);
    let owner = &check["valueOwner"];
    for body in ["{ Other.missing }", "{ rules.Other.first }", "{ get() }"] {
        let rejected = base.edit(&json!([{"revise":owner, "formArgument":0, "body":body}]));
        assert!(rejected.err().unwrap().contains("optional"), "{body}");
    }
    let wrong = restore(base.edit(&json!([{"add":"module route.alternate : sim
        define rules.Items.other = rules.Item { needs:[] }"}])).unwrap());
    let installed = restore(base.edit(&json!([{"add":"module route.source : sim
        define rules.Items.other = rules.Item { needs:[] }"}])).unwrap());
    let removed = restore(installed.remove(&["route.source"]).unwrap());
    for (program, expected) in [(&base, false), (&wrong, false), (&installed, true), (&removed, false)] {
        assert_eq!(run(program, "rules::count", &[]), i32::from(expected));
        let entry = program.inspect(owner.as_str().unwrap()).unwrap();
        assert_eq!(entry["registryChecks"][0]["present"], expected);
        assert_eq!(entry["registryChecks"][0]["reference"], check["reference"]);
        assert_eq!(entry["registryChecks"][0]["argument"], entry["formArguments"][0]["argument"]);
    }
    assert_eq!(removed.version(),base.version());
}

#[test]
fn an_optional_probe_inside_a_form_argument_or_default_keeps_its_binding() {
    let base = restore(Release::compile(&[SourceFile {
        path: "orders.fox".into(), is_mod: false,
        text: "module orders : sim
            struct Item { cost:i32 }
            registry Items:Item
            form item for Items { fee:cost }
            item order fee if let key = #probe Items.other? { 1 } else { 0 }
            fn price(n:i32=if let k = #check Items.other? { 10 } else { 0 })->i32 {
                Items[Items.order].cost+n
            }
            fn count()->i32 { price() }".into(),
    }]).unwrap());
    let watched = restore(base.edit(&json!([{"add":"module watch : sim
        patch read on orders.Items.order at #probe { around() { next() } }
        patch verify on orders.price at #check { around() { next() } }"}])).unwrap());
    let installed = restore(watched.edit(&json!([{"add":"module offer : sim
        define orders.Items.other = orders.Item { cost:4 }"}])).unwrap());
    let removed = restore(installed.remove(&["offer"]).unwrap());
    for (program, expected) in [(&watched, 0), (&installed, 11), (&removed, 0)] {
        assert_eq!(run(program, "orders::count", &[]), expected);
        let table = program.inspect("orders::Items").unwrap();
        let checks = table["registryChecks"].as_array().unwrap();
        assert_eq!(checks.len(), 2);
        for item in checks {
            assert_eq!(item["entry"], "other");
            assert_eq!(item["present"], expected > 0);
        }
    }
    for (mut edit, patch, label) in [
        (json!({"revise":"orders::$Items.order","formArgument":0}), "watch::read", "probe"),
        (json!({"revise":"orders::price","parameter":"n"}), "watch::verify", "check"),
    ] {
        edit["body"] = json!(format!("{{ if let k = #{label} Items.moved? {{ 2 }} else {{ 0 }} }}"));
        assert!(watched.edit(&json!([edit])).err().unwrap().contains("对应未确认"));
        edit["targets"] = json!({patch:label});
        let edited = restore(watched.edit(&json!([edit])).unwrap());
        let query = edited.inspect(edit["revise"].as_str().unwrap()).unwrap();
        assert_eq!(query["registryChecks"][0]["entry"], "moved");
    }
}
