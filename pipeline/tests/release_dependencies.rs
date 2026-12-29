use faux::SourceFile;
use faux_pipeline::release::{Change, Release};
use serde_json::{Value, json};

fn src(text: &str, extension: bool) -> SourceFile {
    SourceFile {
        text: text.into(),
        is_mod: extension,
        path: format!("{}.fx", text.split_whitespace().nth(1).unwrap()),
    }
}

#[test]
fn newly_imported_standard_libraries_are_pinned_transitively_in_the_change() {
    let base = Release::compile(&[src("module base : sim\nfn step()->i32 { 1 }", false)]).unwrap();
    let text = "module dep : sim\nuse std.math.*\nfn local()->fix { unit(1.25) }";
    let source = src(text, true);
    let (change, edited) = base
        .preview(&json!([{"add":text,"path":source.path}]))
        .unwrap();
    assert_eq!(edited.version(), base.append(&[source]).unwrap().version());
    assert_eq!(
        edited
            .modules()
            .iter()
            .map(|m| m.pkg.as_str())
            .collect::<Vec<_>>(),
        ["base", "std.core", "std.bits", "std.math", "dep"]
    );
    for edit in change.edits().as_array().unwrap() {
        assert!(edit["module"].is_object());
    }
    let data = serde_json::to_string(&change).unwrap();
    let decoded: Change = serde_json::from_str(&data).unwrap();
    let target = base.derive(&decoded).unwrap();
    assert_eq!(target.version(), edited.version());
    let mut partial: Value = serde_json::from_str(&data).unwrap();
    partial["edits"].as_array_mut().unwrap().remove(1);
    assert!(
        base.derive(&serde_json::from_value(partial).unwrap())
            .is_err()
    );
    let restored = Release::decode(&target.encode().unwrap()).unwrap();
    let changed = restored
        .edit(&json!([{"revise":"std.math::unit","body":"{ 0.0 }"}]))
        .unwrap();
    assert_eq!(
        restored.inspect("std.math::unit").unwrap()["origin"],
        changed.inspect("std.math::unit").unwrap()["origin"]
    );
    assert_ne!(changed.version(), restored.version());
}

#[test]
fn explicit_modules_take_precedence_and_a_removed_library_is_not_reintroduced() {
    let files = [src("module host : sim\nfn x()->i32 { 1 }", false)];
    let p = Release::compile(&files).unwrap();
    let library = "module std.math : sim\nfn rate()->i32 { 17 }";
    let user = "module consumer : sim\nuse std.math.*\nfn read()->i32 { rate() }";
    let explicit = p.edit(&json!([{"add":user},{"add":library}])).unwrap();
    assert_eq!(explicit.modules().len(), 3);
    assert_eq!(
        explicit
            .instantiate()
            .unwrap()
            .invoke("consumer::read", &[])
            .unwrap(),
        17
    );
    let first = p.edit(&json!([{"add":library}])).unwrap();
    let change = first.change(&json!([{"add":user}])).unwrap();
    assert_eq!(change.edits().as_array().unwrap().len(), 1);
    assert!(
        first
            .edit(&json!([{"remove":"std.math"},{"add":user}]))
            .is_err()
    );
}

#[test]
fn a_supplied_submodule_keeps_its_identity_across_publication_and_new_imports() {
    let base = Release::compile(&[src("module app : sim\nfn launch() {}", false)]).unwrap();
    let tools = "module std.game.tools : sim\nfn price()->i32 { 42 }";
    let user = "module user : sim\nuse std.game.tools\nfn read()->i32 { tools.price() }";
    let target = base.edit(&json!([{"add":user},{"add":tools}])).unwrap();
    assert_eq!(target.modules().len(), 3);
    let opened = Release::decode(&target.encode().unwrap()).unwrap();
    let next = "module second : sim\nuse std.game.tools.*\nfn read()->i32 { price()+1 }";
    let edited = opened.edit(&json!([{"add":next}])).unwrap();
    assert_eq!(edited.modules().len(), 4);
    let mut instance = edited.instantiate().unwrap();
    assert_eq!(instance.invoke("user::read", &[]).unwrap(), 42);
    assert_eq!(instance.invoke("second::read", &[]).unwrap(), 43);
}

#[test]
fn reloading_a_custom_event_library_cannot_skip_its_new_type_bound() {
    let original = "module std.game : sim
        interface Event {}
        interface Stamped {}
        extern fn emit<T:Event>(v:T)";
    let stricter = original.replace("T:Event", "T:Event + Stamped");
    let consumer = "module readings : sim
        use std.game.*
        struct Value { n:i32 }
        impl Event for Value {}
        fn publish() { emit(Value { n:7 }) }";
    let base = Release::compile(&[
        src("module service : sim\nfn idle() {}", false),
        src(original, true),
        src(consumer, true),
    ])
    .unwrap();
    let loaded = Release::decode(&base.encode().unwrap()).unwrap();
    let error = loaded
        .edit(&json!([{"remove":"std.game"}, {"add":stricter}]))
        .err()
        .expect("旧的 Value 没有实现 Stamped");
    assert!(
        error.contains("Stamped") && error.contains("Value"),
        "{error}"
    );
    assert_eq!(loaded.version(), base.version());
    let repaired = format!("{consumer}\nimpl Stamped for Value {{}}");
    let edits = json!([
        {"remove":"readings"}, {"remove":"std.game"},
        {"add":stricter}, {"add":repaired}
    ]);
    let (change, updated) = loaded.preview(&edits).unwrap();
    let replayed = base
        .derive(&serde_json::from_str(&serde_json::to_string(&change).unwrap()).unwrap())
        .unwrap();
    assert_eq!(replayed.version(), updated.version());
    let modules = replayed.modules();
    let value = modules
        .iter()
        .find(|m| m.pkg == "readings")
        .unwrap()
        .decls
        .iter()
        .find(|d| d.id.name == "Value")
        .unwrap();
    assert_eq!(value.kind, faux::core::Kind::Record);
}

#[test]
fn a_saved_revision_contains_the_block_and_generic_state_arguments() {
    let program = "module store : sim
        var hits<T>:i32 = 0
        fn value(x:i32)->i32 { hits<i32> + x }
        fn run()->i32 { hits<bool> = 9; value(2) }";
    let base = Release::compile(&[src(program, false)]).unwrap();
    let edits = json!([
        {"revise":"store::value","body":"{ hits<bool> * x }"},
        {"add":"module extra : sim\npatch edit on store.value { add 1 }"}
    ]);
    let (change, candidate) = base.preview(&edits).unwrap();
    let encoded = serde_json::to_string(&change).unwrap();
    let saved: Change = serde_json::from_str(&encoded).unwrap();
    let body = &saved.edits()[0]["body"];
    assert!(body["block"].is_object());
    assert_eq!(body["stateArgs"].as_array().unwrap().len(), 1);
    assert!(saved.edits()[1]["module"].is_object());
    let before = Release::decode(&base.encode().unwrap()).unwrap();
    let applied = before.derive(&saved).unwrap();
    assert_eq!(applied.version(), candidate.version());
    assert_eq!(applied.version(), base.edit(&edits).unwrap().version());
    assert_eq!(
        applied
            .instantiate()
            .unwrap()
            .invoke("store::run", &[])
            .unwrap(),
        19
    );
    // 旧工具把修订保存成文本。相对编号必须保留其节点和候选身份。
    let mut legacy = serde_json::to_value(&change).unwrap();
    legacy["edits"][0]["body"] = edits[0]["body"].clone();
    let old = before
        .derive(&serde_json::from_value(legacy).unwrap())
        .unwrap();
    assert_eq!(old.encode().unwrap(), applied.encode().unwrap());

    let mut invalid = serde_json::to_value(&change).unwrap();
    invalid["edits"][0]["body"]["block"]["id"] = json!(1);
    assert!(
        before
            .derive(&serde_json::from_value(invalid).unwrap())
            .is_err()
    );

    let mut malformed = serde_json::to_value(&change).unwrap();
    malformed["edits"][0]["body"]["stateArgs"][0][0] = json!(u32::MAX);
    assert!(
        before
            .derive(&serde_json::from_value(malformed).unwrap())
            .is_err()
    );
}
