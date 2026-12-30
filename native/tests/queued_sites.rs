//! 排队点在求完实参和延迟之后组合。任务和动作仍在后续工作执行。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::json;
use std::fs;

const HOST: &str = "module desk : sim
var trace:i32=0
fn mark(n:i32)->i32 { trace=10*trace+n; 1 }
task submit(n:i32,m:i32=mark(3)) { yield; mark(n+m) }
action later(n:i32,m:i32=mark(3)) { mark(n+m) }
fn enqueue() nosuspend { trace=0; start #spot submit(mark(1)) }
fn delayed() nosuspend { trace=0; schedule(#spot later(mark(1)),frames:mark(2)) }
fn read()->i32 { trace }";
const CHANGE: &str = "module sale : sim
use desk.*
patch queue on desk.enqueue at #spot { around(n,m){ mark(4); next(n+3,m); next(n,m+4) } }
patch timer on desk.delayed at #spot { around(n,m){ mark(4); next(n+3,m); next(n,m+4) } }";

#[test]
fn queued_clauses_replay_the_fully_evaluated_call_across_both_delivery_modes() {
    let base = Release::compile(&[SourceFile {
        path: "absent/desk.fox".into(),
        text: HOST.into(),
        is_mod: false,
    }])
    .unwrap();
    let edited = base.edit(&json!([{"add":CHANGE}])).unwrap();
    let edited = Release::decode(&edited.encode().unwrap()).unwrap();
    let dir = std::env::temp_dir().join(format!("faux-queued-{}", std::process::id()));
    let app = dir.join("app");
    Executable::build_program(
        base.clone(),
        Default::default(),
        &dir.join("base"),
        Profile::default(),
    )
    .unwrap()
    .export(&app)
    .unwrap();
    let mut mixed = [Profile::Interpreter, Profile::Jit]
        .map(|p| Instance::new(Executable::load(&app, p).unwrap()).unwrap());
    for instance in &mut mixed {
        let initial = instance.executable().report();
        assert!(initial.bytecode.is_empty() && initial.compiled.is_empty());
        let plan = instance
            .prepare(edited.clone(), Default::default())
            .unwrap();
        instance.adopt(plan).unwrap();
        let report = instance.executable().report();
        assert!(report.aot.contains("desk::submit") && report.aot.contains("desk::later"));
        match report.profile {
            Profile::Interpreter => {
                assert!(report.bytecode.contains_key("desk::delayed") && report.compiled.is_empty())
            }
            Profile::Jit => {
                assert!(report.compiled.contains("desk::delayed") && report.bytecode.is_empty())
            }
        }
    }
    let mut full = Instance::new(
        Executable::build_program(
            edited.clone(),
            Default::default(),
            &dir.join("full"),
            Profile::default(),
        )
        .unwrap(),
    )
    .unwrap();
    let mut reference = edited.instantiate().unwrap();
    let report = full.executable().report();
    assert!(report.bytecode.is_empty() && report.compiled.is_empty());
    for (entry, immediate, final_value) in [
        ("desk::enqueue", 134, 13456),
        ("desk::delayed", 1324, 132456),
    ] {
        reference.call(entry).unwrap();
        for instance in mixed.iter_mut().chain([&mut full]) {
            instance.invoke(entry, &[]).unwrap();
        }
        for (i, value) in [immediate, immediate, final_value].into_iter().enumerate() {
            if i > 0 {
                reference.drain_once().unwrap();
            }
            assert_eq!(reference.invoke("desk::read", &[]).unwrap(), value);
            for instance in mixed.iter_mut().chain([&mut full]) {
                if i > 0 {
                    instance.drain_once().unwrap();
                }
                assert_eq!(instance.invoke("desk::read", &[]).unwrap(), value);
            }
        }
    }
    for instance in &mut mixed {
        let plan = instance.prepare(base.clone(), Default::default()).unwrap();
        instance.adopt(plan).unwrap();
        let report = instance.executable().report();
        assert!(report.bytecode.is_empty() && report.compiled.is_empty());
        instance.invoke("desk::enqueue", &[]).unwrap();
        instance.drain_once().unwrap();
        instance.drain_once().unwrap();
        assert_eq!(instance.invoke("desk::read", &[]).unwrap(), 132);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn queued_callback_lifetimes_survive_release_changes_and_reopening() {
    use faux_pipeline::evolution::Error;
    let source = "module jobs : sim
        var seen:i32 = 0
        fn read()->i32 { seen }
        fn fixed()->i32 { 7 }
        task record(cb:fn()->i32) { yield; seen=10*seen+cb() }
        action note(cb:fn()->i32) { seen=10*seen+cb() }
        fn submit(cb:fn()->i32) { start record(fixed) }
        fn submit_delayed(cb:escaping fn()->i32) { schedule(note(fixed),frames:1) }
        fn enqueue(n:i32) { submit(fn(){n}); submit_delayed(fn(){n+1}) }";
    let rules = "module observer : sim
        patch keep on jobs.submit at call record { around(ready) { next(ready) } }
        patch replace_input on jobs.submit_delayed at call note { around(ready) { next(host.cb) } }";
    let base = Release::compile(&[SourceFile {
        path: "jobs.fox".into(),
        text: source.into(),
        is_mod: false,
    }])
    .unwrap();
    let changed = base.edit(&json!([{"add":rules}])).unwrap();
    let changed = Release::decode(&changed.encode().unwrap()).unwrap();
    let bad = json!([{"revise":"observer::keep","body":"{ next(host.cb) }"}]);
    let message = changed.edit(&bad).err().unwrap();
    assert!(
        message.contains("不逃逸") && message.contains("排队"),
        "{message}"
    );

    let dir = std::env::temp_dir().join(format!("faux-queue-callback-{}", std::process::id()));
    let cache = dir.join("cache");
    let app = dir.join("app");
    Executable::build_program(base.clone(), Default::default(), &cache, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    let mut reference = changed.instantiate().unwrap();
    reference.invoke("jobs::enqueue", &[json!(2)]).unwrap();
    let expected = [0, 1, 2].map(|i| {
        if i > 0 {
            reference.drain_once().unwrap();
        }
        reference.invoke("jobs::read", &[]).unwrap()
    });
    assert_eq!(expected[0], 0);
    assert_eq!(expected[2], 37);
    for profile in [None, Some(Profile::Interpreter), Some(Profile::Jit)] {
        let exe = if let Some(profile) = profile {
            let old = Executable::load(&app, profile).unwrap();
            let delta = old.prepare(changed.clone()).unwrap();
            assert!(delta.report().aot.contains("jobs::record"));
            assert!(delta.report().aot.contains("jobs::note"));
            delta
        } else {
            Executable::build_program(
                changed.clone(),
                Default::default(),
                &cache,
                Profile::default(),
            )
            .unwrap()
        };
        let mut live = Instance::new(exe).unwrap();
        faux_vm::count::start();
        live.invoke("jobs::enqueue", &[json!(2)]).unwrap();
        let stats = faux_vm::count::take();
        if faux_vm::count::ENABLED {
            assert_eq!(stats.ops > 0, profile == Some(Profile::Interpreter));
            assert_eq!(!stats.jit_regions.is_empty(), profile == Some(Profile::Jit));
        }
        let rollback = live.prepare(base.clone(), Default::default()).unwrap();
        for (i, value) in expected.iter().enumerate() {
            if i > 0 {
                assert!(matches!(live.adopt(&rollback), Err(Error::Blocked(_))));
                live.drain_once().unwrap();
            }
            assert_eq!(&live.invoke("jobs::read", &[]).unwrap(), value);
        }
        live.adopt(rollback).unwrap();
        assert_eq!(live.invoke("jobs::read", &[]).unwrap(), 37);
    }
    fs::remove_dir_all(dir).unwrap();
}
