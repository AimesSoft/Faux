use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{evolution::Migration, release::Release};
use serde_json::{Value, json};

const SOURCE: &str = "module service : sim
use std.program.*
struct Totals { value:i32, other:i32 }
struct State { totals:Totals }
var state:State = default
fn adjust(n:i32) { state.totals.value += n }
fn update(n:i32) { adjust(n) }
fn unpack(t:Totals) -> i32 { t.value }
fn fail(n:i32) -> i32 { adjust(n); 1/(n-n) }
fn watch(name:Text,n:i32) -> Text { observe_field(name,n) }
fn mistaken(name:Text,n:i32)->i32 { observe_field(name,n); 1/(n-n) }
fn inspect(name:Text)->Text { inspect_definition(name) }
fn frames(name:Text)->Text { inspect_frames(name) }
task later() { adjust(2); yield; adjust(3) }";

fn read(instance: &mut Instance, entry: &str, args: &[Value]) -> Value {
    let value = instance.invoke(entry, args).unwrap();
    serde_json::from_str(value.as_str().unwrap()).unwrap()
}

fn check_layouts(i: &mut Instance, expected: &str) {
    let field = "service::Totals.value";
    let report = read(i, "service::inspect", &[json!(field)]);
    assert_eq!(report, i.inspect(field).unwrap());
    let selected = &report["selectedImplementations"];
    let exe = i.executable();
    assert_eq!(selected["executionId"], exe.report().execution_id);
    assert_eq!(selected["scope"], "framePremises");
    assert_eq!(selected["unknown"], json!([]));
    let entries = selected["entries"].as_array().unwrap();
    let entry = |name: &str| entries.iter().find(|e| e["region"] == name);
    let adjust = entry("service::adjust").unwrap_or_else(|| panic!("{selected}"));
    assert_eq!(adjust["backend"], expected);
    assert_eq!(
        adjust["implementationVersion"],
        exe.frames("service::adjust").unwrap()["implementationVersion"]
    );
    let (key, binding) = exe
        .plan()
        .entries
        .iter()
        .find(|(key, _)| key.region == "service::adjust")
        .unwrap();
    assert_eq!(adjust["entry"], json!(key));
    assert_eq!(adjust["binding"], json!(binding));
    assert_eq!(adjust["frames"][0]["frame"], 0);
    assert_eq!(adjust["frames"][0]["region"], "service::adjust");
    assert_eq!(
        entry("service::unpack").unwrap()["hostedShape"],
        true,
        "{selected}"
    );
    let update = exe.frames("service::update").unwrap();
    let inlined = update["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["region"] == "service::adjust");
    let caller = entry("service::update");
    assert_eq!(caller.is_some(), inlined.is_some(), "{selected}");
    if let (Some(caller), Some(frame)) = (caller, inlined) {
        assert_eq!(caller["backend"], update["backend"]);
        assert_eq!(caller["frames"][0]["frame"], frame["index"]);
        assert_eq!(
            caller["frames"][0]["premises"],
            adjust["frames"][0]["premises"]
        );
    }
}

#[test]
fn live_sampling_observes_commits_in_the_current_generation_only() {
    let release = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "service.fox".into(),
        text: SOURCE.into(),
        is_mod: false,
    }]))
    .unwrap();
    let dir = std::env::temp_dir().join(format!("observe-live-{}", std::process::id()));
    let field = "service::Totals.value";
    assert!(release.inspect(field).unwrap()["selectedImplementations"].is_null());
    let sibling = "service::Totals.other";
    let revision = faux_pipeline::evolution::Revision::from_release(&release).unwrap();
    let mut reference = faux_pipeline::evolution::Instance::new(&revision).unwrap();
    let value = reference
        .invoke("service::frames", &[json!("service::update")])
        .unwrap();
    let map: Value = serde_json::from_str(value.as_str().unwrap()).unwrap();
    assert_eq!(map["backend"], "reference");
    assert_eq!(map["frames"].as_array().unwrap().len(), 1);
    assert_eq!(
        release.inline_map("service::update").unwrap()["flavor"],
        "full"
    );
    for profile in [Profile::Interpreter, Profile::Jit] {
        let executable =
            Executable::build_program(release.clone(), Default::default(), &dir, profile).unwrap();
        let mut i = Instance::new(executable).unwrap();
        assert!(i.inspect(field).unwrap()["writers"]["observed"].is_null());
        assert_eq!(
            read(&mut i, "service::watch", &[json!(field), json!(2)])["status"],
            "Pending"
        );
        assert!(
            i.invoke("service::mistaken", &[json!(sibling), json!(5)])
                .is_err()
        );
        i.invoke("service::update", &[json!(4)]).unwrap();
        assert!(i.invoke("service::fail", &[json!(100)]).is_err());
        i.invoke("service::update", &[json!(7)]).unwrap();
        i.invoke("service::update", &[json!(5)]).unwrap();
        let report = read(&mut i, "service::inspect", &[json!(field)]);
        assert_eq!(report, i.inspect(field).unwrap());
        assert!(i.inspect(sibling).unwrap()["writers"]["observed"].is_null());
        let observed = &report["writers"]["observed"];
        assert_eq!(observed["version"], release.version());
        assert_eq!(observed["generation"], 0);
        assert_eq!(observed["startRevision"], 1);
        assert_eq!(observed["endRevision"], 3);
        assert_eq!(observed["complete"], true);
        assert_eq!(observed["segments"][0]["entryBackend"], "aot");
        assert_eq!(observed["segments"][1]["args"], json!([7]));
        assert_eq!(
            observed["segments"][1]["writes"],
            json!([{"path":["resources","service::state","totals","value"],"before":4,"after":11}])
        );
        assert_eq!(
            i.snapshot().resources["service::state"]["totals"]["value"],
            16
        );
        assert!(!report["implementations"].as_array().unwrap().is_empty());
        assert!(
            report["writers"]["unknown"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["kind"] == "commitBoundary")
        );
        let frames = read(&mut i, "service::frames", &[json!("service::update")]);
        assert_eq!(frames, i.executable().frames("service::update").unwrap());
        assert_eq!(frames["flavor"], "selected");
        assert_eq!(frames["backend"], "aot");
        assert_eq!(frames["executionId"], i.executable().report().execution_id);
        assert_eq!(frames["siteScope"], "semanticRegion");
        check_layouts(&mut i, "aot");
        assert!(i.executable().frames("service::absent").is_err());
        let next = release
            .edit(&json!([{"revise":"service::update","body":"{ adjust(n * 2) }"}]))
            .unwrap();
        i.adopt(i.prepare(next.clone(), Migration::default()).unwrap())
            .unwrap();
        assert!(i.inspect(field).unwrap()["writers"]["observed"].is_null());
        let updated = read(&mut i, "service::frames", &[json!("service::update")]);
        assert_eq!(updated, i.executable().frames("service::update").unwrap());
        assert_eq!(
            updated["backend"],
            if profile == Profile::Jit {
                "jit"
            } else {
                "interpreter"
            }
        );
        assert_ne!(updated["executionId"], frames["executionId"]);
        assert_eq!(updated["version"], next.version());
        assert_eq!(updated["frames"].as_array().unwrap().len(), 1);
        check_layouts(&mut i, "aot");
        assert!(i.observe_field(field, 257).is_err());
        i.observe_field(field, 3).unwrap();
        i.invoke("service::update", &[json!(2)]).unwrap();
        assert!(i.work("service::later", &[]).unwrap().is_none());
        i.drain_once().unwrap();
        let report = i.inspect(field).unwrap();
        let window = &report["writers"]["observed"];
        assert_eq!(window["generation"], 1);
        assert_eq!(window["version"], next.version());
        let segments = &window["segments"];
        assert_eq!(
            segments[0]["entryBackend"],
            if profile == Profile::Jit {
                "jit"
            } else {
                "interpreter"
            }
        );
        assert_eq!(segments[0]["writes"][0]["after"], 20);
        assert_eq!(segments[1]["suspended"], true);
        assert_eq!(segments[1]["writes"][0]["after"], 22);
        assert_eq!(segments[2]["drain"], true);
        assert_eq!(segments[2]["writes"][0]["after"], 25);
        i.observe_field(field, 0).unwrap();
        assert!(i.inspect(field).unwrap()["writers"]["observed"].is_null());
        let last = next
            .edit(&json!([{"revise":"service::adjust","body":"{ state.totals.value -= n }"}]))
            .unwrap();
        i.adopt(i.prepare(last, Migration::default()).unwrap())
            .unwrap();
        check_layouts(&mut i, updated["backend"].as_str().unwrap());
        i.invoke("service::update", &[json!(2)]).unwrap();
        assert_eq!(
            i.snapshot().resources["service::state"]["totals"]["value"],
            21
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn indirect_replacements_of_ancestor_records_match_offline_and_live_field_queries() {
    let program = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "service.fox".into(),
        text: format!(
            "{SOURCE}\n{}",
            r#"
fn replace(n:i32) { state=State { totals:Totals { value:n, other:0 } } }
fn send(action:sim fn(i32), n:i32) { action(n) }
fn overwrite(n:i32) { send(replace,n) }
fn reject(n:i32)->i32 { overwrite(n); 1/(n-n) }
"#
        ),
        is_mod: false,
    }]))
    .unwrap();
    let field = "service::Totals.value";
    let dir = std::env::temp_dir().join(format!("faux-indirect-observe-{}", std::process::id()));
    let installed = program.edit(&json!([
        {"revise":"service::overwrite","body":"{ send(replace,n+4) }"},
        {"revise":"service::replace","body":"{ state=State { totals:Totals { value:n*2, other:0 } } }"}
    ])).unwrap();
    let installed = Release::decode(&installed.encode().unwrap()).unwrap();
    let initial = "service::overwrite";
    let fault = "service::reject";
    let inputs = [json!(3)];
    for (version, expected) in [(&program, 3), (&installed, 14)] {
        let mut reference = version.instantiate().unwrap();
        let observed = version.observe(initial, &inputs).unwrap();
        let report = version.inspect_observed(field, &observed).unwrap();
        let writes = &report["writers"]["observed"]["writes"];
        assert_eq!(writes.as_array().unwrap().len(), 1);
        assert_eq!(writes[0]["owner"], "service::replace");
        assert!(
            report["writers"]["possible"]
                .as_array()
                .unwrap()
                .iter()
                .any(|site| site["owner"] == "service::replace" && site["key"] == writes[0]["key"])
        );
        assert!(
            report["writers"]["unknown"]
                .as_array()
                .unwrap()
                .iter()
                .any(|site| site["owner"] == "service::send" && site["kind"] == "indirect")
        );
        assert!(version.observe(fault, &inputs).is_err());
        reference.observe_field(field, 1).unwrap();
        assert!(reference.invoke(fault, &inputs).is_err());
        reference.invoke(initial, &inputs).unwrap();
        let read = reference.inspect(field).unwrap();
        let write = &read["writers"]["observed"]["segments"][0]["writes"][0];
        assert_eq!(write["after"], expected);
    }
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(program.clone(), Default::default(), &dir, profile).unwrap();
        let mut live = Instance::new(exe).unwrap();
        for (version, before, after, backend) in [
            (&program, 0, 3, "aot"),
            (
                &installed,
                3,
                14,
                if profile == Profile::Jit {
                    "jit"
                } else {
                    "interpreter"
                },
            ),
        ] {
            if live.current_release().version() != version.version() {
                let plan = live.prepare(version.clone(), Migration::default()).unwrap();
                live.adopt(plan).unwrap();
            }
            live.observe_field(field, 1).unwrap();
            assert!(live.invoke(fault, &inputs).is_err());
            live.invoke(initial, &inputs).unwrap();
            let report = read(&mut live, "service::inspect", &[json!(field)]);
            let observed = &report["writers"]["observed"];
            let segment = &observed["segments"][0];
            assert_eq!(observed["version"], version.version());
            assert_eq!(segment["entry"], initial);
            assert_eq!(segment["entryBackend"], backend);
            assert_eq!(
                segment["writes"],
                json!([{"path":["resources","service::state","totals","value"],"before":before,"after":after}])
            );
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn observers_report_only_selected_enum_members_by_name_and_payload() {
    let program = Release::compile(&[SourceFile {
        path: "ledger.fox".into(),
        text: r#"module ledger : sim
enum Phase { New, Due, Done }
enum Outcome { None, Cost(i32), Closed }
struct Status { phase:Phase=Phase.New, result:Outcome=Outcome.None }
var status:Status=default
fn charge(n:i32) { status=Status{phase:Phase.Due,result:Outcome.Cost(n)} }
fn close() { status.phase=Phase.Done; status.result=Outcome.Closed }
fn both(n:i32) { charge(n); close() }
"#
        .into(),
        is_mod: false,
    }])
    .unwrap();
    let program = Release::decode(&program.encode().unwrap()).unwrap();
    let dir = std::env::temp_dir().join(format!("faux-variant-observe-{}", std::process::id()));
    let cost = "ledger::Outcome.Cost";
    let due = "ledger::Phase.Due";
    let both = program.observe("ledger::both", &[json!(3)]).unwrap();
    for (name, writers) in [
        (cost, vec!["ledger::charge", "ledger::close"]),
        (due, vec!["ledger::charge", "ledger::close"]),
        ("ledger::Phase.New", vec!["ledger::charge"]),
        ("ledger::Outcome.Closed", vec!["ledger::close"]),
    ] {
        let report = program.inspect_observed(name, &both).unwrap();
        let observed = report["writers"]["observed"]["writes"].as_array().unwrap();
        assert_eq!(
            observed
                .iter()
                .map(|v| v["owner"].as_str().unwrap())
                .collect::<Vec<_>>(),
            writers
        );
        assert!(observed.iter().all(|row| {
            row["fields"]
                .as_array()
                .unwrap()
                .iter()
                .all(|id| !id.as_str().unwrap().ends_with(".$tag"))
        }));
    }
    let change = program.edit(&json!([{"revise":"ledger::charge","body":"{ status=Status{phase:Phase.Due,result:Outcome.Cost(n+4)} }"}])).unwrap();
    let check = |report: Value, path: Value, expected: Value| {
        let samples = &report["writers"]["observed"]["segments"];
        assert_eq!(
            samples[0]["writes"],
            json!([{"path":path,"after":expected}])
        );
        assert_eq!(
            samples[1]["writes"],
            json!([{"path":path,"before":expected}])
        );
        assert_eq!(samples[2]["writes"], json!([]));
    };
    let mut reference = change.instantiate().unwrap();
    for profile in [Profile::Jit, Profile::Interpreter] {
        let exe =
            Executable::build_program(program.clone(), Default::default(), &dir, profile).unwrap();
        let mut live = Instance::new(exe).unwrap();
        live.adopt(live.prepare(change.clone(), Migration::default()).unwrap())
            .unwrap();
        for (field, path, expected) in [
            (
                cost,
                json!(["resources", "ledger::status", "result", "Cost"]),
                json!(7),
            ),
            (
                due,
                json!(["resources", "ledger::status", "phase", "Due"]),
                json!({}),
            ),
        ] {
            reference.observe_field(field, 3).unwrap();
            live.observe_field(field, 3).unwrap();
            for (entry, args) in [
                ("ledger::charge", vec![json!(3)]),
                ("ledger::close", vec![]),
                ("ledger::close", vec![]),
            ] {
                assert_eq!(
                    reference.invoke(entry, &args).unwrap(),
                    live.invoke(entry, &args).unwrap()
                );
            }
            check(
                reference.inspect(field).unwrap(),
                path.clone(),
                expected.clone(),
            );
            check(live.inspect(field).unwrap(), path, expected);
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}
