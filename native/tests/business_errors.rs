use faux::{SourceFile, code::Value as SourceValue};
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{
    evolution::{Change, Instance as Reference, Revision},
    release::Release,
};
use serde_json::{Value, json};

const SERVICE: &str = r#"module billing : sim
struct Reason { code: i32, detail: Text }
enum Outcome { Ok(i32), Refused(Reason), Retry(i32) }
var trace: i32 = 0
fn read() -> i32 { trace }
fn fetch(x: i32) -> Outcome {
    trace += 1
    if x < 0 { return Outcome.Refused(Reason { code: x, detail: "invalid" }) }
    if x > 9 { return Outcome.Retry(x) }
    Outcome.Ok(x)
}
fn charge(x: i32) -> Outcome {
    defer { trace += 10 }
    let n = fetch(x)?
    trace += 100
    Outcome.Ok(60 / n)
}"#;
const PATCH: &str = r#"module revised : sim
use billing.*
patch fee on billing.charge {
    around(x) {
        let n = next(x)?
        Outcome.Ok(n + 1)
    }
}"#;

fn source(text: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        text: text.into(),
        path: format!("{}.fox", text.split_whitespace().nth(1).unwrap()),
        is_mod,
    }
}

fn check(mut invoke: impl FnMut(&str, &[Value]) -> Result<Value, String>, fee: i32) {
    assert_eq!(
        invoke("billing::charge", &[json!(-2)]).unwrap(),
        json!({"Refused":{"code":-2, "detail":"invalid"}})
    );
    assert_eq!(invoke("billing::read", &[]).unwrap(), 11);
    assert_eq!(
        invoke("billing::charge", &[json!(20)]).unwrap(),
        json!({"Retry":20})
    );
    assert_eq!(invoke("billing::read", &[]).unwrap(), 22);
    assert_eq!(
        invoke("billing::charge", &[json!(5)]).unwrap(),
        json!({"Ok":12+fee})
    );
    assert_eq!(invoke("billing::read", &[]).unwrap(), 133);
    assert!(invoke("billing::charge", &[json!(0)]).is_err());
    assert_eq!(invoke("billing::read", &[]).unwrap(), 133);
}

#[test]
fn successful_error_values_commit_but_faults_rollback_on_all_backends() {
    let files = [source(SERVICE, false), source(PATCH, true)];
    for (sources, fee) in [(&files[..1], 0), (&files[..], 1)] {
        let mut legacy = faux::run::Session::new(faux::build(sources).unwrap().code, &[]).unwrap();
        for (input, tag, expected) in [(-2, 1, 11), (20, 2, 22), (5, 0, 133)] {
            let result = legacy
                .call("billing.charge", vec![SourceValue::Int(input)])
                .unwrap();
            let SourceValue::Variant(_, actual, payload) = result else {
                panic!()
            };
            assert_eq!(actual, tag);
            if tag == 0 {
                assert_eq!(payload, vec![SourceValue::Int(12 + fee)]);
            }
            assert_eq!(
                legacy.call("billing.read", vec![]).unwrap(),
                SourceValue::Int(expected)
            );
        }
        let mut revision = Revision::compile(&files[..1]).unwrap();
        if sources.len() > 1 {
            revision = revision.derive(&Change::compile(sources).unwrap()).unwrap();
        }
        let mut reference = Reference::new(&revision).unwrap();
        check(
            |entry, args| reference.invoke(entry, args).map_err(|e| e.to_string()),
            fee as i32,
        );
    }
    let cache = std::env::temp_dir().join(format!("faux-business-{}", std::process::id()));
    let base = Release::compile(&files[..1]).unwrap();
    let next = base.append(&files[1..]).unwrap();
    let script = || serde_json::from_value(json!({"frames":0})).unwrap();
    let full = Executable::build(next.clone(), script(), &cache, Profile::Jit).unwrap();
    let mut native = Instance::new(full).unwrap();
    check(|entry, args| native.invoke(entry, args), 1);
    for profile in [Profile::Jit, Profile::Interpreter] {
        let executable = Executable::build(base.clone(), script(), &cache, profile).unwrap();
        let mut live = Instance::new(executable).unwrap();
        let plan = live.prepare(next.clone(), Default::default()).unwrap();
        live.adopt(plan).unwrap();
        check(|entry, args| live.invoke(entry, args), 1);
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn reject_missing_success_payload_or_incompatible_exit() {
    for bad in [
        "fn test() -> i32 { fetch(1)? }",
        "fn test() -> Outcome { defer { let x = fetch(1)? }; fetch(3) }",
        "enum Other { Ok(i32), Refused(Reason) }\nfn test() -> Other { Other.Ok(fetch(1)?) }",
        "enum Empty { Ok, Error }\nfn test(a: Empty) -> Empty { let x = a?; a }",
        "enum Plain { Ok(i32) }\nfn test(a: Plain) -> Plain { let x = a?; a }",
    ] {
        let test = source(&format!("{SERVICE}\n{bad}"), false);
        assert!(Release::compile(&[test]).is_err(), "{bad}");
    }
}

#[test]
fn propagation_is_an_exit_for_linear_around() {
    let strict = PATCH.replace("around(x)", "linear around(x)");
    let base = Release::compile(&[source(SERVICE, false)]).unwrap();
    base.append(&[source(&strict, true)]).unwrap();
    let invalid = strict.replace("let n = next(x)?", "let p = fetch(x)?; let n = next(p)?");
    let err = base.append(&[source(&invalid, true)]).err().unwrap();
    assert!(err.contains("linear"), "{err}");
}

#[test]
fn a_single_tuple_payload_stays_one_value() {
    let src = "module records : sim
enum Outcome { Ok((i32, i32)), Error(i32) }
fn fetch() -> Outcome { Outcome.Ok((2, 4)) }
fn swapped() -> Outcome { let (a, b) = fetch()?; Outcome.Ok((b, a)) }";
    let base = Revision::compile(&[source(src, false)]).unwrap();
    let mut reference = Reference::new(&base).unwrap();
    assert_eq!(
        reference.invoke("records::swapped", &[]).unwrap(),
        json!({"Ok":{"0":4,"1":2}})
    );
}
