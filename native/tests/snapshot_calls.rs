//! The lifetime of an early save is the synchronous segment, including mixed calls.
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::{Value, json};
use std::fs;

const SOURCE: &str = r#"module std.shell : sim
extern struct SaveSlot
extern unique struct SaveTicket
extern struct WorldSnapshot
extern fn SaveSlot.custom(path:Text)->SaveSlot
extern fn snapshot()->WorldSnapshot
extern fn save_ticket(slot:SaveSlot)->SaveTicket
extern fn write_save(ticket:own SaveTicket, slot:SaveSlot, state:WorldSnapshot)
struct Item { old:WorldSnapshot }
enum Envelope { Captured(Item), Skip }
var n:i32=0
fn early()->WorldSnapshot { snapshot() }
fn consume(old:WorldSnapshot) {
    n+=100
    let slot=SaveSlot.custom("sync")
    with ticket=save_ticket(slot) { write_save(move ticket,slot,old) }
}
fn wrap(old:WorldSnapshot)->Envelope { Envelope.Captured(Item { old:old }) }
fn use_item(item:Envelope) {
    match item { Envelope.Captured(row) => consume(row.old), Envelope.Skip => {} }
}
fn run()->i32 { n+=1; let old=early(); n+=10; use_item(wrap(old)); n }
fn fault()->i32 { run(); 1/(n-n) }
fn read()->i32 { n }"#;

#[test]
fn synchronous_arguments_and_results_preserve_the_snapshot_across_changed_calls() {
    let base = Release::compile(&[SourceFile {
        path: "save.fox".into(),
        text: SOURCE.into(),
        is_mod: false,
    }])
    .unwrap();
    let dir = std::env::temp_dir().join(format!("faux-snapshot-calls-{}", std::process::id()));
    let cache = dir.join("cache");
    let app = dir.join("app");
    Executable::build_program(base.clone(), Default::default(), &cache, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    for (owner, body) in [
        ("wrap", "{ n+=3; Envelope.Captured(Item { old:old }) }"),
        (
            "use_item",
            "{ n+=3; match item { Envelope.Captured(row) => consume(row.old), Envelope.Skip => {} } }",
        ),
    ] {
        let edited = base.edit(&json!([
            {"revise":"std.shell::early","body":"{ let old=snapshot(); n+=2; old }"},
            {"revise":"std.shell::consume","body":r#"{ n+=99; let slot=SaveSlot.custom("mixed"); with ticket=save_ticket(slot) { write_save(move ticket,slot,old) } }"#},
            {"revise":format!("std.shell::{owner}"),"body":body}
        ])).unwrap();
        let mut reference = edited.instantiate().unwrap();
        let mut full = Instance::new(
            Executable::build_program(
                edited.clone(),
                Default::default(),
                &cache,
                Profile::default(),
            )
            .unwrap(),
        )
        .unwrap();
        let mut mixed = [Profile::Interpreter, Profile::Jit].map(|profile| {
            let mut instance = Instance::new(Executable::load(&app, profile).unwrap()).unwrap();
            let plan = instance
                .prepare(edited.clone(), Default::default())
                .unwrap();
            instance.adopt(plan).unwrap();
            let report = instance.executable().report();
            match profile {
                Profile::Interpreter => assert!(report.bytecode.contains_key("std.shell::early")),
                Profile::Jit => assert!(
                    report.compiled.contains("std.shell::early")
                        || report.reused_jit.contains("std.shell::early")
                ),
            }
            instance
        });
        assert!(full.executable().report().bytecode.is_empty());
        assert!(reference.invoke("std.shell::fault", &[]).is_err());
        assert!(reference.take_saves().is_empty());
        for client in mixed.iter_mut().chain([&mut full]) {
            assert!(
                client
                    .invoke("std.shell::fault", &[])
                    .unwrap_err()
                    .contains("DivideZero")
            );
            assert!(client.take_saves().is_empty());
            assert_eq!(client.invoke("std.shell::read", &[]).unwrap(), 0);
            assert!(client.invoke("std.shell::consume", &[json!(0)]).is_err());
            assert!(client.take_saves().is_empty());
        }
        for n in [115, 230] {
            assert_eq!(reference.invoke("std.shell::run", &[]).unwrap(), n);
            let requests = reference.take_saves();
            assert_eq!(requests.len(), 1);
            let snapshot: Value =
                serde_json::from_str(requests[0].snapshot.as_ref().unwrap()).unwrap();
            assert_eq!(
                snapshot["world"]["resources"]["std.shell::n"],
                n - 114,
                "{snapshot}"
            );
            for client in mixed.iter_mut().chain([&mut full]) {
                assert_eq!(client.invoke("std.shell::run", &[]).unwrap(), n);
                let delivered = client.take_saves();
                assert_eq!(delivered.len(), 1);
                assert_eq!(delivered[0].slot, "mixed");
                let data: Value =
                    serde_json::from_str(delivered[0].snapshot.as_ref().unwrap()).unwrap();
                assert_eq!(data["resources"][0]["value"]["Int"], (n - 114).to_string());
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_snapshot_in_a_generic_closure_can_cross_calls_but_cannot_leave_the_work() {
    let source = format!(
        "{SOURCE}\n{}",
        r#"
        fn capture<T>(old:T)->[fn()->T] { [fn(){old}] }
        fn held()->[fn()->WorldSnapshot] { capture(snapshot()) }
        fn apply_held()->i32 { n+=1; let list=held(); n+=10; consume(list[0]()); n }
    "#
    );
    let base = Release::compile(&[SourceFile {
        path: "save.fox".into(),
        text: source,
        is_mod: false,
    }])
    .unwrap();
    let edited = base
        .edit(&json!([{
            "revise":"std.shell::held", "body":"{ let old=snapshot(); n+=2; capture(old) }"
        }]))
        .unwrap();
    let dir = std::env::temp_dir().join(format!("faux-snapshot-closures-{}", std::process::id()));
    let cache = dir.join("cache");
    let app = dir.join("app");
    let build =
        |r| Executable::build_program(r, Default::default(), &cache, Profile::default()).unwrap();
    build(base).export(&app).unwrap();
    let mut reference = edited.instantiate().unwrap();
    assert!(reference.invoke("std.shell::held", &[]).is_err());
    assert_eq!(reference.invoke("std.shell::apply_held", &[]).unwrap(), 113);
    let mut full = Instance::new(build(edited.clone())).unwrap();
    let mut mixed = [Profile::Interpreter, Profile::Jit].map(|profile| {
        let mut live = Instance::new(Executable::load(&app, profile).unwrap()).unwrap();
        let plan = live.prepare(edited.clone(), Default::default()).unwrap();
        live.adopt(plan).unwrap();
        let report = live.executable().report();
        match profile {
            Profile::Interpreter => assert!(report.bytecode.contains_key("std.shell::held")),
            Profile::Jit => assert!(report.compiled.contains("std.shell::held")),
        }
        live
    });
    for live in mixed.iter_mut().chain([&mut full]) {
        assert!(live.invoke("std.shell::held", &[]).is_err());
        assert_eq!(live.invoke("std.shell::read", &[]).unwrap(), 0);
        assert_eq!(live.invoke("std.shell::apply_held", &[]).unwrap(), 113);
        let delivered = live.take_saves();
        assert_eq!(delivered.len(), 1);
        let snapshot: Value =
            serde_json::from_str(delivered[0].snapshot.as_ref().unwrap()).unwrap();
        assert_eq!(snapshot["resources"][0]["value"]["Int"], "1");
    }
    fs::remove_dir_all(dir).unwrap();
}
