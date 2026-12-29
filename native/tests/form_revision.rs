use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::json;
use std::fs;

const RULES: &str = include_str!("../../examples/evolving/rules/registry.fx");
const ACTIONS: &str = include_str!("../../examples/evolving/rules/choices.fx");
const MORE: &str = include_str!("../../examples/evolving/rules/bonus.fx");

#[test]
fn optional_rule_invalidation_and_retraction_match_the_rebuilt_native_program() {
    let source = SourceFile {
        path: "absent/rules.fx".into(),
        text: RULES.into(),
        is_mod: false,
    };
    let base=Release::compile(&[source]).unwrap().edit(&json!([
        {"add":ACTIONS},
        {"add":"module note : sim\npatch keep on actions.present at #choice { around() { next() } }"}
    ])).unwrap();
    let script = || serde_json::from_value(json!({"frames":0})).unwrap();
    let root = std::env::temp_dir().join(format!("faux-rules-{}", std::process::id()));
    let app = root.join("app");
    let cache = root.join("cache");
    Executable::build(base.clone(), script(), &cache, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    fs::remove_dir_all(cache).unwrap();
    let after = base.edit(&json!([{"add":MORE}])).unwrap();
    let full = Executable::build(
        after.clone(),
        script(),
        &root.join("rebuilt"),
        Profile::default(),
    )
    .unwrap();
    let mut fresh = Instance::new(full).unwrap();
    for profile in [Profile::Jit, Profile::Interpreter] {
        let original = Executable::load(&app, profile).unwrap();
        let mut instance = Instance::new(original).unwrap();
        assert_eq!(instance.invoke("actions::present", &[]).unwrap(), 0);
        assert_eq!(
            instance.invoke("actions::dispatch", &[json!(3)]).unwrap(),
            6
        );
        let current = instance.current_release();
        let change = current.change(&json!([{"add":MORE}])).unwrap();
        let candidate = current.derive(&change).unwrap();
        assert_eq!(candidate.version(), after.version());
        instance
            .adopt(instance.prepare(candidate, Default::default()).unwrap())
            .unwrap();
        let report = instance.executable().report();
        assert!(!report.aot.contains("actions::present"));
        assert!(report.aot.contains("actions::count"));
        assert_eq!(instance.invoke("actions::present", &[]).unwrap(), 1);
        for n in [-2, 0, 3, 17] {
            let args = [json!(n)];
            let value = instance.invoke("actions::dispatch", &args).unwrap();
            assert_eq!(value, n + 10);
            assert_eq!(value, fresh.invoke("actions::dispatch", &args).unwrap());
        }
        let original = instance.current_release().remove(&["more"]).unwrap();
        instance
            .adopt(instance.prepare(original, Default::default()).unwrap())
            .unwrap();
        let report = instance.executable().report();
        assert!(report.compiled.is_empty() && report.bytecode.is_empty());
        assert_eq!(instance.invoke("actions::present", &[]).unwrap(), 0);
        assert_eq!(
            instance.invoke("actions::dispatch", &[json!(3)]).unwrap(),
            6
        );
    }
    fs::remove_dir_all(root).unwrap();
}
