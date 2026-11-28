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
