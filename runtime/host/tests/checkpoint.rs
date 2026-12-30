//! 宿主检查点只来自已排空的原生实例。参考执行器不提供原生世界存档。
use faux::SourceFile;
use faux_host::{Command, Host};
use faux_pipeline::{evolution::Error, release::Release};

fn release() -> Release {
    Release::compile(&faux::library::complete(vec![SourceFile {
        path: "ledger.fox".into(),
        text: r#"module ledger : sim
            var total:i32=0
            extern fn post(value:i32)
            fn step(n:i32)->i32 { total+=n; total }
            fn send() { post(total) }
            task wait() { total+=1; yield; total+=2 }
        "#
        .into(),
        is_mod: false,
    }]))
    .unwrap()
}

#[test]
fn the_reference_executor_reports_its_unsupported_checkpoint_format() {
    let mut host = Host::open(release()).unwrap();
    let command: Command = serde_json::from_str(r#""checkpoint""#).unwrap();
    assert!(matches!(
        host.dispatch(command, None),
        Err(Error::Unavailable(_))
    ));
}

#[cfg(feature = "native")]
#[test]
fn a_drained_checkpoint_moves_data_and_definitions_between_delivery_profiles() {
    use faux_native::delivery::{Checkpoint, Executable, Profile};
    use serde_json::{Value, json};
    let base = release();
    let dir = std::env::temp_dir().join(format!("faux-host-resume-{}", std::process::id()));
    let app = dir.join("app");
    let build = |profile| {
        Executable::build_program(base.clone(), Default::default(), &dir, profile).unwrap()
    };
    let change = base
        .change(&json!([{"revise":"ledger::step","body":"{ total+=n*10; total }"}]))
        .unwrap();
    let invoke = |name: &str, args: Vec<Value>| Command::Invoke {
        entry: format!("ledger::{name}"),
        args,
    };
    let call = |host: &mut Host, cmd| host.dispatch(cmd, None).unwrap();
    let step = |host: &mut Host| call(host, invoke("step", vec![json!(3)]));
    let checkpoint = |host: &mut Host| host.dispatch(Command::Checkpoint, None);
    for (old, new) in [
        (Profile::Jit, Profile::Interpreter),
        (Profile::Interpreter, Profile::Jit),
    ] {
        let executable = build(old);
        executable.export(&app).unwrap();
        let mut host = Host::native(executable).unwrap();
        assert_eq!(step(&mut host), 3);
        call(&mut host, Command::Adopt(change.clone()));
        assert_eq!(step(&mut host), 33);
        call(&mut host, invoke("send", vec![]));
        assert!(matches!(checkpoint(&mut host), Err(Error::Blocked(_))));
        assert_eq!(call(&mut host, Command::Requests)[0]["args"], json!([33]));
        call(
            &mut host,
            Command::Work {
                entry: "ledger::wait".into(),
                args: vec![],
            },
        );
        assert!(matches!(checkpoint(&mut host), Err(Error::Blocked(_))));
        call(&mut host, Command::Drain);
        let data = checkpoint(&mut host).unwrap();
        let current = Release::decode(data["current"].as_str().unwrap()).unwrap();
        let state = || Checkpoint::decode(data["state"].as_str().unwrap().as_bytes()).unwrap();
        assert!(matches!(
            Host::restore(build(new), state()),
            Err(Error::Stale)
        ));
        assert_eq!(step(&mut host), 66);
        drop(host);
        let next = Executable::load_revision(&app, new, Some(current.clone())).unwrap();
        assert_eq!(next.report().profile, new);
        let mut restored = Host::restore(next, state()).unwrap();
        let status = call(&mut restored, Command::Status);
        assert_eq!(status["version"], current.version());
        assert_eq!(status["generation"], 1);
        assert_eq!(
            call(&mut restored, Command::Snapshot)["resources"]["ledger::total"],
            36
        );
        assert_eq!(step(&mut restored), 66);
        let edit = current
            .change(&json!([{"revise":"ledger::step","body":"{ total-=n; total }"}]))
            .unwrap();
        call(&mut restored, Command::Adopt(edit));
        assert_eq!(step(&mut restored), 63);
        assert_eq!(call(&mut restored, Command::Status)["generation"], 2);
    }
    std::fs::remove_dir_all(dir).unwrap();
}
