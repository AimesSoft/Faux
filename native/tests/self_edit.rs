use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::{Value, json};

fn read(i: &mut Instance, entry: &str) -> Value {
    let value = i.invoke(&format!("notebook::{entry}"), &[]).unwrap();
    serde_json::from_str(value.as_str().unwrap()).unwrap()
}

#[test]
fn program_changes_itself_from_the_distributed_graph() {
    let files = faux::library::complete(vec![SourceFile {
        path: "notebook.fx".into(),
        text: include_str!("../../examples/evolving/self_edit.fx").into(),
        is_mod: false,
    }]);
    let base = Release::compile(&files).unwrap();
    let root = std::env::temp_dir().join(format!("faux-self-{}", std::process::id()));
    let cache = root.join("cache");
    let app = root.join("app");
    Executable::build(
        base.clone(),
        serde_json::from_value(json!({"frames":0})).unwrap(),
        &cache,
        Profile::default(),
    )
    .unwrap()
    .export(&app)
    .unwrap();
    std::fs::remove_dir_all(cache).unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let shared = std::rc::Rc::new(Executable::load(&app, profile).unwrap());
        let mut waiting = Instance::shared(shared.clone()).unwrap();
        assert!(
            waiting
                .work("notebook::change_after_wait", &[json!(9)])
                .unwrap()
                .is_none()
        );
        assert_eq!(waiting.generation(), 0);
        assert_eq!(waiting.invoke("notebook::status", &[]).unwrap(), "Pending");
        waiting.drain_once().unwrap();
        assert_eq!(waiting.snapshot().resources["notebook::after_resume"], 4);
        assert_eq!(waiting.invoke("notebook::status", &[]).unwrap(), "Adopted");
        assert_eq!(waiting.invoke("notebook::score", &[json!(1)]).unwrap(), 11);
        let mut i = Instance::shared(shared).unwrap();
        assert_eq!(i.invoke("notebook::version", &[]).unwrap(), base.version());
        let def = i
            .invoke("notebook::describe", &[json!("notebook::score")])
            .unwrap();
        let info: Value = serde_json::from_str(def.as_str().unwrap()).unwrap();
        assert_eq!(info["version"], base.version());
        assert_eq!(info["id"], "notebook::score");
        assert!(info["uses"].as_array().unwrap().len() >= 1);
        assert!(i.invoke("notebook::fail", &[json!(3)]).is_err());
        assert_eq!(i.generation(), 0);
        assert_eq!(i.snapshot().resources["notebook::ticket"], 0);
        assert_eq!(i.invoke("notebook::revise", &[json!(3)]).unwrap(), 2);
        assert_eq!(i.generation(), 1);
        assert_eq!(i.invoke("notebook::score", &[json!(1)]).unwrap(), 5);
        let state = i.snapshot();
        let observed: Value =
            serde_json::from_str(state.resources["notebook::observed"].as_str().unwrap()).unwrap();
        assert_eq!(observed["status"], "Pending");
        let impact = read(&mut i, "report");
        assert_eq!(impact["base"], base.version());
        assert_eq!(impact["target"], i.current_release().version());
        assert!(
            impact["affected"]
                .as_array()
                .unwrap()
                .contains(&json!("notebook::score"))
        );
        assert_eq!(read(&mut i, "outcome")["status"], "Adopted");
        let edit = json!([{"add":"module second : sim\nfn three()->i32 { 3 }\npatch boost on notebook.score { around(n) { next(n) * three() } }"}]).to_string();
        assert_eq!(i.invoke("notebook::compose", &[json!(edit)]).unwrap(), 5);
        assert_eq!(read(&mut i, "outcome")["status"], "Adopted");
        assert_eq!(i.invoke("second::three", &[]).unwrap(), 3);
        assert_eq!(i.generation(), 2);
        let bad =
            json!([{"patch":"bad::change","target":"second::three","op":"replace","value":true}])
                .to_string();
        i.invoke("notebook::compose", &[json!(bad)]).unwrap();
        assert_eq!(read(&mut i, "outcome")["status"], "Conflict");
        assert_eq!(i.generation(), 2);
        let previous = i.current_release().clone();
        let old_score = i.invoke("notebook::score", &[json!(1)]).unwrap();
        let revision = json!([
            {"revise":"notebook::score","body":"{ n + 2 }"},
            {"revise":"second::three","body":"{ 4 }"}
        ]);
        assert_eq!(
            i.invoke("notebook::compose", &[json!(revision.to_string())])
                .unwrap(),
            old_score
        );
        assert_eq!(read(&mut i, "outcome")["status"], "Adopted");
        assert_eq!(i.generation(), 3);
        assert_eq!(i.invoke("notebook::score", &[json!(1)]).unwrap(), 15);
        let next = Release::decode(&i.current_release().encode().unwrap()).unwrap();
        for name in ["notebook::score", "second::three", "notebook::ticket"] {
            assert_eq!(
                next.inspect(name).unwrap()["origin"],
                previous.inspect(name).unwrap()["origin"]
            );
        }
        assert_eq!(
            read(&mut i, "report")["changed"],
            json!(["notebook::score", "second::three"])
        );
        for (source, status) in [
            ("notebook::version", "Conflict"),
            ("notebook::alternate", "Adopted"),
        ] {
            assert_eq!(
                i.invoke(
                    "notebook::transplant",
                    &[json!(source), json!("notebook::score")]
                )
                .unwrap(),
                15
            );
            assert_eq!(read(&mut i, "outcome")["status"], status);
        }
        assert_eq!(i.generation(), 4);
        assert_eq!(i.invoke("notebook::score", &[json!(1)]).unwrap(), 47);
        assert_eq!(
            read(&mut i, "report")["changed"],
            json!(["notebook::score"])
        );
        i.invoke("notebook::release_ticket", &[]).unwrap();
        assert_eq!(read(&mut i, "outcome")["status"], "Unknown");
    }
    std::fs::remove_dir_all(root).unwrap();
}
