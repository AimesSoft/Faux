use super::{Backend, Command, Error, Host, Release, Request};
use faux::SourceFile;
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpListener,
    time::Duration,
};

fn service() -> Host {
    let release = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "service.fox".into(),
        text: include_str!("../tests/service.fox").into(),
        is_mod: false,
    }]))
    .unwrap();
    Host::open(release).unwrap()
}

#[test]
fn a_host_reference_cannot_settle_an_unrelated_operation() {
    let mut host = service();
    let closure = host
        .dispatch(
            Command::Invoke {
                entry: "service::make".into(),
                args: vec![json!(4)],
            },
            None,
        )
        .unwrap();
    let reference = closure["$closure"].as_u64().unwrap();
    let operation = host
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
        host.dispatch(Command::Cancel { id: reference }, None),
        Err(Error::Stale)
    );
    assert_eq!(
        host.dispatch(Command::Release { id: operation }, None),
        Err(Error::Stale)
    );
    let status = host.dispatch(Command::Status, None).unwrap();
    assert_eq!(status["operations"], json!([operation]));
    assert_eq!(status["closures"], json!([reference]));
    host.dispatch(Command::Release { id: reference }, None)
        .unwrap();
    host.dispatch(Command::Cancel { id: operation }, None)
        .unwrap();
    assert_eq!(
        host.dispatch(Command::Status, None).unwrap()["blockers"],
        json!([])
    );
}

#[test]
fn closing_before_a_tcp_reply_releases_the_program_without_waiting_for_the_peer() {
    let mut host = service();
    let program = match &host.instance {
        Backend::Reference(instance, _) => instance.revision().watch(),
        #[cfg(feature = "native")]
        _ => unreachable!(),
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let request = Request::Exchange {
        peer: listener.local_addr().unwrap(),
        data: b"request".to_vec(),
        timeout_ms: 10_000,
    };
    let command = Command::Submit {
        entry: "service::delivered".into(),
        request,
    };
    host.dispatch(command, None).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut sent = vec![];
    peer.read_to_end(&mut sent).unwrap();
    assert_eq!(sent, b"request");
    assert!(program.alive());
    drop(host);
    assert!(!program.alive());
    peer.write_all(b"late reply").unwrap();
}
