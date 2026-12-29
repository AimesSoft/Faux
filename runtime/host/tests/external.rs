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
        text: include_str!("service.fx").into(),
        path: "service.fx".into(),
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
    assert_eq!(wait(&mut host, write), 0);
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
