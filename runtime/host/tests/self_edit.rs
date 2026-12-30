//! 同一发布物、同一宿主命令在参考、AOT+解释和 AOT+JIT 三种执行下的结果。
use faux::SourceFile;
use faux_host::{Command, Host};
use faux_pipeline::release::Release;
use serde_json::{Value, json};

const NOTEBOOK: &str = include_str!("../../../examples/evolving/self_edit.fox");

fn exercise(text: &str, test: impl Fn(&mut Host, &Release, &str)) {
    let files = faux::library::complete(vec![SourceFile {
        path: "application.fox".into(),
        text: text.into(),
        is_mod: false,
    }]);
    let base = Release::compile(&files).unwrap();
    let mut host = Host::open(base.clone()).unwrap();
    test(&mut host, &base, "reference");
    #[cfg(feature = "native")]
    {
        use faux_native::delivery::{Executable, Profile};
        let dir = std::env::temp_dir().join(format!(
            "faux-host-edit-{}-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("test"),
            base.version()
        ));
        for profile in [Profile::Interpreter, Profile::Jit] {
            let executable =
                Executable::build_program(base.clone(), Default::default(), &dir, profile).unwrap();
            let mut host = Host::native(executable).unwrap();
            test(&mut host, &base, "aot");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

fn run(host: &mut Host, cmd: Command) -> Value {
    host.dispatch(cmd, None).unwrap()
}

fn invoke(entry: &str, args: &[Value]) -> Command {
    Command::Invoke {
        entry: entry.into(),
        args: args.to_vec(),
    }
}

fn call(host: &mut Host, entry: &str, args: &[Value]) -> Value {
    run(host, invoke(entry, args))
}

#[test]
fn a_completed_callback_releases_its_version_before_adoption_and_export() {
    exercise(NOTEBOOK, |host, base, _| {
        let initial = run(host, Command::Status);
        assert_eq!(call(host, "notebook::version", &[]), base.version());
        assert!(
            host.dispatch(invoke("notebook::fail", &[json!(3)]), None)
                .is_err()
        );
        assert_eq!(call(host, "notebook::status", &[]), "Unknown");
        assert_eq!(run(host, Command::Status), initial);
        let begin = Command::Begin {
            entry: "notebook::revise".into(),
        };
        let id = run(host, begin).as_u64().unwrap();
        assert_eq!(call(host, "notebook::revise", &[json!(4)]), 2);
        assert_eq!(call(host, "notebook::status", &[]), "Blocked");
        let blocked = run(host, Command::Status);
        assert_eq!(blocked["generation"], 0);
        let outcome = |host: &mut Host| {
            let receipt = call(host, "notebook::outcome", &[]);
            serde_json::from_str::<Value>(receipt.as_str().unwrap()).unwrap()
        };
        let receipt = outcome(host);
        assert_eq!(receipt["version"], base.version());
        assert_eq!(receipt["generation"], 0);
        assert!(receipt["error"].is_string());
        assert!(!blocked["blockers"].as_array().unwrap().is_empty());
        assert_eq!(receipt["blockers"], blocked["blockers"]);
        let complete = Command::Complete {
            id,
            args: vec![json!(-3)],
        };
        assert_eq!(run(host, complete), 2);
        assert_eq!(call(host, "notebook::status", &[]), "Adopted");
        assert_eq!(call(host, "notebook::score", &[json!(1)]), -1);
        let next = base
            .edit(&json!([{"patch":"extra::bonus","target":"notebook::score",
            "key":"$entry","op":"add","value":-3}]))
            .unwrap();
        let status = run(host, Command::Status);
        assert_eq!(status["generation"], 1);
        assert_eq!(status["version"], next.version());
        let accepted = outcome(host);
        assert_eq!(accepted["version"], next.version());
        assert_eq!(accepted["generation"], 1);
        assert!(accepted["id"].as_u64().unwrap() > receipt["id"].as_u64().unwrap());
        assert_eq!(accepted.get("error"), Some(&Value::Null));
        assert!(!accepted.as_object().unwrap().contains_key("blockers"));
        assert_eq!(call(host, "notebook::version", &[]), next.version());
        let change = json!([{"add":"module extra2 : sim\nfn answer()->i32 { 42 }"}]);
        assert_eq!(
            call(host, "notebook::compose", &[json!(change.to_string())]),
            -1
        );
        assert_eq!(call(host, "extra2::answer", &[]), 42);
        assert_eq!(run(host, Command::Status)["generation"], 2);
        call(host, "notebook::release_ticket", &[]);
        assert_eq!(call(host, "notebook::status", &[]), "Unknown");
        let published = Release::decode(&run(host, Command::Export).to_string()).unwrap();
        assert_eq!(published.version(), next.edit(&change).unwrap().version());
        let mut fresh = Host::open(published).unwrap();
        assert_eq!(call(&mut fresh, "extra2::answer", &[]), 42);
        assert_eq!(call(&mut fresh, "notebook::score", &[json!(1)]), -1);
    });
}

#[test]
fn multiple_requests_from_one_work_keep_the_same_base() {
    let text = format!(
        "{NOTEBOOK}\n{}",
        r#"
var second_ticket:i64 = 0
fn both() -> i32 {
    let before = revise(3)
    second_ticket = request_adoption(patch_integer("other::boost","notebook::score","$entry","add",7))
    before
}
fn second_status() -> Text { read_property(adoption_result(second_ticket),"/status") }
"#
    );
    exercise(&text, |host, _, _| {
        assert_eq!(call(host, "notebook::both", &[]), 2);
        assert_eq!(call(host, "notebook::status", &[]), "Adopted");
        assert_eq!(call(host, "notebook::second_status", &[]), "Stale");
        assert_eq!(run(host, Command::Status)["generation"], 1);
        assert_eq!(call(host, "notebook::score", &[json!(1)]), 5);
    });
}

#[test]
fn a_suspended_task_keeps_the_original_body() {
    let text = format!(
        "{NOTEBOOK}\n{}",
        "
fn launch() { start change_after_wait(9) }
fn resumed() -> i32 { after_resume }"
    );
    exercise(&text, |host, base, _| {
        call(host, "notebook::launch", &[]);
        assert_eq!(run(host, Command::Drain)["version"], base.version());
        assert_eq!(call(host, "notebook::status", &[]), "Pending");
        assert_eq!(run(host, Command::Drain)["generation"], 1);
        assert_eq!(call(host, "notebook::resumed", &[]), 4);
        assert_eq!(call(host, "notebook::status", &[]), "Adopted");
        assert_eq!(call(host, "notebook::score", &[json!(1)]), 11);
    });
}

#[test]
fn a_field_window_omits_faults_and_expires_at_adoption() {
    let text = format!(
        "{NOTEBOOK}\n{}",
        r#"
struct Counter { tally:i32 }
var counter:Counter = default
fn watch() -> Text { observe_field("notebook::Counter.tally", 2) }
fn record(n:i32) { counter.tally += n }
fn lose(n:i32) -> i32 { record(n); 1/(n-n) }
"#
    );
    exercise(&text, |host, base, backend| {
        let field = "notebook::Counter.tally";
        let inspect = || Command::Inspect { name: field.into() };
        call(host, "notebook::watch", &[]);
        call(host, "notebook::record", &[json!(3)]);
        assert!(
            host.dispatch(invoke("notebook::lose", &[json!(100)]), None)
                .is_err()
        );
        call(host, "notebook::record", &[json!(5)]);
        let report = run(host, inspect());
        let via_program = call(host, "notebook::describe", &[json!(field)]);
        assert_eq!(
            report,
            serde_json::from_str::<Value>(via_program.as_str().unwrap()).unwrap()
        );
        let window = &report["writers"]["observed"];
        assert_eq!(window["version"], base.version());
        assert_eq!(window["startRevision"], 1);
        assert_eq!(window["endRevision"], 3);
        assert_eq!(window["segments"][0]["entryBackend"], backend);
        assert_eq!(window["segments"][1]["writes"][0]["before"], 3);
        assert_eq!(window["segments"][1]["writes"][0]["after"], 8);
        call(host, "notebook::revise", &[json!(2)]);
        assert!(run(host, inspect())["writers"]["observed"].is_null());
    });
}

#[test]
fn migration_failure_leaves_the_last_committed_write_in_the_old_unit() {
    let text = concat!(
        include_str!("../../../examples/evolving/units.fox"),
        "\nfn read()->i32 { total }"
    );
    let change = json!([{"add":"
module units : sim
use meter.*
fn fail(n:i32)->i32 { 1/(n-4) }
fn wrong(n:i32)->i32 { total = 99; n }
fn scale(n:i32)->i32 { n*100 }
patch cents on meter.record { around(delta) { next(scale(delta)) } }"}]);
    exercise(text, |host, base, _| {
        for (name, last, total, status) in [
            ("wrong", 3, 3, "Blocked"),
            ("fail", 1, 4, "Failed"),
            ("scale", 3, 7, "Adopted"),
        ] {
            let steps =
                json!([{"convert":["meter::total","meter::total",format!("units::{name}")]}]);
            assert_eq!(
                call(
                    host,
                    "meter::revise",
                    &[
                        json!(change.to_string()),
                        json!(steps.to_string()),
                        json!(last)
                    ]
                ),
                total
            );
            assert_eq!(call(host, "meter::status", &[]), status);
            if status != "Adopted" {
                assert_eq!(call(host, "meter::read", &[]), total);
                assert_eq!(run(host, Command::Status)["version"], base.version());
            }
        }
        assert_eq!(call(host, "meter::read", &[]), 700);
        call(host, "meter::record", &[json!(2)]);
        assert_eq!(call(host, "meter::read", &[]), 900);
    });
}

#[test]
fn a_program_can_change_one_use_inside_an_earlier_change_and_undo_both() {
    let extension = json!([{"add":"
module growth : sim
fn scale(x:i32)->i32 { 2*x }
patch wrap on notebook.score { around(n) { scale(next(n)) } }"}]);
    exercise(NOTEBOOK, |host, base, backend| {
        let score = |host: &mut Host| call(host, "notebook::score", &[json!(1)]);
        let edit = |host: &mut Host, edits: &Value| {
            call(host, "notebook::compose", &[json!(edits.to_string())])
        };
        let adjust = |host: &mut Host, pointer: &str| {
            call(
                host,
                "notebook::adjust_use",
                &[
                    json!("bonus::tip"),
                    json!("growth::scale"),
                    json!(pointer),
                    json!(3),
                ],
            )
        };
        assert_eq!(edit(host, &extension), 2);
        assert_eq!(call(host, "notebook::status", &[]), "Adopted");
        let first = base.edit(&extension).unwrap();
        assert_eq!(call(host, "notebook::version", &[]), first.version());
        let uses = first.inspect("growth::scale").unwrap()["uses"].clone();
        assert_eq!(uses.as_array().unwrap().len(), 1);
        assert_eq!(uses[0]["owner"], "growth::wrap");
        assert_eq!(adjust(host, "/uses/1"), 4);
        assert_eq!(call(host, "notebook::status", &[]), "Conflict");
        assert_eq!(call(host, "notebook::version", &[]), first.version());
        assert_eq!(adjust(host, "/uses/0"), 4);
        assert_eq!(call(host, "notebook::status", &[]), "Adopted");
        assert_eq!(score(host), 7);
        assert_eq!(call(host, "growth::scale", &[json!(2)]), 4);
        let issued = Release::decode(&run(host, Command::Export).to_string()).unwrap();
        let actual = issued.inspect("growth::wrap").unwrap();
        assert_eq!(actual["layers"][0]["id"], "bonus::tip");
        assert_eq!(actual["layers"][0]["key"], uses[0]["key"]);
        let expected = first.edit(&json!([{"patch":"bonus::tip","target":"growth::wrap","key":uses[0]["key"],"op":"add","value":3}])).unwrap();
        assert_eq!(issued.version(), expected.version());
        #[cfg(feature = "native")]
        if backend == "reference" {
            use faux_native::delivery::{Executable, Profile};
            let dir =
                std::env::temp_dir().join(format!("faux-host-republished-{}", std::process::id()));
            let executable = Executable::build_program(
                issued.clone(),
                Default::default(),
                &dir,
                Profile::Interpreter,
            )
            .unwrap();
            assert!(executable.report().compiled.is_empty());
            assert!(executable.report().bytecode.is_empty());
            let mut rebuilt = Host::native(executable).unwrap();
            assert_eq!(score(&mut rebuilt), 7);
            assert_eq!(call(&mut rebuilt, "growth::scale", &[json!(2)]), 4);
            drop(rebuilt);
            std::fs::remove_dir_all(dir).unwrap();
        }
        #[cfg(not(feature = "native"))]
        let _ = backend;
        assert_eq!(edit(host, &json!([{"remove":"growth"}])), 7);
        assert_eq!(call(host, "notebook::status", &[]), "Conflict");
        assert_eq!(call(host, "notebook::version", &[]), issued.version());
        assert_eq!(
            edit(host, &json!([{"remove":"growth"},{"remove":"bonus"}])),
            7
        );
        assert_eq!(call(host, "notebook::status", &[]), "Adopted");
        assert_eq!(score(host), 2);
        assert_eq!(run(host, Command::Status)["generation"], 3);
        assert_eq!(call(host, "notebook::version", &[]), base.version());
        assert!(
            host.dispatch(invoke("growth::scale", &[json!(2)]), None)
                .is_err()
        );
    });
}

#[test]
fn a_registered_listener_rebuilds_its_captures_from_live_data_after_self_revision() {
    exercise(
        include_str!("../../../examples/evolving/receiver.fox"),
        |host, base, _| {
            let entry = "receiver::receive";
            let id = run(
                host,
                Command::Register {
                    entry: entry.into(),
                    params: vec!["i32".into()],
                    result: "i32".into(),
                },
            )
            .as_u64()
            .unwrap();
            let deliver = || Command::Deliver {
                id,
                args: vec![json!(5)],
            };
            call(host, "receiver::configure", &[json!(7)]);
            assert_eq!(run(host, deliver()), 12);

            // 两条实参相同的消息，只有第一条已经接纳。它的回调阻止换版。
            let operation = run(
                host,
                Command::Begin {
                    entry: entry.into(),
                },
            )
            .as_u64()
            .unwrap();
            call(host, "receiver::update", &[]);
            assert_eq!(call(host, "receiver::status", &[]), "Blocked");
            assert_eq!(
                run(
                    host,
                    Command::Complete {
                        id: operation,
                        args: vec![json!(5)]
                    }
                ),
                12
            );
            assert_eq!(run(host, Command::Status)["generation"], 0);

            // 请求只尝试一次。明确重试后，原注册号进入新程序。
            call(host, "receiver::update", &[]);
            assert_eq!(call(host, "receiver::status", &[]), "Adopted");
            assert_eq!(run(host, deliver()), 17);
            call(host, "receiver::configure", &[json!(1)]);
            assert_eq!(run(host, deliver()), 11);
            run(host, Command::Release { id });
            let saved = Release::decode(&run(host, Command::Export).to_string()).unwrap();
            assert_ne!(base.version(), saved.version());
            let mut restored = Host::open(saved).unwrap();
            call(&mut restored, "receiver::configure", &[json!(7)]);
            assert_eq!(call(&mut restored, entry, &[json!(5)]), 17);
        },
    );
}

#[test]
fn direct_task_admission_pins_the_old_version_and_faults_roll_back_only_the_resumption() {
    use faux_pipeline::evolution::Error;
    let text = format!(
        "{NOTEBOOK}\n{}",
        r#"
var divisor:i32=0
fn recover() { divisor=2 }
fn value()->i32 { after_resume }
task delayed() { after_resume=3; yield; after_resume+=5; after_resume+=8/divisor }"#
    );
    exercise(&text, |host, base, _| {
        let work = |name: &str, args: Value| {
            serde_json::from_value(json!({
                "work":{"entry":format!("notebook::{name}"),"args":args}
            }))
            .unwrap()
        };
        let task = "notebook::change_after_wait";
        for cmd in [
            invoke(task, &[json!(9)]),
            Command::Begin { entry: task.into() },
            work("change_after_wait", json!(["bad"])),
        ] {
            assert!(host.dispatch(cmd, None).is_err());
        }
        assert_eq!(call(host, "notebook::status", &[]), "Unknown");
        assert_eq!(run(host, Command::Status)["blockers"], json!([]));
        assert_eq!(
            run(host, work("change_after_wait", json!([9]))),
            json!({"status":"Suspended"})
        );
        assert_eq!(call(host, "notebook::status", &[]), "Pending");
        let patch = base
            .change(&json!([{"revise":"notebook::score","body":"{ n+3 }"}]))
            .unwrap();
        for cmd in [Command::Adopt(patch), Command::Export] {
            assert!(matches!(host.dispatch(cmd, None), Err(Error::Blocked(_))));
        }
        assert_eq!(run(host, Command::Drain)["generation"], 1);
        assert_eq!(call(host, "notebook::value", &[]), 4);
        assert_eq!(call(host, "notebook::status", &[]), "Adopted");
        assert_eq!(
            run(host, work("score", json!([1]))),
            json!({"status":"Completed","value":11})
        );
        assert_eq!(
            run(host, work("delayed", json!([]))),
            json!({"status":"Suspended"})
        );
        assert!(matches!(
            host.dispatch(Command::Drain, None),
            Err(Error::Fault(_))
        ));
        assert_eq!(call(host, "notebook::value", &[]), 3);
        assert!(matches!(
            host.dispatch(Command::Export, None),
            Err(Error::Blocked(_))
        ));
        call(host, "notebook::recover", &[]);
        assert_eq!(run(host, Command::Drain)["blockers"], json!([]));
        assert_eq!(call(host, "notebook::value", &[]), 12);
    });
}

#[test]
fn only_an_actual_closure_in_the_return_value_blocks_the_requests_own_publication() {
    let text = format!(
        "{NOTEBOOK}\n{}",
        r#"
struct Batch { calls:[escaping fn(i32)->i32] }
fn emit_batch(keep:bool)->Batch {
    revise(5)
    if keep {
        let f:escaping fn(i32)->i32 = fn(x:i32) { score(x) }
        return Batch { calls:[f] }
    }
    Batch { calls:[] }
}
fn run(batch:Batch)->i32 {
    let f=batch.calls[0]
    f(3)
}"#
    );
    exercise(&text, |host, _, _| {
        let result = call(host, "notebook::emit_batch", &[json!(true)]);
        let id = result["calls"][0]["$closure"].as_u64().unwrap();
        assert_eq!(call(host, "notebook::status", &[]), "Blocked");
        assert_eq!(call(host, "notebook::run", &[result]), 4);
        run(host, Command::Release { id });
        assert_eq!(
            call(host, "notebook::emit_batch", &[json!(false)]),
            json!({"calls":[]})
        );
        assert_eq!(call(host, "notebook::status", &[]), "Adopted");
        assert_eq!(call(host, "notebook::score", &[json!(3)]), 9);
    });
}

#[test]
fn closure_arguments_outlive_an_external_call_or_the_queue_that_published_them() {
    use faux_pipeline::evolution::Error;
    use std::sync::{Arc, Mutex};
    let text = format!(
        "{NOTEBOOK}\n{}",
        r#"
extern fn reflect(f:escaping fn(i32)->i32)->escaping fn(i32)->i32
extern fn publish(f:escaping fn(i32)->i32)
fn make(n:i32)->escaping fn(i32)->i32 { fn(x:i32) { score(x)+n } }
fn use_it(f:escaping fn(i32)->i32)->i32 { f(3) }
fn relay()->i32 { let f=reflect(make(4)); f(3) }
fn emit_bad(n:i32)->i32 { publish(make(n)); 1/(n-n) }
task emit_later() { yield; revise(2); publish(make(7)) }
fn emit_now() { revise(2); publish(make(6)) }
"#
    );
    exercise(&text, |host, _, _| {
        let held = Arc::new(Mutex::new(Value::Null));
        let captured = held.clone();
        let command = invoke("notebook::relay", &[]);
        let result = host
            .dispatch(
                command,
                Some(Arc::new(move |entry, args| {
                    assert_eq!(entry, "notebook::reflect");
                    *captured.lock().unwrap() = args[0].clone();
                    Some(Ok(args[0].clone()))
                })),
            )
            .unwrap();
        assert_eq!(result, 8);
        let f = held.lock().unwrap().clone();
        let id = f["$closure"].as_u64().unwrap();
        assert_eq!(call(host, "notebook::use_it", &[f.clone()]), 8);
        assert!(matches!(
            host.dispatch(Command::Export, None),
            Err(Error::Blocked(_))
        ));
        run(host, Command::Release { id });
        assert!(matches!(
            host.dispatch(
                invoke("notebook::relay", &[]),
                Some(Arc::new(move |_, _| Some(Ok(f.clone()))))
            ),
            Err(Error::Fault(_))
        ));
        // 回调已实际发生，宿主拿到的参数仍须释放。
        let pending = run(host, Command::Status)["closures"][0].as_u64().unwrap();
        run(host, Command::Release { id: pending });
        assert!(matches!(
            host.dispatch(invoke("notebook::emit_bad", &[json!(2)]), None),
            Err(Error::Fault(_))
        ));
        assert_eq!(run(host, Command::Requests), json!([]));
        assert_eq!(run(host, Command::Status)["closures"], json!([]));
        for (entry, expected) in [("notebook::emit_now", 10), ("notebook::emit_later", 11)] {
            let result = run(
                host,
                Command::Work {
                    entry: entry.into(),
                    args: vec![],
                },
            );
            if result["status"] == "Suspended" {
                run(host, Command::Drain);
            }
            assert_eq!(call(host, "notebook::status", &[]), "Blocked");
            let requests = run(host, Command::Requests);
            let f = requests[0]["args"][0].clone();
            let id = f["$closure"].as_u64().unwrap();
            assert_eq!(requests, json!([{"call":"notebook::publish","args":[f]}]));
            assert_eq!(call(host, "notebook::use_it", &[f]), expected);
            run(host, Command::Release { id });
            assert_eq!(run(host, Command::Status)["blockers"], json!([]));
        }
        call(host, "notebook::revise", &[json!(2)]);
        assert_eq!(call(host, "notebook::status", &[]), "Adopted");
    });
}

#[test]
fn submitted_io_outlives_a_fault_without_committing_the_failed_work() {
    use faux_pipeline::evolution::Error;
    use std::time::{Duration, Instant};
    let text = concat!(
        include_str!("../../../examples/evolving/io.fox"),
        r#"
var attempts:i32=0
var divisor:i32=0
fn recover() { divisor=1 }
task retrieve(id:i64) {
    yield
    cancel(id)
    attempts+=1/divisor
}
fn count()->i32 { attempts }
fn fail(path:Text, n:i32)->i32 {
    attempts+=1
    save(path,[1,127,255])
    attempts/n
}
"#
    );
    let path = std::env::temp_dir().join(format!("faux-fault-write-{}.dat", std::process::id()));
    exercise(text, |host, base, _| {
        let change = base
            .change(&json!([{"revise":"client::count","body":"{ attempts+2 }"}]))
            .unwrap();
        let command = invoke("client::fail", &[json!(path), json!(0)]);
        assert!(matches!(host.dispatch(command, None), Err(Error::Fault(_))));
        assert_eq!(call(host, "client::count", &[]), 0);
        assert_eq!(call(host, "client::pending", &[]), json!([1]));
        assert_eq!(run(host, Command::Requests), json!([]));
        for action in [Command::Adopt(change.clone()), Command::Export] {
            assert!(matches!(host.dispatch(action, None),
                Err(Error::Blocked(paths)) if paths.len() == 1
                    && paths[0].contains("std.io::write_file #1")));
        }
        assert_eq!(run(host, Command::Status)["generation"], 0);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let status = call(host, "client::result", &[json!(1)]);
            if status != json!({"Pending":1}) {
                assert_eq!(status, json!({"Ok":[]}));
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(std::fs::read(&path).unwrap(), [1, 127, 255]);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(run(host, Command::Adopt(change))["generation"], 1);
        assert_eq!(call(host, "client::count", &[]), 2);
        assert_eq!(call(host, "client::pending", &[]), json!([]));
        assert_eq!(
            call(host, "client::cancel", &[json!(1)]),
            json!({"Unknown":1})
        );
        assert_eq!(call(host, "client::time", &[]), json!({"Ok":2}));
        let settled = call(host, "client::cancel", &[json!(2)]);
        assert!(settled == json!({"Cancelled":2}) || settled["Ok"].is_array());
        assert_eq!(
            call(host, "client::result", &[json!(2)]),
            json!({"Unknown":2})
        );
        assert_eq!(call(host, "client::load", &[json!(path)]), json!({"Ok":3}));
        let work = Command::Work {
            entry: "client::retrieve".into(),
            args: vec![json!(3)],
        };
        assert_eq!(run(host, work), json!({"status":"Suspended"}));
        assert!(matches!(
            host.dispatch(Command::Drain, None),
            Err(Error::Fault(_))
        ));
        assert_eq!(call(host, "client::pending", &[]), json!([3]));
        call(host, "client::recover", &[]);
        run(host, Command::Drain);
        assert_eq!(call(host, "client::count", &[]), 3);
        assert_eq!(call(host, "client::pending", &[]), json!([]));
        assert_eq!(run(host, Command::Status)["blockers"], json!([]));
    });
}

#[test]
fn trial_replays_io_and_faults_in_order_without_touching_the_host_or_replacing_live_progress() {
    use faux_pipeline::evolution::Error;
    use std::sync::Arc;
    let text = concat!(
        include_str!("../../../examples/evolving/io.fox"),
        r#"
var total:i32=0
fn add(n:i32)->i32 { total+=n; total }
extern fn bonus(n:i32)->i32
task late() { yield; total+=bonus(total) }
fn make(n:i32)->escaping fn(i32)->i32 { fn(x:i32){x+n} }
fn apply(f:escaping fn(i32)->i32)->i32 { f(5) }
struct Box { hooks:[escaping fn(i32)->i32] = [] }
var saved:Box=default
fn attach() { saved.hooks=[make(9)] }
"#
    );
    let path = std::env::temp_dir().join(format!("faux-no-trial-write-{}.dat", std::process::id()));
    assert!(!path.exists());
    exercise(text, |host, base, _| {
        let change = base
            .change(&json!([{"revise":"client::add","body":"{ total+=2*n; total }"}]))
            .unwrap();
        let cmd = |v: Value| serde_json::from_value::<Command>(v).unwrap();
        let start =
            |replay: Value| cmd(json!({"trial":{"generation":0,"change":change,"replay":replay}}));
        let step = |id: &Value, name: &str, args: Value| {
            cmd(json!({"trial_work":{"id":id,"entry":format!("client::{name}"),"args":args}}))
        };
        let status = |id: &Value| cmd(json!({"trial_status":{"id":id}}));
        let state = |id: &Value| cmd(json!({"trial_snapshot":{"id":id}}));
        let drain = |id: &Value| cmd(json!({"trial_drain":{"id":id}}));
        let promote = |id: &Value| cmd(json!({"promote":{"id":id}}));
        let data = json!([path, [65, 66]]);
        let write = json!({"entry":"std.io::write_file","args":data,"result":{"Ok":{"Ok":17}}});
        assert_eq!(call(host, "client::add", &[json!(3)]), 3);
        let refused = run(host, start(json!([write])));
        let missing = host.dispatch(step(&refused, "save", json!([path, [66]])), None);
        assert!(matches!(missing, Err(Error::Unavailable(_))), "{missing:?}");
        assert_eq!(run(host, status(&refused))["remaining"], 1);
        assert!(matches!(
            host.dispatch(step(&refused, "add", json!([10])), None),
            Err(Error::Unavailable(_))
        ));
        assert_eq!(run(host, state(&refused))["resources"]["client::total"], 3);
        assert!(matches!(
            host.dispatch(promote(&refused), None),
            Err(Error::Unavailable(_))
        ));
        let bad_layout = run(
            host,
            start(json!([{"entry":"std.io::unix_millis","args":[],"result":{"Ok":"bad"}}])),
        );
        assert!(matches!(
            host.dispatch(step(&bad_layout, "time", json!([])), None),
            Err(Error::Unavailable(_))
        ));
        assert_eq!(run(host, status(&bad_layout))["remaining"], 1);

        let id = run(
            host,
            start(json!([
                write,
                {"entry":"std.io::poll_io","args":[17],"result":{"Ok":{"Ok":[67]}}},
                {"entry":"client::bonus","args":[7],"result":{"Err":"offline"}},
                {"entry":"client::bonus","args":[7],"result":{"Ok":8}}
            ])),
        );
        let planned = run(host, status(&id));
        assert_eq!(planned["version"], base.derive(&change).unwrap().version());
        let saved = host
            .dispatch(
                step(&id, "save", data),
                Some(Arc::new(|_, _| panic!("trial called live service"))),
            )
            .unwrap();
        assert_eq!(saved["value"], json!({"Ok":17}));
        assert_eq!(
            run(host, step(&id, "result", json!([17])))["value"],
            json!({"Ok":[67]})
        );
        assert_eq!(run(host, step(&id, "add", json!([2])))["value"], 7);
        assert_eq!(
            run(host, step(&id, "late", json!([])))["status"],
            "Suspended"
        );
        assert!(matches!(
            host.dispatch(drain(&id), None),
            Err(Error::Fault(_))
        ));
        assert_eq!(run(host, status(&id))["remaining"], 1);
        assert_eq!(run(host, state(&id))["resources"]["client::total"], 7);
        assert_eq!(run(host, drain(&id))["remaining"], 0);
        assert_eq!(run(host, state(&id))["resources"]["client::total"], 15);
        let f = run(host, step(&id, "make", json!([6])))["value"].clone();
        assert_eq!(run(host, step(&id, "apply", json!([f])))["value"], 11);
        assert_eq!(
            host.dispatch(invoke("client::apply", &[f.clone()]), None),
            Err(Error::Stale)
        );
        run(
            host,
            cmd(json!({"trial_release":{"id":id,"closure":f["$closure"]}})),
        );
        run(host, step(&id, "attach", json!([])));
        let stored = run(host, status(&id));
        assert_eq!(stored["closures"], json!([]));
        let roots = run(host, cmd(json!({"trial_roots":{"id":id}})));
        assert_eq!(roots["version"], stored["version"]);
        assert_eq!(roots["resources"]["client::saved"], "client::Box");
        assert_eq!(run(host, status(&id)), stored);
        assert!(
            stored["stored_blockers"][0]
                .as_str()
                .unwrap()
                .contains("client::saved.hooks.0")
        );
        assert_eq!(run(host, Command::Status)["stored_blockers"], json!([]));
        let copied = run(host, state(&id))["resources"]["client::saved"]["hooks"][0].clone();
        let closure = copied["$closure"].as_u64().unwrap();
        assert_eq!(run(host, step(&id, "apply", json!([copied])))["value"], 14);
        run(
            host,
            cmd(json!({"trial_release":{"id":id,"closure":closure}})),
        );
        assert_eq!(run(host, status(&id))["closures"], json!([]));
        assert!(!path.exists());
        assert_eq!(call(host, "client::pending", &[]), json!([]));
        assert_eq!(call(host, "client::add", &[json!(1)]), 4);
        assert_eq!(run(host, promote(&id))["generation"], 1);
        assert_eq!(call(host, "client::add", &[json!(1)]), 6);
        for branch in [refused, bad_layout, id] {
            assert_eq!(host.dispatch(promote(&branch), None), Err(Error::Stale));
            run(host, cmd(json!({"release":{"id":branch}})));
            assert_eq!(host.dispatch(status(&branch), None), Err(Error::Stale));
        }
        assert_eq!(run(host, Command::Status)["trials"], json!([]));
    });
}

#[test]
fn a_branch_that_updated_itself_is_not_the_original_candidate() {
    use faux_pipeline::evolution::Error;
    exercise(NOTEBOOK, |host, base, _| {
        let change = base
            .change(&json!([{"revise":"notebook::score","body":"{ n+4 }"}]))
            .unwrap();
        let id = run(
            host,
            Command::Trial {
                generation: 0,
                change,
                migration: Default::default(),
                replay: Default::default(),
            },
        )
        .as_u64()
        .unwrap();
        let planned = run(host, Command::TrialStatus { id });
        let call_branch = |name: &str| Command::TrialWork {
            id,
            entry: format!("notebook::{name}"),
            args: vec![json!(1)],
        };
        assert_eq!(run(host, call_branch("revise"))["value"], 5);
        let revised = run(host, Command::TrialStatus { id });
        assert_ne!(revised["version"], planned["version"]);
        assert_eq!(revised["base_version"], base.version());
        assert_eq!(revised["base_generation"], 0);
        assert_eq!(revised["candidate_version"], planned["version"]);
        assert_eq!(revised["generation"], 1);
        let entry = "notebook::score";
        let command = |input| serde_json::from_value(input).unwrap();
        let online = run(host, Command::Report);
        let branch = run(host, command(json!({"trial_report":{"id":id}})));
        assert_eq!(online["version"], base.version());
        assert_eq!(branch["version"], revised["version"]);
        let frames = json!({"trial_frames":{"id":id,"region":entry}});
        let selection = run(host, command(frames.clone()));
        assert_eq!(selection["executionId"], branch["execution_id"]);
        assert_eq!(selection["version"], branch["version"]);
        let root = run(host, command(json!({"frames":{"region":entry}})));
        assert_eq!(root["executionId"], online["execution_id"]);
        assert_ne!(selection["executionId"], root["executionId"]);
        let inspect = command(json!({"trial_inspect":{"id":id,"name":entry}}));
        let info = run(host, inspect);
        assert_eq!(info["layers"][0]["id"], "extra::bonus");
        let query = Command::TrialWork {
            id,
            entry: "notebook::describe".into(),
            args: vec![json!(entry)],
        };
        let own = run(host, query);
        assert_eq!(
            serde_json::from_str::<Value>(own["value"].as_str().unwrap()).unwrap(),
            info
        );
        assert_eq!(
            run(host, command(json!({"trial_inspect":{"id":id}})))["version"],
            branch["version"]
        );
        assert_eq!(run(host, Command::TrialStatus { id }), revised);
        assert_eq!(run(host, call_branch("score"))["value"], 6);
        assert_eq!(
            host.dispatch(Command::Promote { id }, None),
            Err(Error::Stale)
        );
        assert_eq!(call(host, "notebook::score", &[json!(1)]), 2);
        assert_eq!(run(host, Command::Status)["generation"], 0);
        run(host, Command::Release { id });
        assert_eq!(host.dispatch(command(frames), None), Err(Error::Stale));
    });
}

#[test]
fn an_application_can_republish_the_deep_expression_it_adopted() {
    let sum = vec!["n"; 60].join(" + ");
    let module = format!("module edits : sim\npatch sum on notebook.score {{ replace(n) {{ {sum} }} }}");
    let edits = json!([{"add":module}]);
    exercise(NOTEBOOK, |host, base, _| {
        let arguments = [json!(edits.to_string())];
        assert_eq!(call(host, "notebook::compose", &arguments), 2);
        assert_eq!(call(host, "notebook::status", &[]), "Adopted");
        assert_eq!(call(host, "notebook::score", &[json!(7)]), 420);
        let encoded = run(host, Command::Export).to_string();
        let reopened = Release::decode(&encoded).unwrap();
        assert_eq!(base.edit(&edits).unwrap().version(), reopened.version());
        let mut fresh = Host::open(reopened).unwrap();
        assert_eq!(call(&mut fresh, "notebook::score", &[json!(9)]), 540);
    });
}

#[test]
fn io_receipts_and_local_cancellation_commit_with_the_calling_segment() {
    use faux_pipeline::evolution::Error;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::mpsc,
        time::{Duration, Instant},
    };
    let text = concat!(
        include_str!("../../../examples/evolving/io.fox"),
        r#"
var received:i32=0
var ticket:i64=0
fn value()->i32 { received }
fn abandon(id:i64,n:i32)->i32 {
    cancel(id)
    received+=1
    received/n
}
fn failed_read(n:i32)->i32 { received+=1; received/n }
fn attempt(id:i64,n:i32)->i32 {
    match result(id) {
        Completion.Ok(bytes) => failed_read(n),
        _ => 0
    }
}
struct Receipts { first:Completion, again:Completion, waiting:[i64] }
fn finish(id:i64)->Receipts {
    let answer=result(id)
    ticket=request_adoption(patch_integer("update::raise", "client::value", "$entry", "add", 9))
    Receipts { first:answer, again:result(id), waiting:pending() }
}
fn status()->Text { read_property(adoption_result(ticket), "/status") }
"#
    )
    .replace("use std.io.*", "use std.io.*\nuse std.program.*");
    exercise(&text, |host, base, _| {
        let change = base
            .change(&json!([{"add": "module later : sim
use std.io.*
patch consume on client.result { replace(id) { poll_io(id) } }
patch stop on client.cancel { replace(id) { cancel_io(id) } }"}]))
            .unwrap();
        assert_eq!(run(host, Command::Adopt(change))["generation"], 1);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = json!(listener.local_addr().unwrap().to_string());
        let (send, receive) = mpsc::channel();
        let remote = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut data = Vec::new();
            socket.read_to_end(&mut data).unwrap();
            assert_eq!(data, b"PING");
            receive.recv_timeout(Duration::from_secs(10)).unwrap();
            socket.write_all(b"OK").unwrap();
        });
        assert_eq!(call(host, "client::send", &[peer]), json!({"Ok":1}));
        let attempt = |name: &str| invoke(name, &[json!(1), json!(0)]);
        assert!(matches!(
            host.dispatch(attempt("client::abandon"), None),
            Err(Error::Fault(_))
        ));
        let pending = call(host, "client::pending", &[]);
        send.send(()).unwrap();
        remote.join().unwrap();
        assert_eq!(pending, json!([1]), "取消所在段失败，操作仍可领取");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match host.dispatch(attempt("client::attempt"), None) {
                Err(Error::Fault(_)) => break,
                Ok(value) if value == 0 && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(1))
                }
                other => panic!("等待 TCP 结果：{other:?}"),
            }
        }
        assert_eq!(call(host, "client::value", &[]), 0);
        assert_eq!(call(host, "client::pending", &[]), json!([1]));
        assert!(matches!(
            host.dispatch(Command::Export, None),
            Err(Error::Blocked(_))
        ));
        assert_eq!(
            call(host, "client::finish", &[json!(1)]),
            json!({"first":{"Ok":[79,75]},"again":{"Unknown":1},"waiting":[]})
        );
        assert_eq!(call(host, "client::status", &[]), "Adopted");
        assert_eq!(call(host, "client::value", &[]), 9);
        assert_eq!(
            call(host, "client::result", &[json!(1)]),
            json!({"Unknown":1})
        );
        assert_eq!(run(host, Command::Status)["blockers"], json!([]));
    });
}

#[test]
fn child_cancellation_settles_io_before_switching_the_callers_version() {
    exercise(
        include_str!("../../../examples/evolving/cleanup.fox"),
        |host, base, _| {
            use faux_pipeline::evolution::Error;
            // 更换关闭操作的实现，覆盖来自解释器或 JIT 的清理。
            let change = base
                .change(&json!([{"add": "module tracing : sim
patch release on sampling.close { around(id) { next(id) } }"}]))
                .unwrap();
            assert_eq!(run(host, Command::Adopt(change))["generation"], 1);
            assert_eq!(call(host, "sampling::revise", &[]), json!({"Ok":1}));
            assert_eq!(run(host, Command::Drain)["generation"], 1);
            assert_eq!(call(host, "sampling::pending", &[]), json!([1]));
            assert_eq!(call(host, "sampling::stop", &[json!(1)]), true);
            let waiting = run(host, Command::Drain);
            assert_eq!(waiting["generation"], 1);
            assert!(
                waiting["blockers"]
                    .to_string()
                    .contains("取消清理 sampling::close"),
                "{waiting}"
            );
            assert_eq!(call(host, "sampling::pending", &[]), json!([1]));
            assert_eq!(call(host, "sampling::status", &[]), "Pending");
            assert!(matches!(
                host.dispatch(Command::Export, None),
                Err(Error::Blocked(_))
            ));
            assert_eq!(run(host, Command::Drain)["generation"], 2);
            assert_eq!(call(host, "sampling::pending", &[]), json!([]));
            assert_eq!(call(host, "sampling::status", &[]), "Adopted");
            assert_eq!(call(host, "sampling::spent", &[]), 1);
            assert_eq!(
                call(host, "sampling::result", &[json!(1)]),
                json!({"Cancelled":1})
            );
            assert_eq!(call(host, "sampling::launch", &[]), json!({"Ok":2}));
            run(host, Command::Drain);
            assert_eq!(call(host, "sampling::pending", &[]), json!([2]));
            assert_eq!(run(host, Command::Drain)["blockers"], json!([]));
            assert_eq!(call(host, "sampling::spent", &[]), 6);
            assert_eq!(call(host, "sampling::pending", &[]), json!([]));
            assert!(call(host, "sampling::result", &[json!(2)])["Done"].is_string());
            run(host, Command::Export);
        },
    );
}

#[test]
fn replay_matches_the_concrete_call_even_when_both_arguments_are_the_same_json_number() {
    use faux_pipeline::evolution::Error;
    let text = "module calc : sim
use std.program.*
extern fn external<T>(x:T)->T
var count:i32=0
fn read(n:i32)->i32 { count+=1; external(n) }
fn describe()->Text { inspect_definition(\"calc::external\") }
fn revise(s:Text)->i64 { request_adoption(build_change(s)) }";
    exercise(text, |host, base, _| {
        let edit =
            json!([{"add":"module update : sim\nuse calc.*\nfn wide(t:i64)->i64 { external(t) }"}]);
        let (change, next) = base.preview(&edit).unwrap();
        let info = next.inspect("calc::external").unwrap();
        let layout = |ty: &str| json!({"params":[ty],"result":ty});
        let layouts = info["externalLayouts"].as_array().unwrap();
        assert_eq!(layouts.len(), 2);
        for ty in ["i32", "i64"] {
            assert!(layouts.contains(&layout(ty)));
        }
        let original = base.inspect("calc::external").unwrap();
        assert_eq!(original["externalLayouts"], json!([layout("i32")]));
        let start = |host: &mut Host, replay: Value| {
            let command = json!({"trial":{"generation":0,"change":change,"replay":replay}});
            run(host, serde_json::from_value(command).unwrap()).as_u64().unwrap()
        };
        let work = |id, entry: &str, args| Command::TrialWork {
            id,
            entry: entry.to_owned(),
            args,
        };
        let read = |id| work(id, "calc::read", vec![json!(1)]);
        let record = |ty: &str, result: Value| json!({"entry":"calc::external","layout":layout(ty),"args":[1],"result":result});
        // 即使记录中的值在两份签名下都能通过，参数、结果也须来自实际调用点。
        for wrong in [
            record("i64", json!({"Ok":5})),
            record("i64", json!({"Err":"wrong call"})),
            record("i32", json!({"Ok":2147483648_i64})),
            json!({"entry":"calc::external","layout":{"params":["i32"],"result":"i64"},"args":[1],"result":{"Ok":5}}),
        ] {
            let id = start(host, json!([wrong]));
            assert!(matches!(
                host.dispatch(read(id), None),
                Err(Error::Unavailable(_))
            ));
            assert_eq!(run(host, Command::TrialStatus { id })["remaining"], 1);
            assert_eq!(
                run(host, Command::TrialSnapshot { id })["resources"]["calc::count"],
                0
            );
            assert!(matches!(
                host.dispatch(Command::Promote { id }, None),
                Err(Error::Unavailable(_))
            ));
            run(host, Command::Release { id });
        }
        let id = start(
            host,
            json!([
                record("i32",json!({"Err":"offline"})),
                record("i32",json!({"Ok":5})),
                record("i64",json!({"Ok":2147483648_i64})),
                {"entry":"calc::external","args":[1],"result":{"Ok":7}}
            ]),
        );
        let own = run(host, work(id, "calc::describe", vec![]));
        assert_eq!(
            serde_json::from_str::<Value>(own["value"].as_str().unwrap()).unwrap(),
            info
        );
        assert!(matches!(
            host.dispatch(read(id), None),
            Err(Error::Fault(_))
        ));
        assert_eq!(run(host, Command::TrialStatus { id })["remaining"], 3);
        assert_eq!(run(host, read(id))["value"], 5);
        assert_eq!(
            run(host, work(id, "update::wide", vec![json!(1)]))["value"],
            2147483648_i64
        );
        let undo = json!([{"remove":"update"}]);
        run(
            host,
            work(id, "calc::revise", vec![json!(undo.to_string())]),
        );
        assert_eq!(
            run(host, Command::TrialStatus { id })["version"],
            base.version()
        );
        assert_eq!(run(host, read(id))["value"], 7);
        assert_eq!(
            run(host, Command::TrialSnapshot { id })["resources"]["calc::count"],
            2
        );
        assert_eq!(run(host, Command::TrialStatus { id })["remaining"], 0);
        assert_eq!(
            host.dispatch(Command::Promote { id }, None),
            Err(Error::Stale)
        );
        let ok = start(host, json!([record("i32", json!({"Ok":6}))]));
        assert_eq!(run(host, read(ok))["value"], 6);
        assert_eq!(
            run(host, Command::Promote { id: ok })["version"],
            next.version()
        );
        assert_eq!(run(host, Command::Snapshot)["resources"]["calc::count"], 0);
    });
}

#[test]
fn a_running_program_edits_a_single_part_of_its_body_and_rechecks_the_result() {
    exercise(NOTEBOOK, |host, base, _| {
        let pointer = "/block/stmts/0/kind/Expr/kind/Str";
        let edit = |host: &mut Host, version: &str, path: &str, text: &str| {
            call(
                host,
                "notebook::edit_text",
                &[json!(version), json!("notebook::caption"), json!(path), json!(text)],
            )
        };
        let caption = |host: &mut Host| call(host, "notebook::caption", &[]);
        assert_eq!(caption(host), "before");
        for path in ["/missing", "/block/stmts/0/kind/Expr/kind"] {
            let error = edit(host, base.version(), path, "no");
            let message: Value = serde_json::from_str(error.as_str().unwrap()).unwrap();
            assert!(message["error"].is_string(), "{message}");
            assert_eq!(run(host, Command::Status)["generation"], 0);
            assert_eq!(call(host, "notebook::status", &[]), "Unknown");
        }
        let text = "一行\n\"new\"\\end\t🚀";
        assert_eq!(edit(host, base.version(), pointer, text), "Pending");
        assert_eq!(call(host, "notebook::status", &[]), "Adopted");
        assert_eq!(caption(host), text);
        assert_eq!(edit(host, base.version(), pointer, "old"), "Stale");
        assert_eq!(caption(host), text);
        let release = Release::decode(&run(host, Command::Export).to_string()).unwrap();
        let old = base.inspect("notebook::caption").unwrap();
        let new = release.inspect("notebook::caption").unwrap();
        assert_eq!(new["origin"], old["origin"]);
        assert_ne!(new["revision"], old["revision"]);
        assert_eq!(new["introducedBody"], old["editableBody"]);
        let mut next = Host::open(release.clone()).unwrap();
        assert_eq!(caption(&mut next), text);
        assert_eq!(edit(&mut next, release.version(), pointer, "again"), "Pending");
        assert_eq!(caption(&mut next), "again");
    });
}

#[test]
fn committed_prints_are_delivered_once_across_publication_and_stay_out_of_trials() {
    let source = r#"module stream : sim
        fn send(text:Text, n:i32)->i32 { print(text); 12/n }
        task split() { print("first"); yield; print("second") }"#;
    exercise(source, |host, base, _| {
        let output = |host: &mut Host| run(host, serde_json::from_str(r#""output""#).unwrap());
        let send = |host: &mut Host, word: &str, n: i32| {
            host.dispatch(invoke("stream::send", &[json!(word), json!(n)]), None)
        };
        assert_eq!(send(host, "one", 2).unwrap(), 6);
        assert_eq!(run(host, Command::Requests), json!([]));
        assert!(matches!(send(host, "lost", 0), Err(faux_pipeline::evolution::Error::Fault(_))));
        let patch = base.change(&json!([{"revise":"stream::send",
            "body":r#"{ print("new " + text); 24/n }"#}])).unwrap();
        let branch = run(host, Command::Trial {
            generation: 0,
            change: patch.clone(),
            migration: Default::default(),
            replay: Default::default(),
        }).as_u64().unwrap();
        let reply = run(host, Command::TrialWork {
            id: branch,
            entry: "stream::send".into(),
            args: vec![json!("branch"), json!(2)],
        });
        assert_eq!(reply["output"], json!(["new branch"]));
        run(host, Command::Adopt(patch));
        assert_eq!(send(host, "two", 3).unwrap(), 8);
        assert_eq!(output(host), json!(["one", "new two"]));
        assert_eq!(output(host), json!([]));
        let first = run(host, Command::Work { entry: "stream::split".into(), args: vec![] });
        assert_eq!(first["status"], "Suspended");
        assert_eq!(output(host), json!(["first"]));
        run(host, Command::Drain);
        assert_eq!(output(host), json!(["second"]));
        assert_eq!(output(host), json!([]));
    });
}

#[test]
fn queued_generic_calls_keep_their_signature_and_sending_version_until_collection() {
    let text = r#"
module log : sim
use std.program.*
extern fn post<T>(x:T)
extern fn empty<T>()->T
struct First {}
struct Second {}
fn revise(change:Text) {
    post(1)
    let _=request_adoption(change)
}
fn fail(n:i32)->i32 { post(7); 1/n }
"#;
    exercise(text, |host, base, backend| {
        let edit = json!([{"add":"module more : sim
use log.*
task later(n:i64) {
    post(n)
    let a:First=empty()
    yield
    let b:Second=empty()
}"}]);
        let patch = base.change(&edit).unwrap();
        let next = base.derive(&patch).unwrap();
        let undo = next.change(&json!([{"remove":"more"}])).unwrap();
        call(host, "log::revise", &[json!(json!(patch).to_string())]);
        assert_eq!(run(host, Command::Status)["version"], next.version());
        assert_eq!(
            run(
                host,
                Command::Work {
                    entry: "more::later".into(),
                    args: vec![json!(1)],
                }
            )["status"],
            "Suspended"
        );
        assert!(
            host.dispatch(invoke("log::fail", &[json!(0)]), None)
                .is_err()
        );
        run(host, Command::Drain);
        run(host, Command::Adopt(undo));
        assert_eq!(run(host, Command::Status)["generation"], 2);
        if backend != "reference" {
            assert!(matches!(
                host.dispatch(Command::Checkpoint, None),
                Err(faux_pipeline::evolution::Error::Blocked(_))
            ));
        }
        let typed = || serde_json::from_value(json!("typed_requests")).unwrap();
        let info = next.inspect("log::empty").unwrap();
        let layout = |name: &str| {
            let item = info["externalLayouts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["result"] == name)
                .unwrap();
            assert!(item["schema"].is_string() && item["params"] == json!([]));
            item
        };
        assert_eq!(
            run(host, typed()),
            json!([
                {"generation":0,"version":base.version(),"call":"log::post","args":[1],
                 "layout":{"params":["i32"],"result":"unit"}},
                {"generation":1,"version":next.version(),"call":"log::post","args":[1],
                 "layout":{"params":["i64"],"result":"unit"}},
                {"generation":1,"version":next.version(),"call":"log::empty","args":[],
                 "layout":layout("log::First")},
                {"generation":1,"version":next.version(),"call":"log::empty","args":[],
                 "layout":layout("log::Second")},
            ])
        );
        assert_eq!(run(host, Command::Requests), json!([]));
        if backend != "reference" {
            run(host, Command::Checkpoint);
        }
        assert_eq!(call(host, "log::fail", &[json!(1)]), 1);
        assert_eq!(
            run(host, Command::Requests),
            json!([{"call":"log::post","args":[7]}])
        );
        assert_eq!(run(host, typed()), json!([]));
    });
}

#[test]
fn replay_rechecks_the_published_type_of_an_empty_result_after_a_branch_updates_itself() {
    use faux_pipeline::evolution::Error;
    let text = "module api : sim
use std.program.*
struct Row { data:i32 }
extern fn fetch()->[Row]
fn read()->[Row] { fetch() }
fn more(edits:Text)->i64 { request_adoption(build_change(edits)) }
fn limit()->i32 { 1 }";
    exercise(text, |host, base, _| {
        let old = base.inspect("api::fetch").unwrap()["externalLayouts"][0].clone();
        assert_eq!(old["result"], "array<api::Row>");
        assert!(old["schema"].is_string());
        let record = json!({"entry":"api::fetch","args":[],"result":{"Ok":[]},"layout":old});
        let start = |host: &mut Host, edits: &Value| {
            let change = base.change(edits).unwrap();
            let command =
                json!({"trial":{"generation":0,"change":change,"replay":[record,record]}});
            run(host, serde_json::from_value(command).unwrap())
                .as_u64()
                .unwrap()
        };
        let read = |id| Command::TrialWork {
            id,
            entry: "api::read".into(),
            args: vec![],
        };
        let extended =
            json!([{"add":"module fields : sim\nuse api.*\nextend Row { active:bool=true }"}]);
        for edits in [
            extended.clone(),
            json!([{"remove":"api"},{"add":text,"path":"other.fox"}]),
        ] {
            let id = start(host, &edits);
            let current = run(
                host,
                Command::TrialInspect {
                    id,
                    name: "api::fetch".into(),
                },
            );
            assert_eq!(current["externalLayouts"][0]["result"], old["result"]);
            assert_ne!(current["externalLayouts"][0]["schema"], old["schema"]);
            assert!(matches!(
                host.dispatch(read(id), None),
                Err(Error::Unavailable(_))
            ));
            assert_eq!(run(host, Command::TrialStatus { id })["remaining"], 2);
            assert!(matches!(
                host.dispatch(Command::Promote { id }, None),
                Err(Error::Unavailable(_))
            ));
            run(host, Command::Release { id });
        }

        // 只改普通函数体不会改变这个结果的类型。分支再安装字段后重新核对。
        let id = start(host, &json!([{"revise":"api::limit","body":"{ 2 }"}]));
        assert_eq!(run(host, read(id))["value"], json!([]));
        run(
            host,
            Command::TrialWork {
                id,
                entry: "api::more".into(),
                args: vec![json!(extended.to_string())],
            },
        );
        assert_eq!(run(host, Command::TrialStatus { id })["generation"], 1);
        assert!(matches!(
            host.dispatch(read(id), None),
            Err(Error::Unavailable(_))
        ));
        assert_eq!(run(host, Command::TrialStatus { id })["remaining"], 1);
        assert_eq!(
            host.dispatch(Command::Promote { id }, None),
            Err(Error::Stale)
        );
        assert_eq!(run(host, Command::Status)["generation"], 0);
        run(host, Command::Release { id });
    });
}
