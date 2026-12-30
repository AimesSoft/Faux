use faux::SourceFile;
use faux_pipeline::{evolution::Migration, release::Release};
use serde_json::{Value, json};

fn source(text: &str, index: usize) -> SourceFile {
    SourceFile {
        path: format!("missing/{index}.fox"),
        text: text.into(),
        is_mod: index > 0,
    }
}

fn release(texts: &[&str]) -> Release {
    let sources = texts
        .iter()
        .enumerate()
        .map(|(i, text)| source(text, i))
        .collect::<Vec<_>>();
    Release::compile(&sources).unwrap()
}

fn restore(release: Release) -> Release {
    let encoded = release.encode().unwrap();
    let decoded = Release::decode(&encoded).unwrap();
    assert_eq!(release.version(), decoded.version());
    assert_eq!(encoded, decoded.encode().unwrap());
    decoded
}

const COUNTER: &str = "module counter : sim
var calls:i32 = 0
fn step(n:i32)->i32 { calls += 1; n+1 }";
const GROWTH: &str = "module growth : sim
fn scale(x:i32)->i32 { x * 2 }
patch wrap on counter.step { around(n) { scale(next(n)) } }";
const BONUS: &str = "module bonus : sim
patch tip on growth.wrap at call scale { around(x) { next(x) + 3 } }";

fn call(program: &Release) -> Value {
    serde_json::to_value(program.observe("counter::step", &[json!(1)]).unwrap()).unwrap()["result"]
        .clone()
}

#[test]
fn revise_preserves_the_introduced_definition_and_its_dependents_across_republication() {
    let base = release(&[COUNTER, GROWTH, BONUS]);
    let edits = json!([{"revise":"counter::step","body":"{ calls += 1; n + 2 }"},
        {"revise":"growth::scale","body":"{ x * 3 }"}]);
    let delta = base.change(&edits).unwrap();
    let next = restore(restore(base.clone()).derive(&delta).unwrap());
    assert_eq!(call(&base), 7);
    assert_eq!(call(&next), 12);
    for name in [
        "counter::step",
        "counter::calls",
        "growth::scale",
        "growth::wrap",
        "bonus::tip",
    ] {
        let before = base.inspect(name).unwrap();
        let after = next.inspect(name).unwrap();
        assert_eq!(before["origin"], after["origin"], "{name}");
        assert_eq!(
            before["revision"] != after["revision"],
            matches!(name, "counter::step" | "growth::scale"),
            "{name}"
        );
    }
    Migration::default().validate_origins(&base, &next).unwrap();
    assert!(next.derive(&delta).is_err());
    assert!(next.edit(&edits).is_err());
    let again = restore(
        next.edit(&json!([{"revise":"bonus::tip","body":"{ next(x)+8 }"}]))
            .unwrap(),
    );
    assert_eq!(call(&again), 17);
    assert_eq!(
        again.inspect("bonus::tip").unwrap()["origin"],
        base.inspect("bonus::tip").unwrap()["origin"]
    );
    assert_eq!(call(&again.remove(&["bonus"]).unwrap()), 9);
    let rebuilt = release(&[&COUNTER.replace("n+1", "n+2"), GROWTH, BONUS]);
    assert_ne!(
        rebuilt.inspect("counter::step").unwrap()["origin"],
        next.inspect("counter::step").unwrap()["origin"]
    );
    assert!(
        Migration::default()
            .validate_origins(&base, &rebuilt)
            .is_err()
    );
}

#[test]
fn split_clauses_need_a_unique_explicit_position_and_recheck_all_captures() {
    let base = release(&[COUNTER, GROWTH, BONUS]);
    let edit = |body: &str, targets: Value| json!([{"revise":"growth::wrap","body":body,"targets":targets}]);
    let split = "{ let first = #left scale(next(n)); first + #right scale(n) }";
    let why = base.edit(&edit(split, json!({}))).err().unwrap();
    assert!(why.contains("2 处"), "{why}");
    let single = base
        .edit(&edit("{ scale(next(n)+2) }", json!({})))
        .err()
        .unwrap();
    assert!(
        single.contains("对应未确认") && single.contains("bonus::tip"),
        "{single}"
    );
    for targets in [
        json!({"bonus::tip":"missing"}),
        json!({"bonus::tip":"$entry"}),
        json!({"other::x":"left"}),
    ] {
        assert!(base.edit(&edit(split, targets)).is_err());
    }
    let next = restore(
        base.edit(&edit(split, json!({"bonus::tip":"right"})))
            .unwrap(),
    );
    assert_eq!(
        next.inspect("growth::wrap").unwrap()["layers"][0]["key"],
        "right"
    );
    assert_eq!(
        next.inspect("bonus::tip").unwrap()["origin"],
        base.inspect("bonus::tip").unwrap()["origin"]
    );
    assert_eq!(call(&next), 9);
    let reordered = next.edit(&json!([{"revise":"growth::wrap","body":"{ let r = #right scale(n); #left scale(next(n)) * r }"}])).unwrap();
    assert_eq!(call(&reordered), 20);
    assert!(
        next.edit(&json!([{"revise":"bonus::tip","body":"{ next(x) + host.missing }"}]))
            .is_err()
    );
    assert_eq!(call(&base), 7);
}

#[test]
fn external_signatures_and_introduced_state_cannot_be_overwritten() {
    let base = release(&[&format!("{COUNTER}\nextern fn write(n:i32)")]);
    for edit in [
        json!({"revise":"counter::write","body":"{ calls += n }"}),
        json!({"revise":"counter::calls","body":"{ 0 }"}),
        json!({"revise":"counter::step","body":"{ n } fn unrelated() {}"}),
        json!({"revise":"counter::step","body":"{ true }"}),
    ] {
        assert!(base.edit(&json!([edit])).is_err());
    }
    let next = base
        .edit(&json!([{"revise":"counter::step","body":"{ n+2 }"}]))
        .unwrap();
    let mut value: Value = serde_json::from_str(&next.encode().unwrap()).unwrap();
    value["introductions"]["counter"]["file"]["decls"][0]["kind"]["State"]["name"] =
        json!("replaced");
    assert!(
        Release::decode(&value.to_string())
            .err()
            .unwrap()
            .contains("引入记录")
    );
}

#[test]
fn a_reused_label_cannot_redirect_a_patch_to_a_different_call() {
    let source = "module pricing : sim
fn full(n:i32) -> i32 { n+2 }
fn half(n:i32) -> i32 { n/2 }
fn price(n:i32) -> i32 { #quote full(n) }";
    let adjust = "module pricing_ext : sim
patch add on pricing.price at #quote { around(n) { next(n)+3 } }";
    let base = release(&[source, adjust]);
    let mut edit = json!([{"revise":"pricing::price","body":"{ #quote half(n) }"}]);
    let diagnostic = base.edit(&edit).err().unwrap();
    assert!(
        diagnostic.contains("对应未确认") && diagnostic.contains("pricing_ext::add"),
        "{diagnostic}"
    );
    edit[0]["targets"] = json!({"pricing_ext::add":"quote"});
    let next = restore(base.edit(&edit).unwrap());
    let answer =
        serde_json::to_value(next.observe("pricing::price", &[json!(8)]).unwrap()).unwrap();
    assert_eq!(answer["result"], 7);
}

#[test]
fn structured_blocks_are_rebound_in_the_target_and_reject_duplicate_or_missing_nodes() {
    let donor = release(&["module math : sim
var calls:i32 = 100
fn compute(n:i32) -> i32 { let bonus = n*2; calls + bonus }
fn other(value:i32) -> i32 { value }"]);
    let target = release(&[COUNTER]);
    let body = donor.inspect("math::compute").unwrap()["editableBody"].clone();
    let adopt = |body: Value| target.edit(&json!([{"revise":"counter::step","body":body}]));
    let installed = restore(adopt(body.clone()).unwrap());
    assert_eq!(call(&installed), 2);
    assert_eq!(
        installed.inspect("counter::step").unwrap()["origin"],
        target.inspect("counter::step").unwrap()["origin"]
    );
    let mut changed = body.clone();
    let number = changed
        .pointer_mut("/block/stmts/0/kind/Let/value/kind/Binary/right/kind/Int")
        .unwrap();
    assert_eq!(*number, "2");
    *number = json!("9");
    assert_eq!(call(&adopt(changed).unwrap()), 9);
    let mut duplicate = body.clone();
    duplicate["block"]["stmts"][0]["id"] = duplicate["block"]["id"].clone();
    assert!(adopt(duplicate).err().unwrap().contains("节点号重复"));
    let mut missing = body.clone();
    missing["block"]["stmts"][0]["id"] = json!(0);
    assert!(adopt(missing).err().unwrap().contains("节点号必须为正"));
    assert!(adopt(donor.inspect("math::other").unwrap()["editableBody"].clone()).is_err());
    assert_eq!(call(&target), 2);
}

#[test]
fn malformed_module_identity_is_rejected_before_lowering() {
    let base = release(&[COUNTER]);
    let (_, mut file) = faux::parse_sources(&[source(GROWTH, 1)])
        .unwrap()
        .pop()
        .unwrap();
    let total = file.nodes;
    file.nodes = 1;
    let why = base.edit(&json!([{"module":file}])).err().unwrap();
    assert!(why.contains("节点号重复或越界"), "{why}");
    file.nodes = total;
    let mut malformed = json!(file);
    malformed["decls"][0]["kind"]["Routine"]["name"] = json!([]);
    assert!(
        base.edit(&json!([{"module":malformed}]))
            .err()
            .unwrap()
            .contains("路径")
    );
    assert_eq!(call(&base), 2);
}

#[test]
fn generic_state_arguments_follow_relocated_expression_numbers() {
    let base = release(&["module cache : sim
var uses<T>:i32 = 0
fn read()->i32 { uses<i32> }
fn alternate()->i32 { uses<bool> }
fn sample()->i32 { uses<i32> = 1; uses<bool> = 7; read() }"]);
    let body = base.inspect("cache::alternate").unwrap()["editableBody"].clone();
    assert_eq!(body["stateArgs"].as_array().unwrap().len(), 1);
    let edit = |body: Value| base.edit(&json!([{"revise":"cache::read","body":body}]));
    let revised = restore(edit(body.clone()).unwrap());
    for (release, expected) in [(&base, 1), (&revised, 7)] {
        let answer = serde_json::to_value(release.observe("cache::sample", &[]).unwrap()).unwrap();
        assert_eq!(answer["result"], expected);
    }
    let mut dangling = body;
    dangling["stateArgs"][0][0] = json!(4294967295u32);
    assert!(edit(dangling).err().unwrap().contains("状态实参"));
}

fn derived(release: &Release, name: &str) -> Value {
    let owner = release.inspect(name).unwrap();
    let id = owner["sites"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|site| site["references"].as_array().unwrap())
        .find_map(|name| name.as_str().filter(|n| n.contains("#derived")))
        .unwrap();
    release.inspect(id).unwrap()
}

#[test]
fn anonymous_origins_follow_their_introduction_not_the_order_of_lowering() {
    let base = release(&["module closure : sim
fn other(n:i32) -> i32 { n }
fn apply(n:i32) -> i32 { let f = fn(x:i32) { x + 1 }; f(n) }"]);
    let original = derived(&base, "closure::apply");
    let changed = restore(
        base.edit(
            &json!([{"revise":"closure::other","body":"{ let g = fn(y:i32) { y * 2 }; g(n) }"}]),
        )
        .unwrap(),
    );
    let unchanged = derived(&changed, "closure::apply");
    assert_eq!(original["origin"], unchanged["origin"]);
    assert_ne!(
        original["origin"],
        derived(&changed, "closure::other")["origin"]
    );
    let branch = |n: i32| {
        restore(base.edit(&json!([{"revise":"closure::apply","body":format!("{{ let f = fn(x:i32) {{ x + {n} }}; f(n) }}")}])).unwrap())
    };
    let a = branch(2);
    let b = branch(3);
    let left = derived(&a, "closure::apply");
    let right = derived(&b, "closure::apply");
    assert_eq!(left["id"], right["id"]);
    assert_ne!(left["origin"], right["origin"]);
    assert_ne!(left["origin"], original["origin"]);
    assert_eq!(a.impact(&b)["reintroduced"], json!([left["id"]]));
    let owner = a.inspect("closure::apply").unwrap();
    assert_eq!(
        owner["origin"],
        base.inspect("closure::apply").unwrap()["origin"]
    );
    assert_ne!(owner["introducedBody"], owner["editableBody"]);
    assert_eq!(
        owner["introducedBody"],
        base.inspect("closure::apply").unwrap()["editableBody"]
    );
    let previous = restore(
        a.edit(&json!([{"revise":"closure::apply","body":owner["introducedBody"]}]))
            .unwrap(),
    );
    let result =
        serde_json::to_value(previous.observe("closure::apply", &[json!(2)]).unwrap()).unwrap();
    assert_eq!(result["result"], 3);
}

#[test]
fn rebuilding_identical_code_under_another_origin_affects_its_dependents() {
    let base = release(&[COUNTER, GROWTH, BONUS]);
    let next = restore(
        base.edit(&json!([
            {"remove":"growth"},{"remove":"bonus"},
            {"add":GROWTH,"path":"replacement.fox"},
            {"add":BONUS,"path":"missing/2.fox"}
        ]))
        .unwrap(),
    );
    let report = base.impact(&next);
    assert_eq!(
        report["reintroduced"],
        json!(["bonus::tip", "growth::scale", "growth::wrap"])
    );
    assert_eq!(
        report["affected"],
        json!([
            "bonus::tip",
            "counter::step",
            "growth::scale",
            "growth::wrap"
        ])
    );
    assert_eq!(
        next.inspect("counter::step").unwrap()["origin"],
        base.inspect("counter::step").unwrap()["origin"]
    );
    let revised = restore(
        base.edit(&json!([{"revise":"growth::scale","body":"{ x*3 }"}]))
            .unwrap(),
    );
    assert_eq!(base.impact(&revised)["reintroduced"], json!([]));
}

#[test]
fn retired_dependencies_do_not_rebind_or_block_their_former_users() {
    let lib = "module lib : sim\nfn rate(n:i32)->i32 { n+1 }";
    let app = "module app : sim
var total:i32 = 0
fn read(n:i32)->i32 { lib.rate(n) }
fn other(n:i32)->i32 { n }";
    let panel = "module panel : sim\nfn sample(n:i32)->i32 { app.read(n) }";
    let base = release(&[COUNTER, lib, app, panel]);
    let replacement = json!({"add":lib.replace("n+1","n*5"),"path":"missing/1.fox"});
    for edit in [
        json!([{"remove":"lib"},replacement]),
        json!([{"remove":"lib"},replacement,{"revise":"app::other","body":"{ n+5 }"}]),
        json!([{"remove":"lib"},replacement,{"revise":"app::read","body":"{ lib.rate(n)+1 }"}]),
    ] {
        assert!(base.edit(&edit).is_err(), "{edit}");
    }
    let detached = json!({"revise":"app::read","body":"{ n*3 }"});
    let retired = restore(base.edit(&json!([{"remove":"lib"},detached])).unwrap());
    let staged = restore(base.edit(&json!([detached])).unwrap());
    assert_eq!(
        retired.version(),
        staged.remove(&["lib"]).unwrap().version()
    );
    let replaced = restore(retired.edit(&json!([replacement])).unwrap());
    let together = restore(
        base.edit(&json!([{"remove":"lib"},replacement,detached]))
            .unwrap(),
    );
    assert_eq!(replaced.version(), together.version());
    for candidate in [staged, retired, replaced] {
        for name in ["app::read", "app::total", "panel::sample"] {
            assert_eq!(
                candidate.inspect(name).unwrap()["origin"],
                base.inspect(name).unwrap()["origin"],
                "{name}"
            );
        }
        Migration::default()
            .validate_origins(&base, &candidate)
            .unwrap();
        let result =
            serde_json::to_value(candidate.observe("panel::sample", &[json!(2)]).unwrap()).unwrap();
        assert_eq!(result["result"], 6);
    }
}

#[test]
fn breaking_a_mutual_reference_keeps_both_original_package_identities() {
    let a = "module first : sim
fn count(n:i32)->i32 { if n==0 { 0 } else { second.count(n-1)+1 } }";
    let b = "module second : sim
fn count(n:i32)->i32 { if n==0 { 0 } else { first.count(n-1)+2 } }";
    let base = release(&[COUNTER, a, b]);
    let next = restore(
        base.edit(&json!([{"revise":"first::count","body":"{ n }"}]))
            .unwrap(),
    );
    for name in ["first::count", "second::count"] {
        assert_eq!(
            base.inspect(name).unwrap()["origin"],
            next.inspect(name).unwrap()["origin"]
        );
    }
    let detached = restore(next.remove(&["second"]).unwrap());
    assert_eq!(
        base.inspect("first::count").unwrap()["origin"],
        detached.inspect("first::count").unwrap()["origin"]
    );
    let again = restore(
        detached
            .edit(&json!([{"revise":"first::count","body":"{ n+1 }"}]))
            .unwrap(),
    );
    assert_eq!(
        base.inspect("first::count").unwrap()["origin"],
        again.inspect("first::count").unwrap()["origin"]
    );
    let mut malformed: Value = serde_json::from_str(&again.encode().unwrap()).unwrap();
    malformed["introductions"]["first"]["group"][0]["imports"]["second"]["Local"] = json!(10);
    assert!(
        Release::decode(&malformed.to_string())
            .err()
            .unwrap()
            .contains("引入记录的依赖")
    );
}

#[test]
fn identical_new_closures_remember_which_external_declaration_they_bound() {
    let base = release(&["module app : sim\nfn call(n:i32)->i32 { n }"]);
    let branch = |factor: i32| {
        restore(base.edit(&json!([
        {"add":format!("module lib : sim\nfn adjust(n:i32)->i32 {{ n*{factor} }}"),"path":"lib.fox"},
        {"revise":"app::call","body":"{ let f = fn(x:i32) { #bound lib.adjust(x) }; f(n) }"}
    ])).unwrap())
    };
    let a = branch(2);
    let b = branch(3);
    let left = derived(&a, "app::call");
    let right = derived(&b, "app::call");
    assert_eq!(left["id"], right["id"]);
    assert_ne!(left["origin"], right["origin"]);
    let patch =
        json!([{"patch":"extension::wrap","target":left["id"],"key":"bound","op":"add","value":1}]);
    let added = |release: &Release| {
        restore(release.edit(&patch).unwrap())
            .inspect("extension::wrap")
            .unwrap()["origin"]
            .clone()
    };
    assert_ne!(added(&a), added(&b));
    let revised = restore(
        a.edit(&json!([{"revise":"lib::adjust","body":"{ n+1 }"}]))
            .unwrap(),
    );
    assert_eq!(left["origin"], derived(&revised, "app::call")["origin"]);
    for (release, expected) in [(&a, 4), (&b, 6), (&revised, 3)] {
        let result =
            serde_json::to_value(release.observe("app::call", &[json!(2)]).unwrap()).unwrap();
        assert_eq!(result["result"], expected);
    }
}

#[test]
fn a_whole_call_selector_does_not_hide_a_changed_callee_behind_the_expression_block() {
    let base = release(&["module prices : sim
fn full(n:i32)->i32 { n+3 }
fn half(n:i32)->i32 { n/2 }
fn charge(n:i32)->i32 { #amount full(n) }"]);
    let patched=restore(base.edit(&json!([{"patch":"adj::tax","target":"prices::charge","key":"amount$expr","op":"add","value":1}])).unwrap());
    let mut change = json!([{"revise":"prices::charge","body":"{ #amount half(n) }"}]);
    assert!(patched.edit(&change).err().unwrap().contains("对应未确认"));
    change[0]["targets"] = json!({"adj::tax":"amount$expr"});
    let next = restore(patched.edit(&change).unwrap());
    let answer =
        serde_json::to_value(next.observe("prices::charge", &[json!(10)]).unwrap()).unwrap();
    assert_eq!(answer["result"], 6);
}

#[test]
fn structured_module_state_arguments_must_address_a_name_expression() {
    let base = release(&[COUNTER]);
    let original = "module table : sim
var items<T>: i32 = 0
fn value(x:i32) -> i32 { items<bool> + x }";
    let (_, mut module) = faux::parse_sources(&[source(original, 1)])
        .unwrap()
        .pop()
        .unwrap();
    let entry = base.edit(&json!([{"module":module}])).unwrap();
    let change = base
        .change(&json!([{"add":original, "path":"table.fox"}]))
        .unwrap();
    let persisted = serde_json::from_str(&serde_json::to_string(&change).unwrap()).unwrap();
    assert_eq!(
        entry.version(),
        restore(base.derive(&persisted).unwrap()).version()
    );
    let value = serde_json::to_value(entry.observe("table::value", &[json!(3)]).unwrap()).unwrap();
    assert_eq!(value["result"], 3);
    let (_, ty) = module.state_args.drain().next().unwrap();
    let raw = json!(module);
    let routine = &raw["decls"][1]["kind"]["Routine"];
    for target in [
        &routine["params"][0]["binder"]["id"],
        &routine["params"][0]["ty"]["Named"]["id"],
        &routine["body"]["stmts"][0]["id"],
        &routine["body"]["id"],
    ] {
        let mut malformed = raw.clone();
        malformed["state_args"][target.as_u64().unwrap().to_string()] = json!(ty);
        let err = base.edit(&json!([{"module":malformed}])).err().unwrap();
        assert!(err.contains("状态实参没有绑定到名字表达式"), "{err}");
    }
}

#[test]
fn structured_registration_must_have_room_for_generated_syntax() {
    let base = release(&[COUNTER]);
    for text in [
        "module p : sim
struct Item { rank:i32 }
registry Items: Item
form item for Items { by: rank }
item one by 1",
        "module p : sim
struct Item { rank:i32 }
registry Items: Item
define Items.one = Item { rank: 1 }",
    ] {
        let (_, mut file) = faux::parse_sources(&[source(text, 1)])
            .unwrap()
            .pop()
            .unwrap();
        base.edit(&json!([{"module":file}])).unwrap();
        for left in [0, 1, 4] {
            file.nodes = u32::MAX - left;
            let err = base.edit(&json!([{"module":file}])).err().unwrap();
            assert!(err.contains("节点号耗尽"), "{err}");
        }
    }
    assert_eq!(call(&base), 2);
}

#[test]
fn changing_one_anonymous_body_preserves_its_origin_and_its_siblings() {
    let base = release(&["module counter : sim
fn step(n:i32)->i32 {
    let f = fn(x:i32) { #seed (x + n) }
    let g = fn(y:i32) { y * 2 }
    g(f(3))
}"]);
    let mut names = base.inspect("").unwrap()["definitions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|id| {
            id.as_str()
                .filter(|id| id.contains("#derived"))
                .map(str::to_owned)
        })
        .collect::<Vec<_>>();
    let first = names.remove(
        names
            .iter()
            .position(|name| {
                base.inspect(name).unwrap()["sites"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|site| site["key"] == "seed")
            })
            .unwrap(),
    );
    let second = &names[0];
    let initial = base.inspect(&first).unwrap();
    assert!(initial["editableBody"].is_object());
    let patched = restore(
        base.edit(
            &json!([{"patch":"extra::bonus","target":first,"key":"seed","op":"add","value":1}]),
        )
        .unwrap(),
    );
    assert_eq!(call(&patched), 10);
    let new = json!({"revise":first,"body":"{ #amount (x * 3 + n) }","targets":{"extra::bonus":"amount"}});
    let outer = json!({"revise":"counter::step","body":"{ n + 1 }"});
    for invalid in [
        json!([{"revise":first,"body":"{ #amount (x * 3 + n) }"}]),
        json!([{"revise":first,"body":"{ #seed (missing + n) }"}]),
        json!([{"revise":first,"body":"{ yield; #seed (x + n) }"}]),
        json!([new, outer]),
        json!([outer, new]),
    ] {
        assert!(patched.edit(&invalid).is_err(), "{invalid}");
    }
    let next = restore(patched.edit(&json!([new])).unwrap());
    assert_eq!(call(&next), 22);
    assert_eq!(patched.impact(&next)["reintroduced"], json!([]));
    for name in ["counter::step", &first, second, "extra::bonus"] {
        assert_eq!(
            patched.inspect(name).unwrap()["origin"],
            next.inspect(name).unwrap()["origin"]
        );
    }
    let current = next.inspect(&first).unwrap();
    assert_ne!(current["editableBody"], current["introducedBody"]);
    assert_eq!(current["introducedBody"], initial["editableBody"]);
    let undo =
        json!({"revise":first,"body":current["introducedBody"],"targets":{"extra::bonus":"seed"}});
    let both = restore(
        next.edit(&json!([undo,{"revise":second,"body":"{ y * 3 }"}]))
            .unwrap(),
    );
    assert_eq!(call(&both), 15);
    assert_eq!(patched.impact(&both)["reintroduced"], json!([]));
}

#[test]
fn nested_anonymous_bodies_follow_their_actual_parent_after_its_revision() {
    let base = release(&[COUNTER]);
    let outer = restore(
        base.edit(
            &json!([{"revise":"counter::step","body":"{ let f = fn(x:i32) { x+n }; f(2) }"}]),
        )
        .unwrap(),
    );
    let parent = derived(&outer, "counter::step");
    let next = restore(
        outer
            .edit(
                &json!([{"revise":parent["id"],"body":"{ let g = fn(y:i32) { y * 2 }; g(x+n) }"}]),
            )
            .unwrap(),
    );
    let inner = derived(&next, parent["id"].as_str().unwrap());
    let child = json!({"revise":inner["id"],"body":"{ y * 4 }"});
    let undo = json!({"revise":parent["id"],"body":parent["editableBody"]});
    for overlapping in [json!([undo, child]), json!([child, undo])] {
        let why = next.edit(&overlapping).err().unwrap();
        assert!(why.contains("重叠"), "{why}");
    }
    let edited = restore(next.edit(&json!([child])).unwrap());
    assert_eq!(call(&edited), 12);
    assert_eq!(
        edited.inspect(inner["id"].as_str().unwrap()).unwrap()["introducedBody"],
        inner["editableBody"]
    );
    assert_eq!(next.impact(&edited)["reintroduced"], json!([]));
    let previous = restore(edited.edit(&json!([undo])).unwrap());
    assert_eq!(call(&previous), 3);
    assert!(previous.inspect(inner["id"].as_str().unwrap()).is_err());
    assert_eq!(
        derived(&previous, "counter::step")["origin"],
        parent["origin"]
    );
}

#[test]
fn anonymous_revisions_are_scoped_to_the_containing_advice() {
    let base = release(&[
        COUNTER,
        "module multi : sim
patch wrap on counter.step {
    before { let event = fn(y:i32) { y * 2 }; let ignored = event(2) }
    around(n) { let f = fn(x:i32) { x + 3 }; f(next(n)) }
}",
    ]);
    let first = derived(&base, "multi::wrap");
    let second = derived(&base, "multi::wrap@2");
    assert_ne!(first["id"], second["id"]);
    assert_eq!(second["origin"]["owner"], "multi::wrap@2");
    assert!(second["editableBody"].is_object());
    let update = json!({"revise": second["id"],"body":"{ x + 8 }"});
    let overlap = json!({"revise":"multi::wrap@2","body":"{ next(n) }"});
    assert!(
        base.edit(&json!([overlap, update]))
            .err()
            .unwrap()
            .contains("重叠")
    );
    let next = restore(
        base.edit(&json!([update,{"revise":"multi::wrap","body":"{ let other = 0 }"}]))
            .unwrap(),
    );
    assert_eq!(call(&next), 10);
    assert!(next.inspect(first["id"].as_str().unwrap()).is_err());
    assert_eq!(next.impact(&base)["reintroduced"], json!([]));
    let outer = next.inspect("multi::wrap@2").unwrap();
    assert_ne!(outer["introducedBody"], outer["editableBody"]);
    let cleared = restore(next.edit(&json!([overlap])).unwrap());
    assert_eq!(call(&cleared), 2);
    let encoded: Value = serde_json::from_str(&cleared.encode().unwrap()).unwrap();
    assert!(encoded["introductions"]["multi"]["closures"].is_null());
}

#[test]
fn anonymous_revisions_preserve_the_introduced_generic_state_arguments() {
    let base = release(&["module counter : sim
var count<T>:i32 = 0
fn step(n:i32)->i32 {
    count<bool> = 5
    let f:sim fn(i32)->i32 = fn(x:i32) { count<bool>+x }
    f(n)
}"]);
    let initial = derived(&base, "counter::step");
    let id = initial["id"].as_str().unwrap();
    let next = restore(
        base.edit(&json!([{"revise":id,"body":"{ count<i32>+x }"}]))
            .unwrap(),
    );
    assert_eq!(call(&next), 1);
    let introduced = next.inspect(id).unwrap()["introducedBody"].clone();
    assert_eq!(introduced, initial["editableBody"]);
    assert_eq!(introduced["stateArgs"].as_array().unwrap().len(), 1);
    let undo = restore(
        next.edit(&json!([{"revise":id,"body":introduced}]))
            .unwrap(),
    );
    assert_eq!(call(&undo), 6);
    let mut malformed: Value = serde_json::from_str(&next.encode().unwrap()).unwrap();
    malformed["introductions"]["counter"]["closures"][0]["retained"][0]["derived"]["node"] =
        json!("e9999");
    assert!(
        Release::decode(&malformed.to_string())
            .err()
            .unwrap()
            .contains("引入记录")
    );
}

#[test]
fn each_rebinding_is_checked_for_captures_and_the_same_phase_of_evaluation() {
    let layer = GROWTH.replace("scale(next(n))", "let z = n + 2; scale(next(n))");
    let tip = BONUS.replace("next(x) + 3", "next(x) + host.z");
    let base = release(&[COUNTER, &layer, &tip]);
    let mut edits = json!([{"revise":"growth::wrap","body":"{ let a = #early scale(n); let z = n + 2; a + #late scale(next(n)) }"}]);
    let report = base.preview_with_conflicts(&edits).err().unwrap();
    let options = report["selectors"][0]["candidates"].as_array().unwrap();
    assert_eq!(options.len(), 2, "{report}");
    assert_eq!(options[0]["valid"], false);
    assert!(options[0]["error"].as_str().unwrap().contains("z"));
    assert_eq!(options[1]["valid"], true);
    edits[0]["targets"] = options[1]["targets"].clone();
    assert_eq!(call(&restore(base.edit(&edits).unwrap())), 9);

    let host = release(&["module counter : sim
fn bump(n:i32)->i32 { n + 1 }
fn step(n:i32)->i32 { #old bump(n) }"]);
    let patched = host.edit(&json!([{"patch":"hook::instead","target":"counter::step","key":"old$expr","op":"replace","value":9}])).unwrap();
    let mut update =
        json!([{"revise":"counter::step","body":"{ #fresh bump(n) + #extra bump(n*3) }"}]);
    let report = patched.preview_with_conflicts(&update).err().unwrap();
    let options = report["selectors"][0]["candidates"].as_array().unwrap();
    assert_eq!(options.len(), 2, "{report}");
    for (i, expected) in [13, 11].into_iter().enumerate() {
        assert_eq!(options[i]["valid"], true);
        assert_eq!(options[i]["key"], ["fresh$expr", "extra$expr"][i]);
        assert_eq!(options[i]["references"], json!(["counter::bump"]));
        update[0]["targets"] = options[i]["targets"].clone();
        assert_eq!(call(&restore(patched.edit(&update).unwrap())), expected);
    }
}

#[test]
fn two_replacements_need_joint_rebinding_and_cannot_occupy_the_same_call() {
    let base = release(&[
        "module counter : sim
fn cost(n:i32)->i32 {n+1}
fn step(n:i32)->i32 {#a cost(n)*10+#b cost(n*2)}",
        "module rules : sim
patch large on counter.step at #a {replace(x){7}}
patch small on counter.step at #b {replace(x){4}}",
    ]);
    assert_eq!(call(&base), 74);
    let edits = json!([{"revise":"counter::step","body":"{#first cost(n)*100+#last cost(n+1)}"}]);
    let conflict = base.preview_with_conflicts(&edits).err().unwrap();
    let selectors = conflict["selectors"].as_array().unwrap();
    assert_eq!(selectors.len(), 2);
    for selector in selectors {
        assert!(
            selector["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .all(|c| c["valid"] == false)
        );
    }
    let combined = conflict["combinations"]
        .as_array()
        .unwrap_or_else(|| panic!("{conflict}"));
    assert_eq!(combined.len(), 2, "{conflict}");
    assert_eq!(conflict["combinationSearch"]["checked"], 4);
    assert_eq!(conflict["combinationSearch"]["truncated"], false);
    let mut outcomes = vec![];
    for case in combined {
        assert_eq!(case["change"]["base"], base.version());
        let change = serde_json::from_value(case["change"].clone()).unwrap();
        let next = restore(base.derive(&change).unwrap());
        assert_eq!(case["target"], next.version());
        let choices = case["choices"].as_array().unwrap();
        assert_eq!(choices.len(), 2);
        assert_ne!(choices[0]["key"], choices[1]["key"]);
        for choice in choices {
            let target = next.inspect(choice["clause"].as_str().unwrap()).unwrap();
            assert_eq!(target["editableTarget"]["key"], choice["key"]);
            assert_eq!(choice["references"], json!(["counter::cost"]));
        }
        outcomes.push(call(&next).as_i64().unwrap());
        assert!(next.derive(&change).is_err());
    }
    outcomes.sort();
    assert_eq!(outcomes, [407, 704]);
    assert_eq!(call(&base), 74);
}

#[test]
fn joint_choices_cover_separate_revisions_without_overwriting_supplied_bindings() {
    let base = release(&[
        "module counter : sim
fn inc(n:i32)->i32{n+1}
fn part(n:i32)->i32{#here inc(n)}
fn step(n:i32)->i32{#left inc(n)+#right part(n)}",
        "module rules : sim
patch first on counter.part at #here {map(v){v*2}}
patch second on counter.step at #left {map(v){v+3}}
patch fixed on counter.step at #right {map(v){v+10}}",
    ]);
    let edits = json!([
        {"revise":"counter::part","body":"{#a inc(n)+#b inc(n+2)}"},
        {"revise":"counter::step","body":"{#c inc(n)+#d part(n)}","targets":{"rules::fixed":"d"}}
    ]);
    let conflict = base.preview_with_conflicts(&edits).err().unwrap();
    let combined = conflict["combinations"]
        .as_array()
        .unwrap_or_else(|| panic!("{conflict}"));
    assert_eq!(combined.len(), 4, "{conflict}");
    for item in combined {
        let edits = &item["change"]["edits"];
        assert_eq!(edits[1]["targets"]["rules::fixed"], "d");
        assert!(edits[0]["targets"]["rules::first"].is_string());
        assert!(edits[1]["targets"]["rules::second"].is_string());
        assert_eq!(item["choices"].as_array().unwrap().len(), 2);
        let change = serde_json::from_value(item["change"].clone()).unwrap();
        let next = restore(base.derive(&change).unwrap());
        assert!(matches!(call(&next).as_i64().unwrap(), 23 | 25));
    }
}

#[test]
fn automatic_search_prefers_keeping_unrelated_sites_and_reports_partial_results() {
    let base = release(&[
        "module counter : sim
fn cost(n:i32)->i32 {n+1}
fn step(n:i32)->i32 {#a cost(n)*10+#b cost(n*2)+#fixed cost(0)}",
        "module rules : sim
patch large on counter.step at #a {replace(x){7}}
patch small on counter.step at #b {replace(x){4}}
patch fee on counter.step at #fixed {map(v){v+5}}",
    ]);
    let two = json!([{"revise":"counter::step","body":"{#first cost(n)*100+#last cost(n+1)+#fixed cost(0)}"}]);
    let conflict = base.preview_with_conflicts(&two).err().unwrap();
    let choices = conflict["combinations"].as_array().unwrap();
    assert!(!choices.is_empty());
    for case in choices {
        let targets = &case["change"]["edits"][0]["targets"];
        assert_eq!(targets.as_object().unwrap().len(), 2);
        assert!(targets.get("rules::fee").is_none());
    }
    let body = (0..8)
        .map(|i| format!("#p{i} cost({i})"))
        .collect::<Vec<_>>()
        .join("+");
    let mut many = json!([{"revise":"counter::step","body":format!("{{{body}+#fixed cost(0)}}")}]);
    let conflict = base.preview_with_conflicts(&many).err().unwrap();
    assert_eq!(
        conflict["combinationSearch"],
        json!({"checked":64, "truncated":true})
    );
    many[0]["targets"] = json!({"rules::large":"p7"});
    let conflict = base.preview_with_conflicts(&many).err().unwrap();
    assert!(conflict.get("combinations").is_none());
    let pending = conflict["selectors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["clause"] == "rules::small")
        .unwrap();
    let option = pending["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["key"] == "p6")
        .unwrap();
    assert_eq!(option["valid"], true);
    many[0]["targets"] = option["targets"].clone();
    let next = restore(base.edit(&many).unwrap());
    assert_eq!(call(&next), 38);
}

#[test]
fn repeated_revisions_and_withdrawals_keep_live_references_and_drop_retired_history() {
    let base = release(&["module counter : sim
fn step(n:i32)->i32 { let f = fn(x:i32){#seed (x+n)}; f(2) }"]);
    let parent = derived(&base, "counter::step");
    let owner = parent["id"].as_str().unwrap();
    let tip = json!([{"patch":"extra::tip","target":owner,"key":"seed","op":"add","value":4}]);
    let mut current = restore(base.edit(&tip).unwrap());
    let live = current.inspect("extra::tip").unwrap();
    let descend = json!([{"revise":owner,
        "body":"{ let g = fn(y:i32){ #square (y*y) }; #inner g(x+n) }",
        "targets":{"extra::tip":"inner"}}]);
    let undo =
        json!({"revise":owner,"body":parent["editableBody"],"targets":{"extra::tip":"seed"}});
    let mut dead = None;
    let mut peak = 0;
    let mut sizes = vec![];
    for round in 0..32 {
        let extended = restore(current.edit(&descend).unwrap());
        let child = derived(&extended, owner);
        let nested = child["id"].as_str().unwrap();
        if let Some(retired) = dead.as_deref() {
            assert_ne!(retired, nested);
            assert!(extended.inspect(retired).is_err());
            assert!(
                extended
                    .edit(&json!([{"revise":retired,"body":"{y*4}"}]))
                    .is_err()
            );
        }
        let edit = extended
            .change(&json!([
                {"patch":"second::offset","target":nested,"key":"square","op":"add","value":1},
                {"revise":nested,"body":"{ #square (y*2) }"}
            ]))
            .unwrap();
        let edited = restore(extended.derive(&edit).unwrap());
        assert_eq!(call(&edited), 11);
        assert_eq!(edited.inspect(nested).unwrap()["origin"], child["origin"]);
        assert_eq!(
            edited.inspect("extra::tip").unwrap()["origin"],
            live["origin"]
        );
        assert!(edited.edit(&json!([undo])).is_err());
        let bytes = edited.encode().unwrap();
        peak = peak.max(bytes.len());
        let archived: Value = serde_json::from_str(&bytes).unwrap();
        assert_eq!(
            archived["introductions"]["counter"]["closures"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        current = restore(edited.edit(&json!([undo,{"remove":"second"}])).unwrap());
        assert_eq!(call(&current), 7);
        assert!(current.derive(&edit).is_err());
        assert!(current.inspect(nested).is_err());
        assert!(current.inspect("second::offset").is_err());
        let retained = current.inspect("extra::tip").unwrap();
        assert_eq!(retained["origin"], live["origin"]);
        assert_eq!(retained["editableTarget"], live["editableTarget"]);
        let callback = derived(&current, "counter::step");
        assert_eq!(callback["origin"], parent["origin"]);
        assert_eq!(callback["introducedBody"], parent["editableBody"]);
        let bytes = current.encode().unwrap();
        let raw: Value = serde_json::from_str(&bytes).unwrap();
        let saved = raw["introductions"].as_object().unwrap();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved["counter"]["closures"].as_array().unwrap().len(), 1);
        assert_eq!(
            saved["counter"]["closures"][0]["retained"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        sizes.push(bytes.len());
        if [0, 7, 15, 31].contains(&round) {
            eprintln!(
                "round={} raw={} peak={} high_water={}",
                round + 1,
                bytes.len(),
                peak,
                raw["files"][0][1]["nodes"]
            );
        }
        dead = Some(nested.to_owned());
    }
    // 节点编号可变长，不能为每轮积累一份旧体或选择器。
    assert!(
        sizes.iter().max().unwrap() - sizes.iter().min().unwrap() < 1024,
        "{sizes:?}"
    );
    let clean = restore(current.remove(&["extra"]).unwrap());
    assert_eq!(call(&clean), 3);
    assert_eq!(call(&restore(clean.edit(&tip).unwrap())), 7);
}
