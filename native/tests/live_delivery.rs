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
        path: "base.fx".into(),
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
