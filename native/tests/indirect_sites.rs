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
        path: format!("absent/{is_mod}.fox"),
        is_mod,
    }
}

#[test]
fn a_running_program_checks_the_local_source_of_its_indirect_call_before_rebinding() {
    check_rebinding(
        "local",
        "BODY",
        "{let handle=f; let cb=handle; #spot cb(n)}",
        "{let handle=g; let cb=handle; #spot cb(n+1)}",
        "/callee/source/op/local/slot",
        "f",
        "g",
    );
}

#[test]
fn a_running_program_checks_the_tuple_component_of_a_callback_before_rebinding() {
    check_rebinding(
        "tuple",
        "BODY",
        "{match (f,g) { (cb,_) => #spot cb(n) }}",
        "{match (f,g) { (_,cb) => #spot cb(n+1) }}",
        "/callee/pattern/path/0/0",
        "0",
        "1",
    );
}

#[test]
fn a_running_program_checks_a_reused_capture_slot_before_rebinding() {
    check_rebinding(
        "capture",
        "{let cb=f; let inner=fn(n:i32) BODY; inner(n)}",
        "{#spot cb(n)}",
        "{#spot g(n+1)}",
        "/callee/captures/0/source/op/local/slot",
        "f",
        "g",
    );
}

fn check_rebinding(
    name: &str,
    container: &str,
    original: &str,
    revised: &str,
    path: &str,
    from: &str,
    to: &str,
) {
    let host = r#"module calls : sim
use std.program.*
var ticket:i64=0
fn run(f:escaping fn(i32)->i32,g:escaping fn(i32)->i32,n:i32)->i32 BODY
fn value()->i32 {run(fn(x:i32){x*2},fn(x:i32){x+10},3)}
fn preview(edits:Text)->Text {preview_edits(edits,"calls::run")}
fn update(edits:Text)->i32 {
    ticket=request_adoption(build_change(edits))
    value()
}
fn choose(edits:Text,version:Text,index:i32,from:Text,to:Text)->i32 {
    let report=preview(edits)
    if read_property(report,"/version")!=version {return -1}
    let path="/selectors/0/candidates/"+format(index)
    if read_property(report,path+"/valid")!="true" {return -2}
    let source="SOURCE"
    if read_property(report,"/selectors/0"+source)!=from {return -3}
    if read_property(report,path+source)!=to {return -4}
    let targets=read_property(report,path+"/targets")
    update(replace_property(edits,"/0/targets",targets))
}
fn status()->Text {read_property(adoption_result(ticket),"/status")}"#
        .replace("BODY", &container.replace("BODY", original))
        .replace("SOURCE", path);
    let patch = "module fee : sim\npatch adjust on calls.run at #spot { map(v){v+1} }";
    let base = Release::compile(&[source(&host, false), source(patch, true)]).unwrap();
    let root = std::env::temp_dir().join(format!("faux-rebind-{name}-{}", std::process::id()));
    let owner = base.inspect("fee::adjust").unwrap()["editableTarget"]["owner"].clone();
    let unchanged = json!([{"revise":owner,"body":original.replace("cb(n)","cb(n+1)")}]);
    let modified = json!([{"revise":owner,"body":revised,"targets":{}}]);
    let mut expected = base.instantiate().unwrap();
    let check = |call: &mut dyn FnMut(&str, &[serde_json::Value]) -> serde_json::Value| {
        assert_eq!(call("calls::update", &[json!(unchanged.to_string())]), 7);
        assert_eq!(call("calls::status", &[]), "Adopted");
        let conflict = call("calls::preview", &[json!(modified.to_string())]);
        let report: serde_json::Value = serde_json::from_str(conflict.as_str().unwrap()).unwrap();
        assert!(report["error"].as_str().unwrap().contains("对应未确认"));
        let selected = report["selectors"][0]["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .position(|c| c["key"] == "spot" && c["valid"] == true)
            .unwrap();
        let mut args = [
            json!(modified.to_string()),
            report["version"].clone(),
            json!(selected),
            json!(from),
            json!(from),
        ];
        assert_eq!(call("calls::choose", &args), -4);
        assert_eq!(call("calls::value", &[]), 9);
        args[4] = json!(to);
        assert_eq!(call("calls::choose", &args), 9);
        assert_eq!(call("calls::status", &[]), "Adopted");
        assert_eq!(call("calls::value", &[]), 15);
        assert_eq!(call("calls::choose", &args), -1);
    };
    check(&mut |name, args| expected.invoke(name, args).unwrap());
    let next = expected.current_release().unwrap();
    let build = |release, profile| {
        Instance::new(
            Executable::build_program(release, Default::default(), &root, profile).unwrap(),
        )
        .unwrap()
    };
    let mut full = build(next.clone(), Profile::default());
    assert_eq!(full.invoke("calls::value", &[]).unwrap(), 15);
    for profile in [Profile::Interpreter, Profile::Jit] {
        let mut service = build(base.clone(), profile);
        check(&mut |name, args| service.invoke(name, args).unwrap());
        assert_eq!(service.current_release().version(), next.version());
    }
    fs::remove_dir_all(root).unwrap();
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
