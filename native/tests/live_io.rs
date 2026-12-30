use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{evolution::Error, release::Release};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

fn wait(instance: &mut Instance, id: &Value) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let result = instance
            .invoke("client::result", std::slice::from_ref(id))
            .unwrap();
        if result != json!({"Pending":id}) {
            assert_eq!(
                instance
                    .invoke("client::result", std::slice::from_ref(id))
                    .unwrap(),
                json!({"Unknown":id})
            );
            return result;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
}
fn service() -> Release {
    Release::compile(&faux::library::complete(vec![SourceFile {
        path: "io.fox".into(),
        text: include_str!("../../examples/evolving/io.fox").into(),
        is_mod: false,
    }]))
    .unwrap()
}

#[test]
fn io_across_real_changes_preserves_resources_and_never_replays_a_result() {
    let cache = std::env::temp_dir().join(format!("faux-program-io-{}", std::process::id()));
    let path = cache.join("data.bin");
    let arg = json!(path);
    let base = service();
    let next=base.edit(&json!([{"add":"module update : sim\nuse std.io.*\npatch replacement on client.load { replace(path) { read_file(path) } }"}])).unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap();
        let mut i = Instance::new(exe).unwrap();
        let plan = i.prepare_async(next.clone(), Default::default()).unwrap();
        let bad = i
            .invoke("client::save", &[arg.clone(), json!([256])])
            .unwrap();
        assert!(bad["Error"].is_string(), "{bad}");
        assert!(i.blockers().is_empty());
        let write = i
            .invoke("client::save", &[arg.clone(), json!([0, 128, 255])])
            .unwrap();
        assert_eq!(write, json!({"Ok":1}));
        let plan = plan.finish().unwrap();
        assert!(
            matches!(i.adopt(&plan), Err(Error::Blocked(reasons)) if reasons[0].contains("std.io::write_file #1"))
        );
        assert!(matches!(i.checkpoint(), Err(Error::Blocked(_))));
        assert_eq!(i.invoke("client::pending", &[]).unwrap(), json!([1]));
        assert_eq!(wait(&mut i, &write["Ok"]), json!({"Ok":[]}));
        i.adopt(plan).unwrap();
        let read = i
            .invoke("client::load", std::slice::from_ref(&arg))
            .unwrap();
        assert_eq!(read, json!({"Ok":2}));
        assert_eq!(wait(&mut i, &read["Ok"]), json!({"Ok":[0,128,255]}));
        fs::remove_file(&path).unwrap();
        let saved = i.checkpoint().unwrap();
        let mut restarted = Instance::restore(i.executable().clone(), saved).unwrap();
        let read = restarted
            .invoke("client::load", std::slice::from_ref(&arg))
            .unwrap();
        assert_eq!(read, json!({"Ok":3}));
        assert!(wait(&mut restarted, &read["Ok"])["Error"].is_string());
        let callback = restarted
            .begin("clock-request")
            .unwrap()
            .continuation("client::time")
            .unwrap();
        let clock = callback.resume(&mut restarted, &[]).unwrap();
        assert_eq!(clock, json!({"Ok":4}));
        let millis = wait(&mut restarted, &clock["Ok"]);
        let bytes: Vec<u8> = serde_json::from_value(millis["Ok"].clone()).unwrap();
        assert!(String::from_utf8(bytes).unwrap().parse::<u64>().unwrap() > 0);
        assert!(restarted.blockers().is_empty());
        let restore = restarted.prepare(base.clone(), Default::default()).unwrap();
        let mut trial = restarted.trial(&restore, None).unwrap();
        assert!(matches!(
            trial.work("client::save", &[arg.clone(), json!([1])]),
            Err(Error::Unavailable(_))
        ));
        assert!(!path.exists());
        assert!(matches!(
            restarted.promote(&trial),
            Err(Error::Unavailable(_))
        ));
    }
    fs::remove_dir_all(&cache).unwrap();
}

#[test]
fn tcp_cancellation_removes_only_the_local_ticket_and_the_peer_can_still_finish() {
    let cache = std::env::temp_dir().join(format!("faux-program-tcp-{}", std::process::id()));
    let base = service();
    let exe =
        Executable::build_program(base, Default::default(), &cache, Profile::Interpreter).unwrap();
    let mut i = Instance::new(exe).unwrap();
    for cancel in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = json!(listener.local_addr().unwrap().to_string());
        let (tx, rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut sent = vec![];
            stream.read_to_end(&mut sent).unwrap();
            assert_eq!(sent, b"PING");
            rx.recv_timeout(Duration::from_secs(5)).unwrap();
            stream.write_all(b"OK").unwrap();
        });
        let ticket = i.invoke("client::send", &[peer]).unwrap();
        let id = ticket["Ok"].clone();
        assert!(id.is_i64(), "{ticket}");
        assert_eq!(
            i.invoke("client::result", std::slice::from_ref(&id))
                .unwrap(),
            json!({"Pending":id})
        );
        if cancel {
            assert_eq!(
                i.invoke("client::cancel", std::slice::from_ref(&id))
                    .unwrap(),
                json!({"Cancelled":id})
            );
        }
        tx.send(()).unwrap();
        server.join().unwrap();
        let expected = if cancel {
            json!({"Unknown":id})
        } else {
            json!({"Ok":[79,75]})
        };
        assert_eq!(wait(&mut i, &id), expected);
        assert_eq!(i.invoke("client::pending", &[]).unwrap(), json!([]));
        assert!(i.blockers().is_empty());
    }
    fs::remove_dir_all(&cache).unwrap();
}

#[test]
fn a_program_can_install_its_first_io_dependency_without_the_project() {
    let cache = std::env::temp_dir().join(format!("faux-install-io-{}", std::process::id()));
    let base = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "notebook.fox".into(),
        text: include_str!("../../examples/evolving/self_edit.fox").into(),
        is_mod: false,
    }]))
    .unwrap();
    assert!(base.modules().iter().all(|m| m.pkg != "std.io"));
    let edit = json!([{"add":include_str!("../../examples/evolving/io.fox")}]);
    let expected = base.edit(&edit).unwrap();
    let app = cache.join("app");
    Executable::build_program(base, Default::default(), &cache.join("build"), Profile::Jit)
        .unwrap()
        .export(&app)
        .unwrap();
    fs::remove_dir_all(cache.join("build")).unwrap();
    for profile in [Profile::Jit, Profile::Interpreter] {
        let mut instance = Instance::new(Executable::load(&app, profile).unwrap()).unwrap();
        assert_eq!(
            instance
                .invoke("notebook::compose", &[json!(edit.to_string())])
                .unwrap(),
            2
        );
        let status = instance.invoke("notebook::outcome", &[]).unwrap();
        assert_eq!(
            instance.current_release().version(),
            expected.version(),
            "{status}"
        );
        let clock = instance.invoke("client::time", &[]).unwrap();
        assert_eq!(clock, json!({"Ok":1}));
        assert!(wait(&mut instance, &clock["Ok"])["Ok"].is_array());
        instance
            .executable()
            .export(&cache.join("derived"))
            .unwrap();
        let reloaded = Executable::load(&cache.join("derived"), profile).unwrap();
        assert_eq!(reloaded.release().version(), expected.version());
        assert_eq!(
            reloaded.release().inspect("std.io::unix_millis").unwrap()["id"],
            "std.io::unix_millis"
        );
    }
    fs::remove_dir_all(&cache).unwrap();
}

#[test]
fn replay_an_actual_clock_exchange_and_release_the_last_tested_image_with_the_branch() {
    use faux_pipeline::evolution::{Replay, Revision};
    let cache = std::env::temp_dir().join(format!("faux-clock-replay-{}", std::process::id()));
    let base = service();
    let next = base
        .edit(&json!([{"add":"module update : sim\nfn current()->i32 { 9 }"}]))
        .unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let mut instance = Instance::new(
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap(),
        )
        .unwrap();
        let submission = instance.invoke("client::time", &[]).unwrap();
        let id = submission["Ok"].as_i64().unwrap();
        let mut events =
            vec![json!({"entry":"std.io::unix_millis","args":[],"result":{"Ok":submission}})];
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let result = instance.invoke("client::result", &[json!(id)]).unwrap();
            events.push(json!({"entry":"std.io::poll_io","args":[id],"result":{"Ok":result}}));
            if result.get("Pending").is_none() {
                assert!(result["Ok"].is_array(), "{result}");
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
        let replay = || serde_json::from_value::<Replay>(json!(events)).unwrap();
        let reference = base.instantiate().unwrap();
        let desired = Revision::from_release(&next).unwrap();
        let plan = reference.prepare(&desired).unwrap();
        let log = replay();
        let mut oracle = reference.trial_replay(&plan, &log).unwrap();
        let plan = instance.prepare(next.clone(), Default::default()).unwrap();
        let copy = replay();
        let mut branch = instance.trial_replay(&plan, &copy).unwrap();
        drop(plan);
        for (position, event) in events.iter().enumerate() {
            let args = event["args"].as_array().unwrap();
            let name = if position == 0 {
                "client::time"
            } else {
                "client::result"
            };
            let outcome = branch.work(name, args).unwrap();
            assert_eq!(outcome, oracle.work(name, args).unwrap());
            assert_eq!(outcome.unwrap(), event["result"]["Ok"]);
            assert_eq!(log.remaining(), events.len() - position - 1);
            assert_eq!(copy.remaining(), log.remaining());
        }
        assert!(branch.blockers().is_empty() && oracle.blockers().is_empty());
        let mut other = Instance::shared(instance.executable().clone()).unwrap();
        assert_eq!(other.promote(&branch), Err(Error::Invalid));
        instance.promote(&branch).unwrap();
        let watch = instance.watch();
        let batches = watch.live_batches();
        assert_eq!(batches > 0, profile == Profile::Jit);
        let second = instance.invoke("client::time", &[]).unwrap();
        assert_eq!(second["Ok"], id + 1);
        assert!(wait(&mut instance, &second["Ok"])["Ok"].is_array());
        instance
            .adopt(instance.prepare(base.clone(), Default::default()).unwrap())
            .unwrap();
        assert_eq!(instance.promote(&branch), Err(Error::Stale));
        assert!(watch.alive());
        assert_eq!(watch.live_batches(), batches);
        assert!(matches!(
            branch.work("client::time", &[]),
            Err(Error::Unavailable(_))
        ));
        assert_eq!(instance.promote(&branch), Err(Error::Stale));
        drop(branch);
        assert!(!watch.alive());
        assert_eq!(watch.live_batches(), 0);
    }
    fs::remove_dir_all(cache).unwrap();
}

#[test]
fn a_self_revising_branch_releases_its_original_candidate_after_both_instances_revert() {
    let cache = std::env::temp_dir().join(format!("faux-reclaimed-trial-{}", std::process::id()));
    let base = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "notebook.fox".into(),
        text: include_str!("../../examples/evolving/self_edit.fox").into(),
        is_mod: false,
    }]))
    .unwrap();
    let candidate = base
        .edit(&json!([{"add":"module bonus : sim\npatch more on notebook.score { around(n) { next(n) + 9 } }"}]))
        .unwrap();
    let undo = json!([{"remove":"bonus"}]);
    assert_eq!(candidate.edit(&undo).unwrap().version(), base.version());
    for profile in [Profile::Interpreter, Profile::Jit] {
        let mut live = Instance::new(
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap(),
        )
        .unwrap();
        let plan = live.prepare(candidate.clone(), Default::default()).unwrap();
        let mut branch = live.trial_replay(&plan, &Default::default()).unwrap();
        drop(plan);
        live.promote(&branch).unwrap();
        let old = live.watch();
        let batches = old.live_batches();
        assert_eq!(batches > 0, profile == Profile::Jit);
        live.adopt(live.prepare(base.clone(), Default::default()).unwrap())
            .unwrap();
        assert!(old.alive());
        assert_eq!(old.live_batches(), batches);
        assert_eq!(
            branch
                .work("notebook::compose", &[json!(undo.to_string())])
                .unwrap(),
            Some(json!(11))
        );
        assert_eq!(branch.current_release().version(), base.version());
        assert_eq!((live.generation(), branch.generation()), (2, 1));
        assert_eq!(live.promote(&branch), Err(Error::Stale));
        assert!(!old.alive(), "已自行回退的试验仍持有原候选");
        assert_eq!(old.live_batches(), 0);
        assert_eq!(
            branch.work("notebook::score", &[json!(1)]).unwrap(),
            Some(json!(2))
        );
    }
    fs::remove_dir_all(cache).unwrap();
}

#[test]
fn ambiguous_replay_layout_blocks_promotion_without_consuming_the_record() {
    use faux_pipeline::evolution::{Replay, Revision};
    let cache = std::env::temp_dir().join(format!("faux-layout-replay-{}", std::process::id()));
    let base = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "calc.fox".into(),
        text: "module calc : sim
extern fn external<T>(x:T)->T
extern fn stable(x:i32)->i32
var count:i32 = 0
fn read(n:i32)->i32 { count += 1; external(n) }
fn known(n:i32)->i32 { count += 1; stable(n) }"
            .into(),
        is_mod: false,
    }]))
    .unwrap();
    let next = base
        .edit(&json!([{"add":"module update : sim\nuse calc.*\nfn named(t:Text)->Text { external(t) }"}]))
        .unwrap();
    let desired = Revision::from_release(&next).unwrap();
    let replay = || {
        serde_json::from_value::<Replay>(json!([
            {"entry":"calc::stable","args":[3],"result":{"Err":"recorded host fault"}},
            {"entry":"calc::external","args":[3],"result":{"Ok":5}}
        ]))
        .unwrap()
    };
    let mut reference = base.instantiate().unwrap();
    let plan = reference.prepare(&desired).unwrap();
    let log = replay();
    let mut oracle = reference.trial_replay(&plan, &log).unwrap();
    let fault = oracle.work("calc::known", &[json!(3)]);
    assert!(matches!(fault, Err(Error::Fault(_))));
    assert_eq!(log.remaining(), 1);
    assert!(matches!(
        oracle.work("calc::read", &[json!(3)]),
        Err(Error::Unavailable(reason)) if reason.contains("calc::external")
    ));
    assert_eq!(log.remaining(), 1);
    assert_eq!(oracle.value("calc::count"), Some(json!(0)));
    assert!(matches!(
        reference.promote(&oracle),
        Err(Error::Unavailable(_))
    ));
    assert_eq!(reference.generation(), 0);
    for profile in [Profile::Interpreter, Profile::Jit] {
        let mut live = Instance::new(
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap(),
        )
        .unwrap();
        let plan = live.prepare(next.clone(), Default::default()).unwrap();
        let copy = replay();
        let mut branch = live.trial_replay(&plan, &copy).unwrap();
        assert_eq!(branch.work("calc::known", &[json!(3)]), fault);
        assert_eq!(copy.remaining(), 1);
        let error = branch.work("calc::read", &[json!(3)]);
        assert!(
            matches!(&error, Err(Error::Unavailable(reason)) if reason.contains("calc::external")),
            "{error:?}"
        );
        assert_eq!(branch.work("calc::known", &[json!(3)]), error);
        assert!(matches!(branch.drain_once(), Err(Error::Unavailable(_))));
        assert_eq!(copy.remaining(), 1);
        assert_eq!(branch.snapshot().resources["calc::count"], 0);
        assert!(matches!(live.promote(&branch), Err(Error::Unavailable(_))));
        assert_eq!(live.generation(), 0);
        assert_eq!(live.current_release().version(), base.version());
        assert_eq!(live.snapshot().resources["calc::count"], 0);
    }
    fs::remove_dir_all(cache).unwrap();
}
