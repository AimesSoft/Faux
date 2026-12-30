//! 宿主经补丁调用无补丁的递归函数。进入补丁后，next 和递归都沿用同一份燃料。
use faux::SourceFile;
use faux_exec::{
    model::Fault,
    reference::{ExecutionFault, FrameMeter, Session},
};
use faux_native::delivery::{Executable, Profile};
use faux_pipeline::release::Release;
use serde_json::json;

const BASE: &str = r#"
module service : sim
var total:i32 = 0
task mark() { total += 10 }
fn walk(n:i32) -> i32 { if n == 0 { 0 } else { walk(n - 1) + 1 } }
fn change(n:i32, x:inout i32) -> i32 { x += 1; x }
fn run(n:i32) -> i32 { start mark(); change(n, &total) }
"#;

const WRAP: &str = r#"
module extra : sim
patch wrap on service.change {
    around(n, x) {
        let v = next(n, &x)
        v + service.walk(n)
    }
}
"#;

#[test]
fn recursive_call_inherits_fuel_from_the_immediate_patch_and_rolls_back_on_exhaustion() {
    let base = Release::compile(&[SourceFile {
        path: "service.fox".into(),
        text: BASE.into(),
        is_mod: false,
    }])
    .unwrap();
    let wrapped = base.edit(&json!([{"add":WRAP}])).unwrap();
    let loaded = wrapped.load_program(Default::default()).unwrap();
    let dir = std::env::temp_dir().join(format!("faux-recursive-meter-{}", std::process::id()));
    let mut mismatches = Vec::new();
    for delta in [None, Some(Profile::Interpreter), Some(Profile::Jit)] {
        let initial = if delta.is_some() { &base } else { &wrapped };
        let exe = Executable::build_program(
            initial.clone(),
            Default::default(),
            &dir,
            delta.unwrap_or(Profile::Jit),
        )
        .unwrap();
        let exe = if delta.is_some() {
            exe.prepare(wrapped.clone()).unwrap()
        } else {
            exe
        };
        let report = exe.report();
        assert!(report.aot.contains("service::walk"));
        match delta {
            None => assert!(report.compiled.is_empty() && report.bytecode.is_empty()),
            Some(Profile::Interpreter) => assert!(report.bytecode.contains_key("service::change")),
            Some(Profile::Jit) => assert!(report.compiled.contains("service::change")),
        }

        // start 与 change 消耗预算。next、进入 walk 和七次递归还消耗燃料。
        for (budget, fuel, kind) in [
            (11, 0, Some(Fault::FuelExhausted)),
            (11, 1, Some(Fault::FuelExhausted)),
            (11, 2, Some(Fault::FuelExhausted)),
            (11, 8, Some(Fault::FuelExhausted)),
            (10, 8, Some(Fault::Abandoned)),
            (11, 9, None),
        ] {
            let meter = || FrameMeter { budget, fuel };
            let mut reference = Session::new(&loaded.program).unwrap();
            let mut native = exe.session(None).unwrap();
            let args = [json!(7)];
            let expected = reference
                .root_values("service::run", &args, 0, false, meter())
                .unwrap();
            assert_eq!(expected.as_ref().err().map(|f| &f.kind), kind.as_ref());
            if kind.is_none() {
                assert_eq!(expected, Ok(Some(json!(8))));
            }
            let result = native
                .invoke("service::run", &args, meter())
                .unwrap()
                .map_err(|f| ExecutionFault {
                    kind: f.kind,
                    frame: f.frame,
                    segment: f.segment,
                    site: f.site,
                });
            let value = native.snapshot().resources["service::total"].clone();
            if result != expected
                || value != json!(u8::from(expected.is_ok()))
                || native.task_count() != reference.task_count()
            {
                mismatches.push(format!(
                    "{delta:?} {budget}/{fuel} expected {expected:?}, got {result:?}, total {value}, queued {}",
                    native.task_count()
                ));
            }
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}
