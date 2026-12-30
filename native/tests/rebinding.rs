//! 分裂旧子句中的调用。正在运行的服务从自己的发布物生成草案，等待版本绑定的选择。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::{Value, json};
use std::fs;

#[test]
fn the_service_rechecks_its_own_rebinding_against_the_reviewed_version() {
    let files = faux::library::complete(
        [
            include_str!("../../examples/evolving/service.fox"),
            include_str!("../../examples/evolving/rule.fox"),
            include_str!("../../examples/evolving/correction.fox"),
            include_str!("../../examples/evolving/rebind.fox"),
        ]
        .into_iter()
        .enumerate()
        .map(|(n, text)| SourceFile {
            path: format!("absent/{n}.fox"),
            text: text.into(),
            is_mod: n > 0,
        })
        .collect(),
    );
    let base = Release::compile(&files).unwrap();
    let dir = std::env::temp_dir().join(format!("faux-service-rebinding-{}", std::process::id()));
    let script = || serde_json::from_value(json!({"frames":0})).unwrap();
    let code = dir.join("code");
    let app = dir.join("app");
    Executable::build(base.clone(), script(), &code, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    fs::remove_dir_all(code).unwrap();
    let mut branches = vec![];
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe = std::rc::Rc::new(Executable::load(&app, profile).unwrap());
        assert!(exe.report().compiled.is_empty() && exe.report().bytecode.is_empty());
        for (at, (key, two, four)) in [("two", 5, 4), ("four", 2, 7)].into_iter().enumerate() {
            let mut instance = Instance::shared(exe.clone()).unwrap();
            let review = instance.invoke("editor::review", &[]).unwrap();
            let report: Value = serde_json::from_str(review.as_str().unwrap()).unwrap();
            let pointer = format!("/selectors/0/candidates/{at}");
            let candidate = report.pointer(&pointer).unwrap();
            assert_eq!(candidate["key"], key);
            assert_eq!(candidate["valid"], true);
            assert_eq!(
                instance.invoke("service::decode", &[json!("two")]).unwrap(),
                5
            );
            assert_eq!(
                instance
                    .invoke(
                        "editor::choose",
                        &[report["version"].clone(), json!("/unknown")]
                    )
                    .unwrap(),
                "Conflict"
            );
            assert_eq!(instance.generation(), 0);
            let selection = [report["version"].clone(), json!(pointer)];
            assert_eq!(
                instance.invoke("editor::choose", &selection).unwrap(),
                "Pending"
            );
            assert_eq!(instance.invoke("editor::status", &[]).unwrap(), "Adopted");
            assert_eq!(
                instance.invoke("editor::choose", &selection).unwrap(),
                "Stale"
            );
            assert_eq!(instance.generation(), 1);
            if branches.len() <= at {
                let current =
                    Release::decode(&instance.current_release().encode().unwrap()).unwrap();
                let reference = current.instantiate().unwrap();
                let full = Instance::new(
                    Executable::build(
                        current,
                        script(),
                        &dir.join(format!("full-{at}")),
                        Profile::default(),
                    )
                    .unwrap(),
                )
                .unwrap();
                branches.push((reference, full));
            }
            let (reference, full) = &mut branches[at];
            assert_eq!(
                instance.current_release().version(),
                full.current_release().version()
            );
            for (text, expected) in [("one", 1), ("two", two), ("four", four), ("other", 0)] {
                let args = [json!(text)];
                assert_eq!(instance.invoke("service::decode", &args).unwrap(), expected);
                assert_eq!(full.invoke("service::decode", &args).unwrap(), expected);
                assert_eq!(
                    reference.invoke("service::decode", &args).unwrap(),
                    expected
                );
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_program_can_compare_and_apply_joint_choices_without_partially_rebinding_one_selector() {
    let files = [
        r#"module counter : sim
use std.program.*
var ticket:i64=0
fn cost(n:i32)->i32 {n+1}
fn step(n:i32)->i32 {#a cost(n)*10+#b cost(n*2)}
fn options(edits:Text)->Text {preview_edits(edits,"counter::step")}
fn pick(report:Text, choice:i32)->i32 {
    let change=read_property(report,"/combinations/"+format(choice)+"/change")
    ticket=request_adoption(change)
    step(1)
}
fn status()->Text {read_property(adoption_result(ticket),"/status")}"#,
        "module rules : sim\npatch large on counter.step at #a {replace(x){7}}\npatch small on counter.step at #b {replace(x){4}}",
    ].into_iter().enumerate().map(|(i,text)|SourceFile{path:format!("absent/{i}.fox"), text:text.into(),is_mod:i>0}).collect::<Vec<_>>();
    let base = Release::compile(&files).unwrap();
    let edits = json!([{"revise":"counter::step","body":"{#first cost(n)*100+#last cost(n+1)}"}]);
    let report = base.preview_report(&edits, "counter::step").unwrap_err();
    let cache = std::env::temp_dir().join(format!("faux-combinations-{}", std::process::id()));
    let build = |release, profile| {
        let exe = Executable::build_program(release, Default::default(), &cache, profile).unwrap();
        assert!(exe.report().bytecode.is_empty() && exe.report().compiled.is_empty());
        Instance::new(exe).unwrap()
    };
    let cases = report["combinations"].as_array().unwrap();
    assert_eq!(cases.len(), 2);
    let mut results = Vec::new();
    for (at, case) in cases.iter().enumerate() {
        let next = base
            .derive(&serde_json::from_value(case["change"].clone()).unwrap())
            .unwrap();
        let mut full = build(next.clone(), Profile::default());
        let expected = full.invoke("counter::step", &[json!(1)]).unwrap();
        results.push(expected.as_i64().unwrap());
        let mut reference = base.instantiate().unwrap();
        let exercise = |call: &mut dyn FnMut(&str, &[Value]) -> Value| {
            let received = call("counter::options", &[json!(edits.to_string())]);
            assert_eq!(
                serde_json::from_str::<Value>(received.as_str().unwrap()).unwrap(),
                report
            );
            assert_eq!(call("counter::step", &[json!(1)]), 74);
            assert_eq!(call("counter::pick", &[received.clone(), json!(at)]), 74);
            assert_eq!(call("counter::status", &[]), "Adopted");
            assert_eq!(call("counter::step", &[json!(1)]), expected);
            assert_eq!(call("counter::pick", &[received, json!(1 - at)]), expected);
            assert_eq!(call("counter::status", &[]), "Stale");
        };
        exercise(&mut |entry, args| reference.invoke(entry, args).unwrap());
        for profile in [Profile::Jit, Profile::Interpreter] {
            let mut instance = build(base.clone(), profile);
            exercise(&mut |entry, args| instance.invoke(entry, args).unwrap());
            assert_eq!(instance.current_release().version(), case["target"]);
            assert_eq!(instance.generation(), 1);
        }
    }
    results.sort();
    assert_eq!(results, [407, 704]);
    fs::remove_dir_all(cache).unwrap();
}
