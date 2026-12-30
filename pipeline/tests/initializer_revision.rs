use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::{Value, json};

const HOST: &str = "module bill : sim
const step:i32 = 2
fn leaf()->i32 { step }
fn total()->i32 { #sum leaf() + 1 }
fn sibling()->i32 { 11 }";
const EXTRA: &str = "module sale : sim
const active:bool = false
patch tweak when active on bill.total at #sum { around() { next()+4 } }
patch raise on bill.step { add 3 }";

fn restore(program: Release) -> Release {
    let encoded = program.encode().unwrap();
    let decoded = Release::decode(&encoded).unwrap();
    assert_eq!(program.version(), decoded.version());
    decoded
}

fn base(source: &str) -> Release {
    Release::compile(&[SourceFile {
        path: "absent/billing.fox".into(),
        text: source.into(),
        is_mod: false,
    }])
    .unwrap()
}
fn run(program: &Release, entry: &str) -> Value {
    serde_json::to_value(program.observe(entry, &[]).unwrap()).unwrap()["result"].clone()
}
fn edited(base: &Release, edits: Value) -> Release {
    let change = base.change(&edits).unwrap();
    restore(base.derive(&change).unwrap())
}

#[test]
fn folded_constants_and_adjustments_can_be_revised_under_their_original_declaration() {
    let base = edited(&base(HOST), json!([{"add":EXTRA}]));
    let next = edited(
        &base,
        json!([
            {"revise":"bill::step","body":"{ 5 }"},
            {"revise":"sale::raise","body":"{ 7 }"}
        ]),
    );
    assert_eq!(run(&base, "bill::total"), 6);
    assert_eq!(run(&next, "bill::total"), 13);
    let changed = base.impact(&next);
    let mut restore = vec![];
    for name in ["bill::step", "sale::raise"] {
        let old = base.inspect(name).unwrap();
        let current = next.inspect(name).unwrap();
        assert_eq!(old["origin"], current["origin"]);
        assert_ne!(old["revision"], current["revision"]);
        assert_eq!(current["introducedBody"], old["editableBody"]);
        restore.push(json!({"revise":name, "body":current["introducedBody"]}));
        assert!(
            next.edit(&json!([{"revise":name,"body":"{ true }"}]))
                .is_err()
        );
        assert!(
            next.edit(&json!([{"revise":name,"body":current["editableBody"]}]))
                .is_err()
        );
    }
    for name in ["bill::step", "sale::raise", "bill::leaf", "bill::total"] {
        assert!(
            changed["affected"]
                .as_array()
                .unwrap()
                .contains(&json!(name)),
            "{changed}"
        );
    }
    assert!(
        !changed["affected"]
            .as_array()
            .unwrap()
            .contains(&json!("bill::sibling"))
    );
    let back = edited(&next, Value::Array(restore));
    assert_eq!(run(&back, "bill::total"), 6);
}

#[test]
fn switching_a_clause_off_and_on_preserves_the_target_binding_and_all_sibling_identities() {
    let base = edited(&base(HOST), json!([{"add":EXTRA}]));
    let silent = edited(
        &base,
        json!([{"revise":"sale::tweak","body":"{ next()+10 }"}]),
    );
    let on = edited(
        &silent,
        json!([{"revise":"sale::active","body":"{ true }"}]),
    );
    let off = edited(&on, json!([{"revise":"sale::active","body":"{ false }"}]));
    for (version, active, amount) in [
        (&base, false, 6),
        (&silent, false, 6),
        (&on, true, 16),
        (&off, false, 6),
    ] {
        let tweak = version.inspect("sale::tweak").unwrap();
        assert_eq!(tweak["condition"]["enabled"], active);
        assert_eq!(tweak["condition"]["target"]["key"], "sum");
        assert_eq!(tweak["condition"]["target"]["decl"]["name"], "total");
        assert_eq!(tweak["condition"]["references"][0]["name"], "active");
        assert_eq!(
            tweak["origin"],
            base.inspect("sale::tweak").unwrap()["origin"]
        );
        assert_eq!(
            version.inspect("sale::raise").unwrap()["origin"],
            base.inspect("sale::raise").unwrap()["origin"]
        );
        assert_eq!(
            version.inspect("bill::total").unwrap()["layers"]
                .as_array()
                .unwrap()
                .len(),
            usize::from(active)
        );
        assert!(
            version.inspect("sale::active").unwrap()["uses"]
                .as_array()
                .unwrap()
                .iter()
                .any(|u| u["owner"] == "sale::tweak" && u["kind"] == "condition")
        );
        assert_eq!(run(version, "bill::total"), amount);
    }
    let mut edit = json!([{"revise":"bill::total","body":"{ #sum sibling() + 1 }"}]);
    assert!(off.edit(&edit).err().unwrap().contains("对应未确认"));
    edit[0]["targets"] = json!({"sale::tweak":"sum"});
    let rebound = edited(&off, edit);
    let enabled = edited(
        &rebound,
        json!([{"revise":"sale::active","body":"{ true }"}]),
    );
    assert_eq!(run(&enabled, "bill::total"), 22);
    assert!(
        off.edit(&json!([{"revise":"sale::active","body":"{ active }"}]))
            .err()
            .unwrap()
            .contains("循环依赖")
    );
}

#[test]
fn generators_are_rechecked_before_rebuilding_a_registry() {
    let source = r#"module stock : sim
stage seed
struct Item { n:i32 }
registry Stock: Item
generate supply in seed { define Stock["supplied"] = Item { n: 6 } }
fn total() -> i32 {
    var amount = 0
    for (_, item) in Stock { amount += item.n }
    amount
}"#;
    let first = base(source);
    let supply = first.inspect("stock::supply").unwrap();
    let next = edited(
        &first,
        json!([{"revise":"stock::supply","body":r#"{ define Stock["supplied"] = Item { n: 17 } }"#}]),
    );
    assert_eq!(
        supply["origin"],
        next.inspect("stock::supply").unwrap()["origin"]
    );
    assert_eq!(supply["registrations"][0]["entry"], "supplied");
    assert_eq!(run(&first, "stock::total"), 6);
    assert_eq!(run(&next, "stock::total"), 17);
    let original = edited(
        &next,
        json!([{"revise":"stock::supply","body":supply["editableBody"]}]),
    );
    assert_eq!(run(&original, "stock::total"), 6);
    assert!(
        next.edit(&json!([{"revise":"stock::supply","body":"{ yield }"}]))
            .is_err()
    );
}

#[test]
fn a_disabled_clause_does_not_silently_rebind_across_an_unrelated_republication() {
    let root = base("module app : sim\nfn stable()->i32 { 11 }");
    let condition = "module sale : sim
const active:bool = false
patch tweak when active on bill.total at #sum { around() { next()+4 } }";
    let before = edited(&root, json!([{"add":HOST},{"add":condition}]));
    let replacement = HOST.replace("step:i32 = 2", "step:i32 = 20");
    let other = edited(&root, json!([{"add":replacement},{"add":condition}]));
    assert_ne!(
        before.inspect("sale::tweak").unwrap()["origin"],
        other.inspect("sale::tweak").unwrap()["origin"]
    );
    let err = before
        .edit(&json!([{"remove":"bill"},{"add":replacement}]))
        .err()
        .unwrap();
    assert!(err.contains("仍依赖已撤销的 bill"), "{err}");
}

#[test]
fn a_dormant_wrapper_and_its_nested_edits_keep_typed_sites_and_dependencies() {
    let rates = "module rates : sim
fn scale(n:i32)->i32 { 2*n }
fn other(n:i32)->i32 { 3*n }";
    let tweak = "module sale : sim
const active:bool = false
patch tweak when active on bill.total { around() { #charge rates.scale(next()) } }";
    let dependent = "module extra : sim
patch tip on sale.tweak at #charge { around(n) { next(n)+3 } }";
    let start = edited(&base(HOST), json!([{"add":rates},{"add":tweak}]));
    let quiet = start.inspect("sale::tweak").unwrap();
    assert!(quiet["sites"].as_array().unwrap().iter().any(|node| {
        node["key"] == "charge"
            && node["references"]
                .as_array()
                .unwrap()
                .contains(&json!("rates::scale"))
    }));
    assert!(
        start
            .edit(&json!([{"remove":"rates"},{"add":rates.replace("2*n","9*n")}]))
            .is_err()
    );
    let nested = edited(&start, json!([{"add":dependent}]));
    let mut change = json!([{"revise":"sale::tweak","body":"{ #charge rates.other(next()) }"}]);
    assert!(nested.edit(&change).err().unwrap().contains("对应未确认"));
    change[0]["targets"] = json!({"extra::tip":"charge"});
    let changed = edited(&nested, change);
    let enabled = edited(
        &changed,
        json!([{"revise":"sale::active","body":"{ true }"}]),
    );
    let off = edited(
        &enabled,
        json!([{"revise":"sale::active","body":"{ false }"}]),
    );
    let original = edited(
        &off,
        json!([{"revise":"sale::tweak","body":quiet["editableBody"],"targets":{"extra::tip":"charge"}},{"revise":"sale::active","body":"{ true }"}]),
    );
    let origin = nested.inspect("extra::tip").unwrap()["origin"].clone();
    let activation = changed.impact(&enabled);
    assert_eq!(activation["changed"], json!(["sale::active"]));
    assert!(
        activation["affected"]
            .as_array()
            .unwrap()
            .contains(&json!("bill::total"))
    );
    assert_eq!(
        changed.inspect("sale::tweak").unwrap()["revision"],
        enabled.inspect("sale::tweak").unwrap()["revision"]
    );
    for (program, active, expected) in [
        (&nested, false, 3),
        (&changed, false, 3),
        (&enabled, true, 12),
        (&off, false, 3),
        (&original, true, 9),
    ] {
        assert_eq!(run(program, "bill::total"), expected);
        let tip = program.inspect("extra::tip").unwrap();
        assert_eq!(tip["origin"], origin);
        assert_eq!(tip["definition"]["target"]["key"], "charge");
        assert_eq!(tip["active"], active);
        assert_eq!(
            program.inspect("sale::tweak").unwrap()["layers"]
                .as_array()
                .unwrap()
                .len(),
            usize::from(active)
        );
        assert_eq!(
            program.modules().iter().flat_map(|m| &m.patches).count(),
            usize::from(active) * 2
        );
    }
    let structural = edited(
        &start,
        json!([{"patch":"extra::override","target":"sale::tweak","key":"charge","op":"replace","value":88}]),
    );
    assert_eq!(run(&structural, "bill::total"), 3);
    let published = edited(
        &structural,
        json!([{"revise":"sale::active","body":"{ true }"}]),
    );
    assert_eq!(run(&published, "bill::total"), 88);
}

#[test]
fn closures_in_a_dormant_second_advice_have_a_revision_but_no_execution_entry() {
    let patch = "module sale : sim
const active:bool=false
patch tweak when active on bill.total {
    before {}
    around() { let f = fn(n:i32) { n+3 }; f(next()) }
}";
    let start = edited(&base(HOST), json!([{"add":patch}]));
    let owner = start.inspect("sale::tweak@2").unwrap();
    let id = owner["anonymous"][0].as_str().unwrap();
    let original = start.inspect(id).unwrap();
    assert_eq!(original["origin"]["owner"], "sale::tweak@2");
    assert_eq!(original["active"], false);
    assert!(
        start
            .modules()
            .iter()
            .flat_map(|m| &m.decls)
            .all(|d| d.id.derivation().is_none())
    );
    let revised = edited(&start, json!([{"revise":id,"body":"{ n+7 }"}]));
    let enabled = edited(
        &revised,
        json!([{"revise":"sale::active","body":"{ true }"}]),
    );
    let back = edited(
        &enabled,
        json!([{"revise":id,"body":original["editableBody"]}]),
    );
    for (p, active, result) in [
        (&start, false, 3),
        (&revised, false, 3),
        (&enabled, true, 10),
        (&back, true, 6),
    ] {
        assert_eq!(run(p, "bill::total"), result);
        let now = p.inspect(id).unwrap();
        assert_eq!(original["origin"], now["origin"]);
        assert_eq!(now["active"], active);
        assert_eq!(now["introducedBody"], original["editableBody"]);
    }
}

#[test]
fn a_shared_when_expression_has_a_distinct_revision_and_checked_body() {
    let conditional = "module sale : sim
const active:bool=false
var flag:bool=false
fn allow()->bool { flag }
fn force()->bool { flag=true; true }
fn set() { flag=true }
patch pair when active on bill.total { map(v) { v*2 }, map(v) { v+5 } }";
    let initial = edited(&base(HOST), json!([{"add":conditional}]));
    let original = initial.inspect("sale::pair").unwrap();
    let peer = initial.inspect("sale::pair@2").unwrap();
    assert!(original["condition"]["editableBody"].is_object());
    assert_eq!(original["condition"], peer["condition"]);
    let change = |owner: &str, body: &str| json!({"revise":owner,"condition":true,"body":body});
    for invalid in [
        json!([change("sale::pair", "{ active }")]),
        json!([change("sale::pair", "{ 3 }")]),
        json!([change("sale::pair", "{ force() }")]),
        json!([
            change("sale::pair", "{ true }"),
            change("sale::pair@2", "{ false }")
        ]),
        json!([change("bill::total", "{ true }")]),
        json!([{"revise":"sale::pair","condition":true,"parameter":"v","body":"{ true }"}]),
    ] {
        assert!(initial.edit(&invalid).is_err(), "{invalid}");
    }
    let switched = edited(&initial, json!([change("sale::pair@2", "{ true }")]));
    assert_eq!(run(&initial, "bill::total"), 3);
    assert_eq!(run(&switched, "bill::total"), 16);
    assert_ne!(
        original["revision"],
        switched.inspect("sale::pair").unwrap()["revision"]
    );
    let dynamic = edited(
        &switched,
        json!([
            change("sale::pair","{ allow() }"),
            {"revise":"sale::pair@2","body":"{ v+6 }"}
        ]),
    );
    let query = dynamic.inspect("sale::pair@2").unwrap();
    assert_eq!(peer["origin"], query["origin"]);
    assert_eq!(
        peer["condition"]["editableBody"],
        query["condition"]["introducedBody"]
    );
    assert!(query["condition"]["enabled"].is_null());
    let mut instance = dynamic.instantiate().unwrap();
    assert_eq!(instance.invoke("bill::total", &[]).unwrap(), 3);
    instance.invoke("sale::set", &[]).unwrap();
    assert_eq!(instance.invoke("bill::total", &[]).unwrap(), 18);
    let off = edited(
        &dynamic,
        json!([{"revise":"sale::pair","condition":true,"body":query["condition"]["introducedBody"]}]),
    );
    assert_eq!(run(&off, "bill::total"), 3);
    assert_eq!(
        off.inspect("sale::pair").unwrap()["condition"]["enabled"],
        false
    );
}

#[test]
fn a_lambda_in_a_when_expression_can_be_edited_separately_from_the_advice() {
    let conditional = "module sale : sim
fn accepted(f:fn(i32)->bool)->bool { f(1) }
patch test when accepted(fn(n:i32) { n<0 }) on bill.total { map(v) { v+1 } }";
    let initial = edited(&base(HOST), json!([{"add":conditional}]));
    let user = initial.inspect("sale::test").unwrap();
    let id = user["anonymous"][0].as_str().unwrap();
    let lambda = initial.inspect(id).unwrap();
    assert_eq!(lambda["origin"]["condition"], true);
    assert!(lambda["editableBody"].is_object());
    let update = json!({"revise":id,"body":"{ n>0 }"});
    assert!(
        initial
            .edit(&json!([update,{"revise":"sale::test","condition":true,"body":"{ true }"}]))
            .is_err()
    );
    let enabled = edited(
        &initial,
        json!([update, {"revise":"sale::test","body":"{ v+7 }"}]),
    );
    assert_eq!(run(&initial, "bill::total"), 3);
    assert_eq!(run(&enabled, "bill::total"), 10);
    let revised = enabled.inspect(id).unwrap();
    assert_eq!(lambda["origin"], revised["origin"]);
    assert_eq!(lambda["editableBody"], revised["introducedBody"]);
    let restored = edited(
        &enabled,
        json!([{"revise":id,"body":revised["introducedBody"]}]),
    );
    assert_eq!(run(&restored, "bill::total"), 3);
}

fn reference(texts: &[&str], name: &str) -> i64 {
    let sources = texts
        .iter()
        .enumerate()
        .map(|(i, text)| SourceFile {
            path: format!("{i}.fox"),
            text: (*text).into(),
            is_mod: i > 0,
        })
        .collect::<Vec<_>>();
    let mut reference = faux::run::Session::new(faux::build(&sources).unwrap().code, &[]).unwrap();
    match reference.call(name, vec![]).unwrap() {
        faux::code::Value::Int(value) => value.try_into().unwrap(),
        other => panic!("expected integer, got {other:?}"),
    }
}

#[test]
fn conditions_use_the_composed_value_of_direct_and_transitive_constants() {
    for (original, enabled, expected) in [("false", "true", 8), ("true", "false", 3)] {
        let package = format!(
            "module sale : sim
const requested:bool={original}
const active:bool=requested and true
patch tweak when active on bill.total {{ map(v) {{ v+5 }} }}"
        );
        let switch = format!(
            "module policy : sim
patch force on sale.requested {{ replace {{ {enabled} }} }}"
        );
        let initial = edited(&base(HOST), json!([{"add":package}]));
        let modified = edited(&initial, json!([{"add":switch}]));
        assert_eq!(
            reference(&[HOST, &package, &switch], "bill.total"),
            expected
        );
        assert_eq!(run(&modified, "bill::total"), expected);
        let restored = edited(&modified, json!([{"remove":"policy"}]));
        assert_eq!(run(&initial, "bill::total"), run(&restored, "bill::total"));
    }
}

#[test]
fn a_woven_replacement_and_a_map_leave_the_condition_dependent_on_the_loaded_value() {
    let sale = "module sale : sim
const active:bool=false
patch tweak when active on bill.total { map(v){ v+5 } }";
    let replace = "module policy : sim
patch force on sale.active { replace { #flag false } }";
    let nested = "module override_policy : sim
patch tweak on policy.force at expr #flag { replace { true } }";
    let map = "module policy : sim
patch force on sale.active { map(v) { not v } }";
    for input in [vec![HOST, sale, replace, nested], vec![HOST, sale, map]] {
        assert_eq!(reference(&input, "bill.total"), 8);
        let edits = input[1..].iter().map(|text| json!({"add":text})).collect();
        let modified = edited(&base(HOST), Value::Array(edits));
        assert_eq!(
            modified.inspect("sale::tweak").unwrap()["condition"]["enabled"],
            Value::Null
        );
        assert_eq!(run(&modified, "bill::total"), 8);
    }
}
