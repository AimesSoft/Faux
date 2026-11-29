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
fn generated_quarter_loop_preserves_first_fault() {
    let template = include_str!("../loads/math.exec");
    let (header, body) = template.split_once('\n').unwrap();
    for (body, owner) in [
        (body.to_owned(), false),
        (body.replace("\"owner\": null, \"lower\": null}\ntick.0", "\"owner\": \"mod\", \"lower\": null}\ntick.0"), true),
        (body.replace("\"start\", \"temp\"]", "\"start\", \"i\"]"), false),
        (body.replace("\"i\", \"i\", \"one\"]", "\"i\", \"i\", \"start\"]"), false),
        (body.replace("\"limiti\", 512", "\"limiti\", 0"), false),
        (body.replace("\"start\", \"start\", 17", "\"start\", \"start\", 2147483647"), false),
    ] {
        if owner { assert!(body.contains("\"owner\": \"mod\"")); }
        let code = faux_vm::compile_text(&format!("{header}\n{body}")).unwrap();
        for (budget, fuel) in [(0, 0), (1, 0), (2, 1), (3, 2), (513, 512), (515, 515), (2000, 2000)] {
            let meter = || FrameMeter { budget, fuel };
            let mut fast = code.simulation();
            let actual = fast.root::<true>("tick", meter()).unwrap();
            let mut safe = code.simulation();
            assert_eq!(actual, safe.root::<false>("tick", meter()).unwrap());
            assert_eq!(fast.resources(), safe.resources());
        }
    }
}

#[test]
fn generated_array_page_respects_witnesses_and_rollback() {
    let template = r#"
{"session":"array-page","entry":"main","layouts":{"i32":"I32","bool":"Bool","array":{"Array":"i32"}},"resources":{"array":["array",ITEMS]},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"i32"},"slots":{"array":{"Inout":"array"},"element":{"Inout":"i32"},"index":{"Value":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
test:0 - Resource ["array","array"]
test:1 - Int ["index",INDEX]
test:2 ! Index ["element","array","index"]
test:3 - Int ["result",153]
test:4 ! Write ["element","result"]
test:5 - Mark
test:6 ! Read ["result","element"]
test:7 - Return "result"
"#;
    for (length, index, erase, stale_write, todo) in [
        (64, 63, false, false, false), (64, 63, false, false, true),
        (65, 63, false, false, false), (65, 64, false, false, false), (65, 65, false, false, false),
        (65, -1, false, false, false), (65, 63, true, false, false),
        (65, 64, true, false, false), (65, 63, true, true, false),
    ] {
        let initial = json!((0..length).collect::<Vec<_>>());
        let mut text = template.replace("ITEMS", &initial.to_string()).replace("INDEX", &index.to_string());
        if erase { text = text.replace("test:5 - Mark", "test:5 ! Erase [\"array\",\"index\"]"); }
        if stale_write { text = text.replace("test:6 ! Read [\"result\",\"element\"]", "test:6 ! Write [\"element\",\"result\"]"); }
        if todo { text = text.replace("test:7 - Return \"result\"", "test:7 ! Todo"); }
        let source: Program = text.parse().unwrap();
        let code = compile(&source).unwrap();
        let mut fast = code.simulation();
        let meter = || FrameMeter { budget: 20, fuel: 20 };
        let actual = fast.root::<true>("main", meter()).unwrap();
        let mut reference = Session::new(&source).unwrap();
        let expected = reference.root("main", 0, true, meter()).unwrap();
        assert_eq!(actual.as_ref().err().map(|err| (err.kind, err.frame, err.segment, &err.site)),
            expected.as_ref().err().map(|err| (err.kind, err.frame, err.segment, &err.site)));
        let mut safe = code.simulation();
        assert_eq!(actual, safe.root::<false>("main", meter()).unwrap());
        assert_eq!(fast.resources(), safe.resources());
        assert_eq!(fast.whole_entries(), u64::from(length <= 64 && !erase));
        if todo || erase || !(0..length).contains(&index) { assert_eq!(fast.resources()["array"], initial); }
        else { assert_eq!(fast.resources()["array"][index as usize], 153); }
    }
}

#[test]
fn generated_resource_field_restores_first_write_on_charge_failure() {
    let source: Program = r#"
{"session":"resource-field","entry":"main","layouts":{"i32":"I32","bool":"Bool","record":{"Record":{"word":"i32"}}},"resources":{"state":["record",{"word":19}]},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"i32"},"slots":{"base":{"Inout":"record"},"field":{"Inout":"i32"},"value":{"Value":"i32"}},"owner":"mod","lower":null}
test:0 - Resource ["base","state"]
test:1 ! Field ["field","base","word"]
test:2 - Int ["value",153]
test:3 ! Write ["field","value"]
test:4 ! Charge {"node":"test","ordinal":4}
test:5 ! Read ["value","field"]
test:6 - Return "value"
"#.parse().unwrap();
    let code = compile(&source).unwrap();
    for (budget, fuel, fault) in [(20, 20, None), (20, 0, Some(Fault::FuelExhausted)), (0, 20, Some(Fault::Abandoned))] {
        let meter = || FrameMeter { budget, fuel };
        let mut generated = code.simulation();
        generated.profile_whole_exits();
        let actual = generated.root::<true>("main", meter()).unwrap();
        let mut reference = Session::new(&source).unwrap();
        let expected = reference.root("main", 0, true, meter()).unwrap();
        assert_eq!(actual.as_ref().err().map(|err| (err.kind, err.frame, err.segment, &err.site)),
            expected.as_ref().err().map(|err| (err.kind, err.frame, err.segment, &err.site)));
        assert_eq!(actual.err().map(|err| err.kind), fault);
        assert_eq!(generated.resources()["state"], json!({"word": if fault.is_some() { 19 } else { 153 }}));
        assert_eq!(generated.whole_entries(), 1);
        // 单区域入口在区内回调里服务资源绑定，整个根调用不退出区域。
        #[cfg(feature = "portable-region-v2")]
        assert_eq!(generated.whole_exit_stats().map(|(_, count, _)| count).sum::<u64>(), 0);
    }
}

#[test]
fn generated_faults_and_success_match_exec() {
    for (text, budget, fuel, expected) in [
        (SOURCE.to_owned(), 20, 20, None),
        (
            SOURCE.replace("- Less [\"more\",", "! Numeric [\"more\",\"Lt\","),
            20,
            20,
            None,
        ),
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
        (
            SOURCE.replace(
                "Add [\"result\",\"result\",\"one\"]",
                "Add [\"result\",\"left\",\"right\"]",
            ),
            0,
            0,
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
        assert_eq!(generated.whole_entries(), 1);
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
        assert_eq!(simulation.whole_entries(), 1);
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

#[test]
fn generated_fixed_division_and_conversion_match_rust() {
    let template = r#"
{"session":"fixed","entry":"main","layouts":{"i32":"I32","bool":"Bool","fix":{"Number":"Fix"}},"resources":{"divisor":["fix",DIVISOR]},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"i32"},"slots":{"p":{"Inout":"fix"},"one":{"Value":"i32"},"left":{"Value":"fix"},"right":{"Value":"fix"},"quotient":{"Value":"fix"},"result":{"Value":"i32"}},"owner":null,"lower":null}
read:0 - Resource ["p","divisor"]
load:0 ! Read ["right","p"]
int:0 - Int ["one",-3]
fix:0 ! Convert ["left","one"]
div:0 ! Numeric ["quotient","Div","left","right"]
whole:0 ! Convert ["result","quotient"]
done:0 - Return "result"
"#;
    for (divisor, expected) in [(0, None), (2i64 << 32, Some(-1)), (1i64 << 31, Some(-6))] {
        let source: Program = template.replace("DIVISOR", &divisor.to_string()).parse().unwrap();
        let mut code = compile(&source).unwrap();
        let mut outcomes = vec![];
        for generated in [true, false] {
            if !generated { code.disable_portable(); }
            let mut session = code.mixed_session();
            let entry = session.link("main").unwrap();
            let mut meter = FrameMeter { budget: 20, fuel: 20 };
            let mut frame = session.begin(0, vec![], &mut meter).unwrap();
            let result = match frame.enter(&entry, vec![], None).unwrap() {
                Ok(MixedOutcome::Returned(value)) => Ok(value),
                Err(failure) => Err(failure),
                _ => panic!("不应让出"),
            };
            outcomes.push(result);
        }
        assert_eq!(outcomes[0], outcomes[1]);
        match (&outcomes[0], expected) {
            (Ok(value), Some(expected)) => assert_eq!(*value, json!(expected)),
            (Err(fault), None) => {
                assert_eq!(fault.kind, Fault::DivideZero);
                assert_eq!(fault.site.to_string(), "div:0");
            }
            _ => panic!("定点结果或故障不一致"),
        }
    }
}
