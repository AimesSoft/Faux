use faux::SourceFile;
use faux_pipeline::release::{Observation, Release};
use serde_json::{Value, json};

const BASE: &str = "module ledger : sim
struct Row { count:i32, flag:bool }
var row:Row = default
fn count() -> i32 { row.count }
fn add(n:i32) { row.count += n }
fn via(r:inout Row) { r.count = 5 }
fn sample(direct:bool) -> i32 {
    if direct { add(2) } else { via(&row) }
    count()
}
fn fault() { add(1); row.count = 1/(row.count-1) }
extern fn outside(n:i32)";
const EXT: &str = "module extra : sim
use ledger.*
extend Row { quality:i32=9, adjusted:bool=false }
fn tune() { row.quality += 1 }";
fn base(code: &str) -> Release {
    Release::compile(&[SourceFile {
        path: "ledger.fx".into(),
        text: code.into(),
        is_mod: false,
    }])
    .unwrap()
}
fn owners(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|v| v["owner"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn distinguish_direct_borrowed_and_observed_writes_and_layout_premises() {
    let release = base(BASE);
    let info = release.inspect("ledger::Row.count").unwrap();
    let uses = owners(&info["uses"]);
    assert!(uses.contains(&"ledger::count".to_owned()));
    let writers = owners(&info["writers"]["possible"]);
    assert!(
        writers.contains(&"ledger::add".to_string())
            && writers.contains(&"ledger::via".to_string())
    );
    assert!(!writers.contains(&"ledger::count".to_string()));
    assert!(info["writers"]["observed"].is_null());
    let unknown = info["writers"]["unknown"].as_array().unwrap();
    for kind in ["external", "alias", "inout"] {
        assert!(
            unknown.iter().any(|site| site["kind"] == kind),
            "{unknown:?}"
        );
    }
    assert!(
        info["implementations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["region"] == "ledger::count"),
        "{info}"
    );
    for (direct, writer, n) in [(true, "ledger::add", 2), (false, "ledger::via", 5)] {
        let event =
            serde_json::to_value(release.observe("ledger::sample", &[json!(direct)]).unwrap())
                .unwrap();
        assert_eq!(event["result"], n);
        let record: Observation = serde_json::from_value(event).unwrap();
        let observed = release
            .inspect_observed("ledger::Row.count", &record)
            .unwrap();
        let writes = &observed["writers"]["observed"]["writes"];
        assert_eq!(owners(writes), [writer]);
        assert_eq!(
            writes[0]["write"]["place"]["root"]["Resource"],
            "ledger::row"
        );
        let unchanged = release
            .inspect_observed("ledger::Row.flag", &record)
            .unwrap();
        assert_eq!(unchanged["writers"]["observed"]["writes"], json!([]));
    }
    assert!(
        release
            .observe("ledger::fault", &[])
            .unwrap_err()
            .contains("DivideZero")
    );
}
#[test]
fn extension_fields_report_their_introducing_package_and_external_origin() {
    let initial = base(BASE);
    let edit = json!([{"add":EXT}]);
    let release = initial.edit(&edit).unwrap();
    let release = Release::decode(&release.encode().unwrap()).unwrap();
    let name = "ledger::Row.quality";
    let row = release.inspect("ledger::Row").unwrap();
    assert_eq!(
        row["members"],
        json!([
            "ledger::Row.count",
            "ledger::Row.flag",
            name,
            "ledger::Row.adjusted"
        ])
    );
    let info = release.inspect(name).unwrap();
    assert_eq!(info["origin"]["module"], "extra");
    assert_eq!(info["extension"], true);
    let tune = release.inspect("extra::tune").unwrap();
    assert!(tune["sites"].as_array().unwrap().iter().any(|site| {
        site["references"]
            .as_array()
            .unwrap()
            .contains(&json!(name))
    }));
    let observed = release.observe("extra::tune", &[]).unwrap();
    assert_eq!(
        owners(
            &release.inspect_observed(name, &observed).unwrap()["writers"]["observed"]["writes"]
        ),
        ["extra::tune"]
    );
    let other = base(&BASE.replace("add(2)", "add(3)")).edit(&edit).unwrap();
    assert_ne!(other.inspect(name).unwrap()["origin"], info["origin"]);
    assert!(other.inspect_observed(name, &observed).is_err());
    assert_eq!(
        initial.inspect("ledger::Row.count").unwrap()["origin"],
        release.inspect("ledger::Row.count").unwrap()["origin"]
    );
}

#[test]
fn failed_collection_removals_do_not_report_spurious_writes() {
    let release = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "stock.fx".into(),
        is_mod: false,
        text: "module stock : sim
struct Items { values: [i32], prices: Map<i32, i32> }
var items: Items = default
fn touch() {
    let _ = items.values.pop()
    items.values.push(1)
    let _ = items.values.pop()
    let _ = items.prices.remove(1)
    items.prices[1] = 2
    let _ = items.prices.remove(1)
}"
        .into(),
    }]))
    .unwrap();
    let record = release.observe("stock::touch", &[]).unwrap();
    for member in ["values", "prices"] {
        let info = release
            .inspect_observed(&format!("stock::Items.{member}"), &record)
            .unwrap();
        let writes = &info["writers"]["observed"]["writes"];
        assert_eq!(owners(writes), ["stock::touch", "stock::touch"], "{info}");
    }
}

#[test]
fn whole_value_stores_report_only_actual_nested_records_in_observations() {
    let text = r#"module ledger : sim
struct Line { qty:i32 }
enum Choice { None, Some(Line) }
struct Cart { lines:[Choice]=[] }
struct Order { cart:Cart, tag:i32 }
var order:Order=default
var rows:Map<i32,Choice> = Map()
fn replace(n:i32) { order=Order { cart:Cart{ lines:[Choice.Some(Line{qty:n})] },tag:1 } }
fn nothing() { order=Order { cart:Cart{ lines:[Choice.None] },tag:1 } }
fn tag() { order.tag=1 }
fn clear() { order.cart.lines.clear() }
fn through(f:sim fn(i32)) { f(3) }
fn indirect() { through(replace) }
fn change_case() { replace(1); nothing() }
fn mixed() {
    replace(1)
    order.cart.lines.push(Choice.None)
    let _=order.cart.lines.pop()
    clear()
    rows[1]=Choice.Some(Line{qty:5})
    rows[2]=Choice.None
    let _=rows.remove(2)
    let _=rows.remove(1)
}
"#;
    let release = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "ledger.fx".into(),
        text: text.into(),
        is_mod: false,
    }]))
    .unwrap();
    let field = "ledger::Line.qty";
    let report = release.inspect(field).unwrap();
    let possible = owners(&report["writers"]["possible"]);
    assert!(possible.contains(&"ledger::replace".to_string()));
    assert!(possible.contains(&"ledger::mixed".to_string()));
    assert!(!possible.contains(&"ledger::tag".to_string()));
    assert!(!possible.contains(&"ledger::through".to_string()));
    assert!(
        report["writers"]["unknown"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["kind"] == "indirect" && item["owner"] == "ledger::through")
    );
    let written = |name: &str| {
        let log = release.observe(&format!("ledger::{name}"), &[]).unwrap();
        let report = release.inspect_observed(field, &log).unwrap();
        owners(&report["writers"]["observed"]["writes"])
    };
    assert!(written("nothing").is_empty());
    assert!(written("tag").is_empty());
    assert!(written("clear").is_empty());
    assert_eq!(written("indirect"), ["ledger::replace"]);
    assert_eq!(
        written("change_case"),
        ["ledger::replace", "ledger::nothing"]
    );
    assert_eq!(
        written("mixed"),
        [
            "ledger::replace",
            "ledger::clear",
            "ledger::mixed",
            "ledger::mixed"
        ]
    );
}

#[test]
fn offline_observation_checks_root_identity_and_copyable_inputs_and_results() {
    let release = base(
        r#"module ledger : sim
struct Box { hooks:[escaping fn(i32)->i32] }
struct Balance { amount:i32 }
var balance:Balance=default
private fn secret()->i32 { balance.amount=7; balance.amount }
fn exported()->i32 { secret() }
task pending() { balance.amount=1; yield; balance.amount=2 }
fn dispatch(box:Box) -> i32 { box.hooks[0](1) }
fn action() -> Box {
    let bias = 10
    let f:escaping fn(i32)->i32=fn(x:i32){x+bias}
    Box{hooks:[f]}
}
"#,
    );
    let release = release
        .edit(&json!([{"add":"module rules : sim\npatch wrap on ledger.exported { around { next()+1 } }"}]))
        .unwrap();
    let report = release.inspect("ledger::action").unwrap();
    let inner = report["anonymous"][0].as_str().unwrap();
    for entry in ["ledger::secret", "rules::wrap", inner] {
        let reason = release.observe(entry, &[]).unwrap_err();
        assert!(
            reason.contains("无效的根入口") && reason.contains(entry),
            "{reason}"
        );
    }
    for (entry, args) in [
        ("ledger::action", vec![]),
        ("ledger::dispatch", vec![json!({"hooks":[]})]),
        ("ledger::dispatch", vec![json!({"hooks":[{"$closure":1}]})]),
    ] {
        let reason = release.observe(entry, &args).unwrap_err();
        assert!(
            reason.contains("不能按值复制") && reason.contains(entry),
            "{reason}"
        );
    }
    for (entry, writer, result, suspended) in [
        ("ledger::exported", "ledger::secret", json!(8), false),
        ("ledger::pending", "ledger::pending", Value::Null, true),
    ] {
        let log = release.observe(entry, &[]).unwrap();
        assert_eq!(json!(log)["suspended"], suspended);
        assert_eq!(json!(log)["result"], result);
        let report = release
            .inspect_observed("ledger::Balance.amount", &log)
            .unwrap();
        assert_eq!(owners(&report["writers"]["observed"]["writes"]), [writer]);
    }
}

#[path = "../../compiler/tests/support/mod.rs"]
mod support;

#[test]
fn component_writes_follow_actual_installations_and_ignore_absent_components() {
    let text = r#"module schedule : sim
use std.game.*
struct Scan { amount:i32 }
struct Batch { received:[Scan] }
impl Component for Batch {}
struct Empty { count:i32 }
impl Component for Empty {}
fn assign(row:Entity) { row.add(Batch{received:[Scan{amount:1}]}) }
fn clear(row:Entity) { row.add(Batch{received:[]}) }
fn remove(row:Entity) { row.remove::<Batch>() }
fn drop_row(row:Entity) { destroy(row) }
fn sample() {
    let row=spawn()
    let other=spawn(Empty{ count:2 })
    remove(row)
    assign(row)
    clear(row)
    remove(row)
    remove(row)
    assign(row)
    drop_row(other)
    drop_row(row)
}
"#;
    let release = Release::compile(&faux::library::complete(vec![
        support::runner(),
        SourceFile {
            path: "schedule.fx".into(),
            text: text.into(),
            is_mod: false,
        },
    ]))
    .unwrap();
    let log = release.observe("schedule::sample", &[]).unwrap();
    let deep = release
        .inspect_observed("schedule::Scan.amount", &log)
        .unwrap();
    let possible = owners(&deep["writers"]["possible"]);
    for name in ["assign", "clear", "remove", "drop_row"] {
        assert!(
            possible.contains(&format!("schedule::{name}")),
            "{possible:?}"
        );
    }
    // 初次安装、替换撤下的旧安装、再次安装和最后销毁。空数组不包含 Scan。
    let events = &deep["writers"]["observed"]["writes"];
    assert_eq!(
        owners(events),
        [
            "schedule::assign",
            "schedule::clear",
            "schedule::assign",
            "schedule::drop_row"
        ]
    );
    let batch = release
        .inspect_observed("schedule::Batch.received", &log)
        .unwrap();
    let events = &batch["writers"]["observed"]["writes"];
    assert_eq!(
        owners(events),
        [
            "schedule::assign",
            "schedule::clear",
            "schedule::clear",
            "schedule::remove",
            "schedule::assign",
            "schedule::drop_row"
        ]
    );
    let installation = |i: usize| &events[i]["write"]["place"]["root"]["Component"];
    assert_eq!(installation(0)[1], "schedule::Batch");
    assert_eq!(installation(0), installation(1));
    assert_eq!(installation(2), installation(3));
    assert_eq!(installation(4), installation(5));
    assert_ne!(installation(0), installation(2));
    assert_ne!(installation(2), installation(4));
}

#[test]
fn a_closed_over_copy_is_not_an_addressable_field_inside_the_callback() {
    let text = r#"module ledger : sim
struct Record { amount:i32 }
struct Hooks { actions:[escaping fn(i32)->i32] }
var hooks:Hooks=default
fn install(n:i32) {
    let captured=Record{amount:n}
    let f:escaping fn(i32)->i32=fn(x:i32){x+captured.amount}
    hooks.actions.push(f)
}
fn call(n:i32)->i32 { hooks.actions[0](n) }
"#;
    let release = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "ledger.fx".into(),
        text: text.into(),
        is_mod: false,
    }]))
    .unwrap();
    let field = "ledger::Record.amount";
    let log = release.observe("ledger::install", &[json!(8)]).unwrap();
    let report = release.inspect_observed(field, &log).unwrap();
    assert_eq!(report["writers"]["observed"]["writes"], json!([]));
    let lambda = &release.inspect("ledger::install").unwrap()["anonymous"][0];
    assert!(
        report["writers"]["unknown"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["kind"] == "closureEnvironment" && u["owner"] == *lambda)
    );
    let hooks = release
        .inspect_observed("ledger::Hooks.actions", &log)
        .unwrap();
    assert_eq!(
        owners(&hooks["writers"]["observed"]["writes"]),
        ["ledger::install"]
    );
    let mut instance = release.instantiate().unwrap();
    instance.observe_field(field, 1).unwrap();
    instance.invoke("ledger::install", &[json!(8)]).unwrap();
    let report = instance.inspect(field).unwrap();
    assert_eq!(
        report["writers"]["observed"]["segments"][0]["writes"],
        json!([])
    );
    assert_eq!(instance.invoke("ledger::call", &[json!(3)]).unwrap(), 11);
}

#[test]
fn disabled_clauses_and_shared_conditions_have_lexical_field_uses_separate_from_active_writers() {
    let host = "module ledger : sim
struct Row { count:i32, flag:bool }
var row:Row=default
fn total()->i32{2}";
    let extra = "module extra : sim
use ledger.*
patch pair when row.flag on total {map(v){v*2},map(v){v+1}}
patch staged when false on total { before {row.count+=1} }";
    let initial = base(host).edit(&json!([{"add":extra}])).unwrap();
    let info = initial.inspect("ledger::Row.flag").unwrap();
    assert_eq!(owners(&info["uses"]), ["extra::pair"], "{}", info["uses"]);
    let site = &info["uses"][0];
    assert_eq!(site["kind"], "condition");
    let inactive = initial.inspect("ledger::Row.count").unwrap();
    assert!(owners(&inactive["uses"]).contains(&"extra::staged".to_owned()));
    assert!(owners(&inactive["writers"]["possible"]).is_empty());
    let activate = json!([{"patch":"more::apply","target":site["owner"],"key":site["key"],"op":"replace","value":true}]);
    let revised = initial.edit(&activate).unwrap();
    let mut instance = revised.instantiate().unwrap();
    assert_eq!(instance.invoke("ledger::total", &[]).unwrap(), 6);
    let with_writer = revised
        .edit(&json!([{"revise":"extra::staged","condition":true,"body":"{true}"}]))
        .unwrap();
    let active = with_writer.inspect("ledger::Row.count").unwrap();
    assert_eq!(owners(&active["writers"]["possible"]), ["extra::staged"]);
}

#[test]
fn field_reads_of_values_and_places_report_distinct_editable_expression_keys() {
    let text = "module stock : sim
struct Row { qty:i32 }
var row:Row=Row{qty:3}
fn default_row()->Row {Row{qty:4}}
fn from_store()->i32 {row.qty}
fn from_value()->i32 {default_row().qty}
fn from_label()->i32 {#rate default_row().qty}
fn from_local()->i32 { let copy=default_row(); copy.qty }
const saved:i32=from_value()
fn frozen()->i32 {saved}";
    let initial = base(text);
    let qty = initial.inspect("stock::Row.qty").unwrap();
    for (owner, expected) in [
        ("from_store", 6),
        ("from_value", 7),
        ("from_label", 7),
        ("from_local", 7),
    ] {
        let target = format!("stock::{owner}");
        let sites = qty["uses"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["owner"] == target)
            .collect::<Vec<_>>();
        assert_eq!(sites.len(), 1, "{qty}");
        let site = sites[0];
        let update = json!([{"patch":"bonus::raise","target":site["owner"],"key":site["key"],"op":"add","value":3}]);
        let edited = initial
            .edit(&update)
            .unwrap_or_else(|e| panic!("{owner} {update} {e}"));
        let revised = Release::decode(&edited.encode().unwrap()).unwrap();
        let info = revised.inspect("stock::Row.qty").unwrap();
        assert!(
            info["uses"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["owner"] == target && s["key"] == site["key"])
        );
        let mut instance = revised.instantiate().unwrap();
        assert_eq!(instance.invoke(&target, &[]).unwrap(), expected);
        assert_eq!(
            instance.invoke("stock::frozen", &[]).unwrap(),
            if owner == "from_value" { 7 } else { 4 }
        );
    }
}

#[test]
fn a_label_cannot_silently_move_a_layer_to_another_field_with_the_same_type() {
    let host = "module stock : sim
struct Row { qty:i32, cost:i32 }
var row:Row=Row{qty:3,cost:10}
fn fresh()->Row {Row{qty:4,cost:20}}
fn from_store()->i32 {#rate row.qty}
fn from_value()->i32 {#rate fresh().qty}";
    let root = base(host);
    for (owner, receiver, expected) in [("from_store", "row", 13), ("from_value", "fresh()", 23)] {
        let target = format!("stock::{owner}");
        let fee = root
            .edit(&json!([{"patch":"more::fee","target":target,"key":"rate","op":"add","value":3}]))
            .unwrap();
        let mut revise = json!([{"revise":target,"body":format!("{{ #rate {receiver}.cost }}")}]);
        let conflict = fee
            .preview_with_conflicts(&revise)
            .err()
            .unwrap_or_else(|| panic!("silent rebind {target}"));
        let options = conflict["selectors"][0]["candidates"].as_array().unwrap();
        let proposal = options
            .iter()
            .find(|c| c["valid"] == true && c["key"] == "rate")
            .unwrap_or_else(|| panic!("{conflict}"));
        assert_eq!(proposal["references"], json!(["stock::Row.cost"]));
        revise[0]["targets"] = proposal["targets"].clone();
        let moved = fee.edit(&revise).unwrap();
        assert_eq!(
            moved.instantiate().unwrap().invoke(&target, &[]).unwrap(),
            expected
        );
        let mut edit = json!([{"revise":target,"body":format!("{{ {receiver}.qty }}")}]);
        let conflict = moved.preview_with_conflicts(&edit).err().unwrap();
        let valid = conflict["selectors"][0]["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["valid"] == true)
            .unwrap_or_else(|| panic!("{conflict}"));
        edit[0]["targets"] = valid["targets"].clone();
        let back = moved.edit(&edit).unwrap();
        assert_eq!(
            back.instantiate().unwrap().invoke(&target, &[]).unwrap(),
            if owner == "from_store" { 6 } else { 7 }
        );
    }
}
