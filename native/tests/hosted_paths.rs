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
        if tag == "length" && name == "fill" {
            let save = vm.export_save().unwrap();
            native = module.session(None).unwrap();
            native.import_save(&save).unwrap();
        }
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

#[test]
fn membership_probes_only_keys_even_for_nested_or_absent_values() {
    check("has", r#"module t : sim
use std.game.*
phase p
var rows:Map<i64,[i32]> = Map()
var inner:OrderedMap<i32,Map<i32,i32>> = OrderedMap()
var empty:Map<i32,i32?> = Map()
var hits:i32=0
system setup in p {
    rows[-1]=[1,2,3]
    inner[2]=Map()
    empty[3]=none
}
fn probe(k:i64) -> bool { rows.has(k) and inner.has(2) and empty.has(3) }
system check in p {
    if probe(-1) { hits+=1 }
    if probe(4294967295) or inner.has(-2) or empty.has(0) { hits+=2 }
}
"#, &["probe","check"], &[("check",true),("setup",true),("check",true)]);
}

#[test]
fn length_tracks_edits_rollback_and_reload() {
    check("length", r#"module t : sim
use std.game.*
phase p
var devices:Map<i64,i32> = Map()
var ordered:OrderedMap<i32,i32> = OrderedMap()
var pending:Set<i64> = Set()
var total:i32=0
var zero:i32=0
fn mapCount(v:i32) -> i32 {
    var n=0
    for i in 0..v { if devices.len()>i%128 {n+=1} }
    n
}
system count in p { total=mapCount(4096)+ordered.len()+pending.len() }
system fill in p {
    for i in 0..64 { devices[i64(i)]=i }
    devices[3]=2
    ordered[-1]=1
    pending.insert(8)
}
system abort in p { devices.remove(3); total=devices.len()/zero }
system clear in p { devices.remove(3); ordered.remove(-1); pending.remove(8) }
"#, &["mapCount","count"], &[("count",true),("fill",true),("count",true),
    ("abort",false),("count",true),("clear",true),("count",true)]);
}
