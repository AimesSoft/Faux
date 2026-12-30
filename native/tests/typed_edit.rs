//! 同一个 Faux 调用者在参考执行、原生加解释器和原生加 JIT 下观察相同的提交边界。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::{Value, json};

const SOURCE: &str = concat!(
    include_str!("../../examples/evolving/counter.fox"),
    r#"
var saved: Site = Site.Stale
fn twice() -> i32 { step() + step() }
fn rejects(owner: Text) -> bool {
    let site = definition(owner).call_to("counter::step")
    match site.adjust("extra::test", IntegerEdit.Add(3)).submit().status() {
        Status.Conflict(why) => why != ""
        _ => false
    }
}
fn remember() { saved = definition("counter::step").entry() }
fn reuse() -> Status { saved.adjust("extra::test", IntegerEdit.Scale(3)).submit().status() }
fn invalid() -> bool {
    let attempt = definition("counter::step").revise("{ false }").submit()
    match attempt.status() {
        Status.Conflict(why) => why != ""
        _ => false
    }
}
fn queue_and_check() -> bool {
    add_step(2)
    match pending.status() {
        Status.Pending => true
        _ => false
    }
}
fn clear() { pending.forget() }
"#
);

fn exercise(mut call: impl FnMut(&str, &[Value]) -> Value) {
    assert_eq!(call("counter::status", &[]), json!({"Unknown":{}}));
    assert_eq!(call("counter::advance", &[]), 1);
    for owner in ["counter::step", "counter::twice"] {
        assert_eq!(call("counter::rejects", &[json!(owner)]), true);
    }
    assert_eq!(call("counter::invalid", &[]), true);
    call("counter::remember", &[]);
    assert_eq!(call("counter::set_step", &[json!(4)]), 1);
    assert_eq!(call("counter::status", &[]), json!({"Adopted":{}}));
    assert_eq!(call("counter::reuse", &[]), json!({"Stale":{}}));
    assert_eq!(call("counter::advance", &[]), 5);
    assert_eq!(call("counter::queue_and_check", &[]), true);
    assert_eq!(call("counter::status", &[]), json!({"Adopted":{}}));
    assert_eq!(call("counter::advance", &[]), 11);
    assert_eq!(call("counter::step", &[]), 4);
    assert_eq!(call("counter::twice", &[]), 8);
    call("counter::clear", &[]);
    assert_eq!(call("counter::status", &[]), json!({"Unknown":{}}));
}

#[test]
fn typed_edits_preserve_state_and_take_effect_after_the_current_work() {
    let release = Release::compile_project(&[SourceFile {
        path: "counter.fox".into(),
        text: SOURCE.into(),
        is_mod: false,
    }])
    .unwrap();
    let mut reference = release.instantiate().unwrap();
    exercise(|name, args| reference.invoke(name, args).unwrap());
    assert_eq!(reference.generation(), 2);
    let dir = std::env::temp_dir().join(format!("faux-edit-{}", std::process::id()));
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe = Executable::build(
            release.clone(),
            serde_json::from_value(json!({"frames":0})).unwrap(),
            &dir,
            profile,
        )
        .unwrap();
        let mut instance = Instance::new(exe).unwrap();
        exercise(|name, args| instance.invoke(name, args).unwrap());
        assert_eq!(instance.generation(), 2);
        assert_eq!(
            instance.current_release().version(),
            reference.current_release().unwrap().version()
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}
