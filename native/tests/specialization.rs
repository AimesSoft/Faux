use faux::SourceFile;
use faux_exec::reference::FrameMeter;
use faux_native::delivery::{Executable, Profile};
use faux_pipeline::release::Release;
use serde_json::json;
const BASE: &str = "module scoring : sim
interface Score { fn score(self) -> i32 }
impl<T> Score for T as Generic { fn score(self) -> i32 { 3 } }
fn read<T: Score>(value: T) -> i32 { value.score() }
fn sample() -> i32 { read(1) }
fn other() -> i32 { read(true) }
fn direct() -> i32 { let n: i32 = 1; n.score() }";
const EXT: &str = "module fine : sim
use scoring.*
impl Score for i32 as Exact { fn score(self) -> i32 { 5 } }";

fn source(text: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        text: text.into(),
        path: format!("{}.fx", text.split_whitespace().nth(1).unwrap()),
        is_mod,
    }
}
fn call(exe: &Executable, name: &str) -> i64 {
    exe.session(None)
        .unwrap()
        .invoke(
            &format!("scoring::{name}"),
            &[],
            FrameMeter {
                budget: 1000,
                fuel: 1000,
            },
        )
        .unwrap()
        .unwrap()
        .unwrap()
        .as_i64()
        .unwrap()
}
#[test]
fn exact_receiver_supersedes_the_generic_choice_in_both_delivery_modes() {
    let cache = std::env::temp_dir().join(format!("faux-specialization-{}", std::process::id()));
    let initial = Release::compile(&[source(BASE, false)]).unwrap();
    let addition = source(EXT, true);
    let next = initial.append(&[addition.clone()]).unwrap();
    let original = initial.inspect("scoring::direct").unwrap();
    assert_eq!(original["dispatch"][0]["requiresNoExact"], true);
    let updated = next.inspect("scoring::direct").unwrap();
    assert_eq!(updated["dispatch"][0]["requiresNoExact"], false);
    assert_eq!(updated["dispatch"][0]["implementation"]["pkg"], "fine");
    assert!(
        initial.impact(&next)["affected"]
            .as_array()
            .unwrap()
            .contains(&json!("scoring::sample"))
    );
    let mut legacy = faux::run::Session::new(
        faux::build(&[source(BASE, false), addition]).unwrap().code,
        &[],
    )
    .unwrap();
    for (name, expected) in [("sample", 5), ("other", 3), ("direct", 5)] {
        assert_eq!(
            legacy.call(&format!("scoring.{name}"), vec![]).unwrap(),
            faux::code::Value::Int(expected)
        );
    }
    let script = || serde_json::from_value(json!({"frames":0})).unwrap();
    let fresh = Executable::build(next.clone(), script(), &cache, Profile::Jit).unwrap();
    for profile in [Profile::Jit, Profile::Interpreter] {
        let base = Executable::build(initial.clone(), script(), &cache, profile).unwrap();
        let changed = base.prepare(next.clone()).unwrap();
        for (name, expected) in [("sample", 5), ("other", 3), ("direct", 5)] {
            assert_eq!(call(&base, name), 3);
            assert_eq!(call(&fresh, name), expected);
            assert_eq!(call(&changed, name), expected);
        }
        assert!(changed.report().aot.contains("scoring::other"));
        assert!(!changed.report().aot.contains("scoring::direct"));
        assert!(
            changed
                .report()
                .rejected
                .iter()
                .filter(|r| r.entry.region == "scoring::direct")
                .any(|r| r.changes.iter().any(|c| c.patch.contains("fine::Exact")))
        );
        assert!(
            changed
                .report()
                .aot
                .iter()
                .any(|r| r.starts_with("scoring::read#") && r.contains("bool"))
        );
        let reverted = changed.prepare(next.remove(&["fine"]).unwrap()).unwrap();
        assert_eq!(call(&reverted, "sample"), 3);
        assert!(reverted.report().compiled.is_empty() && reverted.report().bytecode.is_empty());
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn two_matching_rules_of_the_same_priority_are_ambiguous() {
    let initial = Release::compile(&[source(BASE, false)]).unwrap();
    let exact = initial.append(&[source(EXT, true)]).unwrap();
    for (base, extra) in [
        (
            &initial,
            EXT.replace("impl Score for i32", "impl<U> Score for U"),
        ),
        (&exact, EXT.replace("fine", "alternate")),
    ] {
        let error = base.append(&[source(&extra, true)]).err().unwrap();
        assert!(error.contains("实现冲突"), "{error}");
    }
}

#[test]
fn associated_types_follow_the_selected_rule_after_reloading() {
    let code = "module title : sim
interface Key { type Out; fn key(self) -> Out }
impl<T> Key for T { type Out = bool; fn key(self) -> Out { true } }
impl Key for i32 { type Out = i32; fn key(self) -> Out { self } }
fn convert<T: Key>(x: T) -> T.Out { x.key() }
fn sample() -> i32 { if convert(true) { convert(42) } else { 0 } }";
    let invalid = code.replace(
        "fn sample() -> i32 { if convert(true) { convert(42) } else { 0 } }",
        "fn sample() -> bool { convert(42) }",
    );
    assert!(faux::build(&[source(&invalid, false)]).is_err());
    let files = [source(code, false)];
    let code = faux::build(&files).unwrap().code;
    let mut legacy = faux::run::Session::new(code, &[]).unwrap();
    assert_eq!(
        legacy.call("title.sample", vec![]).unwrap(),
        faux::code::Value::Int(42)
    );
    let release = Release::decode(&Release::compile(&files).unwrap().encode().unwrap()).unwrap();
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    let program = release.load(&script).unwrap().program;
    let mut session = faux_exec::reference::Session::new(&program).unwrap();
    let result = session
        .root_values(
            "title::sample",
            &[],
            0,
            false,
            FrameMeter {
                budget: 1000,
                fuel: 1000,
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(result, Some(json!(42)));
}

#[test]
fn generic_clauses_and_their_children_survive_specialization_and_republication() {
    let wrap = "module adjust : sim
fn offset(x:i32)->i32 { x+2 }
patch add on scoring.read { around(n) { #change offset(next(n)) } }";
    let initial = Release::compile(&[source(BASE, false), source(wrap, true)]).unwrap();
    let adjusted = initial.edit(&json!([{"patch":"bonus::tip","target":"adjust::add","key":"change","op":"add","value":10}])).unwrap();
    let next = adjusted.append(&[source(EXT, true)]).unwrap();
    let restored = Release::decode(&next.encode().unwrap()).unwrap();
    let reverted = restored.remove(&["fine"]).unwrap();
    assert_eq!(reverted.version(), adjusted.version());
    for name in [
        "scoring::read",
        "scoring::sample",
        "adjust::add",
        "bonus::tip",
    ] {
        let original = adjusted.inspect(name).unwrap();
        assert_eq!(
            restored.inspect(name).unwrap()["origin"],
            original["origin"],
            "{name}"
        );
        assert_eq!(
            reverted.inspect(name).unwrap()["origin"],
            original["origin"],
            "{name}"
        );
    }
    let cache = std::env::temp_dir().join(format!("faux-generic-clauses-{}", std::process::id()));
    for profile in [Profile::Jit, Profile::Interpreter] {
        let script = serde_json::from_value(json!({"frames":0})).unwrap();
        let base = Executable::build(initial.clone(), script, &cache, profile).unwrap();
        let first = base.prepare(adjusted.clone()).unwrap();
        let second = first.prepare(restored.clone()).unwrap();
        let back = second.prepare(reverted.clone()).unwrap();
        for (exe, expected) in [(&base, 5), (&first, 15), (&second, 17), (&back, 15)] {
            assert_eq!(call(exe, "sample"), expected);
        }
        assert_eq!(call(&second, "other"), 15);
        assert_eq!(call(&second, "direct"), 5);
    }
    std::fs::remove_dir_all(cache).unwrap();
}
