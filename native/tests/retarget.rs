//! 初版和再次发布物都不读取源码，运行中的程序申请整批换目标和撤回。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::{Value, json};

const HOST: &str = r#"module counter : sim
use std.program.*
var ticket:i64=0
fn base(n:i32)->i32 {n+1}
fn step(n:i32)->i32 {#first base(n)}
fn other(n:i32)->i32 {#second base(n*2)}
fn show()->i32 {step(1)*100+other(1)}
fn check(edits:Text)->Text {preview_edits(edits,"bonus::tip")}
fn adopt(change:Text)->i32 {
    ticket=request_adoption(change)
    show()
}
fn withdrawal()->Text {build_change("[{\"remove\":\"growth\"}]")}
fn move_tip(review:Text,choice:i32,expected:Text)->i32 {
    let path="/selectors/0/candidates/"+format(choice)
    if read_property(review,"/selectors/0/clause")!="bonus::tip" {return -1}
    if read_property(review,path+"/valid")!="true" {return -2}
    if read_property(review,path+"/key")!=expected {return -3}
    adopt(read_property(review,path+"/change"))
}
fn input()->Text {read_property(inspect_definition("bonus::tip"),"/introducedTarget/owner")}
fn destination()->Text {read_property(inspect_definition("bonus::tip"),"/editableTarget/owner")}
fn status()->Text {read_property(adoption_result(ticket),"/status")}"#;
const GROWTH: &str = "module growth : sim
fn scale(n:i32)->i32 {n*2}
patch wrap on counter.step {around(n){#paid scale(next(n))}}";
const BONUS: &str = "module bonus : sim
fn plus(x:i32)->i32 {x+3}
patch tip on growth.wrap at #paid {around(x){ #inside plus(next(x)) }}";
const EXTRA: &str = "module extra : sim
patch times on bonus.tip at #inside {map(v){v*2}}";

#[test]
fn the_program_retargets_and_republishes_a_nested_chain_with_its_original_origin() {
    let base = Release::compile(
        &[HOST, GROWTH, BONUS, EXTRA]
            .into_iter()
            .enumerate()
            .map(|(i, text)| SourceFile {
                path: format!("absent/{i}.fx"),
                text: text.to_string(),
                is_mod: i > 0,
            })
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let root = std::env::temp_dir().join(format!("faux-retarget-{}", std::process::id()));
    let cache = root.join("build");
    let app = root.join("app");
    Executable::build_program(base.clone(), Default::default(), &cache, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    std::fs::remove_dir_all(&cache).unwrap();
    let origin = base.inspect("bonus::tip").unwrap()["origin"].clone();
    let edits = json!([{"retarget":"bonus::tip","target":"counter::other","key":"second"}]);
    let before = base.change(&edits).unwrap();
    let first = |call: &mut dyn FnMut(&str, &[Value]) -> Value| {
        assert_eq!(call("counter::input", &[]), "growth::wrap");
        assert_eq!(call("counter::destination", &[]), "growth::wrap");
        let response = call("counter::withdrawal", &[]);
        let report: Value = serde_json::from_str(response.as_str().unwrap()).unwrap();
        let candidates = report["selectors"][0]["candidates"].as_array().unwrap();
        let index = candidates
            .iter()
            .position(|n| n["owner"] == "counter::step" && n["key"] == "first")
            .unwrap();
        let mut args = [response, json!(index), json!("second")];
        assert_eq!(call("counter::move_tip", &args), -3);
        assert_eq!(call("counter::show", &[]), 1403);
        args[2] = json!("first");
        assert_eq!(call("counter::move_tip", &args), 1403);
        assert_eq!(call("counter::status", &[]), "Adopted");
        assert_eq!(call("counter::show", &[]), 1003);
        assert_eq!(
            call(
                "counter::adopt",
                &[json!(serde_json::to_string(&before).unwrap())]
            ),
            1003
        );
        assert_eq!(call("counter::status", &[]), "Stale");
        assert_eq!(call("counter::move_tip", &args), 1003);
        assert_eq!(call("counter::status", &[]), "Stale");
    };
    let last = |call: &mut dyn FnMut(&str, &[Value]) -> Value| {
        assert_eq!(call("counter::input", &[]), "growth::wrap");
        assert_eq!(call("counter::destination", &[]), "counter::step");
        let report = call("counter::check", &[json!(edits.to_string())]);
        let report: Value = serde_json::from_str(report.as_str().unwrap()).unwrap();
        assert_eq!(
            report["candidate"]["introducedTarget"]["owner"],
            "growth::wrap"
        );
        assert_eq!(
            report["candidate"]["editableTarget"]["owner"],
            "counter::other"
        );
        assert_eq!(report["candidate"]["origin"], origin);
        assert_eq!(
            call("counter::adopt", &[json!(report["change"].to_string())]),
            1003
        );
        assert_eq!(call("counter::status", &[]), "Adopted");
        assert_eq!(call("counter::show", &[]), 212);
        assert_eq!(call("counter::destination", &[]), "counter::other");
        assert_eq!(call("counter::input", &[]), "growth::wrap");
    };
    let mut reference = base.instantiate().unwrap();
    first(&mut |entry, args| reference.invoke(entry, args).unwrap());
    let moved = reference.current_release().unwrap().version().to_owned();
    last(&mut |entry, args| reference.invoke(entry, args).unwrap());
    for profile in [Profile::Jit, Profile::Interpreter] {
        let mut instance = Instance::new(Executable::load(&app, profile).unwrap()).unwrap();
        let report = instance.executable().report();
        assert!(report.compiled.is_empty() && report.bytecode.is_empty());
        first(&mut |entry, args| instance.invoke(entry, args).unwrap());
        assert_eq!(instance.generation(), 1);
        assert_eq!(instance.current_release().version(), moved);
        assert!(
            instance
                .executable()
                .report()
                .aot
                .contains("counter::other")
        );
        let dest = root.join(format!("reissued-{profile:?}"));
        instance.executable().republish(&dest, &cache).unwrap();
        let mut next = Instance::new(Executable::load(&dest, profile).unwrap()).unwrap();
        assert_eq!(next.current_release().version(), moved);
        let report = next.executable().report();
        assert!(report.compiled.is_empty() && report.bytecode.is_empty());
        assert_eq!(next.invoke("counter::show", &[]).unwrap(), 1003);
        last(&mut |entry, args| next.invoke(entry, args).unwrap());
        assert_eq!(
            next.current_release().version(),
            reference.current_release().unwrap().version()
        );
        let mut full = Instance::new(
            Executable::build_program(
                next.current_release().clone(),
                Default::default(),
                &cache,
                Profile::default(),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(full.invoke("counter::show", &[]).unwrap(), 212);
        assert_eq!(full.invoke("counter::base", &[json!(1)]).unwrap(), 2);
    }
    std::fs::remove_dir_all(root).unwrap();
}
