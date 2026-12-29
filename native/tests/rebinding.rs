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
            include_str!("../../examples/evolving/service.fx"),
            include_str!("../../examples/evolving/rule.fx"),
            include_str!("../../examples/evolving/correction.fx"),
            include_str!("../../examples/evolving/rebind.fx"),
        ]
        .into_iter()
        .enumerate()
        .map(|(n, text)| SourceFile {
            path: format!("absent/{n}.fx"),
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
