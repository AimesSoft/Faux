use faux_exec::{
    ir::Program,
    model::Fault,
    reference::{FrameMeter, Session},
};
use faux_vm::{MixedOutcome, compile};
use serde_json::json;

const SOURCE: &str = r#"
{"session":"charge","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":1,"fuel":1}
region main {"signature":{"params":[],"result":"i32"},"slots":{"result":{"Value":"i32"}},"owner":null,"lower":null}
before:0 - Int ["result",41]
charge:3 ! Charge {"node":"charge","ordinal":3}
after:0 - Return "result"
"#;

#[test]
fn explicit_charge_matches_reference_without_an_owner() {
    let program: Program = SOURCE.parse().unwrap();
    let code = compile(&program).unwrap();
    for (budget, fuel, fault) in [
        (1, 1, None),
        (0, 0, Some(Fault::Abandoned)),
        (1, 0, Some(Fault::FuelExhausted)),
    ] {
        let mut meter = FrameMeter { budget, fuel };
        let expected = Session::new(&program)
            .unwrap()
            .root("main", 0, false, FrameMeter { budget, fuel })
            .unwrap();
        let mut session = code.mixed_session();
        let main = session.link("main").unwrap();
        let mut frame = session.begin(0, vec![], &mut meter).unwrap();
        let actual = frame.enter(&main, vec![], None).unwrap();
        if let Some(fault) = fault {
            let expected = expected.unwrap_err();
            let actual = actual.err().unwrap();
            assert_eq!(actual.kind, fault);
            assert_eq!(
                (actual.kind, actual.frame, actual.segment, actual.site),
                (
                    expected.kind,
                    expected.frame,
                    expected.segment,
                    expected.site
                )
            );
        } else {
            assert!(expected.is_ok());
            assert!(matches!(actual, Ok(MixedOutcome::Returned(value)) if value == json!(41)));
            frame.commit().unwrap();
            assert_eq!((meter.budget, meter.fuel), (0, 0));
        }
    }
}

#[test]
fn merged_adds_charge_each_adjustment_in_load_order() {
    let program: Program = r#"
{"session":"adjust","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"out":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":2}
region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"},"delta":{"Value":"i32"},"out":{"Inout":"i32"}},"owner":null,"lower":null}
main:0 - Int ["n",10]
main:1 - Resource ["out","out"]
main:2 ! Write ["out","n"]
value@mod-a/0:0 ! Charge {"node":"value@mod-a/0","ordinal":0}
value@mod-b/0:0 ! Charge {"node":"value@mod-b/0","ordinal":0}
main:3 - Int ["delta",5]
main:4 ! Add ["n","n","delta"]
main:5 ! Write ["out","n"]
main:6 - Return "n"
"#.parse().unwrap();
    let code = compile(&program).unwrap();
    for (budget, fuel, fault) in [(4, 1, Some(Fault::FuelExhausted)), (1, 1, Some(Fault::Abandoned)), (4, 2, None)] {
        let mut meter = FrameMeter { budget, fuel };
        let mut reference = Session::new(&program).unwrap();
        let expected = reference.root("main", 0, false, FrameMeter { budget, fuel }).unwrap();
        let mut session = code.mixed_session();
        let entry = session.link("main").unwrap();
        let out = faux_runtime::Place {
            root: faux_runtime::Root::Resource(session.runtime_ids().resources.resolve("out").unwrap()),
            path: vec![],
        };
        let mut frame = session.begin(0, vec![], &mut meter).unwrap();
        let actual = frame.enter(&entry, vec![], None).unwrap();
        if let Some(fault) = fault {
            let expected = expected.unwrap_err();
            let actual = actual.err().unwrap();
            assert_eq!(actual.kind, fault);
            assert_eq!(actual.site.to_string(), "value@mod-b/0:0");
            assert_eq!((actual.kind, actual.frame, actual.segment, actual.site),
                (expected.kind, expected.frame, expected.segment, expected.site));
            assert!(frame.commit().is_err());
        } else {
            assert!(expected.is_ok());
            assert!(matches!(actual, Ok(MixedOutcome::Returned(value)) if value == json!(15)));
            frame.commit().unwrap();
        }
        let mut next = session.begin(1, vec![], &mut meter).unwrap();
        assert_eq!(next.world().load_place_word(&out), Ok(if fault.is_some() { 0 } else { 15 }));
        next.rollback();
    }
}
