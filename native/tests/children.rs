use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{
    evolution::{self, Error, Revision},
    release::Release,
};
use serde_json::{Value, json};
use std::{
    rc::Rc,
    time::{Duration, Instant},
};

fn release() -> Release {
    let extra = r#"
fn fail(n:i32)->i32 { total += 100; submit(); 1 / n }
fn lose(id:i64,n:i32)->i32 { poll_child(id); 1 / n }
fn abort_cancel(id:i64,n:i32)->i32 { cancel_child(id); 1 / n }
fn wait() { yield }
struct Callback { f:escaping fn(i32)->i32 }
fn make(n:i32)->Callback { Callback { f:fn(x:i32) { x + n } } }
fn consume(callbacks:[Callback]) -> i32 { 7 }
fn revise_only() {
    update = request_adoption(patch_integer("policy::new_weight", "batches::weight", "$entry", "add", 4))
}
fn update_one() { submit(); revise_only() }
"#;
    Release::compile(&faux::library::complete(vec![SourceFile {
        path: "tasks.fx".into(),
        is_mod: false,
        text: format!(
            "{}\n{extra}",
            include_str!("../../examples/evolving/tasks.fx")
        ),
    }]))
    .unwrap()
}

enum Runner {
    Reference(evolution::Instance<'static>),
    Native(Instance),
}

fn runners(base: &Release, cache: &std::path::Path) -> Vec<Runner> {
    let mut runners = vec![Runner::Reference(
        evolution::Instance::new(&Revision::from_release(base).unwrap()).unwrap(),
    )];
    for profile in [Profile::Interpreter, Profile::Jit] {
        let app =
            Executable::build_program(base.clone(), Default::default(), cache, profile).unwrap();
        assert!(app.report().compiled.is_empty() && app.report().bytecode.is_empty());
        runners.push(Runner::Native(Instance::new(app).unwrap()));
    }
    runners
}

impl Runner {
    fn work(&mut self, entry: &str) -> Option<Value> {
        match self {
            Self::Reference(i) => i.work(entry, &[]).unwrap(),
            Self::Native(i) => i.work(entry, &[]).unwrap(),
        }
    }
    fn advance(&mut self) -> Result<(), Error> {
        match self {
            Self::Reference(i) => i.drain_once(),
            Self::Native(i) => i.advance().map(drop),
        }
    }

    fn invoke(&mut self, entry: &str, args: &[Value]) -> Result<Value, Error> {
        let name = format!("batches::{entry}");
        match self {
            Self::Reference(i) => i.invoke(&name, args),
            Self::Native(i) => i.work(&name, args).map(Option::unwrap),
        }
    }
    fn step(&mut self) {
        match self {
            Self::Reference(i) => i.drain_once().unwrap(),
            Self::Native(i) => assert_eq!(i.drain_once().unwrap(), 1),
        }
    }
    fn blocking(&self) -> Vec<String> {
        match self {
            Self::Reference(i) => i.blockers(),
            Self::Native(i) => i.blockers(),
        }
    }
}

#[test]
fn child_trees_commit_independently_and_hold_the_callers_version_until_completion() {
    let cache = std::env::temp_dir().join(format!("faux-tasks-{}", std::process::id()));
    let base = release();
    for mut r in runners(&base, &cache) {
        assert_eq!(r.invoke("revise", &[]).unwrap(), json!({"Ok":1}));
        assert_eq!(r.invoke("status", &[]).unwrap(), "Pending");
        assert!(
            r.blocking()
                .iter()
                .any(|s| s.contains("batches::submit #1"))
        );
        if let Runner::Native(i) = &r {
            assert!(matches!(i.checkpoint(), Err(Error::Blocked(_))));
        }
        r.step();
        assert!(
            r.blocking()
                .iter()
                .any(|s| s.contains("batches::add #2") && s.contains("submit #1"))
        );
        assert_eq!(
            r.invoke("result", &[json!(1)]).unwrap(),
            json!({"Pending":1})
        );
        assert_eq!(r.invoke("status", &[]).unwrap(), "Pending");
        r.step();
        assert!(r.blocking().is_empty());
        assert_eq!(r.invoke("value", &[]).unwrap(), 3);
        assert_eq!(r.invoke("status", &[]).unwrap(), "Adopted");
        if let Runner::Native(i) = &mut r {
            let data = serde_json::to_vec(&i.checkpoint().unwrap()).unwrap();
            *i = Instance::restore(
                i.executable().clone(),
                serde_json::from_slice(&data).unwrap(),
            )
            .unwrap();
        }
        assert_eq!(
            r.invoke("result", &[json!(1)]).unwrap(),
            json!({"Done":"{\"Ok\":2}"})
        );
        assert!(matches!(
            r.invoke("lose", &[json!(2), json!(0)]),
            Err(Error::Fault(_))
        ));
        assert_eq!(
            r.invoke("result", &[json!(2)]).unwrap(),
            json!({"Done":"3"})
        );
        assert_eq!(
            r.invoke("result", &[json!(2)]).unwrap(),
            json!({"Unknown":2})
        );
        assert_eq!(r.invoke("submit", &[]).unwrap(), json!({"Ok":3}));
        assert!(matches!(
            r.invoke("abort_cancel", &[json!(3), json!(0)]),
            Err(Error::Fault(_))
        ));
        r.step();
        assert_eq!(
            r.invoke("result", &[json!(3)]).unwrap(),
            json!({"Done":"10"})
        );
        assert_eq!(r.invoke("start_batch", &[]).unwrap(), json!({"Ok":4}));
        r.step();
        assert_eq!(r.invoke("cancel", &[json!(4)]).unwrap(), true);
        assert_eq!(r.invoke("cancel", &[json!(4)]).unwrap(), false);
        r.step();
        for id in [4, 5] {
            assert_eq!(
                r.invoke("result", &[json!(id)]).unwrap(),
                json!({"Cancelled":id})
            );
        }
        assert_eq!(r.invoke("value", &[]).unwrap(), 10);
        assert!(matches!(
            r.invoke("fail", &[json!(0)]),
            Err(Error::Fault(_))
        ));
        assert!(r.blocking().is_empty());
        assert_eq!(
            r.invoke("result", &[json!(6)]).unwrap(),
            json!({"Unknown":6})
        );
        for (target, args) in [
            ("add", "[false]"),
            ("wait", "[]"),
            ("make", "[4]"),
            ("consume", "[[]]"),
            ("absent", "[]"),
            ("add", "bad"),
        ] {
            let result = r
                .invoke(
                    "launch",
                    &[json!(format!("batches::{target}")), json!(args)],
                )
                .unwrap();
            assert!(result["Error"].is_string(), "{result}");
        }
        assert_eq!(
            r.invoke("launch", &[json!("batches::fail"), json!("[0]")])
                .unwrap(),
            json!({"Ok":7})
        );
        r.step();
        let error = r.invoke("result", &[json!(7)]).unwrap();
        assert!(
            error["Failed"].as_str().unwrap().contains("DivideZero"),
            "{error}"
        );
        assert!(r.blocking().is_empty());
        assert_eq!(r.invoke("value", &[]).unwrap(), 10);
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn cancellation_from_a_host_parent_and_draining_use_the_same_task_tree() {
    let cache = std::env::temp_dir().join(format!("faux-tasks-host-{}", std::process::id()));
    let base = release();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe = Rc::new(
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap(),
        );
        let mut i = Instance::shared(exe).unwrap();
        let parent = i.begin("input").unwrap();
        assert_eq!(
            i.resume(&parent, "batches::submit", &[]).unwrap(),
            json!({"Ok":1})
        );
        parent.cancel();
        drop(parent);
        let plan = i.prepare(base.clone(), Default::default()).unwrap();
        assert!(matches!(i.adopt(&plan), Err(Error::Blocked(_))));
        i.drain_and_adopt(&plan, Instant::now() + Duration::from_secs(5), |_| Ok(()))
            .unwrap();
        assert_eq!(
            i.invoke("batches::result", &[json!(1)]).unwrap(),
            json!({"Cancelled":1})
        );
        assert_eq!(i.invoke("batches::value", &[]).unwrap(), 0);
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn synchronous_admission_rejects_before_any_writes_and_async_admission_resumes() {
    let cache = std::env::temp_dir().join(format!("faux-tasks-wait-{}", std::process::id()));
    let base = release()
        .edit(&json!([{"add":"module async : sim
use batches.*
fn run() { revise(); wait(); add(1) }
task entry() { run() }"}]))
        .unwrap();
    for mut r in runners(&base, &cache) {
        let reason = match &mut r {
            Runner::Reference(i) => i.invoke("async::run", &[]).unwrap_err().to_string(),
            Runner::Native(i) => i.invoke("async::run", &[]).unwrap_err(),
        };
        assert!(
            reason.contains("batches::wait") && reason.contains("async::run"),
            "{reason}"
        );
        assert!(r.blocking().is_empty());
        assert_eq!(r.invoke("status", &[]).unwrap(), "Unknown");
        assert!(r.work("async::entry").is_none());
        for _ in 0..3 {
            assert_eq!(r.invoke("status", &[]).unwrap(), "Pending");
            r.step();
        }
        assert!(r.blocking().is_empty());
        assert_eq!(r.invoke("status", &[]).unwrap(), "Adopted");
        assert_eq!(r.invoke("value", &[]).unwrap(), 4);
        assert_eq!(r.invoke("add", &[json!(1)]).unwrap(), 9);
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn self_update_waits_for_its_own_tree_and_attempts_publication_only_once() {
    let cache = std::env::temp_dir().join(format!("faux-task-groups-{}", std::process::id()));
    let base = release();
    for mut r in runners(&base, &cache) {
        r.invoke("submit", &[]).unwrap();
        r.invoke("revise_only", &[]).unwrap();
        assert_eq!(r.invoke("status", &[]).unwrap(), "Blocked");
        r.step();
        assert_eq!(r.invoke("status", &[]).unwrap(), "Blocked");
        r.invoke("update_one", &[]).unwrap();
        r.invoke("submit", &[]).unwrap();
        assert_eq!(r.invoke("status", &[]).unwrap(), "Pending");
        r.step();
        assert_eq!(r.invoke("status", &[]).unwrap(), "Blocked");
        r.step();
        assert_eq!(r.invoke("status", &[]).unwrap(), "Blocked");
        assert_eq!(r.invoke("value", &[]).unwrap(), 9);
        r.invoke("revise_only", &[]).unwrap();
        assert_eq!(r.invoke("status", &[]).unwrap(), "Adopted");
        assert_eq!(r.invoke("add", &[json!(1)]).unwrap(), 14);
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn independent_suspensions_keep_each_request_on_its_own_continuation() {
    let cache = std::env::temp_dir().join(format!("faux-await-groups-{}", std::process::id()));
    let base = release()
        .edit(&json!([{"add":"module waits : sim
use batches.*
task long() { yield; yield; yield }
task short() { revise_only(); yield; add(1) }
task nested() { revise_only(); yield; submit() }
fn both() { start long(); start short() }"}]))
        .unwrap();
    for mut r in runners(&base, &cache) {
        assert!(r.work("waits::both").is_some());
        for status in ["Pending", "Blocked", "Blocked", "Blocked"] {
            r.advance().unwrap();
            assert_eq!(r.invoke("status", &[]).unwrap(), status);
        }
        assert!(r.blocking().is_empty());
        assert_eq!(r.invoke("value", &[]).unwrap(), 1);
        assert!(r.work("waits::nested").is_none());
        r.step();
        assert_eq!(r.invoke("status", &[]).unwrap(), "Pending");
        r.step();
        assert_eq!(r.invoke("status", &[]).unwrap(), "Adopted");
        assert_eq!(r.invoke("value", &[]).unwrap(), 4);
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn a_fault_in_another_resumption_discards_the_whole_steps_progress() {
    let cache = std::env::temp_dir().join(format!("faux-retry-await-{}", std::process::id()));
    let base = release()
        .edit(&json!([{"add":"module messages : sim
use batches.*
var divisor:i32 = 0
task request() { revise_only(); yield; add(2); submit() }
task error() { yield; add(6 / divisor) }
fn start_both() { start request(); start error() }
fn recover() { divisor = 2 }"}]))
        .unwrap();
    for mut r in runners(&base, &cache) {
        r.work("messages::start_both");
        r.advance().unwrap();
        for _ in 0..2 {
            assert!(matches!(r.advance(), Err(Error::Fault(_))));
            assert_eq!(r.invoke("status", &[]).unwrap(), "Pending");
            assert_eq!(r.invoke("value", &[]).unwrap(), 0);
            assert!(!r.blocking().iter().any(|s| s.contains("batches::add")));
        }
        r.work("messages::recover");
        r.advance().unwrap();
        assert_eq!(r.invoke("status", &[]).unwrap(), "Pending");
        assert_eq!(r.invoke("value", &[]).unwrap(), 5);
        r.step();
        assert_eq!(r.invoke("status", &[]).unwrap(), "Adopted");
        assert_eq!(r.invoke("value", &[]).unwrap(), 8);
        assert!(r.blocking().is_empty());
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn a_request_from_a_host_scope_waits_for_its_final_continuation() {
    let cache = std::env::temp_dir().join(format!("faux-host-scope-{}", std::process::id()));
    macro_rules! exercise {
        ($instance:expr) => {{
            let i = &mut *$instance;
            let root = i.begin("host batch").unwrap();
            let sibling = root.child("pending input").unwrap();
            let callback = sibling.continuation("batches::add").unwrap();
            i.resume(&root, "batches::revise_only", &[]).unwrap();
            assert_eq!(i.invoke("batches::status", &[]).unwrap(), "Pending");
            drop(root);
            let first = callback.resume(i, &[json!(2)]).unwrap();
            assert_eq!(first, 2);
            assert_eq!(i.invoke("batches::status", &[]).unwrap(), "Pending");
            drop(sibling);
            assert_eq!(i.invoke("batches::add", &[json!(2)]).unwrap(), 8);
            assert_eq!(i.invoke("batches::status", &[]).unwrap(), "Adopted");
            assert_eq!(i.generation(), 1);
        }};
    }
    for r in &mut runners(&release(), &cache) {
        match r {
            Runner::Reference(i) => exercise!(i),
            Runner::Native(i) => exercise!(i),
        }
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn delayed_host_requests_do_not_survive_a_new_generation_of_the_same_release() {
    let cache = std::env::temp_dir().join(format!("faux-work-aba-{}", std::process::id()));
    let base = release();
    let revision = Revision::from_release(&base).unwrap();
    let extended = base
        .edit(&json!([{"add":"module separate : sim\nfn answer()->i32 { 42 }"}]))
        .unwrap();
    let extra = revision.derive_release(&extended).unwrap();
    macro_rules! request {
        ($instance:expr) => {{
            let i = &mut *$instance;
            let work = i.begin("user session").unwrap();
            i.resume(&work, "batches::revise_only", &[]).unwrap();
            assert_eq!(i.invoke("batches::status", &[]).unwrap(), "Pending");
            std::thread::spawn(move || drop(work)).join().unwrap();
        }};
    }
    for mut r in runners(&base, &cache) {
        match &mut r {
            Runner::Reference(i) => {
                let plan = i.prepare(&extra).unwrap();
                request!(i);
                i.adopt(&plan).unwrap();
                let back = i.prepare_rollback(&revision, Default::default()).unwrap();
                i.adopt(&back).unwrap();
                assert_eq!(i.generation(), 2);
            }
            Runner::Native(i) => {
                let plan = i.prepare(extended.clone(), Default::default()).unwrap();
                request!(i);
                i.adopt(&plan).unwrap();
                let back = i.prepare(base.clone(), Default::default()).unwrap();
                i.adopt(back).unwrap();
                assert_eq!(i.generation(), 2);
            }
        }
        assert_eq!(r.invoke("status", &[]).unwrap(), "Stale");
        assert_eq!(r.invoke("add", &[json!(5)]).unwrap(), 5);
    }
    std::fs::remove_dir_all(cache).unwrap();
}
