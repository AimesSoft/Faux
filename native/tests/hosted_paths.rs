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
        faux_vm::count::start();
        let actual = native.step(&roots, vec![], meter()).unwrap();
        let stats = faux_vm::count::take();
        // 以 --features faux-vm/count 运行时还检查循环体没有反复进入 VM。
        if hosted.contains(&name) {
            assert_eq!(stats.ops, 0, "{name} 执行了字节码 {:?}", stats.regions);
        }
        if name.starts_with("vm_") {
            assert!(module.interpreted_entries().contains_key(roots[0].as_str()));
            if stats.ops != 0 {
                assert!(stats.native_calls > 0, "{name} 没有从解释器进入原生代码 {stats:?} {actual:?}");
                for callee in hosted {
                    assert!(!stats.regions.contains_key(&format!("t::{callee}")), "{:?}", stats.regions);
                }
            }
        }
        assert_eq!(expected.is_ok(), success, "{name}: {expected:?}");
        assert_eq!(actual.err(), expected.err(), "{name}");
        assert_eq!(native.snapshot().resources, vm.resources(), "{name}");
        if name == "fill" {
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
"#, &["mapCount","count","fill","abort","clear"], &[("count",true),("fill",true),("count",true),
    ("abort",false),("count",true),("clear",true),("count",true)]);
}

#[test]
fn signed_map_keys_and_field_witnesses() {
    check("keys", r#"module t : sim
use std.game.*
phase p
var kinds:Map<i32,i32> = Map()
var cells:Map<i64,i32> = Map()
struct Slot { count:i32, other:i32 }
var slots:Map<i64,Slot> = Map()
var total:i32=0
fn kind(k:i32) -> i32 { kinds[k]? ?? 0 }
fn putCell(k:i64,v:i32) { cells[k]=v }
fn readCell(k:i64) -> i32 { cells[k]? ?? 0 }
fn bump(k:i64) { slots[k].count+=1 }
system fill in p {
    kinds[-2147483648]=5
    kinds[2147483647]=6
    putCell(-9223372036854775808,1)
    putCell(9223372036854775807,2)
    putCell(1,3)
    putCell(4294967297,4)
    putCell(1,7)
    slots[-3]=Slot {count:5,other:9}
}
system check in p {
    total=kind(-2147483648)+kind(2147483647)+kind(-1)
    total+=readCell(-9223372036854775808)+readCell(9223372036854775807)
    for i in 0..128 { total+=readCell(1)+readCell(4294967297)+readCell(2) }
    bump(-3)
    if alias v=slots[-3]? { v.other+=v.count }
}
system missing in p { cells[-4]=33; bump(3) }
system stale in p {
    alias v=slots[-3]
    slots.remove(-3)
    slots[-3]=Slot {count:0,other:1}
    v.count+=1
}
"#, &["kind","putCell","readCell","bump","fill","check","missing","stale"],
    &[("fill",true),("check",true),("missing",false),("stale",false),("check",true)]);
}

#[test]
fn local_collections_removal_and_key_order() {
    check("pending", r#"module t : sim
use std.game.*
phase p
var timers:OrderedMap<i64,i32> = OrderedMap()
var pending:Set<i64> = Set()
var result:i32=0
fn expired(now:i32) -> i32 {
    var count=0
    for (_,due) in timers { if due<=now { count+=1 } }
    count
}
fn take(k:i64) -> i32 { timers.remove(k) ?? -1 }
fn dequeue(k:i64) -> bool { pending.remove(k) }
fn firstVisit(k:i64) -> bool {
    var seen:Set<i64> = Set()
    let _=seen.insert(k)
    seen.insert(k)
}
system collect in p {
    result=expired(0)
    timers[7]=3
    timers[-1]=4
    pending.insert(7)
    var due:[i64]=[]
    for (k,v) in timers {
        if v<=4 {due.push(k)}
        timers[8]=1
    }
    for k in due { result=result*10+take(k) }
    result+=take(-1)
    if dequeue(7) { result+=1 }
    if dequeue(7) or firstVisit(7) { result+=1000 }
    pending=Set()
    timers=OrderedMap()
}
"#, &["expired","take","dequeue","firstVisit","collect"], &[("collect",true),("collect",true)]);
}

#[test]
fn iteration_rechecks_positions_without_changing_the_key_snapshot() {
    macro_rules! case {
        ($case:literal, $ok:literal) => {
            check($case, include_str!(concat!("../../conformance/values/", $case, "/host.fx")),
                &["s"], &[("s", $ok)]);
        };
    }
    case!("map-iterate", true);
    case!("map-iterate-gone", false);
    case!("map-insert-stale", false);
    case!("map-iterate-removed", false);
    case!("map-iterate-removed-key", true);
    case!("map-iterate-missing", false);
    case!("set-iterate", true);
    case!("array-iterate-gone", false);
}

#[test]
fn borrowed_entries_and_inline_calls() {
    let pass = include_str!("../../conformance/functions/pass-modes/host.fx");
    check("pass", pass, &["s","bump"], &[("s",true)]);
    // 有环的函数不会被 VM 在装载时内联。只循环一次，结果仍为 6。
    let mixed = pass.replace("x += old + step", "for i in 0..1 { x += old + step }")
        .replace("system s in p {", "task pause() { yield }\nsystem vm_s in p { start pause()");
    check("pass-mixed", &mixed, &["bump"], &[("vm_s",true),("vm_s",true)]);
    for (tag, source, success) in [
        ("disjoint", include_str!("../../conformance/functions/disjoint/host.fx"), true),
        ("overlap", include_str!("../../conformance/functions/runtime-overlap/host.fx"), false),
    ] {
        check(tag, source, &["bump"], &[("s",success)]);
        let mixed = source.replace("a += 2; b += 3", "for j in 0..1 { a += 2; b += 3 }")
            .replace("system s in p {", "task pause() { yield }\nsystem caller in p { start pause()");
        check(&format!("{tag}-mixed"), &mixed, &["bump"], &[("caller",success)]);
    }
}

#[test]
fn vm_lends_array_and_record_to_native_entry() {
    check("borrow", r#"module t : sim
use std.game.*
phase p
struct Orb { cells:[f64], x:f64 }
var orb:Orb=default
var grid:[f64]=[]
var sum:f64=0.0
fn column(g:ref [f64], i:i32) -> f64 { var n:f64=0.0; for j in 0..1 { n=g[i] }; n }
fn drift(o:inout Orb, by:f64) { for j in 0..1 { o.x+=by; o.cells[0]+=o.x } }
fn read(o:ref Orb) -> f64 { var n:f64=0.0; for j in 0..1 { n=o.cells[0]+o.x }; n }
fn stale(x:inout f64) { for j in 0..1 { grid.clear(); x+=1.0 } }
task pause() { yield }
system vm_step in p {
    start pause()
    grid=[2.0,4.0]
    orb.cells=[3.0]
    drift(&orb,column(&grid,1))
    sum=read(&orb)
}
system vm_bound in p { start pause(); sum=column(&grid,-1) }
system vm_lost in p { start pause(); stale(&grid[0]) }
"#, &["column","drift","read","stale"], &[("vm_step",true),("vm_bound",false),("vm_lost",false),("vm_step",true)]);
}

#[test]
fn borrowed_parameters_follow_the_selected_mod_session() {
    use faux_native::aot::infer_domains;
    let files = complete(vec![SourceFile {
        path: "base.fx".into(),
        text: include_str!("../../conformance/functions/pass-modes/host.fx").into(),
        is_mod: false,
    }]);
    let script = serde_json::from_value(serde_json::json!({"frames": 1})).unwrap();
    let load = |sources: &[SourceFile]| {
        faux_pipeline::load_modules(faux::emit_artifacts(sources).unwrap(), files.len(), &script).unwrap()
    };
    let base = load(&files);
    let mut patched = files.clone();
    patched.push(SourceFile {
        path: "addon.fx".into(), is_mod: true,
        text: "module addon : sim\nuse t.*\npatch extra on bump { after { host.x += 7 } }".into(),
    });
    let dir = std::env::temp_dir().join(format!("faux-hosted-mod-borrow-{}", std::process::id()));
    for (sources, n) in [(&files, 6), (&patched, 13), (&files, 6)] {
        let mut current = load(sources);
        let domains = infer_domains(&current);
        let (module, _) = AotModule::compile_with_mods(&base, &mut current, None, &domains, &dir).unwrap();
        if n == 6 { assert!(module.hosted_entries().contains(&"t::bump")); }
        let mut session = module.session(None).unwrap();
        for _ in 0..2 {
            session.step(current.systems(), vec![], FrameMeter { budget: 10000, fuel: 10000 }).unwrap().unwrap();
            assert_eq!(session.snapshot().resources["t::out"]["n"], n);
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn forwarding_two_writable_map_entries_compares_their_witnesses() {
    let stale = include_str!("../../conformance/values/stale-forward/host.fx");
    check("forward", stale, &["keep","s"], &[("s",true)]);
    let same = stale.replace("table.remove(key)", "");
    check("forward-same", &same, &["keep","s"], &[("s",false)]);
}

#[test]
fn numeric_patches_round_once_across_the_native_vm_boundary() {
    use faux_native::aot::infer_domains;
    let mut files = complete(vec![SourceFile {
        path: "host.fx".into(), is_mod: false,
        text: include_str!("../../conformance/patches/adjust-exact/host.fx").into(),
    }]);
    let hosts = files.len();
    let script = serde_json::from_value(serde_json::json!({"frames": 1})).unwrap();
    let load = |sources: &[SourceFile]| {
        faux_pipeline::load_modules(faux::emit_artifacts(sources).unwrap(), hosts, &script).unwrap()
    };
    let base = load(&files);
    for (path, text) in [
        ("mod_1.fx", include_str!("../../conformance/patches/adjust-exact/mod_1.fx")),
        ("mod_2.fx", include_str!("../../conformance/patches/adjust-exact/mod_2.fx")),
    ] {
        files.push(SourceFile { path: path.into(), is_mod: true, text: text.into() });
    }
    let mut current = load(&files);
    let meter = || FrameMeter { budget: 10000, fuel: 10000 };
    let expected = serde_json::json!({"single":true, "double":true, "fixed":true});
    let code = faux_vm::compile(&current.program).unwrap();
    let checked = faux_vm::verify(&current.program, &code.bytes()).unwrap();
    let mut vm = checked.simulation();
    vm.step::<true>(current.systems(), vec![], meter()).unwrap().unwrap();
    assert_eq!(vm.resources()["t::out"], expected);
    let dir = std::env::temp_dir().join(format!("faux-adjust-exact-{}", std::process::id()));
    let domains = infer_domains(&current);
    let (module, _) = AotModule::compile_with_mods(&base, &mut current, None, &domains, &dir).unwrap();
    assert!(module.hosted_entries().contains(&"t::tick"));
    let mut session = module.session(None).unwrap();
    session.step(current.systems(), vec![], meter()).unwrap().unwrap();
    assert_eq!(session.snapshot().resources["t::out"], expected);
    drop(session);
    drop(module);
    std::fs::remove_dir_all(dir).unwrap();
}
