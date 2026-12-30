use faux::{SourceFile, build, run::Session};

fn source(name: &str, text: &str, is_mod: bool) -> SourceFile {
    SourceFile { path: format!("{name}.fox"), text: format!("module {name} : sim\n{text}"), is_mod }
}

#[test]
fn state_identity_patch_and_save() {
    let files = [
        source("store", "struct Count { n: i32 }
var first: Count = Count { n: 3 }
var second: Count = default
var step: i32 = 1", false),
        source("commands", "fn apply() {
    alias x = store.second
    x.n = store.first.n + store.step
}", false),
        source("extra", "use store.*
extend Count { more: i32 = 8 }
patch twice on step { scale 2 }", true),
    ];
    let mut session = Session::new(build(&files).unwrap().code, &[]).unwrap();
    session.call("commands.apply", vec![]).unwrap();
    let save = session.export_save().unwrap();
    let mut restored = Session::new(build(&files).unwrap().code, &[]).unwrap();
    restored.import_save(&save).unwrap();
    let snapshot: serde_json::Value = serde_json::from_str(&restored.snapshot()).unwrap();
    assert_eq!(snapshot["resources"], serde_json::json!({
        "first":{"n":3,"more":8}, "second":{"n":5,"more":8}, "step":2
    }));
}

#[test]
fn generic_state_is_per_concrete_type() {
    let files = [source("cache", "var uses<T>: i32 = 0
var values<T>: Map<i32, T> = Map()
fn record<T>(value: T) {
    uses<T> += 1
    values<T>[0] = value
}
fn apply() {
    record(7)
    record(true)
    record(9)
    uses<bool> += 3
}", false)];
    let mut session = Session::new(build(&files).unwrap().code, &[]).unwrap();
    session.call("cache.apply", vec![]).unwrap();
    let save = session.export_save().unwrap();
    session.import_save(&save).unwrap();
    let snapshot: serde_json::Value = serde_json::from_str(&session.snapshot()).unwrap();
    assert_eq!(snapshot["resources"]["uses<i32>"], 2);
    assert_eq!(snapshot["resources"]["uses<bool>"], 4);
    assert_eq!(snapshot["resources"].as_object().unwrap().len(), 4);
    faux::emit_artifacts(&files).unwrap();
}

#[test]
fn state_initializers_cannot_read_state() {
    assert!(build(&[source("bad", "var a: i32 = 1\nfn read() -> i32 { a }\nvar b: i32 = read()", false)]).is_err());
}
