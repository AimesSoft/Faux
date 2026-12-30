#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::{SourceFile, run::Session};
use faux_pipeline::{Script, load_modules};
use serde_json::{Value, json};

fn run(host: &str, libraries: &[SourceFile], extra: Option<&str>, entry: &str, key: &str, expected: Value) {
    let mut sources = vec![
        SourceFile { path: "core.fox".into(), text: include_str!("../../std/core.fox").into(), is_mod: false },
        SourceFile { path: "host.fox".into(), text: host.into(), is_mod: false },
    ];
    sources.extend_from_slice(libraries);
    let hosts = sources.len();
    if let Some(text) = extra {
        sources.push(SourceFile { path: "extra.fox".into(), text: text.into(), is_mod: true });
    }
    let mut session = Session::new(faux::build(&sources).unwrap().code, &[]).unwrap();
    session.call(entry, vec![]).unwrap();
    let snapshot: Value = serde_json::from_str(&session.snapshot()).unwrap();
    assert_eq!(snapshot["resources"][key], expected);

    let script: Script = serde_json::from_value(json!({"call":entry, "frames":1})).unwrap();
    let mut loaded = load_modules(faux::emit_artifacts(&sources).unwrap(), hosts, &script).unwrap();
    loaded.program.check().unwrap();
    let mut snapshots = vec![];
    loaded.run(&script, |frame| snapshots.push(frame)).unwrap();
    assert_eq!(snapshots[0]["fault"], Value::Null);
    assert_eq!(snapshots[0]["resources"][key], expected);
}

#[test]
fn command_tool_with_and_without_new_step() {
    let host = include_str!("../../conformance/general/calculator/host.fox");
    let extra = include_str!("../../conformance/general/calculator/mod_step.fox");
    run(host, &[], None, "calculator.run", "tape", json!({"value":3,"memory":1,"count":4}));
    run(host, &[], Some(extra), "calculator.run", "tape", json!({"value":9,"memory":3,"count":4,"step":3}));
}

#[test]
fn projections_share_installations() {
    run("module app : sim
use std.game.*
struct H { n: i32 }
impl Component for H {}
var result: i32 = 0
fn run() {
    let e = spawn()
    e[H] = H { n: 4 }
    alias old = components<H>[e]
    components<H>[e] = H { n: 5 }
    old.n += 1
    result = e[H].n
}", &[support::runner()], None, "app.run", "result", json!(6));
}

#[test]
fn generic_state_and_type_index() {
    run("module app : sim
interface Item {}
struct A { n: i32 }
struct B { n: i32 }
impl Item for A {}
impl Item for B {}
var table<T: Item>: Map<i32, T> = Map()
impl<T: Item> TypeIndex<T> for i32 {
    type Store = Map<i32, T>
    alias store = table<T>
}
var result: i32 = 0
fn run() {
    let k = 9
    k[A] = A { n: 4 }
    k[B] = B { n: 5 }
    result = table<A>[k].n + k[B].n
}", &[], None, "app.run", "result", json!(9));
}
