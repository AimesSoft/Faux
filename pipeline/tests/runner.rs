#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::{SourceFile, core::Kind};
use faux_pipeline::{ExecutionLimits, load_program, release::Release};

fn scheduled(source: &str) -> Vec<SourceFile> {
    vec![
        support::runner(),
        SourceFile {
            path: "schedule.fx".into(),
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
        path: "report.fx".into(),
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
fn nested_input_variants_use_declared_tags_and_validate_the_payload() {
    use faux_pipeline::Script;
    use serde_json::json;

    let files = [SourceFile {
        path: "inbox.fx".into(),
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
