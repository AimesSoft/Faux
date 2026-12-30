#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::{SourceFile, core::Kind};
use faux_pipeline::{ExecutionLimits, load_program, release::Release};

fn scheduled(source: &str) -> Vec<SourceFile> {
    vec![
        support::runner(),
        SourceFile {
            path: "schedule.fox".into(),
            is_mod: false,
            text: source.into(),
        },
    ]
}

#[test]
fn phases_without_systems_still_reject_a_dependency_cycle() {
    let files = scheduled(
        "module phases : sim
        use std.game.*
        phase first
        phase second after first",
    );
    let mut modules = faux::emit_artifacts(&files).unwrap();
    let phases = modules.iter_mut().find(|m| m.pkg == "phases").unwrap();
    let id = phases
        .decls
        .iter()
        .find(|d| d.id.name == "second")
        .unwrap()
        .id
        .clone();
    let first = phases
        .decls
        .iter_mut()
        .find(|d| d.id.name == "first")
        .unwrap();
    assert_eq!(first.kind, Kind::Stage);
    first.after.push(id);
    let err = load_program(
        modules,
        files.len(),
        ExecutionLimits::default(),
        None,
        &Default::default(),
    )
    .err()
    .unwrap();
    assert!(err.contains("环"), "{err}");
}

#[test]
fn view_only_schedules_keep_stage_and_dependency_order_after_reloading() {
    let files = scheduled(
        "module panel : view
        use std.game.*
        phase top after empty
        phase empty after bottom
        phase bottom
        system final_pass in top after text {}
        system text in top {}
        system paint in bottom {}
        system shadow in bottom before paint {}",
    );
    let app = Release::compile(&files).unwrap();
    let restored = Release::decode(&app.encode().unwrap()).unwrap();
    let loaded = restored.load_program(Default::default()).unwrap();
    assert!(loaded.systems().is_empty());
    assert_eq!(
        loaded.views(),
        [
            "panel::shadow",
            "panel::paint",
            "panel::text",
            "panel::final_pass"
        ]
    );
}

#[test]
fn inputs_follow_the_declared_module_and_round_trip_through_the_runner() {
    use faux::run::Session;
    use faux_exec::abi::Domain;
    use faux_pipeline::Script;
    use serde_json::{Value, json};

    let mut files = scheduled(
        "module shop.stock : sim
        use std.game.*
        phase tick
        var sum: i32 = 0
        struct Change { n: i32 }
        system count in tick { for item in inputs::<Change>() { sum += item.n } }",
    );
    files.push(SourceFile {
        path: "report.fox".into(),
        text: "module report : view
        struct Change { n: i32 }
        fn render() -> i32 { 1 }"
            .into(),
        is_mod: false,
    });
    let mut session = Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
    let mut loaded = Release::compile(&files)
        .unwrap()
        .load_program(Default::default())
        .unwrap();
    assert_eq!(loaded.execution_domains()["report"], Domain::View);
    let inputs = json!([
        {"type":"shop.stock.Change","data":{"n":5}},
        {"type":"shop.stock::Change","data":{"n":2}},
        {"type":"report.Change","data":{"n":4}},
        {"type":"missing.Change","data":{"n":8}},
        {"type":"shop.stock.Change","data":{"n":2147483648_i64}}
    ]);
    let request =
        |inputs| serde_json::from_value::<Script>(json!({"frames":1,"inputs":[inputs]})).unwrap();
    let script = request(inputs.clone());
    let events = loaded.script_inputs(&script).unwrap();
    assert_eq!(events[0].len(), 3);
    assert_eq!(events[0][2].layout, "report::Change");
    let decoded = inputs
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| {
            session
                .input(item["type"].as_str().unwrap(), &item["data"].to_string())
                .ok()
        })
        .collect();
    assert!(session.step(decoded));
    let expected: Value = serde_json::from_str(&session.snapshot()).unwrap();
    assert_eq!(expected["resources"]["sum"], 7);
    loaded
        .run(&script, |snapshot| assert_eq!(snapshot, expected))
        .unwrap();
    let ambiguous = request(json!([{"type":"Change","data":{"n":7}}]));
    assert!(
        loaded
            .script_inputs(&ambiguous)
            .err()
            .unwrap()
            .contains("不唯一")
    );
    assert!(
        loaded
            .run(&ambiguous, |_| panic!("歧义输入不能提交"))
            .unwrap_err()
            .contains("不唯一")
    );
}

#[test]
fn snapshots_keep_distinct_modules_when_one_stops_sending_events() {
    use faux::run::Session;
    use faux_pipeline::Script;
    use serde_json::{Value, json};

    let mut files = vec![support::runner()];
    for (name, n) in [("shop.stock", 7), ("ledger", 11)] {
        files.push(SourceFile {
            path: format!("{name}.fox"),
            is_mod: false,
            text: format!("module {name} : sim
                use std.game.*
                phase tick
                var count: i32 = 0
                struct Reading {{ value: i32 }}
                impl Event for Reading {{}}
                struct Label {{ value: i32 }}
                impl Component for Label {{}}
                registry Prices: Reading
                define Prices.item = Reading {{ value: {n} }}
                system dispatch in tick {{
                    if count == 0 {{ let _ = spawn(Label {{ value: {n} }}) }}
                    if count < 10 {{ emit(Reading {{ value: {n} }}) }}
                    count += {n}
                }}"),
        });
    }
    files.push(SourceFile {
        path: "panel.fox".into(),
        is_mod: false,
        text: "module panel : sim
            use std.game.*
            phase paint
            var width: i32 = 15
            struct id { code: i32 }
            impl Component for id {}
            system show in paint { let _ = spawn(id { code: width }) }".into(),
    });
    let mut source = Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
    let mut loaded = Release::compile(&files).unwrap().load_program(Default::default()).unwrap();
    let script: Script = serde_json::from_value(json!({"frames":2})).unwrap();
    let mut snapshots = vec![];
    loaded.run(&script, |snapshot| snapshots.push(snapshot)).unwrap();
    for (index, actual) in snapshots.into_iter().enumerate() {
        assert!(source.step(vec![]));
        let expected: Value = serde_json::from_str(&source.snapshot()).unwrap();
        assert_eq!(expected["resources"]["width"], 15);
        assert_eq!(expected["resources"]["shop.stock.count"], 7 * (index + 1));
        assert_eq!(expected["resources"]["ledger.count"], 11 * (index + 1));
        assert_eq!(expected["registries"]["shop.stock.Prices"]["item"]["value"], 7);
        assert_eq!(expected["registries"]["ledger.Prices"]["item"]["value"], 11);
        assert_eq!(source.entity_count("Label"), 0);
        assert_eq!(source.entity_count("shop.stock.Label"), 1);
        assert_eq!(source.entity_count("ledger::Label"), 1);
        let entities = expected["entities"].as_array().unwrap();
        assert!(entities.iter().all(|entity| entity["id"].is_number()));
        assert!(entities.iter().any(|entity| entity["shop.stock.Label"]["value"] == 7));
        assert!(entities.iter().any(|entity| entity["ledger.Label"]["value"] == 11));
        assert!(entities.iter().any(|entity| entity["panel.id"]["code"] == 15));
        let events = expected["events"].as_array().unwrap();
        assert_eq!(events.len(), 2 - index);
        assert!(events.iter().any(|event| event["type"] == "shop.stock.Reading"));
        assert_eq!(actual, expected);
    }
}

#[test]
fn nested_input_variants_use_declared_tags_and_validate_the_payload() {
    use faux_pipeline::Script;
    use serde_json::json;

    let files = [SourceFile {
        path: "inbox.fox".into(),
        text: "module inbox : sim
        enum Light { Red, Green }
        enum Message { Clear, Change(Light, u8), Wait(i32?) }
        struct Batch { data: [Message] }"
            .into(),
        is_mod: false,
    }];
    let loaded = Release::compile(&files)
        .unwrap()
        .load_program(Default::default())
        .unwrap();
    let script: Script = serde_json::from_value(json!({"frames":1,"inputs":[[
        {"type":"Batch","data":{"data":[{"Change":["Green",3]},"Clear",{"Wait":[null]}]}},
        {"type":"Batch","data":{"data":[
            {"tag":"Change","args":[{"tag":"Green"},3]},
            {"tag":"Clear","args":[]},
            {"tag":"Wait","args":[null]}
        ]}},
        {"type":"Batch","data":{"data":[{"Change":["Green",256]}]}},
        {"type":"Batch","data":{"data":[{"Change":["Amber",1]}]}},
        {"type":"Light","data":{"Red":[7]}},
        {"type":"Message","data":{"Wait":[]}}
    ]]}))
    .unwrap();
    let events = loaded.script_inputs(&script).unwrap();
    assert_eq!(events[0].len(), 2);
    assert_eq!(events[0][0].value, events[0][1].value);
    assert_eq!(
        loaded
            .dump_value("inbox::Batch", &events[0][0].value)
            .unwrap(),
        json!({"data":[{"Change":[{"Green":[]},3]},{"Clear":[]},{"Wait":[null]}]})
    );
}

#[test]
fn empty_records_with_shell_names_keep_their_own_layouts() {
    use faux_exec::abi::Layout;
    let files = [SourceFile {
        path: "ordinary.fox".into(),
        text: "module std.shell : sim
            struct SaveSlot {}
            struct SaveTicket {}
            struct WorldSnapshot {}"
            .into(),
        is_mod: false,
    }];
    let published = Release::compile(&files).unwrap();
    let mut saved: serde_json::Value = serde_json::from_str(&published.encode().unwrap()).unwrap();
    let decls = &mut saved["modules"][0]["decls"];
    assert_eq!(decls[0]["externRecord"], false);
    decls[0]["externRecord"] = true.into();
    assert!(Release::decode(&saved.to_string()).is_err());
    saved["modules"][0]["decls"][0].as_object_mut().unwrap().remove("externRecord");
    assert!(Release::decode(&saved.to_string()).is_err());
    for decl in saved["modules"][0]["decls"].as_array_mut().unwrap() {
        decl.as_object_mut().unwrap().remove("externRecord");
    }
    let reopened = Release::decode(&saved.to_string()).unwrap();
    assert_eq!(reopened.version(), published.version());
    assert_eq!(reopened.modules(), published.modules());
    let ordinary = reopened.load_program(Default::default()).unwrap();
    for name in ["SaveSlot", "SaveTicket", "WorldSnapshot"] {
        assert!(matches!(
            &ordinary.program.config.layouts[&format!("std.shell::{name}")],
            Layout::Record(_)
        ));
    }
}

#[test]
fn legacy_opaque_save_handles_keep_their_adapter_layouts() {
    use faux_exec::abi::Layout;
    let shell = support::fixture("std/shell.fox");
    let mut modules = faux::emit_artifacts(&[SourceFile {
        path: "shell.fox".into(),
        text: shell,
        is_mod: false,
    }])
    .unwrap();
    for decl in &mut modules[0].decls {
        decl.extern_record = None;
    }
    let old = load_program(modules, 1, Default::default(), None, &Default::default()).unwrap();
    let layouts = &old.program.config.layouts;
    assert_eq!(layouts["std.shell::SaveSlot"], Layout::Text);
    assert_eq!(layouts["std.shell::SaveTicket"], Layout::SaveTicket);
    assert_eq!(layouts["std.shell::WorldSnapshot"], Layout::Snapshot);
}

#[test]
fn a_snapshot_remains_a_world_read_after_relinking() {
    use faux_exec::abi::Fact;
    let files = faux::library::complete(vec![SourceFile {
        path: "std/shell.fox".into(),
        text: support::fixture("std/shell.fox"),
        is_mod: false,
    }, SourceFile {
        path: "report.fox".into(),
        text: "module report : sim
            use std.shell.snapshot
            fn capture() { let _ = snapshot() }
            fn forward() { capture() }".into(),
        is_mod: false,
    }]);
    let mut modules = faux::emit_artifacts(&files).unwrap();
    let report = modules.iter().position(|m| m.pkg == "report").unwrap();
    assert!(modules[report].decls.iter().all(|d| d.effects.read));
    let load = |modules: Vec<_>| {
        let count = modules.len();
        load_program(modules, count, Default::default(), None, &Default::default())
    };
    let loaded = load(modules.clone()).unwrap();
    assert!(!loaded.changes.iter().any(|change| {
        matches!(&change.key, Fact::Effects(id) if id.starts_with("report::"))
    }));
    modules[report].domain = faux::core::Domain::Any;
    for decl in &mut modules[report].decls {
        decl.effects.read = false;
    }
    let error = load(modules).err().unwrap();
    assert!(error.contains("域不允许效果"), "{error}");
}
