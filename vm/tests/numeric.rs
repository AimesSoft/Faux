use faux_exec::{ir::Program, model::Fault, reference::FrameMeter};
use faux_vm::{compile, verify};

const SOURCE: &str = r#"
{"session":"numeric","entry":"main","layouts":{"i32":"I32","i64":"I64","bool":"Bool"},"resources":{"input":["i64",2147483649]},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"i32"},"slots":{"input":{"Inout":"i64"},"wide":{"Value":"i64"},"small":{"Value":"i32"},"divisor":{"Value":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
test:0 - Resource ["input","input"]
test:1 ! Read ["wide","input"]
test:2 ! Adjust {"dst":"wide","src":"wide","delta":"-2147483670","scale":"2","floor":"-40","cap":"123456789012345678901234567890"}
test:3 ! Add64 ["wide","wide","wide"]
test:4 ! Convert ["small","wide"]
test:5 - Int ["divisor",7]
test:6 ! Numeric ["small","Rem","small","divisor"]
test:7 ! Arithmetic32 ["result","Div","small","divisor"]
test:8 - Return "result"
"#;

#[test]
fn numeric_layouts_and_faults() {
    for text in [
        SOURCE.to_owned(),
        SOURCE.replace("\"divisor\",7]", "\"divisor\",0]"),
    ] {
        let source: Program = text.parse().unwrap();
        let code = compile(&source).unwrap();
        verify(&source, &code.bytes()).unwrap();
        let mut trace = vec![];
        let reference = source
            .start()
            .unwrap()
            .advance_metered(
                &source,
                &mut trace,
                &mut FrameMeter {
                    budget: 20,
                    fuel: 20,
                },
                0,
            )
            .unwrap();
        let run = code.run_fast();
        assert_eq!(trace, run.trace);
        match reference {
            Ok(status) => assert_eq!(run.status, status),
            Err(expected) => {
                let actual = run.failure.unwrap();
                assert_eq!(actual.kind, Fault::DivideZero);
                assert_eq!(
                    (actual.kind, actual.frame, actual.segment, actual.site),
                    (
                        expected.kind,
                        expected.frame,
                        expected.segment,
                        expected.site
                    )
                );
            }
        }
    }
}

#[test]
fn conditional_adjustments_validate_types_and_leave_the_final_range_check_until_after_merging() {
    use faux_vm::{Budget, MixedOutcome, Passes, compile_optimized, verify_optimized};
    use serde_json::json;
    let source = r#"
{"session":"conditional","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"i32"},"slots":{"active":{"Value":"bool"},"other":{"Value":"bool"},"x":{"Value":"i32"}},"owner":null,"lower":null}
test:0 - Int ["x",2147483647]
test:1 - Const ["active",true]
test:2 - Const ["other",false]
test:3 ! Adjust {"dst":"x","src":"x","delta":"1","scale":"1","floor":null,"cap":null,"conditional":[["active",{"Add":"-1"}],["other",{"Scale":"7"}]]}
test:4 - Return "x"
"#;
    for invalid in [
        source.replace(r#"["active",{"Add""#, r#"["x",{"Add""#),
        source.replace(r#""-1""#, r#""-0.5""#),
        source.replace(r#""7""#, r#""bad""#),
    ] {
        let program: Program = invalid.parse().unwrap();
        assert!(program.check().is_err());
        assert!(compile(&program).is_err());
    }
    let program: Program = source.parse().unwrap();
    let code = compile(&program).unwrap();
    let (optimized, _) = compile_optimized(&program, Passes::ALL, Budget::default()).unwrap();
    let invalid = String::from_utf8(code.bytes())
        .unwrap()
        .replace(r#""Add":"-1""#, r#""Add":"-0.5""#);
    assert!(verify(&program, invalid.as_bytes()).is_err());
    assert!(verify_optimized(&program, invalid.as_bytes()).is_err());
    for image in [
        verify(&program, &code.bytes()).unwrap(),
        verify_optimized(&program, &optimized.bytes()).unwrap(),
    ] {
        let mut session = image.mixed_session();
        let mut meter = FrameMeter {
            budget: 20,
            fuel: 20,
        };
        let main = session.link("main").unwrap();
        let mut frame = session.begin(0, vec![], &mut meter).unwrap();
        let result = frame.enter(&main, vec![], None).unwrap().unwrap();
        assert!(matches!(result,MixedOutcome::Returned(value) if value==json!(i32::MAX)));
    }
}
