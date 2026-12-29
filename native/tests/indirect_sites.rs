//! 函数值调用位点，按位置换实参，保留实际目标、捕获和可写位置。
use faux::{SourceFile, code::Value as Product};
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::json;
use std::fs;

const HOST: &str = "module callbacks : sim
var seen:i32=0
fn choose(n:i32)->escaping fn(i32)->i32 {
    seen+=10
    if n<0 { return fn(v:i32){ v*2 } }
    fn(x:i32){ x+n }
}
fn mark(n:i32)->i32 { seen+=1; n }
fn run(n:i32)->i32 {
    seen=0
    let v=#spot choose(n)(mark(n))
    100*v+seen
}
fn bump(first:inout i32,second:inout i32)->i32 { first+=1; second+=2; first+second }
fn edit(i:i32)->i32 {
    var items=[3,7]
    let f:fn(inout i32,inout i32)->i32=bump
    let v=#update f(&items[0],&items[i])
    100*v+10*items[0]+items[1]
}
fn unchanged()->i32 {seen}";

const UPDATE: &str = "module sale : sim
patch apply on callbacks.run at #spot { around(x){ if x==0 {return 7}; next(x+1)+next(x) } }
patch transform on callbacks.edit at #update { around(a,b){ next(&b,&a) } }";

fn source(text: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        text: text.into(),
        path: format!("absent/{is_mod}.fx"),
        is_mod,
    }
}

#[test]
fn replacing_indirect_sites_preserves_callees_arguments_and_locations_on_both_profiles() {
    let original = source(HOST, false);
    let base = Release::compile(std::slice::from_ref(&original)).unwrap();
    let next = base.edit(&json!([{"add":UPDATE}])).unwrap();
    let next = Release::decode(&next.encode().unwrap()).unwrap();
    let undo = next.remove(&["sale"]).unwrap();
    let mut source = faux::run::Session::new(
        faux::build(&[original, source(UPDATE, true)]).unwrap().code,
        &[],
    )
    .unwrap();
    let mut reference = next.instantiate().unwrap();
    let dir = std::env::temp_dir().join(format!("faux-indirect-{}", std::process::id()));
    let app = dir.join("app");
    let code = dir.join("build");
    Executable::build_program(base, Default::default(), &code, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    fs::remove_dir_all(code).unwrap();
    let mut mixed = [Profile::Jit, Profile::Interpreter]
        .map(|p| Instance::new(Executable::load(&app, p).unwrap()).unwrap());
    for service in &mut mixed {
        let report = service.executable().report();
        assert!(
            report.compiled.is_empty()
                && report.bytecode.is_empty()
                && report.aot.contains("callbacks::run")
        );
        assert_eq!(service.invoke("callbacks::run", &[json!(3)]).unwrap(), 611);
        let version = service.prepare(next.clone(), Default::default()).unwrap();
        service.adopt(version).unwrap();
        let report = service.executable().report();
        assert!(report.aot.contains("callbacks::unchanged"));
        match report.profile {
            Profile::Jit => {
                assert!(report.compiled.contains("callbacks::run") && report.bytecode.is_empty())
            }
            Profile::Interpreter => assert!(
                report.bytecode.contains_key("callbacks::run") && report.compiled.is_empty()
            ),
        }
    }
    let mut full = Instance::new(
        Executable::build_program(
            next,
            Default::default(),
            &dir.join("full"),
            Profile::default(),
        )
        .unwrap(),
    )
    .unwrap();
    let report = full.executable().report();
    assert!(report.compiled.is_empty() && report.bytecode.is_empty());
    for (name, n, expected) in [
        ("run", 3, 1311),
        ("run", -2, -589),
        ("run", 0, 711),
        ("edit", 1, 1358),
    ] {
        let name = format!("callbacks::{name}");
        let input = [json!(n)];
        assert_eq!(
            source.call(&name, vec![Product::Int(n.into())]).unwrap(),
            Product::Int(expected.into())
        );
        assert_eq!(reference.invoke(&name, &input).unwrap(), expected);
        for service in mixed.iter_mut().chain([&mut full]) {
            assert_eq!(service.invoke(&name, &input).unwrap(), expected);
        }
    }
    for service in mixed.iter_mut().chain([&mut full]) {
        let before = service.snapshot().resources;
        assert!(service.invoke("callbacks::edit", &[json!(0)]).is_err());
        assert_eq!(before, service.snapshot().resources);
    }
    for service in &mut mixed {
        let version = service.prepare(undo.clone(), Default::default()).unwrap();
        service.adopt(version).unwrap();
        let report = service.executable().report();
        assert!(
            report.compiled.is_empty()
                && report.bytecode.is_empty()
                && report.aot.contains("callbacks::run")
        );
        assert_eq!(service.invoke("callbacks::run", &[json!(3)]).unwrap(), 611);
    }
    fs::remove_dir_all(dir).unwrap();
}
