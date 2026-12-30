//! 同一次外调按调用点的布局交换数据。宿主只需处理名称和 JSON。
use faux::SourceFile;
use faux_exec::reference::ExternHandler;
use faux_host::{Command, Host};
use faux_pipeline::{evolution::Error, release::Release};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

fn invoke(entry: &str, args: &[Value]) -> Command {
    Command::Invoke {
        entry: entry.into(),
        args: args.to_vec(),
    }
}

fn exercise(base: &Release, test: impl Fn(&mut Host)) {
    test(&mut Host::open(base.clone()).unwrap());
    #[cfg(feature = "native")]
    {
        use faux_native::delivery::{Executable, Profile};
        let cache = std::env::temp_dir().join(format!(
            "faux-host-generic-{}-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("external"),
            base.version()
        ));
        for profile in [Profile::Interpreter, Profile::Jit] {
            let app = Executable::build_program(base.clone(), Default::default(), &cache, profile)
                .unwrap();
            test(&mut Host::native(app).unwrap());
        }
        std::fs::remove_dir_all(cache).unwrap();
    }
}

fn service(closure: bool) -> (Release, Value) {
    let base = Release::compile(&[SourceFile {
        path: "host.fox".into(),
        text: "module calc : sim
extern fn echo<T>(x:T)->T
extern fn post<T>(x:T)
var count:i32=0
fn current()->i32 { count }
fn number(n:i32)->i32 { count+=1; echo(n) }
fn post_int(n:i32) { post(n) }"
            .into(),
        is_mod: false,
    }])
    .unwrap();
    let callback = if closure {
        "
fn run(f:escaping fn(i32)->i32)->i32 { f(7) }
fn relay(n:i32)->i32 {
    let f:escaping fn(i32)->i32 = fn(x:i32) { x+n }
    let received=echo(f)
    received(3)
}
fn submit(n:i32) {
    let f:escaping fn(i32)->i32 = fn(x:i32) { x+n }
    post(f)
}
"
    } else {
        ""
    };
    let extra = format!(
        "module added : sim
use calc.*
fn named(t:Text)->Text {{ echo(t) }}
fn enabled(b:bool)->bool {{ echo(b) }}
fn post_text(t:Text) {{ post(t) }}
{callback}"
    );
    let edit = json!([{"add":extra}]);
    (base, edit)
}

#[test]
fn registered_callbacks_use_the_sending_layout_for_each_instantiation() {
    let (base, edit) = service(false);
    let change = base.change(&edit).unwrap();
    exercise(&base, |host| {
        let seen = Arc::new(Mutex::new(vec![]));
        let calls = seen.clone();
        let handler: ExternHandler = Arc::new(move |name, args| {
            calls
                .lock()
                .unwrap()
                .push((name.to_owned(), args[0].clone()));
            (name == "calc::echo").then(|| Ok(args[0].clone()))
        });
        let mut dispatch =
            |entry: &str, arg: Value| host.dispatch(invoke(entry, &[arg]), Some(handler.clone()));
        assert_eq!(dispatch("calc::number", json!(-1)).unwrap(), -1);
        host.dispatch(Command::Adopt(change.clone()), None).unwrap();
        for (entry, arg) in [
            ("calc::number", json!(1)),
            ("added::enabled", json!(true)),
            ("added::named", json!("text")),
        ] {
            let result = host
                .dispatch(
                    invoke(entry, std::slice::from_ref(&arg)),
                    Some(handler.clone()),
                )
                .unwrap();
            assert_eq!(result, arg);
        }
        for (entry, arg) in [
            ("calc::post_int", json!(2)),
            ("added::post_text", json!("queued")),
        ] {
            host.dispatch(invoke(entry, &[arg]), Some(handler.clone()))
                .unwrap();
        }
        assert_eq!(
            host.dispatch(Command::Requests, None).unwrap(),
            json!([
                {"call":"calc::post","args":[2]},
                {"call":"calc::post","args":["queued"]}
            ])
        );
        assert_eq!(
            json!(*seen.lock().unwrap()),
            json!([
                ["calc::echo", -1],
                ["calc::echo", 1],
                ["calc::echo", true],
                ["calc::echo", "text"],
                ["calc::post", 2],
                ["calc::post", "queued"]
            ])
        );
        let bad: ExternHandler = Arc::new(|_, _| Some(Ok(json!(true))));
        assert!(matches!(
            host.dispatch(invoke("calc::number", &[json!(1)]), Some(bad)),
            Err(Error::Fault(_))
        ));
        assert_eq!(
            host.dispatch(invoke("calc::current", &[]), None).unwrap(),
            2
        );
    });
}

#[test]
fn generic_callbacks_encode_only_closure_arguments_and_check_returned_handles() {
    let (base, edit) = service(true);
    let change = base.change(&edit).unwrap();
    exercise(&base, |host| {
        host.dispatch(Command::Adopt(change.clone()), None).unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let calls = seen.clone();
        let handler: ExternHandler = Arc::new(move |name, args| {
            calls.lock().unwrap().push(args[0].clone());
            (name == "calc::echo").then(|| Ok(args[0].clone()))
        });
        assert_eq!(
            host.dispatch(invoke("calc::number", &[json!(2)]), Some(handler.clone()))
                .unwrap(),
            2
        );
        assert_eq!(
            host.dispatch(invoke("added::relay", &[json!(5)]), Some(handler.clone()))
                .unwrap(),
            8
        );
        let callback = seen.lock().unwrap()[1].clone();
        let id = callback["$closure"].as_u64().unwrap();
        assert_eq!(
            host.dispatch(Command::Status, None).unwrap()["closures"],
            json!([id])
        );
        assert_eq!(
            host.dispatch(invoke("added::run", std::slice::from_ref(&callback)), None)
                .unwrap(),
            12
        );
        host.dispatch(Command::Release { id }, None).unwrap();
        let stale: ExternHandler = Arc::new(move |_, _| Some(Ok(callback.clone())));
        assert!(matches!(
            host.dispatch(invoke("added::relay", &[json!(8)]), Some(stale)),
            Err(Error::Fault(_))
        ));
        let held = host.dispatch(Command::Status, None).unwrap()["closures"][0]
            .as_u64()
            .unwrap();
        host.dispatch(Command::Release { id: held }, None).unwrap();
        host.dispatch(invoke("added::submit", &[json!(9)]), Some(handler))
            .unwrap();
        let queued = host.dispatch(Command::Requests, None).unwrap()[0]["args"][0].clone();
        let id = queued["$closure"].as_u64().unwrap();
        assert_ne!(queued, seen.lock().unwrap()[2]);
        assert_eq!(
            host.dispatch(Command::Status, None).unwrap()["closures"],
            json!([id])
        );
        assert_eq!(
            host.dispatch(invoke("added::run", &[queued]), None)
                .unwrap(),
            16
        );
        host.dispatch(Command::Release { id }, None).unwrap();
        assert_eq!(
            host.dispatch(Command::Status, None).unwrap()["closures"],
            json!([])
        );
    });
}

#[test]
fn matching_numbers_reach_the_host_with_their_actual_input_and_result_layouts() {
    let (base, _) = service(false);
    let patch = base
        .change(&json!([{"add":"module added : sim\nuse calc.*\nfn wide(n:i64)->i64 { echo(n) }"}]))
        .unwrap();
    exercise(&base, |host| {
        let callback: faux_exec::external::TypedHandler<Value> = Arc::new(|site, values| {
            assert_eq!(site.name, "calc::echo");
            assert_eq!(values, &[json!(1)]);
            assert_eq!(site.params, [site.result]);
            Some(Ok(match site.result {
                "i32" => json!(5),
                "i64" => json!(2147483648_i64),
                other => panic!("unexpected layout {other}"),
            }))
        });
        let invoke_number = |host: &mut Host, name: &str| {
            host.dispatch_typed(invoke(name, &[json!(1)]), Some(callback.clone()))
                .unwrap()
        };
        assert_eq!(invoke_number(host, "calc::number"), 5);
        host.dispatch(Command::Adopt(patch.clone()), None).unwrap();
        assert_eq!(invoke_number(host, "added::wide"), 2147483648_i64);
        assert_eq!(invoke_number(host, "calc::number"), 5);
        assert!(matches!(
            host.dispatch(invoke("added::wide", &[json!(1)]), None),
            Err(Error::Fault(_))
        ));
    });
}
