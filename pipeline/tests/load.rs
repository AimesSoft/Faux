use faux::core::{Artifact, Domain};
use faux_pipeline::{
    Script,
    link::{link, topo},
    load,
    resume::Saved,
};
use serde_json::json;

fn empty(pkg: &str, base: &str) -> Artifact {
    Artifact {
        format: 1,
        base: base.into(),
        pkg: pkg.into(),
        domain: Domain::Sim,
        imports: vec![],
        decls: vec![],
        extensions: vec![],
        patches: vec![],
    }
}
#[test]
fn versions_need_ledger() {
    assert!(link(vec![empty("host", "1"), empty("mod", "0")], None).is_err());
    assert!(link(vec![empty("host", "1"), empty("host", "1")], None).is_err());
}
#[test]
fn stable_topology() {
    let graph = vec![
        ("outer".into(), vec!["inner".into()]),
        ("second".into(), vec![]),
        ("inner".into(), vec![]),
    ];
    assert_eq!(
        topo(&graph, &Default::default()).unwrap(),
        ["second", "inner", "outer"]
    );
    assert!(topo(&graph[..1], &Default::default()).is_err());
}
#[test]
fn frame_and_resume_identity() {
    let script: Script = serde_json::from_value(json!({"frames":2})).unwrap();
    let mut loaded = load(vec![empty("host", "1")], &script).unwrap();
    let mut frames = vec![];
    loaded
        .run(&script, |state| frames.push(state["frame"].clone()))
        .unwrap();
    assert_eq!(frames, vec![json!(1), json!(2)]);
    let task = loaded.program.start().unwrap().task;
    let saved = Saved::capture(&task, &loaded.program).unwrap();
    assert_eq!(saved.restore(&loaded.program).unwrap(), task);
    let saved = Saved::capture(&task, &loaded.program).unwrap();
    loaded.program.regions.get_mut("$idle").unwrap().steps[0].op =
        faux_exec::ir::Op::Int("zero".into(), 2);
    assert!(saved.restore(&loaded.program).is_err());
}
