//! 活工作只向等待线程传不可变定义、身份及租约。回调在本实例串行边界上重入。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{
    evolution::{Error, Migration},
    release::Release,
};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

const BASE: &str = r#"
module service : sim
var total:i32 = 0
fn stride()->i32 { 1 }
fn add(n:i32)->i32 { total += n * stride(); total }
task pending(){ yield; add(4) }
fn enqueue(){ start pending() }
extern fn checkpoint()
extern fn notify(n:i32)
"#;

const DELTA: &str = r#"
module delta : sim
use service.*
patch double on stride { around(){ next() * 2 } }
fn attempt() {
    add(5)
    enqueue()
    notify(5)
    checkpoint()
    add(3)
    checkpoint()
}
"#;

fn profiles(name: &str, run: impl Fn(&mut Instance, &Release)) {
    let release = Release::compile(&[SourceFile {
        path: "service.fox".into(),
        text: BASE.into(),
        is_mod: false,
    }])
    .unwrap();
    let after = release.edit(&json!([{"add":DELTA}])).unwrap();
    let dir = std::env::temp_dir().join(format!("faux-work-{name}-{}", std::process::id()));
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe = Executable::build(
            release.clone(),
            serde_json::from_value(json!({"frames":0})).unwrap(),
            &dir,
            profile,
        )
        .unwrap();
        let mut instance = Instance::new(exe).unwrap();
        run(&mut instance, &after);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn idle_service_poll_keeps_preview_valid() {
    profiles("idle", |instance, after| {
        let mut plan = instance.prepare(after.clone(), Migration::default()).unwrap();
        instance.preview(&mut plan).unwrap();
        for _ in 0..3 {
            assert_eq!(instance.drain_once().unwrap(), 0);
        }
        instance.adopt(plan).unwrap();
        assert_eq!(instance.invoke("service::add", &[json!(3)]).unwrap(), 6);
    });
}

#[test]
fn drain_resumes_old_callbacks_and_delayed_work_before_converting_latest_values() {
    profiles("drain", |instance, after| {
        let mut other = Instance::shared(instance.executable().clone()).unwrap();
        let foreign = other.prepare(after.clone(), Migration::default()).unwrap();
        let mut observed = instance
            .prepare(after.clone(), Migration::default())
            .unwrap();
        instance.preview(&mut observed).unwrap();
        let registered = instance.register_entry("service::add").unwrap();
        assert!(instance.register_entry("service::pending").is_err());
        assert_eq!(registered.signature().result, "i32");
        assert_eq!(other.deliver(&registered, &[json!(3)]), Err(Error::Invalid));
        let message = std::thread::spawn(move || (registered, [json!(3)]));
        let migration =
            Migration::default().convert("service::total", "service::total", "convert::unit");
        let after = after
            .edit(&json!([{"add":"module convert : sim\nfn unit(x:i32)->i32 { x*10 }"}]))
            .unwrap();
        let mut plan = instance.prepare(after, migration).unwrap();
        let parent = instance.begin("request").unwrap();
        let child = parent.child("worker").unwrap();
        assert_eq!(
            other.resume(&child, "service::add", &[json!(1)]),
            Err(Error::Invalid)
        );
        assert!(child.submit("service::pending").is_err());
        let op = child.submit("service::add").unwrap();
        drop(parent);
        drop(child);
        instance.invoke("service::enqueue", &[]).unwrap();
        assert!(
            instance
                .blockers()
                .iter()
                .any(|p| p.contains(&format!("request@0 → worker → service::add #{}", op.id())))
        );
        assert!(matches!(
            instance.preview(&mut plan),
            Err(Error::Blocked(_))
        ));
        assert!(matches!(
            instance.trial(&plan, None),
            Err(Error::Blocked(_))
        ));
        assert_eq!(
            other.drain_and_adopt(&plan, Instant::now(), |_| panic!()),
            Err(Error::Invalid)
        );
        drop(other);
        let old = instance.watch();
        let mut times = 0;
        let (entry, args) = message.join().unwrap();
        instance
            .drain_and_adopt(&plan, Instant::now() + Duration::from_secs(5), |running| {
                times += 1;
                assert_eq!(
                    running.drain_and_adopt(&foreign, Instant::now(), |_| panic!()),
                    Err(Error::Invalid)
                );
                assert_eq!(
                    running.drain_and_adopt(&observed, Instant::now(), |_| panic!()),
                    Err(Error::Stale)
                );
                assert!(matches!(
                    running.drain_and_adopt(&plan, Instant::now(), |_| panic!()),
                    Err(Error::Blocked(_))
                ));
                assert!(matches!(running.begin("new"), Err(Error::Blocked(_))));
                assert!(matches!(
                    running.deliver(&entry, &args),
                    Err(Error::Blocked(_))
                ));
                assert!(matches!(
                    running.work("service::add", &[json!(1)]),
                    Err(Error::Blocked(_))
                ));
                if times == 1 {
                    assert!(op.complete(op.id() + 1).is_none());
                    let completion = op.clone();
                    let callback =
                        std::thread::spawn(move || completion.complete(completion.id()).unwrap())
                            .join()
                            .unwrap();
                    assert_eq!(callback.resume(running, &[json!(3)])?, 3);
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(times, 2);
        assert!(!op.pending());
        assert_eq!(instance.generation(), 1);
        assert!(!old.alive());
        assert_eq!(instance.snapshot().resources["service::total"], 70);
        assert_eq!(instance.invoke("service::add", &[json!(1)]).unwrap(), 72);
        assert_eq!(instance.deliver(&entry, &args).unwrap(), 78);
        assert_eq!(
            instance.drain_and_adopt(&plan, Instant::now(), |_| panic!()),
            Err(Error::Stale)
        );
    })
}

#[test]
fn cancellation_at_an_external_call_discards_queue_outbox_and_managed_writes() {
    profiles("cancel", |instance, after| {
        let base = instance.current_release().clone();
        instance
            .adopt(
                instance
                    .prepare(after.clone(), Migration::default())
                    .unwrap(),
            )
            .unwrap();
        let mut rollback = instance.prepare(base, Migration::default()).unwrap();
        instance.preview(&mut rollback).unwrap();
        let parent = instance.begin("request").unwrap();
        let child = parent.child("first").unwrap();
        let cancelled = parent.clone();
        let effects = Arc::new(AtomicUsize::new(0));
        let count = effects.clone();
        instance.set_extern_handler(Some(Arc::new(move |name, _| {
            if name != "service::checkpoint" {
                return None;
            }
            count.fetch_add(1, Ordering::SeqCst);
            cancelled.cancel();
            Some(Ok(faux_runtime::Value::Record(Default::default())))
        })));
        assert_eq!(
            instance.resume(&child, "delta::attempt", &[]),
            Err(Error::Cancelled)
        );
        assert!(child.cancelled());
        assert!(matches!(child.child("too late"), Err(Error::Cancelled)));
        assert_eq!(effects.load(Ordering::SeqCst), 1);
        assert!(instance.take_host_requests().is_empty());
        assert_eq!(instance.snapshot().resources["service::total"], 0);
        instance.set_extern_handler(None);
        drop(parent);
        drop(child);
        assert!(instance.blockers().is_empty());
        instance.adopt(rollback).unwrap();
        assert_eq!(instance.drain_once().unwrap(), 0);
        assert_eq!(instance.snapshot().resources["service::total"], 0);
    })
}

#[test]
fn cancellation_during_a_failing_external_call_has_one_outcome_across_backends() {
    profiles("cancel-fault", |instance, after| {
        let plan = instance
            .prepare(after.clone(), Migration::default())
            .unwrap();
        instance.adopt(plan).unwrap();
        let mut reference = after.instantiate().unwrap();
        let old = reference.begin("caller").unwrap();
        let live = instance.begin("caller").unwrap();
        let cancel = old.clone();
        reference.set_extern_handler(Some(Arc::new(move |name, _| {
            if name != "service::checkpoint" {
                return None;
            }
            cancel.cancel();
            Some(Err("cancelled by service".into()))
        })));
        let cancel = live.clone();
        instance.set_extern_handler(Some(Arc::new(move |name, _| {
            if name != "service::checkpoint" {
                return None;
            }
            cancel.cancel();
            Some(Err("cancelled by service".into()))
        })));
        let expected = reference.resume(&old, "delta::attempt", &[]);
        let actual = instance.resume(&live, "delta::attempt", &[]);
        assert_eq!(actual, expected);
        assert_eq!(actual, Err(Error::Cancelled));
        reference.set_extern_handler(None);
        instance.set_extern_handler(None);
        drop(old);
        drop(live);
        assert!(reference.blockers().is_empty());
        assert!(instance.blockers().is_empty());
        assert!(reference.take_host_requests().is_empty());
        assert!(instance.take_json_requests().unwrap().is_empty());
        assert_eq!(reference.value("service::total"), Some(json!(0)));
        assert_eq!(instance.snapshot().resources["service::total"], 0);
    })
}

#[test]
fn timeout_reopens_admission_and_a_trial_rechecks_pending_operations() {
    profiles("race", |instance, after| {
        let plan = instance
            .prepare(after.clone(), Migration::default())
            .unwrap();
        let trial = instance.trial(&plan, None).unwrap();
        let op = instance
            .begin("I/O")
            .unwrap()
            .submit("service::add")
            .unwrap();
        assert!(matches!(instance.promote(&trial), Err(Error::Blocked(_))));
        assert!(matches!(
            instance.drain_and_adopt(&plan, Instant::now(), |_| panic!()),
            Err(Error::Blocked(_))
        ));
        assert_eq!(instance.invoke("service::add", &[json!(1)]).unwrap(), 1);
        let race = op.clone();
        let cancel = std::thread::spawn(move || race.cancel(race.id()));
        let callback = op.complete(op.id());
        let unknown = cancel.join().unwrap();
        assert_ne!(callback.is_some(), unknown.is_some());
        let expected = if let Some(callback) = callback {
            assert_eq!(callback.resume(instance, &[json!(2)]).unwrap(), 3);
            3
        } else {
            assert_eq!(unknown.unwrap().id, op.id());
            1
        };
        instance.promote(&trial).unwrap();
        assert_eq!(
            instance.invoke("service::add", &[json!(1)]).unwrap(),
            expected + 2
        );
        assert!(op.complete(op.id()).is_none());
        assert!(op.cancel(op.id()).is_none());
    })
}

#[test]
fn registering_a_synchronous_continuation_reports_the_active_suspension_chain() {
    profiles("sync-path", |instance, after| {
        let delayed = after
            .edit(&json!([{"add":"module latency : sim
fn pause() { yield }
patch inject on delta.double at #waiting { before { pause() } }"},
                {"revise":"delta::double","body":"{ #waiting maths.scale(next()) }"},
                {"add":"module maths : sim\nfn scale(x:i32)->i32 { x*2 }"}
            ]))
            .unwrap();
        let plan = instance.prepare(delayed, Migration::default()).unwrap();
        let work = instance.begin("old").unwrap();
        drop(work.continuation("service::add").unwrap());
        drop(work);
        instance.adopt(plan).unwrap();
        let work = instance.begin("new").unwrap();
        for why in [
            instance.invoke("service::add", &[json!(1)]).unwrap_err(),
            work.submit("service::add").err().unwrap().to_string(),
            instance
                .resume(&work, "service::add", &[json!(1)])
                .unwrap_err()
                .to_string(),
        ] {
            let mut path = why.as_str();
            for name in [
                "service::add",
                "service::stride",
                "latency::inject",
                "latency::pause",
                "yield",
            ] {
                path = path
                    .split_once(name)
                    .unwrap_or_else(|| panic!("missing {name}: {why}"))
                    .1;
            }
        }
        drop(work.continuation("service::enqueue").unwrap());
        drop(work);
        assert!(instance.blockers().is_empty());
        assert_eq!(instance.snapshot().resources["service::total"], 0);
    })
}
