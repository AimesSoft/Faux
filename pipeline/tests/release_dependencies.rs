use faux::SourceFile;
use faux_pipeline::release::{Change, Release};
use serde_json::{Value, json};

fn src(text: &str, extension: bool) -> SourceFile {
    SourceFile {
        text: text.into(),
        is_mod: extension,
        path: format!("{}.fox", text.split_whitespace().nth(1).unwrap()),
    }
}

#[test]
fn a_custom_type_index_does_not_import_an_implicit_prelude() {
    let custom = src(
        "module std.game : sim
         interface TypeIndex {}
         struct Cell { n:i32 }
         impl TypeIndex for Cell {}
         fn read()->i32 { Cell { n:11 }.n }",
        false,
    );
    let files = [custom];
    let compiled = faux::build(&files).unwrap();
    assert_eq!(compiled.program.files.len(), 1);
    let built = Release::compile(&files).unwrap();
    let opened = Release::decode(&built.encode().unwrap()).unwrap();
    assert_eq!(opened.modules().len(), 1);
    assert_eq!(
        opened
            .instantiate()
            .unwrap()
            .invoke("std.game::read", &[])
            .unwrap(),
        11
    );
}

#[test]
fn the_optional_protocol_must_be_in_the_archive_when_used() {
    let files = [src(
        "module app : sim
         use std.game.*
         phase tick
         system update in tick {}
         fn read()->i32 { 42 }",
        false,
    )];
    assert!(Release::from_syntax(faux::parse_sources(&files).unwrap(), 1).is_err());
    let package = Release::compile(&files);
    if faux::library::MODULES
        .iter()
        .any(|(name, _)| *name == "game")
    {
        let opened = Release::decode(&package.unwrap().encode().unwrap()).unwrap();
        assert_eq!(
            opened
                .modules()
                .iter()
                .map(|m| m.pkg.as_str())
                .collect::<Vec<_>>(),
            ["std.core", "std.game", "app"]
        );
        assert_eq!(
            opened
                .instantiate()
                .unwrap()
                .invoke("app::read", &[])
                .unwrap(),
            42
        );
    } else {
        let error = package.err().expect("缺少 std.game 时必须显式提供");
        assert!(error.contains("app.fox"), "{error}");
        let plain = src(
            "module app : sim\nuse std.game.*\nfn read()->i32 { 42 }",
            false,
        );
        let error = Release::compile(&[plain])
            .err()
            .expect("引入的模块必须存在");
        assert!(error.contains("std.game"), "{error}");
    }
}

#[test]
fn a_first_publication_keeps_transitive_libraries_and_the_original_host_boundary() {
    let main = src(
        "module main : sim\nuse std.math.*\nfn read()->i32 { gcd(15,9) }",
        false,
    );
    let extra = src("module more : sim\nfn value()->i32 { 12 }", true);
    let package = Release::compile(&[main, extra]).unwrap();
    let opened = Release::decode(&package.encode().unwrap()).unwrap();
    assert_eq!(opened.hosts(), 4);
    assert_eq!(
        opened
            .modules()
            .iter()
            .map(|m| m.pkg.as_str())
            .collect::<Vec<_>>(),
        ["std.core", "std.bits", "std.math", "main", "more"]
    );
    assert_eq!(
        opened
            .instantiate()
            .unwrap()
            .invoke("main::read", &[])
            .unwrap(),
        3
    );
    assert_eq!(opened.remove(&["more"]).unwrap().modules().len(), 4);
    assert!(opened.remove(&["std.math"]).is_err());
}

#[test]
fn provided_indexed_storage_pins_its_prelude_on_publication_and_in_a_change() {
    let runner = "module std.game : sim
        interface Service {}
        struct Reading { n:i32 }
        impl Service for Reading {}
        var data<T:Service>: Map<i32, T> = Map()
        impl<T:Service> TypeIndex<T> for i32 {
            type Store = Map<i32, T>
            alias store = data<T>
        }
        fn read()->i32 { let key=3; key[Reading]=Reading { n:19 }; data<Reading>[key].n }";
    let inspect = |program: &Release| {
        let opened = Release::decode(&program.encode().unwrap()).unwrap();
        assert_eq!(
            opened
                .modules()
                .iter()
                .filter(|m| m.pkg == "std.core")
                .count(),
            1
        );
        assert_eq!(
            opened
                .instantiate()
                .unwrap()
                .invoke("std.game::read", &[])
                .unwrap(),
            19
        );
    };
    let source = src(runner, false);
    let direct = Release::compile(std::slice::from_ref(&source)).unwrap();
    assert_eq!(direct.hosts(), 2);
    inspect(&direct);
    let qualified = runner
        .replace("std.game", "catalog")
        .replace("TypeIndex", "std.core.TypeIndex");
    let files = [src(&qualified, false)];
    assert_eq!(faux::build(&files).unwrap().program.files.len(), 2);
    let other = Release::compile(&files).unwrap();
    assert_eq!(other.hosts(), 2);
    assert_eq!(
        other
            .instantiate()
            .unwrap()
            .invoke("catalog::read", &[])
            .unwrap(),
        19
    );
    assert!(Release::from_syntax(faux::parse_sources(&[source]).unwrap(), 1).is_err());
    let base = Release::compile(&[src("module app : sim\nfn ready() {}", false)]).unwrap();
    let change = base.change(&json!([{"add":runner}])).unwrap();
    assert_eq!(change.edits().as_array().unwrap().len(), 2);
    let added = base.derive(&change).unwrap();
    assert_eq!(added.hosts(), 1);
    inspect(&added);
    let mut stripped = serde_json::to_value(&change).unwrap();
    stripped["edits"].as_array_mut().unwrap().remove(0);
    assert!(
        base.derive(&serde_json::from_value(stripped).unwrap())
            .is_err()
    );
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

#[test]
fn independently_pinned_libraries_can_be_shared_without_merging_explicit_definitions() {
    let base = Release::compile(&[src("module base : sim\nfn step()->i32 { 1 }", false)]).unwrap();
    let inputs = ["left", "right", "third"].map(|name| {
        json!({"add":format!(
            "module {name} : sim\nuse std.math.*\nfn read()->i32 {{ gcd(21,14) }}"
        )})
    });
    let changes = inputs
        .each_ref()
        .map(|edit| base.change(&json!([edit])).unwrap());
    let (both, next) = base.preview_batch(&changes[..2]).unwrap();
    assert_eq!(
        next.version(),
        base.edit(&json!(&inputs[..2])).unwrap().version()
    );
    let restored: Change = serde_json::from_str(&serde_json::to_string(&both).unwrap()).unwrap();
    let next = base.derive_batch(&[restored, changes[2].clone()]).unwrap();
    assert_eq!(next.version(), base.edit(&json!(inputs)).unwrap().version());
    let mut instance = next.instantiate().unwrap();
    for entry in ["left::read", "right::read", "third::read"] {
        assert_eq!(instance.invoke(entry, &[]).unwrap(), 7);
    }
    assert!(
        base.derive_batch(&[changes[0].clone(), changes[0].clone()])
            .is_err()
    );
    let pending = serde_json::to_value(&changes[1]).unwrap();
    let mut different = pending.clone();
    different["edits"][1]["path"] = json!("elsewhere/std/bits.fox");
    let different: Change = serde_json::from_value(different).unwrap();
    assert!(base.derive(&different).is_ok());
    assert!(base.derive_batch(&[changes[0].clone(), different]).is_err());
    let mut invalid = pending.clone();
    invalid["edits"].as_array_mut().unwrap().pop();
    let only_dependencies: Change = serde_json::from_value(invalid).unwrap();
    assert!(base.derive(&only_dependencies).is_err());
    let mut explicit = pending;
    for edit in explicit["edits"].as_array_mut().unwrap() {
        edit.as_object_mut().unwrap().remove("dependency");
    }
    let explicit: Change = serde_json::from_value(explicit).unwrap();
    assert!(base.derive(&explicit).is_ok());
    assert!(base.derive_batch(&[changes[0].clone(), explicit]).is_err());
}

#[test]
fn shared_dependencies_keep_the_submitted_library_when_the_receiver_has_no_copy() {
    let base = Release::compile(&[src("module base : sim\nfn step()->i32 { 1 }", false)]).unwrap();
    let (path, module) =
        faux::parse_sources(&[src("module common : sim\nfn level()->i32 { 7 }", true)])
            .unwrap()
            .pop()
            .unwrap();
    let library = json!({"module":module,"path":path,"dependency":true});
    let changes = ["left", "right"].map(|name| {
        let text = format!("module {name} : sim\nuse common.*\nfn read()->i32 {{ level() }}");
        base.change(&json!([library,{"add":text}])).unwrap()
    });
    let next = base.derive_batch(&changes).unwrap();
    assert_eq!(next.modules().len(), 4);
    let mut instance = next.instantiate().unwrap();
    assert_eq!(instance.invoke("left::read", &[]).unwrap(), 7);
    assert_eq!(instance.invoke("right::read", &[]).unwrap(), 7);
    let (_, changed) =
        faux::parse_sources(&[src("module common : sim\nfn level()->i32 { 9 }", true)])
            .unwrap()
            .pop()
            .unwrap();
    let mut other = serde_json::to_value(&changes[1]).unwrap();
    other["edits"][0]["module"] = json!(changed);
    let other: Change = serde_json::from_value(other).unwrap();
    assert!(base.derive(&other).is_ok());
    assert!(base.derive_batch(&[changes[0].clone(), other]).is_err());
}
