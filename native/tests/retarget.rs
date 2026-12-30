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
fn replace_rule(edits:Text,index:i32,from:Text,to:Text)->i32 {
    let review=check(edits)
    let path="/selectors/0/candidates/"+format(index)
    if read_property(review,"/selectors/0/targetOrigin/change")!=from {return -4}
    if read_property(review,path+"/targetOrigin/change")!=to {return -5}
    move_tip(review,index,"paid")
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

fn program(rule: &str) -> Release {
    Release::compile(
        &[HOST, rule, BONUS, EXTRA]
            .into_iter()
            .enumerate()
            .map(|(i, text)| SourceFile {
                path: format!("absent/{i}.fox"),
                text: text.to_string(),
                is_mod: i > 0,
            })
            .collect::<Vec<_>>(),
    )
    .unwrap()
}

#[test]
fn a_reissued_clause_can_split_the_old_site_without_choosing_a_branch_for_the_program() {
    let base = program(GROWTH);
    let cache = std::env::temp_dir().join(format!("faux-split-replace-{}", std::process::id()));
    let split = GROWTH.replace(
        "#paid scale(next(n))",
        "#left scale(next(n))*10 + #right scale(n)",
    );
    let module = Release::compile(
        &[HOST, &split]
            .into_iter()
            .enumerate()
            .map(|(i, text)| SourceFile {
                path: format!("absent/{i}.fox"),
                text: text.into(),
                is_mod: i > 0,
            })
            .collect::<Vec<_>>(),
    )
    .unwrap()
    .inspect("growth::*")
    .unwrap()["moduleEdits"][0]
        .clone();
    let edits = json!([{"remove":"growth"},module]);
    let build = |release, profile| {
        Instance::new(
            Executable::build_program(release, Default::default(), &cache, profile).unwrap(),
        )
        .unwrap()
    };
    for (choice, expected) in [("left", 14203), ("right", 5003)] {
        let apply = |call: &mut dyn FnMut(&str, &[Value]) -> Value| {
            let review = call("counter::check", &[json!(edits.to_string())]);
            let report: Value = serde_json::from_str(review.as_str().unwrap()).unwrap();
            let at = report["selectors"][0]["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .position(|c| {
                    c["owner"] == "growth::wrap" && c["key"] == choice && c["valid"] == true
                })
                .unwrap();
            let mut args = [review, json!(at), json!("paid")];
            assert_eq!(call("counter::move_tip", &args), -3);
            assert_eq!(call("counter::show", &[]), 1403);
            args[2] = json!(choice);
            assert_eq!(call("counter::move_tip", &args), 1403);
            assert_eq!(call("counter::status", &[]), "Adopted");
            assert_eq!(call("counter::show", &[]), expected);
            assert_eq!(call("counter::move_tip", &args), expected);
            assert_eq!(call("counter::status", &[]), "Stale");
        };
        let mut reference = base.instantiate().unwrap();
        apply(&mut |id, args| reference.invoke(id, args).unwrap());
        let target = reference.current_release().unwrap();
        let mut full = build(target.clone(), Profile::default());
        assert_eq!(full.invoke("counter::show", &[]).unwrap(), expected);
        for profile in [Profile::Jit, Profile::Interpreter] {
            let mut app = build(base.clone(), profile);
            apply(&mut |id, args| app.invoke(id, args).unwrap());
            assert_eq!(app.current_release().version(), target.version());
        }
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn the_program_confirms_a_reissued_target_by_origin_before_and_after_republishing() {
    let base = program(GROWTH);
    let cache = std::env::temp_dir().join(format!("faux-new-origin-{}", std::process::id()));
    let origin = base.inspect("bonus::tip").unwrap();
    let mut reference = base.instantiate().unwrap();
    let build = |release, profile| {
        Instance::new(
            Executable::build_program(release, Default::default(), &cache, profile).unwrap(),
        )
        .unwrap()
    };
    let mut services = [Profile::Jit, Profile::Interpreter].map(|p| build(base.clone(), p));
    for (multiplier, old, new) in [(4, 1403, 2203), (6, 2203, 3003)] {
        let before = reference.current_release().unwrap();
        let fresh = program(&GROWTH.replace("n*2", &format!("n*{multiplier}")));
        let module = fresh.inspect("growth::*").unwrap()["moduleEdits"][0].clone();
        let edits = json!([{"remove":"growth"},module]);
        let report = before.preview_report(&edits, "bonus::tip").unwrap_err();
        let index = report["selectors"][0]["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .position(|c| c["owner"] == "growth::wrap" && c["key"] == "paid" && c["valid"] == true)
            .unwrap();
        let from = before.inspect("growth::wrap").unwrap()["origin"]["change"].clone();
        let to = fresh.inspect("growth::wrap").unwrap()["origin"]["change"].clone();
        let apply = |call: &mut dyn FnMut(&str, &[Value]) -> Value| {
            let mut args = [
                json!(edits.to_string()),
                json!(index),
                from.clone(),
                from.clone(),
            ];
            assert_eq!(call("counter::replace_rule", &args), -5);
            assert_eq!(call("counter::show", &[]), old);
            args[3] = to.clone();
            assert_eq!(call("counter::replace_rule", &args), old);
            assert_eq!(call("counter::status", &[]), "Adopted");
            assert_eq!(call("counter::show", &[]), new);
        };
        apply(&mut |id, args| reference.invoke(id, args).unwrap());
        let expected = reference.current_release().unwrap();
        let mut full = build(expected.clone(), Profile::default());
        assert_eq!(full.invoke("counter::show", &[]).unwrap(), new);
        for service in &mut services {
            apply(&mut |id, args| service.invoke(id, args).unwrap());
            assert_eq!(service.current_release().version(), expected.version());
            let tip = service.current_release().inspect("bonus::tip").unwrap();
            assert_eq!(tip["origin"], origin["origin"]);
            assert_eq!(
                tip["introducedTargetOrigin"],
                origin["introducedTargetOrigin"]
            );
            assert_eq!(tip["editableTargetOrigin"]["change"], to);
            if multiplier == 4 {
                let profile = service.executable().report().profile;
                let app = cache.join(format!("app-{profile:?}"));
                service.executable().republish(&app, &cache).unwrap();
                *service = Instance::new(Executable::load(&app, profile).unwrap()).unwrap();
                assert_eq!(service.invoke("counter::show", &[]).unwrap(), new);
            }
        }
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn the_program_retargets_and_republishes_a_nested_chain_with_its_original_origin() {
    let base = program(GROWTH);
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
