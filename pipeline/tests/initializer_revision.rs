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
        path: "absent/billing.fx".into(),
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
