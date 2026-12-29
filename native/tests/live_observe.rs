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

#[test]
fn live_sampling_observes_commits_in_the_current_generation_only() {
    let release = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "service.fx".into(),
        text: SOURCE.into(),
        is_mod: false,
    }]))
    .unwrap();
    let dir = std::env::temp_dir().join(format!("observe-live-{}", std::process::id()));
    let field = "service::Totals.value";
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
    }
    std::fs::remove_dir_all(dir).unwrap();
}
