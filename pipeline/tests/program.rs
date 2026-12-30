//! 完整发布物在参考执行中也能内省并继续采用变更。仅有类型图时不能假定引入记录。
use faux::SourceFile;
use faux_pipeline::{
    evolution::{Change, Error, Migration, Revision},
    release::Release,
};
use serde_json::{Value, json};
use std::{fs, process::Command};

fn source() -> Vec<SourceFile> {
    faux::library::complete(vec![SourceFile {
        path: "/absent/notebook.fox".into(),
        text: include_str!("../../examples/evolving/self_edit.fox").into(),
        is_mod: false,
    }])
}

fn extra() -> SourceFile {
    SourceFile {
        path: "/absent/scale.fox".into(),
        text: "module scale : sim\nfn factor()->i32 { 2 }".into(),
        is_mod: true,
    }
}

#[test]
fn an_isolated_observation_can_read_the_graph_and_request_a_change_without_publishing() {
    let mut files = source();
    files
        .iter_mut()
        .find(|src| src.path.ends_with("notebook.fox"))
        .unwrap()
        .text
        .push_str(
            r#"
struct Sample { score:i32 }
var sample:Sample = default
fn record() -> Text {
    sample.score = revise(4)
    status()
}
"#,
        );
    let base = Release::compile(&files).unwrap();
    let observation = base.observe("notebook::record", &[]).unwrap();
    assert_eq!(
        serde_json::to_value(&observation).unwrap()["result"],
        "Pending"
    );
    let info = base
        .inspect_observed("notebook::Sample.score", &observation)
        .unwrap();
    let writes = &info["writers"]["observed"]["writes"];
    assert_eq!(writes.as_array().unwrap().len(), 1);
    assert_eq!(writes[0]["owner"], "notebook::record");
    let mut instance = base.instantiate().unwrap();
    assert_eq!(instance.invoke("notebook::status", &[]).unwrap(), "Unknown");
    assert_eq!(instance.invoke("notebook::score", &[json!(1)]).unwrap(), 2);
}

#[test]
fn the_cli_reads_the_published_graph_without_the_sources_or_a_native_host() {
    let base = Release::compile(&source()).unwrap();
    let dir = std::env::temp_dir().join(format!("faux-reference-program-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("app"), base.encode().unwrap()).unwrap();
    let run = |entry: &str, args: &str| {
        let result = Command::new(env!("CARGO_BIN_EXE_faux-pipeline"))
            .current_dir(&dir)
            .args(["release", "reference", "app", entry, args])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    assert_eq!(run("notebook::version", "[]"), base.version());
    let definition = run("notebook::describe", r#"["notebook::score"]"#);
    assert_eq!(
        serde_json::from_str::<Value>(definition.as_str().unwrap()).unwrap(),
        base.inspect("notebook::score").unwrap()
    );
    assert_eq!(run("notebook::revise", "[3]"), 2);
    assert_eq!(run("notebook::score", "[1]"), 2);
    assert_eq!(
        fs::read_to_string(dir.join("app")).unwrap(),
        base.encode().unwrap()
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_trial_that_changed_itself_cannot_promote_its_original_plan() {
    let base = Release::compile(&source()).unwrap();
    let mut instance = base.instantiate().unwrap();
    let added = base.append(&[extra()]).unwrap();
    let revision = instance.revision().derive_release(&added).unwrap();
    let plan = instance.prepare(&revision).unwrap();
    let mut branch = instance.trial(&plan, None).unwrap();
    assert_eq!(
        branch.invoke("notebook::version", &[]).unwrap(),
        added.version()
    );
    assert_eq!(branch.invoke("notebook::revise", &[json!(5)]).unwrap(), 2);
    assert_eq!(branch.invoke("notebook::status", &[]).unwrap(), "Adopted");
    assert_eq!(branch.invoke("notebook::score", &[json!(1)]).unwrap(), 7);
    assert_eq!(instance.promote(&branch), Err(Error::Stale));
    assert_eq!(
        instance.invoke("notebook::version", &[]).unwrap(),
        base.version()
    );
    assert_eq!(instance.invoke("notebook::score", &[json!(1)]).unwrap(), 2);
    assert_eq!(instance.invoke("notebook::status", &[]).unwrap(), "Unknown");
}

#[test]
fn a_source_extension_and_rollback_keep_the_definition_graph_bound() {
    let mut files = source();
    let base = Release::compile(&files).unwrap();
    let first = Revision::from_release(&base).unwrap();
    let mut instance = base.instantiate().unwrap();
    files.push(extra());
    let next = first.derive(&Change::compile(&files).unwrap()).unwrap();
    let added = base.append(&[extra()]).unwrap();
    assert!(next.same_program(&Revision::from_release(&added).unwrap()));
    instance.adopt(&instance.prepare(&next).unwrap()).unwrap();
    assert_eq!(
        instance.invoke("notebook::version", &[]).unwrap(),
        added.version()
    );
    assert_eq!(instance.invoke("scale::factor", &[]).unwrap(), 2);
    let incomplete = Revision::from_modules(base.modules().to_vec(), base.hosts()).unwrap();
    assert!(matches!(
        instance.prepare_rollback(&incomplete, Migration::default()),
        Err(Error::Conflict(_))
    ));
    let plan = instance
        .prepare_rollback(&first, Migration::default())
        .unwrap();
    instance.adopt(&plan).unwrap();
    assert_eq!(
        instance.invoke("notebook::version", &[]).unwrap(),
        base.version()
    );
    assert_eq!(instance.invoke("notebook::revise", &[json!(3)]).unwrap(), 2);
    assert_eq!(instance.invoke("notebook::score", &[json!(1)]).unwrap(), 5);
}

#[test]
fn the_same_types_and_bodies_cannot_silently_reassign_origins() {
    let base = Release::compile(&source()).unwrap();
    let revised = base
        .edit(&json!([{"revise":"notebook::score","body":"{ n + 2 }"}]))
        .unwrap();
    let unrelated = Release::from_syntax(revised.syntax().to_vec(), revised.hosts()).unwrap();
    assert_eq!(revised.modules(), unrelated.modules());
    assert_ne!(revised.version(), unrelated.version());
    let live = revised.instantiate().unwrap();
    let plain = Revision::from_release(&unrelated).unwrap();
    assert!(!live.revision().same_program(&plain));
    let change = unrelated.change(&json!([{"add":extra().text}])).unwrap();
    let next = unrelated.derive(&change).unwrap();
    let foreign = plain.derive_release(&next).unwrap();
    assert!(matches!(
        live.revision().derive_release(&next),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(live.prepare(&foreign), Err(Error::Conflict(_))));
    assert!(matches!(
        live.prepare_change(&unrelated, &change, &foreign, Migration::default()),
        Err(Error::Conflict(_))
    ));
    let actual = revised.change(&json!([{"add":extra().text}])).unwrap();
    assert!(matches!(
        live.prepare_change(&revised, &actual, &foreign, Migration::default()),
        Err(Error::Conflict(_))
    ));
    let without_graph = Revision::from_modules(next.modules().to_vec(), next.hosts()).unwrap();
    assert!(matches!(
        live.prepare(&without_graph),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        live.prepare_change(&revised, &actual, &without_graph, Migration::default()),
        Err(Error::Conflict(_))
    ));
}
