//! 共享世界按独立入口冻结执行路径。用 --features faux-vm/count 核对实际分派。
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
        assert!(module.hosted_entries().is_empty());
    }

    let mut session = module.session(None).unwrap();
    count::start();
    session.step(&[name.into()], vec![], meter()).unwrap().unwrap();
    let stats = count::take();
    assert_eq!(session.output, ["ping"]);
    assert_eq!(stats.ops, 0, "{stats:?}");

    // 同一个会话中，混合桥不能保存的挂起任务应从 VM 进入并恢复。
    count::start();
    session.step(&["t::launch".into()], vec![], meter()).unwrap().unwrap();
    assert_eq!(session.task_count(), 1);
    session.step(&[], vec![], meter()).unwrap().unwrap();
    let vm = count::take();
    assert_eq!(session.output, ["ping", "done"]);
    for target in ["t::launch", "t::later"] {
        assert!(module.interpreted_entries().contains_key(target));
        assert!(module.plan().entries.iter().any(|(key, binding)|
            key.region == target && matches!(binding, Binding::CheckedCode(code) if code == target)));
        if vm.ops > 0 {
            assert!(vm.regions.contains_key(target), "{vm:?}");
            assert_eq!(stats.native_calls, 1, "{stats:?}");
        }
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
        let files = complete(vec![SourceFile { path: "t.fx".into(), text, is_mod: false }]);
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
        assert_eq!(audit.report.placement["t::later"], "interpreter");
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
        assert!(!image.symbols.contains_key("t::later"));

        let path = dir.join("bundle");
        module.export_bundle(&path, &BundleMeta::default()).unwrap();
        let (reloaded, _) = AotModule::load_bundle(&path).unwrap();
        assert_eq!(json!(reloaded.plan()), json!(module.plan()));
        check_bridge(&reloaded, extra);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unsupported_bridge_excludes_its_direct_caller() {
    // Component 有 LLVM 实现，但混合字槽桥只支持动态实体的 EntityComponent。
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
    assert!(native_regions(module.plan()).is_empty());
    let mut session = module.session(None).unwrap();
    session.step(&roots, vec![], meter()).unwrap().unwrap();
    assert_eq!(session.snapshot().resources["out"], 5);
    drop(session);
    drop(module);
    fs::remove_dir_all(dir).unwrap();
}
