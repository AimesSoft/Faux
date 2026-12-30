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
        path: "service.fox".into(),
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

#[test]
fn generic_requests_keep_each_call_layout_and_pin_only_the_published_closure() {
    let base = Release::compile(&[SourceFile {
        path: "queue.fox".into(),
        text: "module queue : sim
extern fn post<T>(x:T)
fn send(n:i32) { post(n) }
fn apply(f:escaping fn(i32)->i32)->i32 { f(7) }"
            .into(),
        is_mod: false,
    }])
    .unwrap();
    let after = base
        .edit(&json!([{"add":"module update : sim
use queue.*
fn send_text(t:Text) { post(t) }
fn send_bool(b:bool) { post(b) }
fn publish(n:i32) {
    let f:escaping fn(i32)->i32 = fn(x:i32) { x+n }
    post(f)
}
fn fail(n:i32)->i32 { publish(10); 1/n }
task later() { yield; send_text(\"queued\"); publish(8) }"}]))
        .unwrap();
    let cache = std::env::temp_dir().join(format!("faux-generic-outbox-{}", std::process::id()));
    let desired = Revision::from_release(&after).unwrap();
    let mut oracle = base.instantiate().unwrap();
    oracle.adopt(&oracle.prepare(&desired).unwrap()).unwrap();
    assert!(matches!(
        oracle.invoke("update::fail", &[json!(0)]),
        Err(Error::Fault(_))
    ));
    assert!(oracle.closures().ids().is_empty());
    oracle.invoke("queue::send", &[json!(1)]).unwrap();
    oracle.invoke("update::send_bool", &[json!(true)]).unwrap();
    oracle.work("update::later", &[]).unwrap();
    oracle.drain_once().unwrap();
    let mut expected = json!(oracle.take_host_requests());
    let id = expected[3]["args"][0]["$closure"].as_u64().unwrap();
    assert_eq!(oracle.closures().ids(), vec![id]);
    assert_eq!(
        oracle
            .invoke("queue::apply", &[expected[3]["args"][0].clone()])
            .unwrap(),
        15
    );
    oracle.closures().release(id).unwrap();
    expected[3]["args"][0] = json!({"$closure":0});
    assert_eq!(
        expected,
        json!([
            {"call":"queue::post","args":[1]},
            {"call":"queue::post","args":[true]},
            {"call":"queue::post","args":["queued"]},
            {"call":"queue::post","args":[{"$closure":0}]}
        ])
    );
    for profile in [Profile::Interpreter, Profile::Jit] {
        let app =
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap();
        let mut live = Instance::new(app).unwrap();
        live.adopt(live.prepare(after.clone(), Default::default()).unwrap())
            .unwrap();
        for _ in 0..2 {
            live.invoke("queue::send", &[json!(1)]).unwrap();
            live.invoke("update::send_text", &[json!("ok")]).unwrap();
        }
        let calls = live.take_host_requests();
        assert_eq!(calls.len(), 4);
        assert_ne!(calls[0].params, calls[1].params);
        for i in 0..2 {
            assert!(std::sync::Arc::ptr_eq(&calls[i].params, &calls[i + 2].params));
        }
        assert!(matches!(
            live.work("update::fail", &[json!(0)]),
            Err(Error::Fault(_))
        ));
        assert!(live.closures().ids().is_empty());
        live.invoke("queue::send", &[json!(1)]).unwrap();
        live.invoke("update::send_bool", &[json!(true)]).unwrap();
        live.work("update::later", &[]).unwrap();
        live.drain_once().unwrap();
        let revert = live.prepare(base.clone(), Default::default()).unwrap();
        assert!(matches!(live.adopt(&revert), Err(Error::Blocked(_))));
        let mut requests = json!(live.take_json_requests().unwrap());
        let id = requests[3]["args"][0]["$closure"].as_u64().unwrap();
        assert_eq!(live.closures().ids(), vec![id]);
        let value = requests[3]["args"][0].clone();
        assert_eq!(live.invoke("queue::apply", &[value.clone()]).unwrap(), 15);
        assert!(matches!(live.adopt(&revert), Err(Error::Blocked(_))));
        live.closures().release(id).unwrap();
        assert_eq!(live.work("queue::apply", &[value]), Err(Error::Stale));
        requests[3]["args"][0] = json!({"$closure":0});
        assert_eq!(requests, expected);
        live.invoke("update::send_text", &[json!("old")]).unwrap();
        live.adopt(revert).unwrap();
        live.invoke("queue::send", &[json!(-1)]).unwrap();
        assert_eq!(
            json!(live.take_json_requests().unwrap()),
            json!([
                {"call":"queue::post","args":["old"]},
                {"call":"queue::post","args":[-1]}
            ])
        );
        assert!(live.checkpoint().is_ok());
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn a_legacy_request_without_a_result_needs_one_matching_signature() {
    let base = Release::compile(&[SourceFile {
        path: "queue.fox".into(),
        text: "module queue : sim
struct First {}
extern fn empty<T>()->T
fn send() { let a:First=empty() }"
            .into(),
        is_mod: false,
    }])
    .unwrap();
    let next = base
        .edit(&json!([{"add":"module extra : sim
use queue.*
struct Second {}
fn send_again() { let b:Second=empty() }"}]))
        .unwrap();
    let decode = |program: &Release, request| {
        let revision = Revision::from_release(program).unwrap();
        let codec = faux_vm::extern_json::JsonExtern::new(
            &revision.loaded().program,
            &Default::default(),
        );
        codec.request(&serde_json::from_value(request).unwrap())
    };
    let mut old = json!({"call":"queue::empty","args":[]});
    assert_eq!(decode(&base, old.clone()).unwrap().result, "queue::First");
    assert!(decode(&next, old.clone()).is_err());
    old["result"] = json!("extra::Second");
    assert!(decode(&base, old.clone()).is_err());
    assert_eq!(decode(&next, old).unwrap().result, "extra::Second");
}
