use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{
    evolution::{Error, Hold, Migration},
    release::Release,
};
use serde_json::json;
use std::rc::Rc;

const BASE: &str = "module counter : sim
var count:i32 = 0
fn amount()->i32 { 1 }
fn tick(){ count += amount() }
fn divide(){ tick(); count = 1 / (count - 3) }
fn overflow(){ tick(); count += 2147483647 }
task later(){ yield; tick() }
fn enqueue(){ start later() }";
const A: &str = "module extra : sim
fn stride()->i32 { 2 }
patch use_stride on counter.amount { replace() { stride() } }";
const B: &str = "module revise : sim
patch change_stride on extra.stride { replace() { 5 } }";

fn both(label: &str, source: &str, test: impl Fn(Rc<Executable>)) {
    let dir = std::env::temp_dir().join(format!("faux-live-{label}-{}", std::process::id()));
    let base = Release::compile(&[SourceFile {
        // 独立案例各自验证最后一个活动实例的释放，同一案例仍共享基础镜像。
        path: format!("base-{label}.fox"),
        text: source.into(),
        is_mod: false,
    }])
    .unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe = Executable::build(
            base.clone(),
            serde_json::from_value(json!({"frames":0})).unwrap(),
            &dir,
            profile,
        )
        .unwrap();
        test(Rc::new(exe));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

fn change(base: &Release, src: &str) -> Release {
    base.edit(&json!([{"add":src}])).unwrap()
}
fn check(i: &Instance, p: &Release, g: u64, n: i32) {
    assert_eq!(i.generation(), g);
    assert_eq!(i.current_release().version(), p.version());
    assert_eq!(i.snapshot().resources["counter::count"], n);
}

#[test]
fn adopt_and_reject_without_replaying_initializers() {
    both("counter", BASE, |app| {
        let mut x = Instance::shared(app.clone()).unwrap();
        let mut y = Instance::shared(app.clone()).unwrap();
        let p = app.release();
        let a = change(p, A);
        let b = change(&a, B);
        let first = x.prepare(a.clone(), Migration::default()).unwrap();
        assert_eq!(y.adopt(&first), Err(Error::Invalid));
        check(&y, p, 0, 0);
        let other = y.prepare(a.clone(), Migration::default()).unwrap();
        let mut preview = y.prepare(a.clone(), Migration::default()).unwrap();
        y.preview(&mut preview).unwrap();
        for _ in 0..2 {
            y.invoke("counter::tick", &[]).unwrap();
        }
        let callback = y.hold(Hold::Callback, "storage::read");
        assert_eq!(y.adopt(preview), Err(Error::Stale));
        assert!(
            matches!(y.adopt(&other),Err(Error::Blocked(ids)) if ids[0].contains("storage::read"))
        );
        drop(callback);
        y.adopt(other).unwrap();
        check(&y, &a, 1, 2);
        x.invoke("counter::tick", &[]).unwrap();
        check(&x, p, 0, 1);
        x.adopt(&first).unwrap();
        check(&x, &a, 1, 1);
        for entry in ["counter::divide", "counter::overflow"] {
            assert!(matches!(x.work(entry, &[]), Err(Error::Fault(_))));
            check(&x, &a, 1, 1);
        }
        x.invoke("counter::tick", &[]).unwrap();
        check(&x, &a, 1, 3);
        let stale = x
            .prepare(change(&a, &B.replace("5", "9")), Migration::default())
            .unwrap();
        x.adopt(x.prepare(b.clone(), Migration::default()).unwrap())
            .unwrap();
        x.invoke("counter::tick", &[]).unwrap();
        check(&x, &b, 2, 8);
        assert_eq!(x.adopt(stale), Err(Error::Stale));
        check(&x, &b, 2, 8);
        x.invoke("counter::tick", &[]).unwrap();
        check(&x, &b, 2, 13);
        x.adopt(x.prepare(p.clone(), Migration::default()).unwrap())
            .unwrap();
        assert_eq!(x.adopt(first), Err(Error::Stale));
        check(&x, p, 3, 13);
    });
}

#[test]
fn queued_then_parked_work_keeps_the_original_version() {
    both("queue", BASE, |app| {
        let mut i = Instance::shared(app.clone()).unwrap();
        let a = change(app.release(), A);
        i.invoke("counter::enqueue", &[]).unwrap();
        let plan = i.prepare(a.clone(), Migration::default()).unwrap();
        assert!(plan.blockers()[0].contains("later"));
        for _ in 0..2 {
            assert!(matches!(i.adopt(&plan), Err(Error::Blocked(_))));
            check(&i, app.release(), 0, 0);
            assert_eq!(i.drain_once().unwrap(), 1);
        }
        i.adopt(plan).unwrap();
        check(&i, &a, 1, 1);
        assert!(i.work("counter::later", &[]).unwrap().is_none());
        assert!(!i.blockers().is_empty());
        i.drain_once().unwrap();
        check(&i, &a, 1, 3);
    });
}

#[test]
fn isolated_state_conversion_and_late_failure() {
    both(
        "state",
        "module store : sim
struct Item { amount:i32 = 7 }
var item:Item = default
var total:i32 = 4
fn tick(){ item.amount += 1; total += 1 }",
        |app| {
            let mut i = Instance::shared(app.clone()).unwrap();
            let a = change(
                app.release(),
                "module extra : sim
use store.*
extend Item { weight:i32 = 9 }
fn rate(){ item.weight += 1 }
fn scale(n:i32)->i32 { 100*n }
fn fail(n:i32)->i32 { 1/(n-4) }",
            );
            let convert =
                |entry| Migration::default().convert("store::total", "store::total", entry);
            let bad = i.prepare(a.clone(), convert("extra::fail")).unwrap();
            assert!(matches!(i.adopt(bad), Err(Error::Failed(_))));
            assert_eq!(i.generation(), 0);
            assert_eq!(i.snapshot().resources["store::total"], 4);
            let next = i.prepare(a.clone(), convert("extra::scale")).unwrap();
            i.invoke("store::tick", &[]).unwrap();
            i.adopt(next).unwrap();
            i.invoke("extra::rate", &[]).unwrap();
            assert_eq!(
                i.snapshot().resources["store::item"],
                json!({"amount":8,"weight":10})
            );
            assert_eq!(i.snapshot().resources["store::total"], 500);
            let remove = i
                .prepare(app.release().clone(), Migration::default())
                .unwrap();
            assert!(matches!(i.adopt(remove), Err(Error::Blocked(_))));
            let undo = i
                .prepare(
                    app.release().clone(),
                    Migration::default().discard_field("store::Item", "weight"),
                )
                .unwrap();
            i.adopt(undo).unwrap();
            assert_eq!(i.snapshot().resources["store::item"], json!({"amount":8}));
            assert_eq!(i.snapshot().resources["store::total"], 500);
        },
    );
}

#[test]
fn trial_replays_external_calls_and_promotion_uses_fresh_online_state() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    both(
        "trial",
        "module calc : sim
extern fn transform(n:i32)->i32
var count:i32=0
fn step(){ count += 1 }
fn send()->i32 { step(); transform(count) }",
        |app| {
            let mut online = Instance::shared(app.clone()).unwrap();
            let called = Arc::new(AtomicUsize::new(0));
            let record = called.clone();
            online.set_extern_handler(Some(Arc::new(move |_, _| {
                record.fetch_add(1, Ordering::Relaxed);
                Some(Ok(faux_runtime::Value::Word(42)))
            })));
            let updated = change(
                app.release(),
                "module newcalc : sim
patch twice on calc.step { around() { next(); calc.count += 1 } }",
            );
            let mut plan = online.prepare(updated, Migration::default()).unwrap();
            online.preview(&mut plan).unwrap();
            let mut refused = online.trial(&plan, None).unwrap();
            assert!(matches!(
                refused.work("calc::send", &[]),
                Err(Error::Unavailable(_))
            ));
            assert!(matches!(
                online.promote(&refused),
                Err(Error::Unavailable(_))
            ));
            let mut sandbox = online
                .trial(
                    &plan,
                    Some(Arc::new(|_, _| Some(Ok(faux_runtime::Value::Word(7))))),
                )
                .unwrap();
            assert_eq!(sandbox.work("calc::send", &[]).unwrap(), Some(json!(7)));
            assert_eq!(sandbox.snapshot().resources["calc::count"], 2);
            assert_eq!(called.load(Ordering::Relaxed), 0);
            online.invoke("calc::step", &[]).unwrap();
            assert_eq!(online.adopt(plan), Err(Error::Stale));
            online.promote(&sandbox).unwrap();
            assert_eq!(online.snapshot().resources["calc::count"], 1);
            assert_eq!(online.invoke("calc::send", &[]).unwrap(), 42);
            assert_eq!(online.snapshot().resources["calc::count"], 3);
            assert_eq!(called.load(Ordering::Relaxed), 1);
        },
    );
}

#[test]
fn old_versions_and_their_last_jit_batches_follow_debug_pins() {
    both("reclaim", BASE, |app| {
        let mut i = Instance::shared(app.clone()).unwrap();
        let next = change(app.release(), A);
        let jit = app.report().profile == Profile::Jit;
        for cycle in 0..12 {
            let plan = i.prepare(next.clone(), Migration::default()).unwrap();
            i.adopt(plan).unwrap();
            let watch = i.watch();
            let pin = i.pin("breakpoint");
            assert_eq!(i.pins(), vec![(cycle * 2 + 1, "breakpoint".to_owned())]);
            i.invoke("counter::tick", &[]).unwrap();
            i.adopt(
                i.prepare(app.release().clone(), Migration::default())
                    .unwrap(),
            )
            .unwrap();
            assert!(watch.alive());
            assert_eq!(watch.live_batches(), usize::from(jit));
            assert_eq!(pin.executable().release().version(), next.version());
            drop(pin);
            assert!(!watch.alive());
            assert_eq!(watch.live_batches(), 0);
            assert!(i.pins().is_empty());
        }
        check(&i, app.release(), 24, 24);
    });
}

#[test]
fn concurrent_preparations_keep_the_original_owner_and_generation() {
    both("prepare", BASE, |app| {
        let mut x = Instance::shared(app.clone()).unwrap();
        let mut y = Instance::shared(app.clone()).unwrap();
        let a = change(app.release(), A);
        let first = x.prepare_async(a.clone(), Default::default()).unwrap();
        let second = x.prepare_async(change(&a, B), Default::default()).unwrap();
        x.invoke("counter::tick", &[]).unwrap();
        let next = first.finish().unwrap();
        assert_eq!(y.adopt(&next), Err(Error::Invalid));
        x.adopt(next).unwrap();
        x.invoke("counter::tick", &[]).unwrap();
        let old = second.finish().unwrap();
        assert_eq!(x.adopt(old), Err(Error::Stale));
        check(&x, &a, 1, 3);
        let extra = change(&a, "module other : sim\nfn score()->i32 { 13 }");
        let third = x.prepare_async(extra, Default::default()).unwrap();
        x.invoke("counter::tick", &[]).unwrap();
        let update = third.finish().unwrap();
        if app.report().profile == Profile::Jit {
            assert!(update.report().reused_jit.contains("extra::stride"));
            assert!(update.report().compiled.contains("other::score"));
            assert!(update.report().bytecode.is_empty());
        } else {
            assert!(!update.report().bytecode.is_empty());
        }
        x.adopt(update).unwrap();
        x.invoke("counter::tick", &[]).unwrap();
        assert_eq!(x.snapshot().resources["counter::count"], 7);
        assert_eq!(x.invoke("other::score", &[]).unwrap(), 13);
    });
}

#[test]
fn asynchronous_edits_preserve_constants_resume_windows_and_old_aot_entries() {
    both("async-windows", BASE, |app| {
        let mut i = Instance::shared(app.clone()).unwrap();
        let changed = app.release().edit(&json!([
            {"revise":"counter::later","body":"{ let n = amount() + 5; yield; count += n }"},
            {"add":"module notice : sim\nstruct Data { code:i32, label:Text }\nfn make(n:i32)->Data { Data { code:n, label:\"读数\" } }"}
        ])).unwrap();
        let pending = i
            .prepare_async(changed.clone(), Default::default())
            .unwrap();
        i.invoke("counter::tick", &[]).unwrap();
        let plan = pending.finish().unwrap();
        let name = "counter::later";
        let report = plan.report();
        assert!(report.aot.contains("counter::amount"));
        match report.profile {
            Profile::Interpreter => assert!(report.bytecode[name] > 0),
            Profile::Jit => assert!(report.compiled.contains(name) && report.bytecode.is_empty()),
        }
        i.adopt(plan).unwrap();
        assert_eq!(
            i.invoke("notice::make", &[json!(9)]).unwrap(),
            json!({"code":9,"label":"读数"})
        );
        assert!(i.work(name, &[]).unwrap().is_none());
        let revert = i
            .prepare_async(app.release().clone(), Default::default())
            .unwrap()
            .finish()
            .unwrap();
        assert!(revert.report().compiled.is_empty() && revert.report().bytecode.is_empty());
        assert!(matches!(i.adopt(&revert), Err(Error::Blocked(_))));
        check(&i, &changed, 1, 1);
        i.drain_once().unwrap();
        check(&i, &changed, 1, 7);
        i.adopt(revert).unwrap();
        check(&i, app.release(), 2, 7);
    });
}

#[test]
fn a_suspended_blocker_names_each_waiting_caller_and_its_active_child() {
    both(
        "suspended-chain",
        "module jobs : sim
var progress:i32 = 0
fn pause(){ yield; yield; progress += 1 }
fn relay(){ pause() }
task request(){ relay() }",
        |app| {
            let mut instance = Instance::shared(app.clone()).unwrap();
            let edited = change(
                app.release(),
                "module slow : sim
patch deeper on jobs.relay { around() { next() } }",
            );
            for release in [app.release(), &edited] {
                if instance.current_release().version() != release.version() {
                    instance
                        .adopt(
                            instance
                                .prepare(release.clone(), Default::default())
                                .unwrap(),
                        )
                        .unwrap();
                }
                assert!(instance.work("jobs::request", &[]).unwrap().is_none());
                for _ in 0..2 {
                    let blockers = instance.blockers();
                    assert_eq!(blockers.len(), 1);
                    let mut path = blockers[0].as_str();
                    for name in ["jobs::request", "jobs::relay", "jobs::pause"] {
                        path = path
                            .split_once(name)
                            .unwrap_or_else(|| panic!("missing {name} in {blockers:?}"))
                            .1;
                    }
                    instance.drain_once().unwrap();
                }
                assert!(instance.blockers().is_empty());
            }
            assert_eq!(instance.snapshot().resources["jobs::progress"], 2);
        },
    );
}

#[test]
fn a_shared_baseline_reuses_live_batches_across_independent_plans() {
    both("shared-code", BASE, |app| {
        let jit = app.report().profile == Profile::Jit;
        let mut x = Instance::shared(app.clone()).unwrap();
        let mut y = Instance::shared(app.clone()).unwrap();
        let a = change(app.release(), A);
        let b = change(&a, B);
        let old = x.prepare(a.clone(), Default::default()).unwrap();
        let first = old.report().compiled.clone();
        assert_eq!(!first.is_empty(), jit);
        x.adopt(old).unwrap();
        let watch = x.watch();
        let pin = x.pin("inspect stride");
        x.adopt(x.prepare(b, Default::default()).unwrap()).unwrap();
        let back = x.prepare(a.clone(), Default::default()).unwrap();
        assert_eq!(back.report().reused_jit, first);
        assert!(back.report().compiled.is_empty());
        drop(back);
        let pending = y.prepare_async(a.clone(), Default::default()).unwrap();
        x.adopt(
            x.prepare(app.release().clone(), Default::default())
                .unwrap(),
        )
        .unwrap();
        drop(pin);
        assert!(!watch.alive());
        assert_eq!(watch.live_batches(), usize::from(jit));
        let adopted = pending.finish().unwrap();
        assert_eq!(adopted.report().reused_jit, first);
        assert_eq!(adopted.report().compile_ns, 0);
        y.adopt(adopted).unwrap();
        y.invoke("counter::tick", &[]).unwrap();
        x.invoke("counter::tick", &[]).unwrap();
        check(&x, app.release(), 3, 1);
        check(&y, &a, 1, 2);
        drop(y);
        assert_eq!(watch.live_batches(), 0);
        assert_eq!(
            x.prepare(a, Default::default()).unwrap().report().compiled,
            first
        );
    });
}

#[test]
fn parallel_batches_with_the_same_local_ordinal_can_be_linked_together() {
    both("parallel-link", BASE, |app| {
        let mut i = Instance::shared(app.clone()).unwrap();
        let left = "module left : sim\nfn score(n:i32)->i32 { n + 2 }";
        let right = "module right : sim\nfn score(n:i32)->i32 { n * 3 }";
        let a = i
            .prepare_async(change(app.release(), left), Default::default())
            .unwrap();
        let b = i
            .prepare_async(change(app.release(), right), Default::default())
            .unwrap();
        let plans = (a.finish().unwrap(), b.finish().unwrap());
        let both = change(&change(app.release(), left), right);
        let combined = i.prepare(both, Default::default()).unwrap();
        if app.report().profile == Profile::Jit {
            assert_eq!(
                combined.report().reused_jit,
                ["left::score".into(), "right::score".into()].into()
            );
            assert_eq!(combined.report().compile_ns, 0);
        }
        drop(plans);
        i.adopt(combined).unwrap();
        assert_eq!(i.invoke("left::score", &[json!(7)]).unwrap(), 9);
        assert_eq!(i.invoke("right::score", &[json!(7)]).unwrap(), 21);
    });
}

#[test]
fn a_pending_background_build_keeps_reusable_batches_without_owning_the_old_program() {
    both("reclaim-pending", BASE, |app| {
        let mut online = Instance::shared(app.clone()).unwrap();
        let changed = change(app.release(), A);
        online
            .adopt(
                online
                    .prepare(changed.clone(), Migration::default())
                    .unwrap(),
            )
            .unwrap();
        let old = online.watch();
        let batches = old.live_batches();
        assert_eq!(batches > 0, app.report().profile == Profile::Jit);
        let request = online
            .prepare_async(
                change(&changed, "module api : sim\nfn value()->i32 { 23 }"),
                Migration::default(),
            )
            .unwrap();
        online
            .adopt(
                online
                    .prepare(app.release().clone(), Migration::default())
                    .unwrap(),
            )
            .unwrap();
        assert!(!old.alive(), "未领取的准备结果仍保留整个旧程序");
        assert_eq!(old.live_batches(), batches);
        let stale = request.finish().unwrap();
        if app.report().profile == Profile::Jit {
            assert!(stale.report().reused_jit.contains("extra::stride"));
        }
        assert_eq!(online.adopt(stale), Err(Error::Stale));
        assert_eq!(old.live_batches(), 0);
        check(&online, app.release(), 2, 0);
    });
}
