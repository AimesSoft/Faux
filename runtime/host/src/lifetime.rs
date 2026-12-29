use super::{Backend, Command, Host, Release, Request};
use faux::SourceFile;
use std::{
    io::{Read, Write},
    net::TcpListener,
    time::Duration,
};

#[test]
fn closing_before_a_tcp_reply_releases_the_program_without_waiting_for_the_peer() {
    let release = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "service.fx".into(),
        text: include_str!("../tests/service.fx").into(),
        is_mod: false,
    }]))
    .unwrap();
    let mut host = Host::open(release).unwrap();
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
