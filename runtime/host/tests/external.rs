use faux::SourceFile;
use faux_host::{Command, Host};
use faux_pipeline::{evolution::Error, release::Release};
use faux_runtime::host::Request;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

fn release() -> Release {
    Release::compile(&faux::library::complete(vec![SourceFile {
        text: include_str!("service.fox").into(),
        path: "service.fox".into(),
        is_mod: false,
    }]))
    .unwrap()
}

fn submit(host: &mut Host, request: Request) -> u64 {
    host.dispatch(
        Command::Submit {
            entry: "service::delivered".into(),
            request,
        },
        None,
    )
    .unwrap()
    .as_u64()
    .unwrap()
}

fn wait(host: &mut Host, id: u64) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let result = host.dispatch(Command::Poll { id }, None).unwrap();
        if result["ready"] == true {
            assert_eq!(host.dispatch(Command::Poll { id }, None), Err(Error::Stale));
            return result["result"].clone();
        }
        assert!(Instant::now() < deadline, "external request timed out");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn file_results_are_delivered_to_faux_and_an_unsettled_callback_blocks_the_next_version() {
    let p = release();
    let change=p.change(&json!([{"add":"module revised : sim\npatch more on service.step { around(n) { next(n + 10) } }"}])).unwrap();
    let mut host = Host::open(p).unwrap();
    let path = std::env::temp_dir().join(format!("faux-host-stream-{}", std::process::id()));
    let write = submit(
        &mut host,
        Request::Write {
            path: path.clone(),
            data: vec![0, 255, 1],
        },
    );
    assert!(matches!(
        host.dispatch(Command::Adopt(change.clone()), None),
        Err(Error::Blocked(_))
    ));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let status = host.dispatch(Command::Status, None).unwrap();
        let operation = &status["operation_details"][0];
        assert_eq!(operation["id"], write);
        assert_eq!(operation["kind"], "write");
        assert_eq!(operation["generation"], 0);
        assert_eq!(operation["entry"], "service::delivered");
        assert!(status["blockers"].as_array().unwrap().iter().any(|p| {
            p.as_str()
                .unwrap()
                .ends_with(&format!("service::delivered #{write}"))
        }));
        if operation["state"] == "claimed" {
            break;
        }
        assert_eq!(operation["state"], "pending");
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        host.dispatch(Command::Cancel { id: write }, None),
        Err(Error::Stale)
    );
    assert_eq!(wait(&mut host, write), 0);
    assert_eq!(
        host.dispatch(Command::Status, None).unwrap()["operation_details"],
        json!([])
    );
    let read = submit(&mut host, Request::Read { path: path.clone() });
    assert_eq!(wait(&mut host, read), 256);
    std::fs::remove_file(&path).unwrap();
    let missing = submit(&mut host, Request::Read { path });
    assert_eq!(wait(&mut host, missing), -1);
    let published = host.dispatch(Command::Adopt(change.clone()), None).unwrap();
    assert_eq!(published["generation"], 1);
    assert!(matches!(
        host.dispatch(Command::Adopt(change), None),
        Err(Error::Conflict(_))
    ));
    let args = Command::Invoke {
        entry: "service::step".into(),
        args: vec![json!(3)],
    };
    assert_eq!(host.dispatch(args, None).unwrap(), 269);
    let bytes = host.dispatch(Command::Export, None).unwrap().to_string();
    assert_eq!(
        Release::decode(&bytes).unwrap().version(),
        published["version"]
    );
}

#[test]
fn tcp_reply_is_owned_and_only_the_original_operation_can_consume_it() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let peer = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut data = Vec::new();
        socket.read_to_end(&mut data).unwrap();
        assert_eq!(data, b"ping");
        socket.write_all(&[1, 2, 3, 4]).unwrap();
    });
    let mut host = Host::open(release()).unwrap();
    let id = submit(
        &mut host,
        Request::Exchange {
            peer,
            data: b"ping".to_vec(),
            timeout_ms: 2000,
        },
    );
    assert_eq!(
        host.dispatch(Command::Complete { id, args: vec![] }, None),
        Err(Error::Invalid)
    );
    assert_eq!(wait(&mut host, id), 10);
    server.join().unwrap();
    let clock = submit(&mut host, Request::Clock);
    assert!(wait(&mut host, clock).as_i64().unwrap() > 10);
}

#[test]
fn mismatched_io_callback_is_rejected_before_launch() {
    let mut host = Host::open(release()).unwrap();
    let command = Command::Submit {
        entry: "service::step".into(),
        request: Request::Clock,
    };
    assert!(matches!(
        host.dispatch(command, None),
        Err(Error::Failed(_))
    ));
    let status = host.dispatch(Command::Status, None).unwrap();
    assert_eq!(status["operations"], json!([]));
    assert_eq!(status["blockers"], json!([]));
}

#[cfg(feature = "native")]
#[test]
fn native_callbacks_convert_record_layouts_and_return_invalid_values_as_faults() {
    use faux_native::delivery::{Executable, Profile};
    use std::sync::Arc;
    let source = SourceFile {
        path: "types.fox".into(),
        text: r#"
            module typed : sim
            struct Packet { tag: i32, bytes: [i32] }
            extern fn transform(p: Packet) -> Packet
            extern fn accept(p: Packet)
            fn run() -> i32 {
                let packet = transform(Packet { tag: -2, bytes: [8,9] })
                packet.tag + packet.bytes[0]
            }
            fn send() { accept(Packet { tag: -1, bytes: [3,4] }) }
        "#
        .into(),
        is_mod: false,
    };
    let r = Release::compile(&faux::library::complete(vec![source])).unwrap();
    let cache = std::env::temp_dir().join(format!("faux-host-typed-{}", std::process::id()));
    let executable = Executable::build(
        r,
        serde_json::from_value(json!({"frames":0})).unwrap(),
        &cache,
        Profile::Interpreter,
    )
    .unwrap();
    let mut host = Host::native(executable).unwrap();
    let call = || Command::Invoke {
        entry: "typed::run".into(),
        args: vec![],
    };
    let bad = host.dispatch(call(), Some(Arc::new(|_, _| Some(Ok(json!(1))))));
    assert!(matches!(bad, Err(Error::Fault(_))));
    let value = host
        .dispatch(
            call(),
            Some(Arc::new(|entry, args| {
                assert_eq!(entry, "typed::transform");
                assert_eq!(args, &[json!({"tag":-2,"bytes":[8,9]})]);
                Some(Ok(json!({"tag":-1,"bytes":[5,9]})))
            })),
        )
        .unwrap();
    assert_eq!(value, 4);
    host.dispatch(
        Command::Invoke {
            entry: "typed::send".into(),
            args: vec![],
        },
        None,
    )
    .unwrap();
    assert_eq!(
        host.dispatch(Command::Requests, None).unwrap(),
        json!([{"call":"typed::accept","args":[{"tag":-1,"bytes":[3,4]}]}])
    );
    assert_eq!(host.dispatch(Command::Requests, None).unwrap(), json!([]));
    drop(host);
    std::fs::remove_dir_all(cache).unwrap();
}

#[cfg(feature = "native")]
#[test]
fn self_programming_refreshes_the_host_entry_table_and_exported_version() {
    use faux_native::delivery::{Executable, Profile};
    let text = include_str!("../../../examples/evolving/self_edit.fox");
    let r = Release::compile(&faux::library::complete(vec![SourceFile {
        text: text.into(),
        path: "notebook.fox".into(),
        is_mod: false,
    }]))
    .unwrap();
    let edits = json!([{"add":"module attachment : sim\nfn next_value(n: i32) -> i32 { n + 3 }"}]);
    let expected = r.edit(&edits).unwrap();
    let cache = std::env::temp_dir().join(format!("faux-host-self-{}", std::process::id()));
    for profile in [Profile::Jit, Profile::Interpreter] {
        let executable = Executable::build(
            r.clone(),
            serde_json::from_value(json!({"frames":0})).unwrap(),
            &cache,
            profile,
        )
        .unwrap();
        let mut host = Host::native(executable).unwrap();
        let begin = Command::Begin {
            entry: "notebook::compose".into(),
        };
        let id = host.dispatch(begin, None).unwrap().as_u64().unwrap();
        let response = host
            .dispatch(
                Command::Complete {
                    id,
                    args: vec![Value::String(edits.to_string())],
                },
                None,
            )
            .unwrap();
        assert_eq!(response, 2);
        let status = host.dispatch(Command::Status, None).unwrap();
        assert_eq!(status["generation"], 1);
        assert_eq!(status["version"], expected.version());
        assert_eq!(
            host.dispatch(
                Command::Invoke {
                    entry: "attachment::next_value".into(),
                    args: vec![json!(6)]
                },
                None
            )
            .unwrap(),
            9
        );
        let published = host.dispatch(Command::Export, None).unwrap().to_string();
        assert_eq!(
            Release::decode(&published).unwrap().version(),
            expected.version()
        );
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn checked_migration_guards_the_generation_and_keeps_old_data_after_failure() {
    let p = release();
    let change = p
        .change(&serde_json::from_str(include_str!("change.json")).unwrap())
        .unwrap();
    let mut host = Host::open(p).unwrap();
    let invoke = |n: i32| Command::Invoke {
        entry: "service::step".into(),
        args: vec![json!(n)],
    };
    let migrate = |generation, entry| {
        serde_json::from_value::<Command>(json!({"migrate":{
            "generation":generation,
            "change":change,
            "migration":[{"convert":["service::total","service::total",entry]}]
        }}))
        .unwrap()
    };
    assert_eq!(host.dispatch(invoke(10), None).unwrap(), 10);
    let id = host
        .dispatch(
            Command::Begin {
                entry: "service::step".into(),
            },
            None,
        )
        .unwrap()
        .as_u64()
        .unwrap();
    assert_eq!(
        host.dispatch(migrate(1, "adjust::scale"), None),
        Err(Error::Stale)
    );
    assert!(matches!(
        host.dispatch(migrate(0, "adjust::scale"), None),
        Err(Error::Blocked(_))
    ));
    host.dispatch(Command::Cancel { id }, None).unwrap();
    assert!(
        matches!(host.dispatch(migrate(0,"adjust::fail"),None), Err(Error::Failed(why)) if why.contains("DivideZero"))
    );
    assert_eq!(host.dispatch(invoke(0), None).unwrap(), 10);
    assert_eq!(
        host.dispatch(migrate(0, "adjust::scale"), None).unwrap()["generation"],
        1
    );
    assert_eq!(
        host.dispatch(migrate(0, "adjust::scale"), None),
        Err(Error::Stale)
    );
    assert_eq!(host.dispatch(invoke(2), None).unwrap(), 1012);
}

#[test]
fn faux_can_issue_and_consume_its_own_host_operations() {
    let release = Release::compile(&faux::library::complete(vec![SourceFile {
        text: include_str!("../../../examples/evolving/io.fox").into(),
        path: "client.fox".into(),
        is_mod: false,
    }]))
    .unwrap();
    let change = release
        .change(&json!([{"add":"module other : sim\nfn value()->i32 { 23 }"}]))
        .unwrap();
    let mut host = Host::open(release).unwrap();
    let call = |name: &str, args: Vec<Value>| Command::Invoke {
        entry: format!("client::{name}"),
        args,
    };
    let ticket = host
        .dispatch(call("time", vec![]), Some(std::sync::Arc::new(|_, _| None)))
        .unwrap();
    assert_eq!(ticket, json!({"Ok":1}));
    assert!(
        matches!(host.dispatch(Command::Adopt(change.clone()),None),Err(Error::Blocked(reasons)) if reasons[0].contains("std.io::unix_millis #1"))
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let result = host.dispatch(call("result", vec![json!(1)]), None).unwrap();
        if result != json!({"Pending":1}) {
            assert!(result["Ok"].as_array().unwrap().len() > 10);
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    host.dispatch(Command::Adopt(change), None).unwrap();
    assert_eq!(
        host.dispatch(call("result", vec![json!(1)]), None).unwrap(),
        json!({"Unknown":1})
    );
    assert_eq!(
        host.dispatch(call("pending", vec![]), None).unwrap(),
        json!([])
    );
}
