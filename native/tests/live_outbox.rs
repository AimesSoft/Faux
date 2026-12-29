//! 各工作发出的请求按提交顺序交付。排空与换版都不会替宿主领取。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{
    evolution::{self, Error, Revision},
    release::Release,
};
use serde_json::json;

const SERVICE: &str = r#"
module messages : sim
struct Row { label:Text, n:i32 }
extern fn send(row:Row)
fn post(n:i32) { send(Row {label:"old", n:n}) }
task later() { post(2); yield; post(3) }
fn start_work() { post(1); start later() }
fn failed(n:i32)->i32 { post(100); 1/n }
"#;
const REPLACEMENT: &str = r#"
module messages : sim
extern fn forward(n:i32)
fn post(n:i32) { forward(n) }
"#;

#[test]
fn unclaimed_requests_keep_their_original_layout_after_drain_and_unload() {
    let base = Release::compile(&[SourceFile {
        path: "service.fx".into(),
        text: "module service : sim\nfn tick() {}".into(),
        is_mod: false,
    }])
    .unwrap();
    let old = base.edit(&json!([{"add":SERVICE}])).unwrap();
    let change = old
        .change(&json!([{"remove":"messages"},{"add":REPLACEMENT}]))
        .unwrap();
    let after = old.derive(&change).unwrap();
    let mut reference = evolution::Instance::new(&Revision::from_release(&old).unwrap()).unwrap();
    reference.call("messages::start_work").unwrap();
    reference.drain_once().unwrap();
    assert!(matches!(
        reference.invoke("messages::failed", &[json!(0)]),
        Err(Error::Fault(_))
    ));
    reference.drain_once().unwrap();
    let next = Revision::from_release(&after).unwrap();
    let plan = reference
        .prepare_change(&old, &change, &next, Default::default())
        .unwrap();
    reference.adopt(&plan).unwrap();
    reference.invoke("messages::post", &[json!(4)]).unwrap();
    let expected = reference.take_host_requests();
    assert_eq!(
        json!(expected),
        json!([
            {"call":"messages::send","args":[{"label":"old","n":1}]},
            {"call":"messages::send","args":[{"label":"old","n":2}]},
            {"call":"messages::send","args":[{"label":"old","n":3}]},
            {"call":"messages::forward","args":[4]}
        ])
    );
    assert!(reference.take_host_requests().is_empty());
    let cache = std::env::temp_dir().join(format!("faux-outbox-{}", std::process::id()));
    for profile in [Profile::Interpreter, Profile::Jit] {
        let app =
            Executable::build_program(old.clone(), Default::default(), &cache, profile).unwrap();
        let mut i = Instance::new(app).unwrap();
        let watch = i.watch();
        i.invoke("messages::start_work", &[]).unwrap();
        i.drain_once().unwrap();
        assert!(matches!(
            i.work("messages::failed", &[json!(0)]),
            Err(Error::Fault(_))
        ));
        i.drain_once().unwrap();
        i.adopt(i.prepare(after.clone(), Default::default()).unwrap())
            .unwrap();
        assert!(!watch.alive());
        i.invoke("messages::post", &[json!(4)]).unwrap();
        i.adopt(i.prepare(base.clone(), Default::default()).unwrap())
            .unwrap();
        assert!(matches!(i.checkpoint(), Err(Error::Blocked(_))));
        assert_eq!(i.take_json_requests().unwrap(), expected);
        assert!(i.take_json_requests().unwrap().is_empty());
        assert!(i.checkpoint().is_ok());
    }
    std::fs::remove_dir_all(cache).unwrap();
}
