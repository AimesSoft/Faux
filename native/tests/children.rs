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
fn abort_forget(id:i64,n:i32)->i32 { forget_child(id); 1 / n }
fn twice(id:i64)->bool { forget_child(id) and not forget_child(id) }
fn parent()->bool {
    match start_child("batches::fail","[0]") {
        Child.Ok(id) => forget_child(id),
        Child.Error(_) => false
    }
}
fn wait() { yield }
enum Grade { Base, Plus }
fn grade(g:Grade)->i32 { 2 }
struct Callback { f:escaping fn(i32)->i32 }
fn make(n:i32)->Callback { Callback { f:fn(x:i32) { x + n } } }
fn consume(callbacks:[Callback]) -> i32 { 7 }
fn revise_only() {
    update = request_adoption(patch_integer("policy::new_weight", "batches::weight", "$entry", "add", 4))
}
fn update_one() { submit(); revise_only() }
fn discard() { forget_result(update) }
fn abort_discard(n:i32)->i32 { discard(); 1 / n }
fn submit_unobserved() { revise(); discard() }
fn submit_observed() { forget_result(update + 1); revise_only() }
"#;
    Release::compile(&faux::library::complete(vec![SourceFile {
        path: "tasks.fox".into(),
        is_mod: false,
        text: format!(
            "{}\n{extra}",
            include_str!("../../examples/evolving/tasks.fox")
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
fn discarding_a_ticket_releases_its_future_result_without_cancelling_adoption() {
    let cache = std::env::temp_dir().join(format!("faux-discard-{}", std::process::id()));
    let base = release();
    for mut r in runners(&base, &cache) {
        r.invoke("revise", &[]).unwrap();
        assert!(matches!(r.invoke("abort_discard", &[json!(0)]), Err(Error::Fault(_))));
        assert_eq!(r.invoke("status", &[]).unwrap(), "Pending");
        r.step();
        r.invoke("discard", &[]).unwrap();
        assert_eq!(r.invoke("status", &[]).unwrap(), "Unknown");
        assert_eq!(r.invoke("weight", &[json!(1)]).unwrap(), 1);
        r.step();
        assert_eq!(r.invoke("status", &[]).unwrap(), "Unknown");
        assert_eq!(r.invoke("add", &[json!(1)]).unwrap(), 8);
        if let Runner::Native(i) = &mut r {
            *i = Instance::restore(i.executable().clone(), i.checkpoint().unwrap()).unwrap();
            assert_eq!(r.invoke("status", &[]).unwrap(), "Unknown");
        }
    }
    for mut r in runners(&base, &cache) {
        r.invoke("submit_unobserved", &[]).unwrap();
        assert_eq!(r.invoke("status", &[]).unwrap(), "Unknown");
        r.step();
        r.step();
        assert_eq!(r.invoke("status", &[]).unwrap(), "Unknown");
        assert_eq!(r.invoke("add", &[json!(1)]).unwrap(), 8);
        // 释放尚未签发的编号不得影响下一份申请。
        r.invoke("submit_observed", &[]).unwrap();
        assert_eq!(r.invoke("status", &[]).unwrap(), "Conflict");
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn releasing_child_results_keeps_the_work_and_propagates_failures() {
    let cache = std::env::temp_dir().join(format!("faux-task-release-{}", std::process::id()));
    for mut r in runners(&release(), &cache) {
        assert_eq!(r.invoke("forget", &[json!(1)]).unwrap(), false);
        assert_eq!(r.invoke("revise", &[]).unwrap(), json!({"Ok":1}));
        r.step();
        // 父项已返回，仍等子孙。故障撤销放弃，随后释放两项都不能提前换版。
        for id in [1, 2] {
            assert!(matches!(
                r.invoke("abort_forget", &[json!(id), json!(0)]),
                Err(Error::Fault(_))
            ));
            assert_eq!(
                r.invoke("result", &[json!(id)]).unwrap(),
                json!({"Pending":id})
            );
            assert_eq!(r.invoke("twice", &[json!(id)]).unwrap(), true);
            assert_eq!(
                r.invoke("result", &[json!(id)]).unwrap(),
                json!({"Unknown":id})
            );
        }
        assert_eq!(r.invoke("status", &[]).unwrap(), "Pending");
        r.step();
        assert_eq!(r.invoke("status", &[]).unwrap(), "Adopted");
        assert_eq!(r.invoke("value", &[]).unwrap(), 3);

        // 忽略后代返回值不能吞掉应传播给父项的故障。
        let args = [json!("batches::parent"), json!("[]")];
        assert_eq!(r.invoke("launch", &args).unwrap(), json!({"Ok":3}));
        r.step();
        r.step();
        let fault = r.invoke("result", &[json!(3)]).unwrap();
        assert!(
            fault["Failed"].as_str().unwrap().contains("DivideZero"),
            "{fault}"
        );
        assert_eq!(
            r.invoke("result", &[json!(4)]).unwrap(),
            json!({"Unknown":4})
        );

        // 放弃结果并不取消，仍可以通过原编号取消旧工作。
        assert_eq!(r.invoke("submit_slow", &[]).unwrap(), json!({"Ok":6}));
        r.step();
        assert_eq!(r.invoke("forget", &[json!(6)]).unwrap(), true);
        assert_eq!(r.invoke("cancel", &[json!(6)]).unwrap(), true);
        r.step();
        assert_eq!(r.invoke("value", &[]).unwrap(), 8);
        assert_eq!(r.invoke("submit", &[]).unwrap(), json!({"Ok":7}));
        r.step();
        assert!(matches!(
            r.invoke("abort_forget", &[json!(7), json!(0)]),
            Err(Error::Fault(_))
        ));
        assert_eq!(r.invoke("forget", &[json!(7)]).unwrap(), true);
        for _ in 0..128 {
            assert_eq!(r.invoke("submit_untracked_result", &[]).unwrap(), true);
            r.step();
        }
        assert!(r.blocking().is_empty());
        assert_eq!(r.invoke("value", &[]).unwrap(), 15 + 128 * 7);
        if let Runner::Native(i) = &mut r {
            let checkpoint = i.checkpoint().unwrap();
            let tasks = &serde_json::to_value(&checkpoint).unwrap()["tasks"];
            assert_eq!(tasks, &json!({"last":135,"results":{}}));
            *i = Instance::restore(i.executable().clone(), checkpoint).unwrap();
        }
        for id in [1, 2, 6, 7, 135] {
            assert_eq!(
                r.invoke("result", &[json!(id)]).unwrap(),
                json!({"Unknown":id})
            );
        }
        assert_eq!(r.invoke("submit", &[]).unwrap(), json!({"Ok":136}));
        r.step();
        assert_eq!(
            r.invoke("result", &[json!(136)]).unwrap(),
            json!({"Done":"918"})
        );
        assert_eq!(r.invoke("forget", &[json!(136)]).unwrap(), false);
    }
    std::fs::remove_dir_all(cache).unwrap();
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
            ("wait", "[0]"),
            ("grade", r#"[{"$tag":2}]"#),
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

#[test]
fn suspended_values_survive_next_and_each_child_has_a_separate_resumption() {
    let cache = std::env::temp_dir().join(format!("faux-task-layers-{}", std::process::id()));
    let base = release();
    let edited = base
        .edit(&json!([{"add":"module adjustment : sim
patch delta on batches.paused { around(n) { next(n+1) + 7 } }"}]))
        .unwrap();
    // 参考执行、改后全量 AOT、原始 AOT 加两种增量。两个孩子同时持有局部变量。
    let mut all = runners(&edited, &cache);
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap();
        let changed = exe.prepare(edited.clone()).unwrap();
        let report = changed.report();
        assert!(report.aot.contains("batches::relay"));
        assert_eq!(report.bytecode.is_empty(), profile == Profile::Jit);
        assert_eq!(report.compiled.is_empty(), profile == Profile::Interpreter);
        all.push(Runner::Native(Instance::new(changed).unwrap()));
    }
    for (mode, mut r) in all.into_iter().enumerate() {
        for id in 1..=2 {
            assert_eq!(r.invoke("submit_slow", &[]).unwrap(), json!({"Ok":id}));
        }
        faux_vm::count::start();
        r.step();
        r.step();
        let counts = faux_vm::count::take();
        if faux_vm::count::ENABLED && mode != 0 {
            assert_eq!(counts.ops > 0, mode == 3, "{counts:?}");
            assert!(counts.native_calls > 0);
            if mode == 3 {
                assert!(counts.native_to_vm > 0, "{counts:?}");
            }
            if mode == 4 {
                assert!(counts.aot_to_jit > 0, "{counts:?}");
            }
        }
        assert_eq!(r.invoke("value", &[]).unwrap(), 2);
        let blockers = r.blocking();
        for id in [1, 2] {
            assert!(
                blockers
                    .iter()
                    .any(|s| s.contains(&format!("子任务 {id}："))
                        && s.contains("batches::relay")
                        && s.contains("batches::paused")),
                "{blockers:?}"
            );
        }
        if let Runner::Native(instance) = &mut r {
            let plan = instance.prepare(base.clone(), Default::default()).unwrap();
            assert!(matches!(instance.adopt(plan), Err(Error::Blocked(_))));
            assert!(matches!(instance.checkpoint(), Err(Error::Blocked(_))));
        }
        assert!(matches!(
            r.invoke("abort_cancel", &[json!(1), json!(0)]),
            Err(Error::Fault(_))
        ));
        assert_eq!(r.invoke("cancel", &[json!(2)]).unwrap(), true);
        r.step();
        r.step();
        assert_eq!(
            r.invoke("result", &[json!(1)]).unwrap(),
            json!({"Pending":1})
        );
        assert_eq!(
            r.invoke("result", &[json!(2)]).unwrap(),
            json!({"Cancelled":2})
        );
        assert_eq!(r.invoke("value", &[]).unwrap(), 2);
        r.step();
        assert_eq!(r.invoke("value", &[]).unwrap(), 8);
        assert_eq!(
            r.invoke("result", &[json!(1)]).unwrap(),
            json!({"Done":"25"})
        );
        assert!(r.blocking().is_empty());
        if let Runner::Native(instance) = &mut r {
            instance.checkpoint().unwrap();
            let plan = instance.prepare(base.clone(), Default::default()).unwrap();
            instance.adopt(plan).unwrap();
            assert_eq!(instance.invoke("batches::value", &[]).unwrap(), 8);
        }
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn adoption_from_either_segment_waits_for_the_entire_work_tree() {
    let cache = std::env::temp_dir().join(format!("faux-resume-groups-{}", std::process::id()));
    let base = release()
        .edit(&json!([{"add":r#"module scopes : sim
use batches.*
task later() { submit_slow(); yield; revise_only() }
task requester() { revise_only(); yield; add(2) }
task wait_for_me() { launch("scopes::requester", "[]"); yield; yield; add(3) }
"#}]))
        .unwrap();
    for mut r in runners(&base, &cache) {
        // 根的第二段申请时，第一段启动的子项仍在运行。
        assert!(r.work("scopes::later").is_none());
        for (total, status) in [
            (1, "Unknown"),
            (1, "Pending"),
            (1, "Pending"),
            (6, "Adopted"),
        ] {
            r.step();
            assert_eq!(r.invoke("value", &[]).unwrap(), total);
            assert_eq!(r.invoke("status", &[]).unwrap(), status);
        }
        assert_eq!(
            r.invoke("result", &[json!(1)]).unwrap(),
            json!({"Done":"16"})
        );
        assert_eq!(r.invoke("add", &[json!(1)]).unwrap(), 11);
        assert!(r.blocking().is_empty());
    }
    for mut r in runners(&base, &cache) {
        // 反向顺序，子项先申请并返回。父项仍挂起，自更新不能提前得到 Blocked。
        assert!(r.work("scopes::wait_for_me").is_none());
        for (total, status) in [
            (0, "Pending"),
            (0, "Pending"),
            (2, "Pending"),
            (5, "Adopted"),
        ] {
            r.step();
            assert_eq!(r.invoke("value", &[]).unwrap(), total);
            assert_eq!(r.invoke("status", &[]).unwrap(), status);
        }
        assert_eq!(r.invoke("add", &[json!(1)]).unwrap(), 10);
        assert!(r.blocking().is_empty());
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn a_child_fault_on_resume_rolls_back_just_that_segment_and_survives_parent_return() {
    let cache = std::env::temp_dir().join(format!("faux-resume-failure-{}", std::process::id()));
    let base = release()
        .edit(&json!([{"add":r#"module nested : sim
use batches.*
fn delayed_fault(n:i32) -> i32 {
    add(1)
    yield
    revise_only()
    submit()
    add(100) / n
}
task parent() {
    launch("nested::delayed_fault", "[0]")
    yield
    yield
    add(2)
}
"#}]))
        .unwrap();
    for mut r in runners(&base, &cache) {
        assert_eq!(
            r.invoke("launch", &[json!("nested::parent"), json!("[]")])
                .unwrap(),
            json!({"Ok":1})
        );
        for total in [0, 1, 1, 1] {
            r.step();
            assert_eq!(r.invoke("value", &[]).unwrap(), total);
            assert_eq!(
                r.invoke("result", &[json!(1)]).unwrap(),
                json!({"Pending":1})
            );
        }
        let fault = r.invoke("result", &[json!(2)]).unwrap();
        assert!(
            fault["Failed"].as_str().unwrap().contains("DivideZero"),
            "{fault}"
        );
        assert_eq!(r.invoke("status", &[]).unwrap(), "Unknown");
        assert_eq!(
            r.invoke("result", &[json!(3)]).unwrap(),
            json!({"Unknown":3})
        );
        r.step();
        assert_eq!(r.invoke("result", &[json!(1)]).unwrap(), fault);
        assert!(r.blocking().is_empty());
        assert_eq!(r.invoke("value", &[]).unwrap(), 3);
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn cancellation_runs_registered_cleanup_on_the_old_version_before_adoption() {
    let cache = std::env::temp_dir().join(format!("faux-task-cleanup-{}", std::process::id()));
    let base = release();
    let edited = base
        .edit(&json!([{"add": r#"module cleanup : sim
use batches.*
use std.tasks.*
fn note(n:i32) { total=total*10+weight(n) }
fn release(n:i32) { note(n); revise_only() }
fn fail(n:i32)->i32 { note(7); 1/n }
fn register()->bool { on_cancel("cleanup::note","[9]") }
fn suspend() { yield }
fn invalid()->bool {
    on_cancel("cleanup::note","[true]") or
    on_cancel("cleanup::suspend","[]") or
    on_cancel("batches::make","[1]") or
    on_cancel("unknown","[]")
}
task child() {
    if invalid() { note(9) }
    if not on_cancel("cleanup::release","[2]") { note(8) }
    if not on_cancel("cleanup::note","[1]") { note(8) }
    yield
    note(6)
}
task parent() {
    on_cancel("cleanup::note","[3]")
    start_child("cleanup::child","[]")
}
task broken() {
    on_cancel("cleanup::note","[4]")
    on_cancel("cleanup::fail","[0]")
    yield
}
task normal() { register(); note(5) }
task family() {
    on_cancel("cleanup::note","[0]")
    start_child("cleanup::broken","[]")
}
task failed_registration() {
    register()
    fail(0)
}
"#}]))
        .unwrap();
    let mut runs = runners(&edited, &cache);
    for profile in [Profile::Interpreter, Profile::Jit] {
        let app =
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap();
        runs.push(Runner::Native(
            Instance::new(app.prepare(edited.clone()).unwrap()).unwrap(),
        ));
    }
    for mut r in runs {
        assert_eq!(r.work("cleanup::register"), Some(json!(false)));
        assert_eq!(
            r.invoke("launch", &[json!("cleanup::parent"), json!("[]")])
                .unwrap(),
            json!({"Ok":1})
        );
        r.step();
        r.step();
        assert_eq!(r.invoke("value", &[]).unwrap(), 0);
        assert_eq!(r.invoke("cancel", &[json!(1)]).unwrap(), true);
        for (total, status, entry) in [
            (0, "Unknown", "note"),
            (1, "Unknown", "release"),
            (12, "Pending", "note"),
        ] {
            r.step();
            assert_eq!(r.invoke("value", &[]).unwrap(), total);
            assert_eq!(
                r.invoke("result", &[json!(1)]).unwrap(),
                json!({"Pending":1})
            );
            assert_eq!(r.invoke("status", &[]).unwrap(), status);
            let chain = r.blocking();
            assert!(
                chain
                    .iter()
                    .any(|x| x.contains(&format!("取消清理 cleanup::{entry}"))),
                "{chain:?}"
            );
            assert_eq!(r.invoke("cancel", &[json!(1)]).unwrap(), false);
        }
        r.step();
        assert_eq!(r.invoke("value", &[]).unwrap(), 123);
        assert_eq!(r.invoke("status", &[]).unwrap(), "Adopted");
        assert_eq!(r.invoke("weight", &[json!(3)]).unwrap(), 7);
        assert!(r.blocking().is_empty());
        for id in [1, 2] {
            assert_eq!(
                r.invoke("result", &[json!(id)]).unwrap(),
                json!({"Cancelled":id})
            );
        }
        assert_eq!(
            r.invoke("launch", &[json!("cleanup::broken"), json!("[]")])
                .unwrap(),
            json!({"Ok":3})
        );
        r.step();
        assert_eq!(r.invoke("cancel", &[json!(3)]).unwrap(), true);
        for _ in 0..3 {
            r.step();
        }
        let failed = r.invoke("result", &[json!(3)]).unwrap();
        assert!(
            failed["Failed"].as_str().unwrap().contains("DivideZero"),
            "{failed}"
        );
        assert_eq!(r.invoke("value", &[]).unwrap(), 1238);
        assert_eq!(
            r.invoke("launch", &[json!("cleanup::normal"), json!("[]")])
                .unwrap(),
            json!({"Ok":4})
        );
        r.step();
        assert!(r.blocking().is_empty());
        assert_eq!(r.invoke("value", &[]).unwrap(), 12389);
        // 父项已返回，等待被取消的子项。子项清理失败仍需清理父项并上报首个故障。
        assert_eq!(
            r.invoke("launch", &[json!("cleanup::family"), json!("[]")])
                .unwrap(),
            json!({"Ok":5})
        );
        r.step();
        r.step();
        assert_eq!(r.invoke("cancel", &[json!(5)]).unwrap(), true);
        for _ in 0..4 {
            r.step();
        }
        for id in [5, 6] {
            let error = r.invoke("result", &[json!(id)]).unwrap();
            assert!(
                error["Failed"].as_str().unwrap().contains("DivideZero"),
                "{error}"
            );
        }
        assert_eq!(r.invoke("value", &[]).unwrap(), 1238984);
        assert!(r.blocking().is_empty());
        assert_eq!(
            r.invoke(
                "launch",
                &[json!("cleanup::failed_registration"), json!("[]")]
            )
            .unwrap(),
            json!({"Ok":7})
        );
        r.step();
        assert!(r.invoke("result", &[json!(7)]).unwrap()["Failed"].is_string());
        assert!(r.blocking().is_empty());
        assert_eq!(r.invoke("value", &[]).unwrap(), 1238984);
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn cancelling_a_host_parent_on_another_thread_drains_cleanup_and_its_children() {
    let cache = std::env::temp_dir().join(format!("faux-host-cleanup-{}", std::process::id()));
    let base = release()
        .edit(&json!([{"add":r#"module cleanup : sim
use batches.*
use std.tasks.*
fn finish() {
    if on_cancel("batches::add","[100]") { add(100) }
    add(1)
    submit()
}
task collect() {
    on_cancel("cleanup::finish","[]")
    yield
    add(100)
}"#}]))
        .unwrap();
    let next = base
        .edit(&json!([{"add":"module changed : sim
patch increased on batches.weight { around(n) { next(n)+5 } }"}]))
        .unwrap();

    macro_rules! drain {
        ($instance:expr, $plan:expr) => {{
            let instance = &mut *$instance;
            let parent = instance.begin("input").unwrap();
            assert_eq!(instance.resume(&parent,"batches::launch",&[json!("cleanup::collect"),json!("[]")]).unwrap(),json!({"Ok":1}));
            instance.drain_once().unwrap();
            std::thread::spawn(move || parent.cancel()).join().unwrap();
            instance.drain_once().unwrap();
            let reason=instance.drain_and_adopt(&$plan,Instant::now(),|_| Ok(())).unwrap_err();
            assert!(matches!(&reason,Error::Blocked(why) if why.iter().any(|s| s.contains("取消清理 cleanup::finish"))),"{reason}");
            assert_eq!(instance.invoke("batches::value",&[]).unwrap(),0);
            let mut drains=0;
            instance.drain_and_adopt(&$plan,Instant::now()+Duration::from_secs(5),|i| {
                assert!(i.begin("another").is_err());
                drains+=1;
                Ok(())
            }).unwrap();
            assert_eq!(drains,2);
        }};
    }
    for mut r in runners(&base, &cache) {
        match &mut r {
            Runner::Native(i) => {
                let plan = i.prepare(next.clone(), Default::default()).unwrap();
                drain!(i, plan);
            }
            Runner::Reference(i) => {
                let revision = i.revision().derive_release(&next).unwrap();
                let plan = i.prepare(&revision).unwrap();
                drain!(i, plan);
            }
        }
        assert_eq!(r.invoke("value", &[]).unwrap(), 4);
        assert_eq!(r.invoke("weight", &[json!(1)]).unwrap(), 6);
        assert_eq!(
            r.invoke("result", &[json!(1)]).unwrap(),
            json!({"Cancelled":1})
        );
        assert_eq!(
            r.invoke("result", &[json!(2)]).unwrap(),
            json!({"Done":"4"})
        );
        assert!(r.blocking().is_empty());
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn serialized_messages_cannot_copy_unique_values_even_in_empty_containers() {
    let cache = std::env::temp_dir().join(format!("faux-task-unique-{}", std::process::id()));
    let base = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "unique.fox".into(),
        is_mod: false,
        text: r#"module batches : sim
use std.tasks.*
extern unique struct Pass
unique struct Claim { n:i32 }
enum Envelope { Nothing, Claimant(Claim) }
fn consume<T>(item:own T)->i32 { 7 }
fn issue(pass:own Pass)->i32 { consume(move pass) }
fn Claim.read(self:ref Claim)->i32 { self.n }
fn Claim.finish(self:own Claim)->i32 { self.n + consume(move self) }
fn execute()->i32 {
    let item = Claim { n:17 }
    alias other = item
    other.read() + item.finish()
}
fn redeem(claim:own Claim)->i32 { claim.n }
fn many(items:own [Claim])->i32 { 5 }
fn nested(items:own Map<i32,[Claim]>)->i32 { 5 }
fn envelope(item:own Envelope)->i32 { 5 }
fn ordinary(items:own [i32])->i32 { items[0] }
fn apply(items:own [i32])->i32 { consume(move items) }
fn cleanup()->bool { on_cancel("batches::issue","[{}]") }
fn launch(entry:Text,args:Text)->Child { start_child(entry,args) }
fn result(id:i64)->ChildResult { poll_child(id) }"#
            .into(),
    }]))
    .unwrap();

    // 旧制品没有外部记录标志或源码，仍保留 unique 声明身份。
    let mut modules = base.modules().to_vec();
    for module in &mut modules {
        for decl in &mut module.decls {
            decl.extern_record = None;
        }
    }
    let legacy = Revision::from_modules(modules, base.hosts()).unwrap();
    let legacy = evolution::Instance::new(&legacy).unwrap();
    let cases = [
        ("issue", json!([{}]), "Pass"),
        ("redeem", json!([{"n":10}]), "Claim"),
        ("many", json!([[]]), "Claim"),
        ("nested", json!([[]]), "Claim"),
        ("envelope", json!([{"Nothing":{}}]), "Claim"),
    ];
    for (entry, args, ty) in &cases {
        let name = format!("batches::{entry}");
        let reason = base.observe(&name, args.as_array().unwrap()).unwrap_err();
        assert!(
            reason.contains(&format!("batches::{ty} 不能按值复制")),
            "{reason}"
        );
        assert!(legacy.register_entry(&name).is_err(), "{name}");
    }
    assert!(legacy.register_entry("batches::apply").is_ok());
    for mut r in runners(&base, &cache) {
        for (entry, args, ty) in &cases {
            let name = format!("batches::{entry}");
            let registration = match &r {
                Runner::Reference(i) => i.register_entry(&name),
                Runner::Native(i) => i.register_entry(&name),
            };
            assert!(registration.is_err(), "{name}");
            for _ in 0..2 {
                let result = r
                    .invoke("launch", &[json!(name), json!(args.to_string())])
                    .unwrap();
                assert!(
                    result["Error"]
                        .as_str()
                        .unwrap()
                        .contains(&format!("batches::{ty} 不能按值复制")),
                    "{result}"
                );
            }
        }
        assert!(r.blocking().is_empty());
        for (id, entry, args, expected) in [
            (1, "ordinary", "[[21]]", "21"),
            (2, "apply", "[[9]]", "7"),
            (3, "cleanup", "[]", "false"),
            (4, "execute", "[]", "41"),
        ] {
            assert_eq!(
                r.invoke("launch", &[json!(format!("batches::{entry}")), json!(args)])
                    .unwrap(),
                json!({"Ok":id})
            );
            r.step();
            assert_eq!(
                r.invoke("result", &[json!(id)]).unwrap(),
                json!({"Done":expected})
            );
        }
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn a_self_update_from_a_child_stops_a_competing_drain_before_more_host_work() {
    let cache = std::env::temp_dir().join(format!("faux-drain-self-update-{}", std::process::id()));
    let base = release();
    let other = base
        .edit(&json!([{"add":"module other : sim\nfn score()->i32 { 7 }"}]))
        .unwrap();
    let next = Revision::from_release(&other).unwrap();
    for mut run in runners(&base, &cache) {
        run.invoke("update_one", &[]).unwrap();
        assert_eq!(run.invoke("status", &[]).unwrap(), "Pending");
        let deadline = Instant::now() + Duration::from_secs(5);
        let expired = || Error::Failed("已失效的排空不应再请求宿主处理完成事件".into());
        let result = match &mut run {
            Runner::Reference(i) => {
                let plan = i.prepare(&next).unwrap();
                i.drain_and_adopt(&plan, deadline, |_| Err(expired()))
            }
            Runner::Native(i) => {
                let plan = i.prepare(other.clone(), Default::default()).unwrap();
                i.drain_and_adopt(&plan, deadline, |_| Err(expired()))
            }
        };
        assert_eq!(result, Err(Error::Stale));
        assert_eq!(run.invoke("status", &[]).unwrap(), "Adopted");
        assert_eq!(run.invoke("value", &[]).unwrap(), 3);
        assert_eq!(run.invoke("add", &[json!(1)]).unwrap(), 8);
        assert!(run.blocking().is_empty());
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn a_child_returning_after_the_deadline_keeps_its_commit_and_reopens_admission() {
    let cache = std::env::temp_dir().join(format!("faux-drain-slow-{}", std::process::id()));
    let base = release()
        .edit(&json!([{"add":"module hold : sim
use batches.*
extern fn await_reply()
task wait_for_reply() { await_reply(); add(5) }"}]))
        .unwrap();
    let other = base
        .edit(&json!([{"add":"module other : sim\nfn score()->i32 { 7 }"}]))
        .unwrap();
    let next = Revision::from_release(&other).unwrap();
    for mut run in runners(&base, &cache) {
        let launch = run
            .invoke("launch", &[json!("hold::wait_for_reply"), json!("[]")])
            .unwrap();
        assert_eq!(launch, json!({"Ok":1}));
        macro_rules! check {
            ($instance:ident, $plan:expr, $unit:expr) => {{
                let plan = $plan;
                let deadline = Instant::now() + Duration::from_millis(100);
                $instance.set_extern_handler(Some(std::sync::Arc::new(move |name, _| {
                    assert_eq!(name, "hold::await_reply");
                    std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
                    Some(Ok($unit))
                })));
                let result = $instance.drain_and_adopt(&plan, deadline, |_| {
                    Err(Error::Failed("超时后不应再等待宿主事件".into()))
                });
                assert!(
                    matches!(&result, Err(Error::Blocked(reasons)) if reasons[0].contains("超时")),
                    "{result:?}"
                );
                assert_eq!($instance.generation(), 0);
                $instance.set_extern_handler(None);
                assert_eq!($instance.invoke("batches::value", &[]).unwrap(), 5);
                $instance.adopt(&plan).unwrap();
                assert_eq!($instance.generation(), 1);
            }};
        }
        match &mut run {
            Runner::Reference(i) => check!(i, i.prepare(&next).unwrap(), json!({})),
            Runner::Native(i) => check!(
                i,
                i.prepare(other.clone(), Default::default()).unwrap(),
                faux_runtime::Value::Record(Default::default())
            ),
        }
        assert_eq!(
            run.invoke("result", &[json!(1)]).unwrap(),
            json!({"Done":"{}"})
        );
        assert_eq!(
            run.invoke("result", &[json!(1)]).unwrap(),
            json!({"Unknown":1})
        );
    }
    std::fs::remove_dir_all(cache).unwrap();
}
