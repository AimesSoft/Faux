use faux::SourceFile;
use faux_pipeline::evolution::{Change, Error, Instance, Revision};
use serde_json::json;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

fn versions() -> (Revision, Revision) {
    let src = [
        "module service : sim
         var counter: i32 = 0
         fn amount() -> i32 { 1 }
         fn commit(delta: i32) -> i32 { counter += amount() * delta; counter }
         extern fn checkpoint()
         task repeat() { counter += 10 }
         fn abort() { counter = 7; start repeat(); checkpoint(); counter += 2 }",
        "module double : sim
         patch raise on service.amount { replace() { 2 } }",
    ];
    let files = std::array::from_fn::<_, 2, _>(|i| SourceFile {
        text: src[i].into(),
        path: format!("{i}.fox"),
        is_mod: i == 1,
    });
    let base = Revision::compile(&files[..1]).unwrap();
    let next = base.derive(&Change::compile(&files).unwrap()).unwrap();
    (base, next)
}

#[test]
fn idle_service_poll_keeps_preview_valid() {
    let (base, next) = versions();
    let mut service = Instance::new(&base).unwrap();
    let mut plan = service.prepare(&next).unwrap();
    service.preview(&mut plan).unwrap();
    for _ in 0..3 {
        service.drain_once().unwrap();
    }
    service.adopt(&plan).unwrap();
    assert_eq!(service.invoke("service::commit", &[json!(3)]).unwrap(), 6);
}

#[test]
fn draining_admits_only_existing_continuations_and_they_keep_the_old_code() {
    let (p, q) = versions();
    let mut i = Instance::new(&p).unwrap();
    let mut other = Instance::new(&p).unwrap();
    let foreign = other.prepare(&q).unwrap();
    let mut observed = i.prepare(&q).unwrap();
    i.preview(&mut observed).unwrap();
    i.invoke("service::commit", &[json!(0)]).unwrap();
    let registered = i.register_entry("service::commit").unwrap();
    assert_eq!(other.deliver(&registered, &[json!(3)]), Err(Error::Invalid));
    assert!(i.register_entry("service::repeat").is_err());
    let parent = i.begin("request").unwrap();
    let child = parent.child("worker").unwrap();
    assert_eq!(
        other.resume(&child, "service::commit", &[json!(3)]),
        Err(Error::Invalid)
    );
    let operation = child.submit("service::commit").unwrap();
    drop(child);
    drop(parent);
    assert!(operation.complete(operation.id() + 1).is_none());
    let plan = i.prepare(&q).unwrap();
    assert!(plan.blockers().iter().any(|s| s.contains(&format!(
        "request@0 → worker → service::commit #{}",
        operation.id()
    ))));
    i.drain_and_adopt(&plan, Instant::now() + Duration::from_secs(5), |session| {
        assert_eq!(
            session.drain_and_adopt(&foreign, Instant::now(), |_| panic!()),
            Err(Error::Invalid)
        );
        assert_eq!(
            session.drain_and_adopt(&observed, Instant::now(), |_| panic!()),
            Err(Error::Stale)
        );
        assert!(matches!(
            session.drain_and_adopt(&plan, Instant::now(), |_| panic!()),
            Err(Error::Blocked(_))
        ));
        assert!(matches!(
            session.invoke("service::commit", &[json!(99)]),
            Err(Error::Blocked(_))
        ));
        assert!(matches!(session.begin("new"), Err(Error::Blocked(_))));
        assert!(matches!(
            session.deliver(&registered, &[json!(3)]),
            Err(Error::Blocked(_))
        ));
        let callback = operation.complete(operation.id()).unwrap();
        assert_eq!(callback.resume(session, &[json!(3)])?, 3);
        Ok(())
    })
    .unwrap();
    assert!(!operation.pending());
    assert!(operation.cancel(operation.id()).is_none());
    assert_eq!(i.deliver(&registered, &[json!(3)]).unwrap(), 9);
}

#[test]
fn cancellation_propagates_discards_managed_writes_and_does_not_commit_delayed_actions() {
    let (p, q) = versions();
    let mut i = Instance::new(&p).unwrap();
    let parent = i.begin("request").unwrap();
    let child = parent.child("compute").unwrap();
    let cancel = parent.clone();
    i.set_extern_handler(Some(Arc::new(move |name, _| {
        assert_eq!(name, "service::checkpoint");
        cancel.cancel();
        Some(Ok(json!({})))
    })));
    assert_eq!(
        i.resume(&child, "service::abort", &[]),
        Err(Error::Cancelled)
    );
    assert!(child.cancelled());
    assert!(matches!(child.child("too late"), Err(Error::Cancelled)));
    i.set_extern_handler(None);
    drop(parent);
    drop(child);
    let plan = i.prepare(&q).unwrap();
    assert!(plan.blockers().is_empty());
    i.drain_once().unwrap();
    assert_eq!(i.value("service::counter"), Some(json!(0)));
    i.adopt(&plan).unwrap();
}

#[test]
fn timeout_reopens_admission_and_external_completion_competes_with_cancellation_once() {
    let (p, q) = versions();
    let mut i = Instance::new(&p).unwrap();
    let op = i
        .begin("file read")
        .unwrap()
        .submit("service::commit")
        .unwrap();
    let plan = i.prepare(&q).unwrap();
    assert!(matches!(
        i.drain_and_adopt(&plan, Instant::now(), |_| panic!()),
        Err(Error::Blocked(_))
    ));
    assert_eq!(i.invoke("service::commit", &[json!(1)]).unwrap(), 1);
    let race = op.clone();
    let cancelling = std::thread::spawn(move || race.cancel(race.id()));
    let complete = op.complete(op.id());
    let cancelled = cancelling.join().unwrap();
    assert_ne!(complete.is_some(), cancelled.is_some());
    if let Some(callback) = complete {
        assert_eq!(callback.resume(&mut i, &[json!(1)]).unwrap(), 2);
    } else {
        assert_eq!(cancelled.unwrap().id, op.id());
    }
    i.adopt(&plan).unwrap();
    assert!(op.complete(op.id()).is_none());
}

#[test]
fn a_thread_registration_after_preview_is_rechecked_before_publication() {
    let (base, next) = versions();
    let mut instance = Instance::new(&base).unwrap();
    let mut plan = instance.prepare(&next).unwrap();
    instance.preview(&mut plan).unwrap();
    let acquire = instance.resource_holder();
    let lease = std::cell::OnceCell::new();
    // 已取得预演结果并做过第一次阻塞检查。工作线程恰在最后一个取消点登记资源。
    let outcome = instance.adopt_cancellable(&plan, || {
        let reader = std::thread::scope(|scope| {
            scope
                .spawn(|| acquire("stream callback".into()))
                .join()
                .unwrap()
        });
        lease.set(reader).unwrap();
        false
    });
    assert!(matches!(outcome, Err(Error::Blocked(paths))
        if paths == ["Resource → stream callback"]));
    assert_eq!(instance.generation(), 0);
    drop(lease);
    instance.adopt(&plan).unwrap();
    assert_eq!(instance.generation(), 1);
    assert_eq!(instance.invoke("service::commit", &[json!(2)]).unwrap(), 4);
}

#[test]
fn a_panicking_progress_callback_does_not_leave_admission_closed() {
    let (p, q) = versions();
    let mut i = Instance::new(&p).unwrap();
    let plan = i.prepare(&q).unwrap();
    let held = i.begin("held").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut entered = false;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        i.drain_and_adopt(&plan, deadline, |instance| {
            assert!(matches!(instance.begin("blocked"), Err(Error::Blocked(_))));
            entered = true;
            panic!("host aborted");
        })
    }));
    assert!(entered && result.is_err());
    drop(held);
    drop(i.begin("after").unwrap());
    i.adopt(&plan).unwrap();
}
