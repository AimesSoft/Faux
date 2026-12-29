//! 只有完整匹配外调契约的名字可以进入标准服务。其余调用仍能由宿主实现。
use faux::SourceFile;
use faux_exec::reference::ExternHandler;
use faux_host::{Command, Host};
use faux_pipeline::release::Release;
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};

fn call(entry: &str, args: &[Value]) -> Command {
    Command::Invoke {
        entry: entry.into(),
        args: args.to_vec(),
    }
}

fn exercise(sources: &[&str], test: impl Fn(&mut Host, &Release, &Path)) {
    let files: Vec<_> = sources
        .iter()
        .enumerate()
        .map(|(n, text)| SourceFile {
            path: format!("module{n}.fx"),
            text: text.to_string(),
            is_mod: false,
        })
        .collect();
    let base = Release::decode(&Release::compile(&files).unwrap().encode().unwrap()).unwrap();
    let cache = std::env::temp_dir().join(format!(
        "faux-services-{}-{}",
        base.version(),
        std::process::id()
    ));
    std::fs::create_dir_all(&cache).unwrap();
    test(&mut Host::open(base.clone()).unwrap(), &base, &cache);
    #[cfg(feature = "native")]
    {
        use faux_native::delivery::{Executable, Profile};
        for profile in [Profile::Interpreter, Profile::Jit] {
            let app = Executable::build_program(base.clone(), Default::default(), &cache, profile)
                .unwrap();
            test(&mut Host::native(app).unwrap(), &base, &cache);
        }
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn wrong_file_signature_cannot_submit_a_write_or_leave_a_ticket() {
    exercise(
        &["module std.io : sim
        extern fn write_file(path:Text,data:[i32])->i32
        extern fn pending_io()->[i64]
        fn save(path:Text)->i32 { write_file(path,[42]) }
        fn pending()->[i64] { pending_io() }"],
        |host, _, dir| {
            let path = dir.join("forbidden.bin");
            let save = || call("std.io::save", &[json!(path)]);
            let check = |host: &mut Host| {
                assert_eq!(
                    host.dispatch(call("std.io::pending", &[]), None).unwrap(),
                    json!([])
                );
                assert_eq!(
                    host.dispatch(Command::Status, None).unwrap()["blockers"],
                    json!([])
                );
                assert!(!path.exists());
            };
            assert!(host.dispatch(save(), None).is_err());
            check(host);
            let handler: ExternHandler = Arc::new(|name, args| {
                assert_eq!(name, "std.io::write_file");
                assert_eq!(args[1], json!([42]));
                Some(Ok(json!(71)))
            });
            assert_eq!(host.dispatch(save(), Some(handler)).unwrap(), 71);
            check(host);
            assert!(host.dispatch(save(), None).is_err());
            check(host);
        },
    );
}

#[test]
fn standard_services_keep_extended_results_and_defer_incompatible_contracts_to_the_host() {
    let sources = &[
        "module std.io : sim
            enum Submission { Ok(i64), Error(i32) }
            extern fn unix_millis()->Submission
            extern fn read_file<T>(path:T)->T
            fn clock()->Submission { unix_millis() }
            fn send_text()->Text { read_file(\"path\") }
            fn send_number()->i32 { read_file(44) }",
        "module std.tasks : sim
            enum Child { Ok(i64), Error(Text) }
            enum ChildResult { Pending(i64), Done(Text), Failed(Text), Cancelled(i64), Unknown(i64), Extra }
            extern fn start_child(entry:Text,args:Text)->Child pure
            extern fn poll_child(id:i64)->ChildResult
            fn spawn()->Child pure { start_child(\"std.io::clock\",\"[]\") }
            fn query()->ChildResult { poll_child(1) }",
        "module std.program : sim
            extern fn current_program()->i32
            fn version()->i32 { current_program() }",
    ];
    exercise(sources, |host, _, _| {
        let handler: ExternHandler = Arc::new(|name, args| {
            Some(Ok(match name {
                "std.io::unix_millis" => json!({"Error":13}),
                "std.io::read_file" => args[0].clone(),
                "std.tasks::start_child" => json!({"Ok":55}),
                "std.program::current_program" => json!(11),
                _ => panic!("意外调用 {name}"),
            }))
        });
        for (entry, expected) in [
            ("std.io::clock", json!({"Error":13})),
            ("std.io::send_text", json!("path")),
            ("std.io::send_number", json!(44)),
            ("std.tasks::spawn", json!({"Ok":55})),
            ("std.tasks::query", json!({"Unknown":1})),
            ("std.program::version", json!(11)),
        ] {
            assert_eq!(
                host.dispatch(call(entry, &[]), Some(handler.clone()))
                    .unwrap(),
                expected,
                "{entry}"
            );
        }
        assert_eq!(
            host.dispatch(Command::Status, None).unwrap()["blockers"],
            json!([])
        );
    });
}

#[test]
fn a_new_service_is_bound_after_adoption_and_after_removing_a_callback() {
    exercise(
        &["module base : sim\nfn value()->i32 { 7 }"],
        |host, base, _| {
            let edit = json!([{"add":"module client : sim
            use std.io.*
            use std.tasks.*
            fn pending()->[i64] { pending_io() }
            fn query()->ChildResult { poll_child(7) }"}]);
            let change = base.change(&edit).unwrap();
            host.dispatch(Command::Adopt(change), None).unwrap();
            let unexpected: ExternHandler =
                Arc::new(|_, _| Some(Err("不应越过已绑定的服务".into())));
            for handler in [None, Some(unexpected), None] {
                assert_eq!(
                    host.dispatch(call("client::pending", &[]), handler.clone())
                        .unwrap(),
                    json!([])
                );
                assert_eq!(
                    host.dispatch(call("client::query", &[]), handler).unwrap(),
                    json!({"Unknown":7})
                );
            }
        },
    );
}

#[test]
fn replacing_a_service_can_reuse_the_old_name_with_a_new_result_type() {
    exercise(&["module app : sim\nfn run() {}"], |host, base, _| {
        let mut program = base.clone();
        let install = |ty: &str| {
            json!({"add":format!("module std.io : sim
              extern fn pending_io()->[{ty}]
              fn list()->[{ty}] {{ pending_io() }}")})
        };
        let custom: ExternHandler = Arc::new(|name, _| {
            assert_eq!(name, "std.io::pending_io");
            Some(Ok(json!([71])))
        });
        for (edits, expected) in [
            (json!([install("i64")]), json!([])),
            (json!([{"remove":"std.io"}, install("i32")]), json!([71])),
            (json!([{"remove":"std.io"}, install("i64")]), json!([])),
        ] {
            let change = program.change(&edits).unwrap();
            program = program.derive(&change).unwrap();
            host.dispatch(Command::Adopt(change), None).unwrap();
            let list = || call("std.io::list", &[]);
            for handler in [None, Some(custom.clone()), None] {
                let standard = handler.is_none();
                let result = host.dispatch(list(), handler);
                if standard && expected == json!([71]) {
                    assert!(result.is_err());
                } else {
                    assert_eq!(result.unwrap(), expected);
                }
            }
        }
    });
}
