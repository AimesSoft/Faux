#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::SourceFile;
use faux_exec::{
    model::{Place, Root},
    reference::{FrameMeter, Session},
};
use faux_pipeline::{FaultMap, Script, load_modules};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn base_sources(extra: Vec<SourceFile>) -> Vec<SourceFile> {
    let mut sources = vec![support::runner(), SourceFile {
        path: "std/core.fox".into(),
        text: include_str!("../../std/core.fox").into(),
        is_mod: false,
    }];
    sources.extend(extra);
    sources
}

fn default_script() -> Script {
    serde_json::from_value(json!({ "frames": 1 })).unwrap()
}

fn run_single_frame(sources: Vec<SourceFile>) -> (faux_pipeline::Loaded, BTreeMap<String, Value>) {
    let hosts = sources.iter().filter(|s| !s.is_mod).count();
    let artifacts = faux::emit_artifacts(&sources).unwrap_or_else(|e| panic!("编译失败：{e:?}"));
    let loaded = load_modules(artifacts, hosts, &default_script())
        .unwrap_or_else(|e| panic!("装载失败：{e}"));
    loaded.program.check().unwrap();
    let mut session = Session::new(&loaded.program).unwrap();
    for system in loaded.systems() {
        session
            .root(
                system,
                0,
                false,
                FrameMeter {
                    budget: 1_000_000,
                    fuel: 1_000_000,
                },
            )
            .unwrap()
            .unwrap_or_else(|fault| panic!("系统 `{system}` 故障：{:?}", loaded.resolve_fault_info(&fault)));
    }
    let mut resources = BTreeMap::new();
    for name in loaded.program.config.resources.keys() {
        if name.starts_with("$literal:") {
            continue;
        }
        let val = session
            .world
            .read(&Place {
                root: Root::Resource(name.clone()),
                path: vec![],
            })
            .unwrap();
        resources.insert(name.clone(), val);
    }
    (loaded, resources)
}

#[test]
fn while_and_while_let_loops_run_in_pipeline() {
    let sources = base_sources(vec![SourceFile {
        path: "game.fox".into(),
        is_mod: false,
        text: r#"
module game : sim; use std.game.*
phase tick
struct OutState {
    sum: i32 = 0
    drained: i32 = 0
    bounded: i32 = 0
}; var out: OutState = default
system run in tick {
    var n = 5
    var s = 0
    while n > 0 {
        s += n
        n -= 1
    }
    out.sum = s

    var a = [10, 20, 30]
    var d = 0
    while let x = a.pop() {
        d += x
    }
    out.drained = d

    var b = [1, 2, 3, 4]
    var limit = 2
    var acc = 0
    while limit > 0, let x = b.pop() {
        acc += x
        limit -= 1
    }
    out.bounded = acc
}
"#
        .into(),
    }]);
    let (_, resources) = run_single_frame(sources);
    assert_eq!(
        resources["game::out"],
        json!({ "sum": 15, "drained": 60, "bounded": 7 })
    );
}

#[test]
fn record_update_preserves_mod_extension_fields() {
    let sources = base_sources(vec![
        SourceFile {
            path: "game.fox".into(),
            is_mod: false,
            text: r#"
module game : sim; use std.game.*
phase tick
struct Point {
    x: i32 = 1
    y: i32 = 2
    note: i32? = none
}
struct StateState {
    p: Point
    same: Point
}; var state: StateState = default
fn bump(p: Point) -> Point {
    p with { x: 10, note: 7 }
}
system run in tick {
    state.p.y = 2
    state.p = bump(state.p)
    state.same = state.p with {}
}
"#
            .into(),
        },
        SourceFile {
            path: "addon.fox".into(),
            is_mod: true,
            text: r#"
module addon : sim
use game.*
extend Point {
    z: i32 = 99
}
"#
            .into(),
        },
    ]);
    let (_, resources) = run_single_frame(sources);
    let expected = json!({ "x": 10, "y": 2, "note": { "some": 7 }, "z": 99 });
    assert_eq!(resources["game::state"]["p"], expected);
    assert_eq!(resources["game::state"]["same"], expected);
}

#[test]
fn set_and_map_and_ordered_map_methods_work_end_to_end() {
    let sources = base_sources(vec![SourceFile {
        path: "game.fox".into(),
        is_mod: false,
        text: r#"
module game : sim; use std.game.*
phase tick
struct Item {
    name: Text = ""
}
registry Stock: Item
define Stock.apple = Item { name: "Apple" }
define Stock.pear = Item { name: "Pear" }
struct BagState {
    nums: Set<i32>
    items: Set<Id<Stock>>
    scores: Map<i32, i32>
    ordered: OrderedMap<Id<Stock>, i32>
    ok_insert_first: bool = false
    ok_insert_dup: bool = false
    ok_has_num: bool = false
    ok_remove_num: bool = false
    ok_remove_missing: bool = false
    num_len: i32 = 0
    local_set_len: i32 = 0
    item_has: bool = false
    item_len: i32 = 0
    map_has_yes: bool = false
    map_has_no: bool = false
    map_len: i32 = 0
    omap_has_before: bool = false
    omap_removed: i32 = 0
    omap_has_after: bool = false
    omap_len: i32 = 0
}; var bag: BagState = default
system run in tick {
    bag.ok_insert_first = bag.nums.insert(10)
    bag.ok_insert_dup = bag.nums.insert(10)
    let _ = bag.nums.insert(20)
    bag.ok_has_num = bag.nums.has(20)
    bag.ok_remove_num = bag.nums.remove(10)
    bag.ok_remove_missing = bag.nums.remove(999)
    bag.num_len = bag.nums.len()

    var local_set: Set<i32> = Set()
    let _ = local_set.insert(1)
    let _ = local_set.insert(2)
    bag.local_set_len = local_set.len()

    let _ = bag.items.insert(Stock.apple)
    let _ = bag.items.insert(Stock.pear)
    let _ = bag.items.remove(Stock.apple)
    bag.item_has = bag.items.has(Stock.pear)
    bag.item_len = bag.items.len()

    bag.scores[1] = 100
    bag.scores[2] = 200
    bag.map_has_yes = bag.scores.has(1)
    bag.map_has_no = bag.scores.has(3)
    bag.map_len = bag.scores.len()

    bag.ordered[Stock.apple] = 42
    bag.ordered[Stock.pear] = 84
    bag.omap_has_before = bag.ordered.has(Stock.apple)
    if let v = bag.ordered.remove(Stock.apple) {
        bag.omap_removed = v
    }
    bag.omap_has_after = bag.ordered.has(Stock.apple)
    bag.omap_len = bag.ordered.len()
}
"#
        .into(),
    }]);
    let hosts = sources.iter().filter(|s| !s.is_mod).count();
    let artifacts = faux::emit_artifacts(&sources).unwrap_or_else(|e| panic!("编译失败：{e:?}"));
    let script = default_script();
    let mut loaded = load_modules(artifacts, hosts, &script).unwrap_or_else(|e| panic!("装载失败：{e}"));
    let mut states = vec![];
    loaded.run(&script, |state| states.push(state)).unwrap();
    let bag = &states[0]["resources"]["bag"];
    assert_eq!(bag["nums"], json!([20]));
    assert_eq!(bag["items"], json!(["pear"]));
    assert_eq!(bag["ok_insert_first"], json!(true));
    assert_eq!(bag["ok_insert_dup"], json!(false));
    assert_eq!(bag["ok_has_num"], json!(true));
    assert_eq!(bag["ok_remove_num"], json!(true));
    assert_eq!(bag["ok_remove_missing"], json!(false));
    assert_eq!(bag["num_len"], json!(1));
    assert_eq!(bag["local_set_len"], json!(2));
    assert_eq!(bag["item_has"], json!(true));
    assert_eq!(bag["item_len"], json!(1));
    assert_eq!(bag["map_has_yes"], json!(true));
    assert_eq!(bag["map_has_no"], json!(false));
    assert_eq!(bag["map_len"], json!(2));
    assert_eq!(bag["omap_has_before"], json!(true));
    assert_eq!(bag["omap_removed"], json!(42));
    assert_eq!(bag["omap_has_after"], json!(false));
    assert_eq!(bag["omap_len"], json!(1));
}

#[test]
fn scalar_match_and_early_return_in_match_arms() {
    let sources = base_sources(vec![SourceFile {
        path: "game.fox".into(),
        is_mod: false,
        text: r#"
module game : sim; use std.game.*
phase tick
enum Mode {
    Idle
    Busy
}
struct OutState {
    num_res: i32 = 0
    txt_res: i32 = 0
    bool_res: i32 = 0
    opt_res: i32 = 0
    early_res: i32 = 0
}; var out: OutState = default
fn classify_num(x: i32) -> i32 {
    match x {
        0 => 100
        1 => 200
        _ => x + 1
    }
}
fn classify_text(s: Text) -> i32 {
    match s {
        "hit" => 10
        "miss" => 20
        _ => 30
    }
}
fn classify_bool(b: bool) -> i32 {
    match b {
        true => 7
        _ => 8
    }
}
fn classify_opt(v: i32?) -> i32 {
    match v {
        none => -1
        _ => 9
    }
}
fn early_enum(m: Mode) -> i32 {
    match m {
        Mode.Idle => { return 11 }
        Mode.Busy => 22
    }
}
system run in tick {
    out.num_res = classify_num(1) + classify_num(5)
    out.txt_res = classify_text("hit") + classify_text("other")
    out.bool_res = classify_bool(true) + classify_bool(false)
    out.opt_res = classify_opt(none) + classify_opt(5)
    out.early_res = early_enum(Mode.Idle) + early_enum(Mode.Busy)
}
"#
        .into(),
    }]);
    let (_, resources) = run_single_frame(sources);
    assert_eq!(
        resources["game::out"],
        json!({
            "num_res": 206,
            "txt_res": 40,
            "bool_res": 15,
            "opt_res": 8,
            "early_res": 33,
        })
    );
}

#[test]
fn fault_map_and_unit_enums_metadata_round_trip() {
    let sources = base_sources(vec![
        SourceFile {
            path: "game.fox".into(),
            is_mod: false,
            text: r#"
module game : sim; use std.game.*
phase tick
enum Season {
    Spring
    Summer
    Autumn
    Winter
}
enum EventPayload {
    Empty
    Damage(amount: i32)
}
struct StateState {
    season: Season?
    val: i32 = 0
}; var state: StateState = default
fn explode(d: i32) -> i32 {
    10 / d
}
system run in tick {
    state.val = explode(0)
}
"#
            .into(),
        },
        SourceFile {
            path: "mod_a.fox".into(),
            is_mod: true,
            text: r#"
module mod_a : sim
use game.*
extend Season {
    Monsoon else Season.Summer
}
"#
            .into(),
        },
    ]);
    let hosts = sources.iter().filter(|s| !s.is_mod).count();
    let artifacts = faux::emit_artifacts(&sources).unwrap();
    let loaded = load_modules(artifacts, hosts, &default_script()).unwrap();

    // 验证 unit_enums 只包含纯无参枚举，且保持声明/扩展后的变体顺序
    let enums = loaded.unit_enums();
    assert_eq!(
        enums.get("game::Season"),
        Some(&vec![
            "Spring".to_string(),
            "Summer".to_string(),
            "Autumn".to_string(),
            "Winter".to_string(),
            "Monsoon".to_string(),
        ])
    );
    assert!(!enums.contains_key("game::EventPayload"));

    // 验证 FaultMap 序列化往返，且解析结果与 Loaded::resolve_fault_info 完全一致
    let fault_map = loaded.fault_map();
    let encoded = serde_json::to_string(&fault_map).unwrap();
    let decoded: FaultMap = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, fault_map);
    assert_eq!(decoded.mods, vec!["mod_a".to_string()]);

    let mut session = Session::new(&loaded.program).unwrap();
    let fault = session
        .root(
            &loaded.systems()[0],
            0,
            false,
            FrameMeter {
                budget: 100_000,
                fuel: 100_000,
            },
        )
        .unwrap()
        .expect_err("除以零应当触发故障");
    let expected = loaded.resolve_fault_info(&fault);
    let resolved = decoded.resolve_fault_info(&fault);
    assert_eq!(resolved, expected);
    assert_eq!(resolved.file.as_deref(), Some("game.fox"));
    assert!(resolved.line.is_some() && resolved.col.is_some());
}
