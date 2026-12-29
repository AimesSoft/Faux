//! 对运行中的匿名函数直接修订，已交给宿主的环境在释放前仍调用旧体。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{evolution::Error, release::Release};
use serde_json::json;
use std::fs;

const RULES: &str = r#"module rules : sim
use std.program.*
fn make(n:i32)->escaping fn(i32)->i32 { fn(x:i32) { x+n } }
fn apply(f:escaping fn(i32)->i32, x:i32)->i32 { f(x) }
fn alternate(x:i32,n:i32)->i32 { x*n }
fn total(n:i32)->i32 { apply(make(n), 5) }
var ticket:i64 = 0
fn install()->i32 {
    let target=read_property(inspect_definition("rules::make"),"/anonymous/0")
    let body=read_property(inspect_definition("rules::alternate"),"/editableBody")
    ticket=request_adoption(revise_definition(target,body))
    total(4)
}
fn status()->Text { read_property(adoption_result(ticket),"/status") }
"#;

#[test]
fn editing_the_captured_function_rechecks_the_lease_and_only_changes_future_work() {
    let files = faux::library::complete(vec![SourceFile {
        path: "absent/rules.fx".into(),
        text: RULES.into(),
        is_mod: false,
    }]);
    let initial = Release::compile(&files).unwrap();
    let make = initial.inspect("rules::make").unwrap();
    let target = make["anonymous"][0].as_str().unwrap();
    let root = std::env::temp_dir().join(format!("faux-closure-revision-{}", std::process::id()));
    let script = || serde_json::from_value(json!({"frames":0})).unwrap();
    let app = root.join("app");
    let code = root.join("code");
    Executable::build(initial.clone(), script(), &code, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    fs::remove_dir_all(code).unwrap();
    let mut fresh = None;
    for profile in [Profile::Jit, Profile::Interpreter] {
        let exe = Executable::load(&app, profile).unwrap();
        assert!(exe.report().compiled.is_empty() && exe.report().bytecode.is_empty());
        let mut instance = Instance::new(exe).unwrap();
        let old = instance.invoke("rules::make", &[json!(4)]).unwrap();
        let lease = old["$closure"].as_u64().unwrap();
        assert_eq!(instance.invoke("rules::install", &[]).unwrap(), 9);
        assert_eq!(instance.invoke("rules::status", &[]).unwrap(), "Blocked");
        assert_eq!(
            instance
                .invoke("rules::apply", &[old.clone(), json!(3)])
                .unwrap(),
            7
        );
        instance.closures().release(lease).unwrap();
        assert_eq!(instance.invoke("rules::install", &[]).unwrap(), 9);
        assert_eq!(instance.invoke("rules::status", &[]).unwrap(), "Adopted");
        assert!(matches!(
            instance.work("rules::apply", &[old, json!(3)]),
            Err(Error::Stale)
        ));
        let next = instance.current_release().clone();
        assert_eq!(
            next.inspect(target).unwrap()["origin"],
            initial.inspect(target).unwrap()["origin"]
        );
        let report = instance.executable().report();
        assert!(report.aot.contains("rules::alternate"));
        match profile {
            Profile::Jit => assert!(report.compiled.contains(target)),
            Profile::Interpreter => assert!(report.bytecode.contains_key(target)),
        }
        let fresh = fresh.get_or_insert_with(|| {
            let decoded = Release::decode(&next.encode().unwrap()).unwrap();
            Instance::new(
                Executable::build(decoded, script(), &root.join("fresh"), Profile::default())
                    .unwrap(),
            )
            .unwrap()
        });
        for n in [-4, 0, 4, 9] {
            let args = [json!(n)];
            let answer = instance.invoke("rules::total", &args).unwrap();
            assert_eq!(answer, 5 * n);
            assert_eq!(answer, fresh.invoke("rules::total", &args).unwrap());
        }
        let new = instance.invoke("rules::make", &[json!(4)]).unwrap();
        let after = new["$closure"].as_u64().unwrap();
        assert_ne!(after, lease);
        assert_eq!(
            instance.invoke("rules::apply", &[new, json!(3)]).unwrap(),
            12
        );
        instance.closures().release(after).unwrap();
    }
    fs::remove_dir_all(root).unwrap();
}
