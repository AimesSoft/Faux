#![cfg(feature = "portable")]

use faux_exec::{
    ir::Program,
    model::Fault,
    reference::{FrameMeter, Session},
};
use faux_vm::{MixedOutcome, compile};
use serde_json::json;

const SOURCE: &str = r#"
{"session":"portable","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"i32"},"slots":{"left":{"Value":"i32"},"right":{"Value":"i32"},"result":{"Value":"i32"},"one":{"Value":"i32"},"more":{"Value":"bool"}},"owner":"mod","lower":null}
test.0:0 - Int ["left",-2147483648]
test.1:0 - Int ["right",-1]
test.2:0 ! Arithmetic32 ["result","Rem","left","right"]
test.3:0 - Int ["one",1]
test.4:0 - Less ["more","result","one"]
test.5:0 - Branch ["more","test.6:0","test.8:0"]
test.6:0 ! Add ["result","result","one"]
test.7:0 ! Back "test.4:0"
test.8:0 - Copy ["left","result"]
test.9:0 - Return "left"
"#;

#[test]
fn generated_faults_and_success_match_exec() {
    for (text, budget, fuel, expected) in [
        (SOURCE.to_owned(), 20, 20, None),
        (
            SOURCE.replace("\"right\",-1]", "\"right\",0]"),
            20,
            20,
            Some(Fault::DivideZero),
        ),
        (
            SOURCE.replace("\"Rem\"", "\"Div\""),
            20,
            20,
            Some(Fault::Overflow),
        ),
        (SOURCE.to_owned(), 0, 0, Some(Fault::Abandoned)),
        (SOURCE.to_owned(), 20, 0, Some(Fault::FuelExhausted)),
    ] {
        let source: Program = text.parse().unwrap();
        let mut code = compile(&source).unwrap();
        let mut reference = Session::new(&source).unwrap();
        let mut generated = code.simulation();
        let meter = || FrameMeter { budget, fuel };
        let result = generated.root::<true>("main", meter()).unwrap();
        let reference = reference.root("main", 0, true, meter()).unwrap();
        assert!(generated.portable_stats().1 >= 3);
        if let Some(expected_kind) = expected {
            let actual = result.as_ref().unwrap_err();
            let expected = reference.unwrap_err();
            assert_eq!(actual.kind, expected_kind);
            assert_eq!(
                (actual.kind, actual.frame, actual.segment, &actual.site),
                (
                    expected.kind,
                    expected.frame,
                    expected.segment,
                    &expected.site
                )
            );
        } else {
            assert!(result.is_ok() && reference.is_ok());
        }
        drop(generated);
        code.disable_portable();
        assert_eq!(
            code.simulation().root::<true>("main", meter()).unwrap(),
            result
        );
    }
}

#[test]
fn generated_words_survive_yield_and_retry() {
    let text = SOURCE.replace(
        "test.9:0 - Return \"left\"",
        concat!(
            "test.9:0 - Yield\n",
            "test.10:0 ! Add [\"right\",\"left\",\"one\"]\n",
            "test.11:0 - Copy [\"result\",\"right\"]\n",
            "test.12:0 - Return \"result\"",
        ),
    );
    let source: Program = text.parse().unwrap();
    let code = compile(&source).unwrap();
    let mut session = code.mixed_session();
    let entry = session.link("main").unwrap();
    let mut meter = FrameMeter { budget: 2, fuel: 2 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    let MixedOutcome::Suspended(continuation) =
        frame.enter(&entry, vec![], Some(&entry)).unwrap().unwrap()
    else {
        panic!("应当让出")
    };
    frame.commit().unwrap();
    assert_eq!((meter.budget, meter.fuel), (1, 1));

    for retry in [false, true] {
        let mut frame = session.begin(1, vec![], &mut meter).unwrap();
        let MixedOutcome::Returned(value) = frame.resume(&continuation).unwrap().unwrap() else {
            panic!("应当返回")
        };
        assert_eq!(value, json!(2));
        if retry {
            frame.commit().unwrap();
        } else {
            frame.rollback();
        }
    }
}

#[test]
fn generated_integer_overflow_policies() {
    let template = r#"
{"session":"policies","entry":"main","layouts":{"i32":"I32","bool":"Bool","n":{"Number":{"Integer":{"bits":64,"signed":false,"overflow":"POLICY"}}}},"resources":{"value":["n",18446744073709551615]},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"n"},"slots":{"p":{"Inout":"n"},"value":{"Value":"n"},"result":{"Value":"n"}},"owner":null,"lower":null}
read:0 - Resource ["p","value"]
load:0 ! Read ["value","p"]
mul:0 ! Numeric ["result","Mul","value","value"]
mark:0 - Mark
copy:0 - Copy ["value","result"]
result:0 - Return "value"
"#;
    for (policy, value) in [
        ("Check", None),
        ("Saturate", Some(u64::MAX)),
        ("Wrap", Some(1)),
    ] {
        let source: Program = template.replace("POLICY", policy).parse().unwrap();
        let mut code = compile(&source).unwrap();
        let expected = code.run_safe();
        let mut simulation = code.simulation();
        let meter = || FrameMeter {
            budget: 20,
            fuel: 20,
        };
        let generated = simulation.root::<true>("main", meter()).unwrap();
        assert_eq!(generated.is_ok(), value.is_some());
        assert_eq!(generated.err(), expected.failure);
        assert!(simulation.portable_stats().1 > 0);
        drop(simulation);

        for generated in [true, false] {
            if !generated {
                code.disable_portable();
            }
            let mut session = code.mixed_session();
            let entry = session.link("main").unwrap();
            let mut meter = meter();
            let mut frame = session.begin(0, vec![], &mut meter).unwrap();
            match (frame.enter(&entry, vec![], None).unwrap(), value) {
                (Ok(MixedOutcome::Returned(actual)), Some(value)) => {
                    assert_eq!(actual, json!(value))
                }
                (Err(actual), None) => assert_eq!(actual.site.to_string(), "mul:0"),
                _ => panic!("溢出策略或结果不一致"),
            }
        }
    }
}
