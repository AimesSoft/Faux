//! 共享世界按独立入口冻结执行路径。用 --features faux-vm/count 核对实际分派。
#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::{SourceFile, library::complete};
use faux_exec::{abi::Binding, ir::Program, reference::FrameMeter};
use faux_native::{
    aot::{AotModule, infer_domains},
    bundle::{BundleMeta, StaticBundle},
    program::native_regions,
};
use faux_vm::count;
use serde_json::json;
use std::fs;

fn meter() -> FrameMeter {
    FrameMeter { budget: 1000, fuel: 1000 }
}

fn check_bridge(module: &AotModule, extra: bool) {
    let name = "t::log";
    assert!(native_regions(module.plan()).contains(name));
    assert!(!module.interpreted_entries().contains_key(name));
    assert!(!module.hosted_entries().contains(&name));
    assert_eq!(module.hosted_entries().contains(&"t::add"), extra);
    if !extra {
        assert!(module.hosted_entries().iter().all(|name| !name.starts_with("t::")), "{:?}", module.hosted_entries());
    }

    let mut session = module.session(None).unwrap();
    count::start();
    session.step(&[name.into()], vec![], meter()).unwrap().unwrap();
    let stats = count::take();
    assert_eq!(session.output, ["ping"]);
    assert_eq!(stats.ops, 0, "{stats:?}");

    count::start();
    session.step(&["t::launch".into()], vec![], meter()).unwrap().unwrap();
    assert_eq!(session.task_count(), 1);
    session.step(&[], vec![], meter()).unwrap().unwrap();
    let resumed = count::take();
    assert_eq!(session.output, ["ping", "done"]);
    assert!(module.bytecode_entries().is_empty());
    assert!(module.interpreted_entries().is_empty());
    assert_eq!(resumed.ops, 0);
    if stats.native_calls > 0 {
        assert_eq!(stats.native_calls, 1);
        assert_eq!(resumed.native_calls, 3);
    }
    for target in ["t::launch", "t::later"] {
        assert!(module.plan().entries.iter().any(|(key, binding)|
            key.region == target && matches!(binding, Binding::Signed(_))));
    }
}

#[test]
fn unrelated_hosted_entry_keeps_the_bridge_and_published_plan() {
    let dir = std::env::temp_dir().join(format!("faux-aot-plan-{}", std::process::id()));
    for extra in [false, true] {
        let mut text = r#"module t : sim
use std.game.*
phase p
var n: i32 = 0
system log in p { print("ping") }
task later() { yield; print("done") }
system launch in p { start later() }
"#.to_owned();
        if extra {
            text.push_str("system add in p { n += 1 }\n");
        }
        let files = complete(vec![support::runner(), SourceFile { path: "t.fox".into(), text, is_mod: false }]);
        let artifacts = faux::emit_artifacts(&files).unwrap();
        let script = serde_json::from_value(json!({"frames": 3})).unwrap();
        let load = || faux_pipeline::load_modules(artifacts.clone(), files.len(), &script).unwrap();
        let base = load();
        let full = AotModule::compile_program(&base.program, base.systems(), &[], &dir).unwrap();
        check_bridge(&full, extra);

        let mut current = load();
        let domains = infer_domains(&current);
        let (module, audit) = AotModule::compile_with_mods(&base, &mut current, None, &domains, &dir).unwrap();
        assert_eq!(json!(current.backend_plan().unwrap()), json!(audit.plan));
        assert_eq!(json!(module.plan()), json!(audit.plan));
        assert_eq!(audit.report.placement["t::log"], "full");
        assert_eq!(audit.report.placement["t::later"], "full");
        assert_eq!(audit.checked, module.interpreted_entries().len());
        check_bridge(&module, extra);

        let (bundle, _) = StaticBundle::build(&base, None, &domains).unwrap();
        let mut loaded = load();
        let image = bundle.publish(&mut loaded, &domains).unwrap();
        let plan = loaded.backend_plan().unwrap();
        assert_eq!(json!(plan), json!(audit.plan));
        assert_eq!(json!(image.interpret_bridged(plan)), json!(plan));
        assert_eq!(image.hosted_entries(), module.hosted_entries());
        assert!(image.symbols.contains_key("t::log"));
        assert!(image.symbols.contains_key("t::later"));

        let path = dir.join("bundle");
        module.export_bundle(&path, &BundleMeta::default()).unwrap();
        let (reloaded, _) = AotModule::load_bundle(&path).unwrap();
        assert_eq!(json!(reloaded.plan()), json!(module.plan()));
        check_bridge(&reloaded, extra);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn fixed_component_and_direct_caller_stay_native() {
    let program: Program = r#"{"session":"bridge","entry":"main","layouts":{"bool":"Bool","i32":"I32","pos":{"Record":{"x":"i32"}}},"resources":{"out":["i32",0]},"components":{"pos":"pos"},"installed":[[7,"pos",{"x":5}]],"budget":64,"fuel":64}
region read {"signature":{"params":[],"result":"i32"},"slots":{"p":{"Inout":"pos"},"xp":{"Inout":"i32"},"x":{"Value":"i32"}},"owner":null,"lower":null}
r:0 ! Component ["p",7,"pos"]
r:1 ! Field ["xp","p","x"]
r:2 ! Read ["x","xp"]
r:3 - Return "x"
region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"},"out":{"Inout":"i32"}},"owner":null,"lower":null}
m:0 ! Call ["n","read",{}]
m:3 - Resource ["out","out"]
m:4 ! Write ["out","n"]
m:5 - Return "n"
"#.parse().unwrap();
    let dir = std::env::temp_dir().join(format!("faux-aot-direct-{}", std::process::id()));
    let roots = ["main".into()];
    let module = AotModule::compile_program(&program, &roots, &[], &dir).unwrap();
    assert_eq!(native_regions(module.plan()).len(), 2);
    assert!(module.bytecode_entries().is_empty());
    let mut session = module.session(None).unwrap();
    session.step(&roots, vec![], meter()).unwrap().unwrap();
    assert_eq!(session.snapshot().resources["out"], 5);
    drop(session);
    drop(module);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nested_calls_and_next_resume_twice_without_bytecode() {
    let source = include_str!("../../exec/samples/default.exec")
        .replace(r#"main:0 - Return "x""#, r#"main:0 - Resource ["out","count"]
main:1 ! Write ["out","x"]
main:2 - Return "x""#)
        .replacen(r#""slots":{"#, r#""slots":{"out":{"Inout":"i32"},"#, 1);
    let program: Program = source.parse().unwrap();
    let dir = std::env::temp_dir().join(format!("faux-aot-nested-{}", std::process::id()));
    let roots = ["main".to_owned()];
    let module = AotModule::compile_program(&program, &roots, &[], &dir).unwrap();
    assert!(module.bytecode_entries().is_empty());
    let mut session = module.session(None).unwrap();
    count::start();
    for (i, expected) in [1, 1, 6].into_iter().enumerate() {
        session.step(if i == 0 { &roots } else { &[] }, vec![], meter()).unwrap().unwrap();
        assert_eq!(session.snapshot().resources["count"], expected);
        assert_eq!(session.task_count(), usize::from(i < 2));
    }
    assert_eq!(count::take().ops, 0);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn fixed_program_keeps_closed_optimizations_without_compiling_edit_candidates() {
    use faux_pipeline::release::Release;
    let release = Release::compile(&[SourceFile {
        path: "scalar.fox".into(),
        is_mod: false,
        text: "module scalar : sim
fn step(n:i32)->i32 { n+1 }
fn run(n:i32)->i32 { 2*step(n) }"
            .into(),
    }])
    .unwrap();
    let dir = std::env::temp_dir().join(format!("faux-fixed-{}", std::process::id()));
    let base = release.load_program(Default::default()).unwrap();
    let (catalog, _) = StaticBundle::build(&base, None, &Default::default()).unwrap();
    let editable = json!(catalog);
    assert!(!editable["table"].as_object().unwrap().is_empty());
    assert!(
        editable["image"]["hosted"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["tabled"] == true)
    );
    let module = AotModule::compile_fixed(&base.program, &[], &[], &dir).unwrap();
    let file = module.export_bundle(&dir, &BundleMeta::default()).unwrap();
    let fixed: serde_json::Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    let entries = fixed["image"]["hosted"].as_array().unwrap();
    assert!(
        entries
            .iter()
            .all(|entry| entry["tabled"] == false && entry["guards"] == json!([]))
    );
    let caller = entries
        .iter()
        .find(|entry| entry["target"] == "scalar::run")
        .unwrap();
    assert_eq!(caller["inlined"], json!(["scalar::step"]));
    let (app, _) = AotModule::load_bundle(&dir).unwrap();
    assert!(app.bytecode_entries().is_empty());
    assert!(app.hosted_entries().contains(&"scalar::run"));
    let mut session = app.session(None).unwrap();
    count::start();
    let value = session
        .invoke("scalar::run", &[json!(3)], meter())
        .unwrap()
        .unwrap();
    let stats = count::take();
    assert_eq!(value, Some(json!(8)));
    assert_eq!(stats.ops, 0);
    assert!(!count::ENABLED || stats.native_calls > 0);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn import_preserves_timer_metering_even_without_current_patches() {
    use faux_pipeline::release::Release;
    let release = Release::compile(&[SourceFile {
        path: "meters.fox".into(),
        is_mod: false,
        text: "module meters : sim
var total:i32=0
task mark() { total += 1 }
action tick() { start mark() }
fn queue() { schedule(tick(), frames:1) }"
            .into(),
    }])
    .unwrap();
    let base = release.load_program(Default::default()).unwrap();
    let dir = std::env::temp_dir().join(format!("faux-meter-store-{}", std::process::id()));
    let wrapped = release
        .edit(&json!([{"add":"module modded : sim
patch log on meters.queue { around() { next() } }"}]))
        .unwrap();
    let old = wrapped.load_program(Default::default()).unwrap();
    let previous = AotModule::compile_program(&old.program, &[], &[], &dir).unwrap();
    let mut origin = previous.session(None).unwrap();
    origin
        .step(&["meters::queue".into()], vec![], meter())
        .unwrap()
        .unwrap();
    let saved = origin.export_save().unwrap();
    assert!(saved.timers[0].metered);

    let module = AotModule::compile_fixed(&base.program, &[], &[], &dir).unwrap();
    let mut session = module.session(None).unwrap();
    session.import_save(&saved).unwrap();
    let failure = session
        .step(
            &[],
            vec![],
            FrameMeter {
                budget: 1000,
                fuel: 0,
            },
        )
        .unwrap()
        .unwrap_err();
    assert_eq!(failure.kind, faux_exec::model::Fault::FuelExhausted);
    assert_eq!(session.snapshot().resources["meters::total"], 0);
    session.step(&[], vec![], meter()).unwrap().unwrap();
    assert_eq!(session.snapshot().resources["meters::total"], 1);
    fs::remove_dir_all(dir).unwrap();
}
