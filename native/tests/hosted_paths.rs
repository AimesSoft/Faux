//! 从 Faux 源码走共享世界 AOT。既检查独立入口，也逐次对照 VM 的状态和故障。
use faux::{SourceFile, library::complete};
use faux_exec::reference::FrameMeter;
use faux_native::aot::AotModule;

fn check(tag: &str, source: &str, hosted: &[&str], steps: &[(&str, bool)]) {
    let files = complete(vec![SourceFile { path: "test.fx".into(), text: source.into(), is_mod: false }]);
    let script = serde_json::from_value(serde_json::json!({"frames": 1})).unwrap();
    let artifacts = faux::emit_artifacts(&files).unwrap_or_else(|errors| {
        panic!("{}", errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))
    });
    let loaded = faux_pipeline::load_modules(artifacts, files.len(), &script).unwrap();
    let dir = std::env::temp_dir().join(format!("faux-hosted-{tag}-{}", std::process::id()));
    let module = AotModule::compile_program(&loaded.program, loaded.systems(), &[], &dir).unwrap();
    for name in hosted {
        let key = format!("t::{name}");
        assert!(module.hosted_entries().contains(&key.as_str()), "{key} 缺少原生入口，已生成 {:?}", module.hosted_entries());
        assert!(!module.interpreted_entries().contains_key(key.as_str()));
    }
    let code = faux_vm::compile(&loaded.program).unwrap();
    let mut vm = code.simulation();
    let mut native = module.session(None).unwrap();
    for &(name, success) in steps {
        let roots = [format!("t::{name}")];
        let meter = || FrameMeter { budget: 1 << 22, fuel: 1 << 22 };
        let expected = vm.step::<true>(&roots, vec![], meter()).unwrap();
        let actual = native.step(&roots, vec![], meter()).unwrap();
        assert_eq!(expected.is_ok(), success, "{name}: {expected:?}");
        assert_eq!(actual.err(), expected.err(), "{name}");
        assert_eq!(native.snapshot().resources, vm.resources(), "{name}");
    }
    drop(native);
    drop(module);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn checked_shifts_in_array_loops() {
    check("shifts", r#"module t : sim
use std.game.*
phase p
var data:[i32]=[]
var out:i32=0
var u:u32=1
var n:i32=31
fn shifts(n:i32) -> [i32] {
    var a:[i32]=[]
    for i in 0..n {
        var row=0
        for j in 0..16 { if j>=i%16 {row+=1 << j} }
        a.push(row)
    }
    move a
}
system mask in p { data=shifts(64); out=(-2) << 3; u=u << 31 }
system bad in p { out=42; out=1 << n }
system negative in p { out=1 << (0-n) }
system wide in p { u=u << 32 }
"#, &["shifts","mask","bad","negative","wide"],
        &[("mask",true),("bad",false),("negative",false),("wide",false)]);
}
