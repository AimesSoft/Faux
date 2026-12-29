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
