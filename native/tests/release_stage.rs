//! 旧工具可能送来未冻结登记表或未检查初值的变更。三种执行均须在选版前拒绝。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::{Value, json};

#[test]
fn an_invalid_data_stage_is_a_definition_conflict_on_all_backends() {
    let text = concat!(
        include_str!("../../examples/evolving/self_edit.fx"),
        r#"
const amount:i32=3
stage seed
registry Items:i32
generate supply in seed { define Items["book"]=1 }
fn total()->i32 { var n=0; for (_,v) in Items { n+=v*amount }; n }
fn build(edits:Text)->Text { build_change(edits) }
"#
    );
    let base = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "notebook.fx".into(),
        text: text.into(),
        is_mod: false,
    }]))
    .unwrap();
    let dir = std::env::temp_dir().join(format!("faux-release-stage-{}", std::process::id()));
    let valid = json!([{"revise":"notebook::amount","body":"{ 8 }"}]);
    let revised = base.edit(&valid).unwrap();
    let run = |invoke: &mut dyn FnMut(&str, &[Value]) -> Value| {
        let mut call = |name: &str, args: &[Value]| invoke(&format!("notebook::{name}"), args);
        let decode = |json: Value| serde_json::from_str::<Value>(json.as_str().unwrap()).unwrap();
        for (edit, reason) in [
            (
                json!([{"revise":"notebook::amount","body":"{ 1/0 }"}]),
                "DivideZero",
            ),
            (
                json!([{"revise":"notebook::supply","body":r#"{ define Items["book"]=3; define Items["book"]=4 }"#}]),
                "重复登记",
            ),
        ] {
            let received = json!({"base":base.version(),"edits":edit});
            assert_eq!(call("apply", &[json!(received.to_string())]), 2);
            let outcome = decode(call("outcome", &[]));
            assert_eq!(outcome["status"], "Conflict", "{outcome}");
            assert_eq!(outcome["generation"], 0);
            assert_eq!(outcome["version"], base.version());
            for report in [
                outcome,
                decode(call("report", &[])),
                decode(call("build", &[json!(edit.to_string())])),
            ] {
                assert!(
                    report["error"]
                        .as_str()
                        .is_some_and(|msg| msg.contains(reason)),
                    "{report}"
                );
            }
            assert_eq!(call("total", &[]), 3);
        }
        assert_eq!(call("compose", &[json!(valid.to_string())]), 2);
        let outcome = decode(call("outcome", &[]));
        assert_eq!(outcome["status"], "Adopted", "{outcome}");
        assert_eq!(outcome["generation"], 1);
        assert_eq!(outcome["version"], revised.version());
        assert_eq!(call("total", &[]), 8);
    };
    let mut reference = base.instantiate().unwrap();
    run(&mut |name, args| reference.invoke(name, args).unwrap());
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &dir, profile).unwrap();
        let mut live = Instance::new(exe).unwrap();
        run(&mut |name, args| live.invoke(name, args).unwrap());
    }
    std::fs::remove_dir_all(dir).unwrap();
}
