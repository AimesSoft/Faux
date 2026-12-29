use faux::{SourceFile, build, library, run::Session};

fn file(name: &str, body: &str) -> SourceFile {
    SourceFile {
        path: format!("{name}.fx"),
        is_mod: false,
        text: format!("module {name} : sim\n{body}"),
    }
}

#[test]
fn an_application_uses_only_the_requested_modules() {
    let sources = library::complete(vec![file("plain", "fn step(x: i32) -> i32 { x + 1 }")]);
    let built = build(&sources).unwrap();
    let names: Vec<_> = built
        .program
        .files
        .iter()
        .map(|(_, module)| module.module.join("."))
        .collect();
    assert_eq!(names, ["std.core", "plain"]);

    let app = file("consumer", "use std.game.*\nphase sample");
    if cfg!(feature = "embedded-game") {
        build(&[app]).unwrap();
    } else {
        assert!(!library::MODULES.iter().any(|(name, _)| *name == "game"));
        assert!(build(&[app]).err().unwrap().join(" ").contains("std.game"));
    }
}

#[test]
fn supplied_library_can_add_regular_externs_and_registries() {
    let sources = library::complete(vec![
        file(
            "std.game",
            "
            extern fn send(value: i32)
            struct Label { value: i32 }
            registry Labels: Label
            define Labels.test = Label { value: 12 }",
        ),
        file(
            "app",
            "
            use std.game.*
            fn run() { send(Labels[Labels.test].value) }",
        ),
    ]);
    let built = build(&sources).unwrap();
    let mut session = Session::new(built.code, &[]).unwrap();
    session.call("app.run", vec![]).unwrap();
    let snapshot: serde_json::Value = serde_json::from_str(&session.snapshot()).unwrap();
    assert_eq!(snapshot["registries"]["Labels"]["test"]["value"], 12);
}

#[test]
fn cli_only_drives_a_scheduler_when_requested_or_needed() {
    let path = std::env::temp_dir().join(format!("faux-plain-{}.fx", std::process::id()));
    std::fs::write(
        &path,
        "module plain : sim
        fn answer() -> i32 { 42 }
        task job() { yield }
        fn run() { start job() }",
    )
    .unwrap();
    let run = |name: &str, extra: &[&str]| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_fauxc"))
            .arg("run")
            .arg(&path)
            .args(["--call", name])
            .args(extra)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let answer = run("plain.answer", &[]);
    assert_eq!(answer.lines().last(), Some("42"));
    assert!(run("plain.answer", &["--frames", "2"]).contains("运行到第 2 帧"));
    assert!(run("plain.run", &[]).contains("运行到第 60 帧"));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn ordinary_functions_cannot_be_mistaken_for_framework_operations() {
    let valid = file(
        "app",
        "fn query1(x:i32) -> [i32] { [x] }
         fn total() -> i32 {
             var n = 0
             for x in query1(4) { n += x }
             n
         }",
    );
    let built = build(std::slice::from_ref(&valid)).unwrap();
    let mut session = Session::new(built.code, &[]).unwrap();
    assert_eq!(
        session.call("app.total", vec![]).unwrap(),
        faux::code::Value::Int(4)
    );
    faux::emit_artifacts(&[valid]).unwrap();

    for iter in ["query1(4)", "[2,3]"] {
        let sources = [
            file("std.game", "extern fn pairs()"),
            file(
                "app",
                &format!(
                    "use std.game.pairs
                     fn query1(x:i32) -> [i32] {{ [x] }}
                     fn run() {{ for (a,b) in pairs({iter}) {{ let _ = a+b }} }}"
                ),
            ),
        ];
        let errors = faux::emit_artifacts(&sources).unwrap_err();
        assert!(errors.join(" ").contains("组件查询"), "{errors:?}");
    }

    for name in ["inputs", "events", "query1", "transform"] {
        let sources = [file(
            "app",
            &format!(
                "fn echo(x:i32) -> i32 {{ x }}
                 fn run() -> i32 {{ let {name} = echo; {name}::<12>(3) }}"
            ),
        )];
        let errors = faux::emit_artifacts(&sources).unwrap_err();
        assert!(errors.join(" ").contains("显式常量实参"), "{errors:?}");
    }
}

#[test]
fn schedule_can_be_a_function_or_a_module_without_changing_legacy_timers() {
    use faux::{code::Value, core::Op};
    let files = [
        file(
            "calendar",
            "
            fn schedule(n:i32)->i32 { n+1 }
            fn local()->i32 { schedule(1) }",
        ),
        file("schedule", "fn tomorrow(n:i32)->i32 { n+7 }"),
        file(
            "client",
            "
            use calendar.schedule
            fn run()->i32 { schedule(4) }
            fn indirect()->i32 { let callback = schedule; callback(9) }",
        ),
        file(
            "timer",
            "
            var total:i32 = 0
            action add(n:i32) { total += n }
            fn later() { schedule(add(schedule.tomorrow(3)), frames: 1) }
            fn read()->i32 { total }",
        ),
    ];
    let modules = faux::emit_artifacts(&files).unwrap();
    let mut timers = vec![];
    for module in &modules {
        for decl in &module.decls {
            for node in decl.body.iter().flat_map(|body| &body.nodes) {
                if matches!(node.op, Op::Schedule { .. }) {
                    timers.push((module.pkg.as_str(), decl.id.name.as_str()));
                }
            }
        }
    }
    assert_eq!(timers, [("timer", "later")]);
    let mut session = Session::new(build(&files).unwrap().code, &[]).unwrap();
    for (entry, result) in [
        ("calendar.local", 2),
        ("client.run", 5),
        ("client.indirect", 10),
    ] {
        assert_eq!(session.call(entry, vec![]).unwrap(), Value::Int(result));
    }
    session.call("timer.later", vec![]).unwrap();
    for amount in [0, 10] {
        assert!(session.step(vec![]));
        assert_eq!(
            session.call("timer.read", vec![]).unwrap(),
            Value::Int(amount)
        );
    }
    for source in [
        "fn schedule() {} fn schedule() {}",
        "fn schedule(n:i32)->i32 { n } action pending() {} fn wrong() { schedule(pending(), frames:1) }",
        "fn wrong() { schedule(1, frames:1) }",
    ] {
        assert!(faux::emit_artifacts(&[file("bad", source)]).is_err());
    }
}

#[test]
fn only_real_imports_of_a_parent_module_request_its_embedded_library() {
    let plain = file(
        "plain",
        r#"// uses; use std.game.*
        fn note()->Text { "a; use std.math.*" }"#,
    );
    let complete = library::complete(vec![plain]);
    assert_eq!(complete.len(), 2);
    build(&complete).unwrap();

    let tools = file("std.game.tools", "fn price()->i32 { 42 }");
    for import in [
        "use std.game.tools",
        "use std.game.tools.*",
        "use std.game.tools.price",
        "use std.game.tools.{price}",
    ] {
        let call = if import.ends_with(".tools") {
            "tools.price()"
        } else {
            "price()"
        };
        let files = [
            file("shop", &format!("{import}\nfn read()->i32 {{ {call} }}")),
            tools.clone(),
        ];
        let built = build(&files).unwrap();
        assert_eq!(built.program.files.len(), 2);
        let mut session = Session::new(built.code, &[]).unwrap();
        assert_eq!(
            session.call("shop.read", vec![]).unwrap(),
            faux::code::Value::Int(42)
        );
        let complete = library::complete(files.to_vec());
        assert_eq!(complete.len(), 3);
        build(&complete).unwrap();
    }

    let mut supplied = file("std.math", "fn value()->i32 { 7 }");
    supplied.text = supplied
        .text
        .replace("module std.math", "  module  std . math");
    let consumer = file("user", "use std.math.value\nfn result()->i32 { value() }");
    let files = library::complete(vec![consumer, supplied]);
    assert_eq!(files.len(), 3);
    build(&files).unwrap();

    let consumer = file(
        "user",
        "use   std . math . {\n unit,\n}\nfn result()->fix { unit(1.25) }",
    );
    build(&library::complete(vec![consumer])).unwrap();
}
