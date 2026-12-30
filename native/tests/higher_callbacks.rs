//! 参数中含回调时，分派和外部函数值都保留完整的嵌套契约。
use faux::{SourceFile, code::Value as SourceValue};
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::json;
use std::fs;

const SERVICE: &str = r#"module service : sim
var result:i32=0
fn instant(callback:fn()->i32)->i32 { callback() }
fn deferred(callback:escaping fn()->i32)->i32 { let copy=callback; copy()+1 }
fn entry()->i32 {
    let now=instant
    let later=deferred
    let bias=42
    let cb=fn(){bias}
    result=now(cb)+later(cb)
    result
}
fn first()->escaping fn(fn()->i32)->i32 { instant }
fn second()->escaping fn(escaping fn()->i32)->i32 { deferred }
fn take_first(f:fn(fn()->i32)->i32)->i32 { f(fn(){42}) }
fn take_second(f:fn(escaping fn()->i32)->i32)->i32 { f(fn(){42}) }
"#;

#[test]
fn nested_callback_lifetimes_survive_dispatch_updates_and_republication() {
    let files = [SourceFile {
        path: "absent/service.fox".into(),
        text: SERVICE.into(),
        is_mod: false,
    }];
    let mut source = faux::run::Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
    assert_eq!(
        source.call("service.entry", vec![]).unwrap(),
        SourceValue::Int(85)
    );
    let targets = [
        ("first", "take_first", "take_second", 42),
        ("second", "take_second", "take_first", 43),
    ];
    for (make, accept, reject, result) in targets {
        let value = source.call(&format!("service.{make}"), vec![]).unwrap();
        assert_eq!(
            source
                .call(&format!("service.{reject}"), vec![value.clone()])
                .unwrap_err()
                .kind,
            "InvalidArguments"
        );
        assert_eq!(
            source
                .call(&format!("service.{accept}"), vec![value])
                .unwrap(),
            SourceValue::Int(i128::from(result))
        );
    }
    let release = Release::compile(&files).unwrap();
    let mut reference = release.instantiate().unwrap();
    assert_eq!(reference.invoke("service::entry", &[]).unwrap(), 85);
    let next = release
        .edit(&json!([{"revise":"service::deferred","body":"{ let copy=callback; copy()+4 }"}]))
        .unwrap();
    let root = std::env::temp_dir().join(format!("nested-callbacks-{}", std::process::id()));
    let app = root.join("app");
    let cache = root.join("cache");
    Executable::build_program(release, Default::default(), &cache, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe = Executable::load(&app, profile).unwrap();
        assert!(exe.report().compiled.is_empty() && exe.report().bytecode.is_empty());
        let mut live = Instance::new(exe).unwrap();
        assert_eq!(live.invoke("service::entry", &[]).unwrap(), 85);
        for (make, accept, reject, result) in targets {
            let handle = live.invoke(&format!("service::{make}"), &[]).unwrap();
            assert!(
                live.invoke(&format!("service::{reject}"), std::slice::from_ref(&handle))
                    .is_err()
            );
            assert_eq!(
                live.invoke(&format!("service::{accept}"), std::slice::from_ref(&handle))
                    .unwrap(),
                result
            );
            live.closures()
                .release(handle["$closure"].as_u64().unwrap())
                .unwrap();
        }
        let plan = live.prepare(next.clone(), Default::default()).unwrap();
        live.adopt(plan).unwrap();
        let report = live.executable().report();
        match profile {
            Profile::Interpreter => assert!(
                report.bytecode.contains_key("service::deferred") && report.compiled.is_empty()
            ),
            Profile::Jit => {
                assert!(report.compiled.contains("service::deferred") && report.bytecode.is_empty())
            }
        }
        assert_eq!(live.invoke("service::entry", &[]).unwrap(), 88);
        let dest = root.join(format!("next-{profile:?}"));
        live.executable().republish(&dest, &cache).unwrap();
        let reopened = Executable::load(&dest, profile).unwrap();
        assert!(reopened.report().compiled.is_empty() && reopened.report().bytecode.is_empty());
        assert_eq!(
            Instance::new(reopened)
                .unwrap()
                .invoke("service::entry", &[])
                .unwrap(),
            88
        );
    }
    fs::remove_dir_all(root).unwrap();
}
