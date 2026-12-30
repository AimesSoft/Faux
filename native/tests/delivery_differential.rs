//! 同一份修改后的程序，分别走参考执行、完整 AOT、两种增量配置。
//! 逐次检查调用结果、故障位点、托管根、挂起及外部操作，不比较日志措辞。
#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::SourceFile;
use faux_exec::{
    abi::Names,
    model::Fault,
    reference::{Event, ExecutionFault, ExternHandler, FrameMeter, HostRequest, Session},
};
use faux_native::delivery::{Executable, Profile};
use faux_pipeline::{Script, release::Release};
use faux_vm::extern_json::JsonExtern;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const BASE: &str = r#"
module stream : sim
use std.game.*
struct Reading { n:i32 }
impl Event for Reading {}
fn observe() { for e in events::<Reading>() { total += e.n } }
fn send() { emit(Reading { n: 10 }) }
var total: i32 = 0
extern fn sample(x: i32) -> i32
extern fn publish(x: i32)
fn step(x: i32) -> i32 { x + 1 }
fn walk(n: i32) -> i32 {
    if n == 0 { return 0 }
    step(n) + walk(n - 1)
}
fn apply(n: i32, f: fn(i32) -> i32) -> i32 { f(n) }
fn make(bias: i32) -> escaping fn(i32) -> i32 {
    fn(x: i32) { step(x) + bias }
}
fn mapped(n: i32) -> i32 { apply(n, make(5)) + apply(n, step) }
fn record(n: i32) -> i32 {
    let data = sample(n)
    publish(n)
    emit(Reading { n:n })
    total += step(data)
    publish(total)
    total
}
task later(n: i32) {
    let f = make(n)
    let saved = record(n)
    yield
    let value = f(saved)
    yield
    record(value)
}
fn queue(n: i32) { start later(n) }
action alarm() { record(25) }
fn schedule_alarm() { schedule(alarm(), frames: 1) }
fn fail(n: i32) -> i32 {
    let current = record(n)
    queue(n)
    current / (n - n)
}
fn overflow(n: i32) { record(n); total += 2147483647 }
task retry(n: i32) { record(n); yield; fail(n) }
"#;

const DELTA: &str = r#"
module update : sim
use stream.*
patch double on step { around(x) { next(x) * 2 } }
task inserted(n: i32) {
    let saved = walk(n)
    yield
    record(saved)
}
fn launch(n: i32) { start inserted(n) }
fn request(n: i32) -> i32 { record(n) + record(n+1) }
action deliver(n: i32) { total += n }
fn arm(n: i32) { schedule(deliver(sample(n) / (n-1)), frames:sample(2)-3) }
"#;

#[derive(Clone, Copy, Debug)]
enum Work {
    Invoke(&'static str, Option<i32>),
    Run(&'static [&'static str]),
}

#[derive(Debug, PartialEq)]
struct Observation {
    outcome: Result<Option<Value>, ExecutionFault>,
    frame: u64,
    roots: Names<Value>,
    events: Vec<Event>,
    pending: usize,
    issued: Vec<Value>,
    committed: Vec<HostRequest>,
}

fn handler() -> (Arc<Mutex<Vec<Value>>>, ExternHandler) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let trace = events.clone();
    let handler = Arc::new(move |name: &str, args: &[Value]| {
        if name == "stream::sample" {
            trace.lock().unwrap().push(args[0].clone());
            Some(Ok(json!(args[0].as_i64().unwrap() + 2)))
        } else {
            None
        }
    });
    (events, handler)
}

fn script() -> Script {
    serde_json::from_value(json!({"frames":0})).unwrap()
}

fn meter() -> FrameMeter {
    let s = script();
    FrameMeter {
        budget: s.budget,
        fuel: s.fuel,
    }
}

fn reference(program: &Release, work: &[Work]) -> Vec<Observation> {
    let loaded = program.load(&script()).unwrap();
    let mut session = Session::new(&loaded.program).unwrap();
    let (trace, handler) = handler();
    session.set_extern_handler(Some(handler));
    work.iter()
        .map(|job| {
            let outcome = match *job {
                Work::Invoke(name, n) => session
                    .root_values(
                        name,
                        &n.into_iter().map(Value::from).collect::<Vec<_>>(),
                        0,
                        false,
                        meter(),
                    )
                    .unwrap(),
                Work::Run(entries) => session
                    .step(
                        &entries
                            .iter()
                            .map(|&name| name.to_owned())
                            .collect::<Vec<_>>(),
                        vec![],
                        meter(),
                    )
                    .unwrap()
                    .map(|segments| Some(json!(segments))),
            };
            Observation {
                outcome,
                frame: session.frame,
                events: session.events.clone(),
                roots: session.world.resource_snapshot(),
                pending: session.task_count(),
                issued: std::mem::take(&mut *trace.lock().unwrap()),
                committed: session.host_requests.clone(),
            }
        })
        .collect()
}

fn native(exe: &Executable, work: &[Work]) -> Vec<Observation> {
    let mut session = exe.session(None).unwrap();
    let codec = Arc::new(JsonExtern::new(
        &exe.loaded().program,
        session.runtime_ids(),
    ));
    let (trace, handler) = handler();
    session.set_extern_handler(Some(codec.handler(handler)));
    work.iter()
        .map(|job| {
            let outcome = match *job {
                Work::Invoke(name, n) => session
                    .invoke(
                        name,
                        &n.into_iter().map(Value::from).collect::<Vec<_>>(),
                        meter(),
                    )
                    .unwrap(),
                Work::Run(entries) => session
                    .step(
                        &entries
                            .iter()
                            .map(|&name| name.to_owned())
                            .collect::<Vec<_>>(),
                        vec![],
                        meter(),
                    )
                    .unwrap()
                    .map(|segments| Some(json!(segments))),
            }
            .map_err(|f| ExecutionFault {
                kind: f.kind,
                frame: f.frame,
                segment: f.segment,
                site: f.site,
            });
            let snapshot = session.snapshot();
            Observation {
                outcome,
                frame: session.frame(),
                events: snapshot.events,
                roots: snapshot.resources,
                pending: session.task_count(),
                issued: std::mem::take(&mut *trace.lock().unwrap()),
                committed: session
                    .host_requests
                    .iter()
                    .map(|q| codec.request(q).unwrap())
                    .collect(),
            }
        })
        .collect()
}

#[test]
fn independent_program_rebuilds_and_profile_deltas_match_every_step() {
    use Work::Invoke as Call;
    const STEP: Work = Work::Run(&[]);
    let before = Release::compile(&[
        support::runner(),
        SourceFile {
            path: "stream.fox".into(),
            text: BASE.into(),
            is_mod: false,
        },
    ])
    .unwrap();
    let change = before.change(&json!([{"add":DELTA}])).unwrap();
    let after = before.derive(&change).unwrap();
    let dir = std::env::temp_dir().join(format!("faux-differential-{}", std::process::id()));
    let full = Executable::build(after.clone(), script(), &dir, Profile::Interpreter).unwrap();
    assert!(full.report().compiled.is_empty() && full.report().bytecode.is_empty());
    let prepare = |profile| {
        let base = Executable::build(before.clone(), script(), &dir, profile).unwrap();
        assert!(base.report().bytecode.is_empty() && base.report().compiled.is_empty());
        let delta = base.derive(&change).unwrap();
        assert_eq!(delta.release().version(), after.version());
        assert!(!delta.report().aot.is_empty());
        delta
    };
    let interpreted = prepare(Profile::Interpreter);
    let jit = prepare(Profile::Jit);
    assert!(
        interpreted
            .report()
            .bytecode
            .contains_key("update::inserted")
    );
    assert!(jit.report().compiled.contains("update::inserted") && jit.report().bytecode.is_empty());
    let scenarios: &[(&str, &[Work])] = &[
        (
            "recursive and indirect",
            &[
                Call("stream::walk", Some(7)),
                Call("stream::mapped", Some(9)),
            ],
        ),
        (
            "faults",
            &[
                Call("update::request", Some(3)),
                Call("stream::fail", Some(7)),
                Call("stream::overflow", Some(11)),
                STEP,
            ],
        ),
        (
            "resume",
            &[Call("stream::queue", Some(3)), STEP, STEP, STEP, STEP],
        ),
        (
            "new task",
            &[Call("update::launch", Some(4)), STEP, STEP, STEP],
        ),
        (
            "interleaved",
            &[
                Call("stream::queue", Some(2)),
                STEP,
                Call("stream::queue", Some(4)),
                STEP,
                STEP,
                STEP,
                STEP,
            ],
        ),
        (
            "FIFO resume before launch",
            &[
                Call("update::inserted", Some(3)),
                Call("stream::queue", Some(9)),
                STEP,
                STEP,
                STEP,
            ],
        ),
        (
            "retry after second continuation faults",
            &[
                Call("update::inserted", Some(3)),
                Call("stream::retry", Some(9)),
                STEP,
                STEP,
            ],
        ),
        (
            "timer argument order",
            &[
                Call("update::arm", Some(1)),
                Call("update::arm", Some(3)),
                STEP,
                STEP,
            ],
        ),
        (
            "timers",
            &[
                Call("stream::schedule_alarm", None),
                Call("stream::step", Some(5)),
                STEP,
                STEP,
                STEP,
            ],
        ),
        (
            "published versus root events",
            &[
                Work::Run(&["stream::send", "stream::send"]),
                Call("stream::record", Some(3)),
                Call("stream::record", Some(5)),
                Call("stream::observe", None),
                Work::Run(&["stream::observe", "stream::observe", "stream::observe"]),
                STEP,
            ],
        ),
    ];
    let mut diffs = Vec::new();
    for &(scenario, work) in scenarios {
        let expected = reference(&after, work);
        if scenario == "timer argument order" {
            assert_eq!(
                expected[0].outcome.as_ref().unwrap_err().kind,
                Fault::DivideZero
            );
            assert_eq!(expected[0].issued, vec![json!(1)]);
            assert_eq!(expected[1].issued, vec![json!(3), json!(2)]);
            assert_eq!(expected[2].roots["stream::total"], 0);
            assert_eq!(expected[3].roots["stream::total"], 2);
        }
        if scenario == "faults" {
            assert_eq!(
                expected[1].outcome.as_ref().unwrap_err().kind,
                Fault::DivideZero
            );
            assert_eq!(
                expected[2].outcome.as_ref().unwrap_err().kind,
                Fault::Overflow
            );
            assert_eq!(expected[0].issued, vec![json!(3), json!(4)]);
            assert_eq!(expected[1].issued, vec![json!(7)]);
            assert_eq!(expected[0].committed.len(), 4);
            assert_eq!(expected[1].committed, expected[0].committed);
            assert_eq!(expected[1].roots, expected[0].roots);
            assert_eq!(expected[1].pending, 0);
        }
        if scenario == "retry after second continuation faults" {
            assert_eq!(expected[2].outcome.as_ref().unwrap_err().segment, 1);
            assert_eq!(expected[2].pending, 2);
            assert_eq!(expected[2].issued, vec![json!(18), json!(9)]);
            assert_eq!(expected[2], expected[3]);
        }
        if scenario == "published versus root events" {
            assert_eq!(expected[3].events.len(), 4);
            assert_eq!(expected[3].committed.len(), 4);
            assert_eq!(expected[3].roots["stream::total"], 28);
            assert_eq!(expected[4].roots["stream::total"], 58);
        }
        let mut edges = (0, 0);
        let mut positions = std::collections::BTreeMap::new();
        for (label, exe) in [
            ("full", &full),
            ("interpreted", &interpreted),
            ("JIT", &jit),
        ] {
            faux_vm::count::start();
            let actual = native(exe, work);
            let counts = faux_vm::count::take();
            if faux_vm::count::ENABLED {
                use faux_vm::count::Direction::*;
                for (direction, actual) in [
                    (NativeToVm, counts.native_to_vm), (VmToNative, counts.vm_to_native),
                    (AotToJit, counts.aot_to_jit), (JitToAot, counts.jit_to_aot),
                ] {
                    let by_site: u64 = counts.bridges.iter().filter(|row| row.key.direction == direction)
                        .map(|row| row.calls).sum();
                    assert_eq!(by_site, actual, "{label} {scenario} {direction:?} {:?}", counts.bridges);
                }
                let mut sites = std::collections::BTreeMap::new();
                for bridge in &counts.bridges {
                    let key = &bridge.key;
                    let entering = matches!(key.direction, NativeToVm | AotToJit);
                    *sites.entry((entering, key.target.clone(), key.site.clone().unwrap())).or_insert(0u64) += bridge.calls;
                }
                let report = exe.report();
                assert!(counts.regions.keys().all(|name| report.bytecode.contains_key(name)));
                assert!(counts.jit_regions.keys().all(|name| report.compiled.contains(name)));
                match label {
                    "interpreted" => {
                        assert!(counts.ops > 0, "{scenario} must run changed code");
                        positions = sites;
                        edges = (counts.native_to_vm, counts.vm_to_native);
                    }
                    "JIT" => {
                        assert_eq!(counts.ops, 0);
                        assert_eq!((counts.aot_to_jit, counts.jit_to_aot), edges, "{scenario}");
                        assert_eq!(sites, positions, "{scenario}");
                        assert!(!counts.jit_regions.is_empty(), "{scenario}");
                        if scenario == "recursive and indirect" {
                            // 七次递归中的调用、一次捕获环境中的调用和一次函数值调用。
                            assert_eq!(counts.jit_regions["stream::step"].calls, 9);
                            assert_eq!(counts.jit_regions["stream::step#layer1"].calls, 9);
                            assert_eq!(edges, (9, 0));
                        }
                        if scenario == "new task" {
                            let visits = &counts.jit_regions["update::inserted"];
                            assert_eq!((visits.calls, visits.resumes), (1, 1));
                            assert_eq!(edges, (5, 2));
                        }
                    }
                    _ => {
                        assert_eq!(counts.ops, 0);
                        assert!(counts.jit_regions.is_empty());
                        assert!(counts.native_calls > 0);
                    }
                }
            }
            for (index, (a, b)) in expected.iter().zip(actual.iter()).enumerate() {
                if a != b {
                    diffs.push(format!(
                        "{label} {scenario} #{index} {:?}\nreference {a:?}\nactual {b:?}",
                        work[index]
                    ));
                }
            }
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
    assert!(diffs.is_empty(), "{}", diffs.join("\n"));
}

#[test]
fn migration_keeps_event_ordinals_and_root_effects_separate() {
    let release = Release::compile(&[
        support::runner(),
        SourceFile {
            path: "log.fox".into(),
            text: r#"
module log : sim
use std.game.*
struct Mark { n:i32 }
impl Event for Mark {}
var total:i32 = 0
task mark(n:i32) { emit(Mark { n:n }) }
fn fire() { start mark(3); start mark(7) }
fn between() { emit(Mark { n:10 }) }
task read() { for e in events::<Mark>() { total += e.n } }
fn poll() { start read(); start read() }
"#
            .into(),
            is_mod: false,
        },
    ])
    .unwrap();
    let after = release
        .edit(&json!([{"add":"module update : sim
use log.*
extend Mark { code:i32 = 4 }
"}]))
        .unwrap();
    use faux_pipeline::evolution::{Instance, Revision};
    let current = Revision::from_release(&release).unwrap();
    let next = Revision::from_release(&after).unwrap();
    let mut reference = Instance::new(&current).unwrap();
    reference.call("log::fire").unwrap();
    reference.drain_once().unwrap();
    reference.call("log::between").unwrap();
    let mut plan = reference.prepare(&next).unwrap();
    reference.preview(&mut plan).unwrap();
    let mut trial = reference.trial(&plan, None).unwrap();
    trial.invoke("log::poll", &[]).unwrap();
    trial.drain_once().unwrap();
    assert_eq!(trial.value("log::total"), Some(json!(17)));
    assert_eq!(reference.value("log::total"), Some(json!(0)));
    reference.adopt(&plan).unwrap();
    let events = reference.events().to_vec();
    reference.call("log::poll").unwrap();
    reference.drain_once().unwrap();
    assert_eq!(reference.value("log::total"), Some(json!(17)));
    assert!(reference.events().is_empty());
    let dir = std::env::temp_dir().join(format!("faux-migrate-events-{}", std::process::id()));
    for profile in [Profile::Interpreter, Profile::Jit] {
        let base = Executable::build(release.clone(), script(), &dir, profile).unwrap();
        let mut instance = faux_native::delivery::Instance::new(base).unwrap();
        instance.invoke("log::fire", &[]).unwrap();
        assert_eq!(instance.drain_once().unwrap(), 2);
        instance.invoke("log::between", &[]).unwrap();
        let plan = instance.prepare(after.clone(), Default::default()).unwrap();
        instance.adopt(plan).unwrap();
        assert_eq!(instance.snapshot().events, events);
        assert_eq!(
            instance
                .snapshot()
                .events
                .into_iter()
                .map(|e| e.value)
                .collect::<Vec<_>>(),
            [
                json!({"n":3,"code":4}),
                json!({"n":7,"code":4}),
                json!({"n":10,"code":4})
            ]
        );
        instance.invoke("log::poll", &[]).unwrap();
        assert_eq!(instance.drain_once().unwrap(), 2);
        // 第 0 段读到 3 和 7，第 1 段仍可读到 7，两段都读不到根事件 10。
        assert_eq!(instance.snapshot().resources["log::total"], 17);
        assert!(instance.snapshot().events.is_empty());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn live_events_keep_declaration_origins_and_block_before_a_faulting_converter() {
    use faux_native::delivery::Instance;
    use faux_pipeline::evolution::{Error, Migration, Revision};
    use std::time::{Duration, Instant};
    const NOTICE: &str = r#"
module notice : sim
use std.game.*
struct Mark { value:i32 }
impl Event for Mark {}
struct Hook { f:escaping fn(i32)->i32 }
impl Event for Hook {}
task post() { emit(Mark { value:7 }) }
fn queue() { start post() }
fn send() { emit(Mark { value:8 }) }
fn capture(bias:i32) {
    let f:escaping fn(i32)->i32 = fn(x:i32) { x+bias }
    emit(Hook { f:f })
}
"#;
    let base = Release::compile(&[
        support::runner(),
        SourceFile {
            path: "store.fox".into(),
            text: "module store : sim\nvar n:i32=2".into(),
            is_mod: false,
        },
        SourceFile {
            path: "notice.fox".into(),
            text: NOTICE.into(),
            is_mod: true,
        },
    ])
    .unwrap();
    let change = base
        .change(&json!([{"remove":"notice"},{"add":NOTICE.replace("value:8","value:80")}]))
        .unwrap();
    let next = base.derive(&change).unwrap();
    let revision = Revision::from_release(&next).unwrap();
    let fault = base
        .change(&json!([{"add":"module audit : sim\nfn fail(n:i32)->i32 { 1/(n-2) }"}]))
        .unwrap();
    let bad = base.derive(&fault).unwrap();
    let failing = Revision::from_release(&bad).unwrap();
    let convert = Migration::default().convert("store::n", "store::n", "audit::fail");
    let blocked = |r: Result<(), Error>, path: &str| {
        assert!(
            matches!(&r,Err(Error::Blocked(why)) if why.iter().any(|s| s.contains(path))),
            "{r:?}"
        );
    };
    let mut reference = base.instantiate().unwrap();
    let plan = reference
        .prepare_change(&base, &change, &revision, Migration::default())
        .unwrap();
    let fail = reference
        .prepare_change(&base, &fault, &failing, convert.clone())
        .unwrap();
    reference.invoke("notice::capture", &[json!(3)]).unwrap();
    blocked(reference.adopt(&fail), "notice::Hook.f");
    reference.drain_once().unwrap();
    assert!(matches!(reference.adopt(&fail), Err(Error::Failed(_))));
    reference.call("notice::queue").unwrap();
    reference.drain_once().unwrap();
    blocked(reference.adopt(&plan), "同名异源");
    reference.drain_once().unwrap();
    reference.call("notice::send").unwrap();
    blocked(reference.adopt(&plan), "同名异源");
    assert!(
        reference
            .prepare_change(&base, &change, &revision, Migration::default())
            .unwrap()
            .blockers()
            .iter()
            .any(|s| s.contains("notice::Mark"))
    );
    let events = reference.events().to_vec();
    let deadline = || Instant::now() + Duration::from_secs(3);
    reference
        .drain_and_adopt(&plan, deadline(), |_| Ok(()))
        .unwrap();
    reference.call("notice::send").unwrap();
    assert_eq!(reference.events()[0].value["value"], 80);
    let dir =
        std::env::temp_dir().join(format!("faux-migrate-events-origin-{}", std::process::id()));
    for mode in [Profile::Interpreter, Profile::Jit] {
        let exe = Executable::build(base.clone(), script(), &dir, mode).unwrap();
        let mut instance = Instance::new(exe).unwrap();
        let plan = instance
            .prepare(next.clone(), Migration::default())
            .unwrap();
        let fail = instance.prepare(bad.clone(), convert.clone()).unwrap();
        instance.invoke("notice::capture", &[json!(3)]).unwrap();
        blocked(instance.adopt(&fail), "notice::Hook.f");
        instance.drain_once().unwrap();
        assert!(matches!(instance.adopt(&fail), Err(Error::Failed(_))));
        instance.invoke("notice::queue", &[]).unwrap();
        instance.drain_once().unwrap();
        blocked(instance.adopt(&plan), "同名异源");
        instance.drain_once().unwrap();
        instance.invoke("notice::send", &[]).unwrap();
        blocked(instance.adopt(&plan), "同名异源");
        assert_eq!(instance.snapshot().events, events);
        assert_eq!(instance.generation(), 0);
        let async_plan = instance
            .prepare_async(next.clone(), Migration::default())
            .unwrap()
            .finish()
            .unwrap();
        assert!(
            async_plan
                .blockers()
                .iter()
                .any(|s| s.contains("notice::Mark"))
        );
        instance
            .drain_and_adopt(&async_plan, deadline(), |_| Ok(()))
            .unwrap();
        instance.invoke("notice::send", &[]).unwrap();
        assert_eq!(instance.snapshot().events, reference.events());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn pending_event_fields_are_checked_before_converters_and_can_expire_while_draining() {
    use faux_native::delivery::Instance;
    use faux_pipeline::evolution::{Error, Migration, Revision};
    use std::time::{Duration, Instant};
    let base = Release::compile(&[
        support::runner(),
        SourceFile {
            path: "notice.fox".into(),
            text: r#"
module notice : sim
use std.game.*
var count:i32=3
struct Mark { value:i32 }
impl Event for Mark {}
task post() { emit(Mark { value:7 }) }
fn queue() { start post() }
fn send() { emit(Mark { value:8 }) }
fn fail(n:i32)->i32 { 1/(n-3) }
"#
            .into(),
            is_mod: false,
        },
    ])
    .unwrap();
    let current = base
        .edit(&json!([{"add":
        "module extra : sim\nuse notice.*\nextend Mark { code:i32 = 4 }"}]))
        .unwrap();
    let remove = current.change(&json!([{"remove":"extra"}])).unwrap();
    let next = current.derive(&remove).unwrap();
    let revision = Revision::from_release(&next).unwrap();
    let conversion = Migration::default().convert("notice::count", "notice::count", "notice::fail");
    let blocked = |r: Result<(), Error>| {
        assert!(
            matches!(&r, Err(Error::Blocked(paths))
            if paths.iter().any(|p| p.contains("notice::Mark.code"))),
            "{r:?}"
        );
    };
    let deadline = || Instant::now() + Duration::from_secs(5);
    let mut reference = current.instantiate().unwrap();
    let fail = reference
        .prepare_change(&current, &remove, &revision, conversion.clone())
        .unwrap();
    reference.call("notice::queue").unwrap();
    reference.drain_once().unwrap();
    blocked(reference.adopt(&fail));
    reference.drain_once().unwrap();
    assert!(matches!(reference.adopt(&fail), Err(Error::Failed(_))));
    reference.call("notice::send").unwrap();
    blocked(reference.adopt(&fail));
    let events = reference.events().to_vec();
    let dir = std::env::temp_dir().join(format!("faux-event-drop-{}", std::process::id()));
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe = Executable::build(current.clone(), script(), &dir, profile).unwrap();
        let mut instance = Instance::new(exe).unwrap();
        let fail = instance.prepare(next.clone(), conversion.clone()).unwrap();
        instance.invoke("notice::queue", &[]).unwrap();
        instance.drain_once().unwrap();
        faux_vm::count::start();
        blocked(instance.adopt(&fail));
        let stats = faux_vm::count::take();
        assert_eq!((stats.native_calls, stats.ops), (0, 0));
        instance.drain_once().unwrap();
        assert!(matches!(instance.adopt(&fail), Err(Error::Failed(_))));
        instance.invoke("notice::send", &[]).unwrap();
        blocked(instance.adopt(&fail));
        assert_eq!(instance.snapshot().events, events);
        assert_eq!(instance.generation(), 0);
        let mut explicit = instance
            .prepare(
                next.clone(),
                Migration::default().discard_field("notice::Mark", "code"),
            )
            .unwrap();
        assert!(explicit.blockers().is_empty());
        assert_eq!(
            instance.preview(&mut explicit).unwrap().events[0].value,
            json!({"value":8})
        );
        assert_eq!(instance.snapshot().events, events);
        let plan = instance
            .prepare_async(next.clone(), Migration::default())
            .unwrap()
            .finish()
            .unwrap();
        assert!(
            plan.blockers()
                .iter()
                .any(|p| p.contains("notice::Mark.code"))
        );
        instance
            .drain_and_adopt(&plan, deadline(), |_| Ok(()))
            .unwrap();
        assert!(instance.snapshot().events.is_empty());
        assert_eq!(instance.snapshot().resources["notice::count"], 3);
        assert_eq!(instance.generation(), 1);
    }
    let plan = reference
        .prepare_change(&current, &remove, &revision, Migration::default())
        .unwrap();
    assert!(
        plan.blockers()
            .iter()
            .any(|p| p.contains("notice::Mark.code"))
    );
    reference
        .drain_and_adopt(&plan, deadline(), |_| Ok(()))
        .unwrap();
    assert!(reference.events().is_empty());
    assert_eq!(reference.value("notice::count"), Some(json!(3)));
    assert_eq!(reference.generation(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}
