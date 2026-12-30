//! 这些用例需要标准调度协议或 shell。普通源码测试不加载它们。
use super::{call, sources, support};
use faux::{SourceFile, build, run::Session};

fn scheduled(host: &str, modules: &[&str]) -> Vec<SourceFile> {
    let mut files = sources(&format!("use std.game.*\nphase p\n{host}"), modules);
    files.insert(0, support::runner());
    files
}

fn load(host: &str, modules: &[&str]) -> Session {
    let built =
        build(&scheduled(host, modules)).unwrap_or_else(|errors| panic!("{}", errors.join("\n")));
    Session::new(built.code, &[]).unwrap()
}

fn reject(host: &str, modules: &[&str]) -> String {
    super::rejection(&scheduled(host, modules))
}

#[test]
fn schedule_cycles_are_rejected() {
    for host in [
        "phase alpha after beta\nphase beta after alpha",
        "system alpha in p after beta {}\nsystem beta in p after alpha {}",
    ] {
        let diagnostic = reject(host, &[]);
        assert!(
            diagnostic.contains("成环")
                && diagnostic.contains("alpha")
                && diagnostic.contains("beta"),
            "{diagnostic}"
        );
    }
}

#[test]
fn view_systems_cannot_suspend() {
    assert!(
        reject(
            "",
            &["module m : view; use std.game.*\nuse t.*\nsystem render in p { yield }"]
        )
        .contains("系统不能让出")
    );
}

#[test]
fn events_use_actual_segment_positions() {
    let mut session = load(
        r#"
struct Ping { n: i32 }; impl Event for Ping {}
struct OutState { early: i32, same: i32, late: i32 }; var out: OutState = default
system early in p {
    for event in events::<Ping>() { out.early += event.n }
}
system publisher in p {
    for event in events::<Ping>() { out.same += event.n }
    if out.same == 0 { emit(Ping { n: 3 }) }
}
system late in p {
    for event in events::<Ping>() { out.late += event.n }
}
"#,
        &[r#"module view : view; use std.game.*
use t.*
system show in p { for event in events::<Ping>() { print(format(event.n)) } }
"#],
    );
    for _ in 0..3 {
        assert!(session.step(vec![]));
    }
    assert!(
        session
            .snapshot()
            .contains(r#""out":{"early":3,"same":3,"late":3}"#)
    );
    assert_eq!(session.output, ["3"]);
    assert!(
        reject(
            "struct Ping { n: i32 }; impl Event for Ping {}\nfn bad() { events::<Ping>() }",
            &[]
        )
        .contains("只能用在")
    );
}

#[test]
fn yielded_events_are_visible_but_faulting_frames_do_not_publish() {
    let mut session = load(
        r#"
struct Ping { n: i32 }; impl Event for Ping {}
struct OutState { n: i32 }; var out: OutState = default
task publish() {
    emit(Ping { n: 1 })
    yield
    emit(Ping { n: 2 })
}
task observe() {
    loop {
        for event in events::<Ping>() { out.n += event.n }
        if out.n == 3 { todo }
        yield
    }
}
fn setup() { start publish(); start observe() }
"#,
        &[],
    );
    call(&mut session, "t.setup");
    assert!(session.step(vec![]));
    assert!(session.snapshot().contains(r#""out":{"n":1}"#));
    assert!(!session.step(vec![]));
    let snapshot = session.snapshot();
    assert!(snapshot.contains(r#""out":{"n":1}"#));
    assert!(snapshot.contains(r#""events":[{"type":"Ping","data":{"n":1}}]"#));
}

#[test]
fn optional_query_reads_the_component_when_reaching_the_row() {
    let mut session = load(
        r#"
struct Base { n: i32 }; impl Component for Base {}
struct Tag { n: i32 }; impl Component for Tag {}
fn sample() -> i32 {
    let first = spawn(Base { n: 1 })
    let second = spawn(Base { n: 2 })
    var total = 0
    for (entity, _, tag) in query2::<Base, Tag?>() {
        if entity == first { second.add(Tag { n: 7 }) }
        if let value = tag { total += value.n }
    }
    total
}
"#,
        &[],
    );
    assert_eq!(call(&mut session, "t.sample"), "7");
}

#[test]
fn unique_values_cannot_escape_or_be_copied() {
    let prelude = "use std.shell.{SaveSlot, SaveTicket, save_ticket}\n\n";
    for (body, diagnostic) in [
        (
            "fn leak(slot: SaveSlot) -> SaveTicket { save_ticket(slot) }",
            "不能由有函数体的函数返回",
        ),
        (
            "fn copy(slot: SaveSlot) { with ticket = save_ticket(slot) { let duplicate = ticket } }",
            "不能复制",
        ),
        (
            "fn pack(slot: SaveSlot) { let items = [save_ticket(slot)] }",
            "`unique struct`",
        ),
    ] {
        let mut files = sources(&format!("{prelude}{body}"), &[]);
        files.insert(
            0,
            SourceFile {
                path: "shell.fox".into(),
                text: support::fixture("std/shell.fox"),
                is_mod: false,
            },
        );
        let errors = super::rejection(&files);
        assert!(errors.contains(diagnostic), "{errors}");
    }
}

#[test]
fn view_fault_records_the_start_of_the_frame() {
    let mut session = load(
        "",
        &[
            "module m : view; use std.game.*\nuse t.*\nsystem render in p { let zero = 0; let bad = 1 / zero }",
        ],
    );
    assert!(session.step(vec![]));
    assert_eq!((session.frame(), session.view_errors[0].frame), (1, 0));
    assert!(session.step(vec![]));
    assert_eq!((session.frame(), session.view_errors[0].frame), (2, 1));
}

#[test]
fn printing_commits_with_load_and_frames() {
    let mut session = load(
        r#"
stage seed
generate init in seed { print("load") }
struct OutState { n: i32 }; var out: OutState = default
system say in p { print("frame"); out.n += 1 }
system fail in p { if out.n == 2 { todo } }
fn value() -> i32 { print("call"); 9 }
"#,
        &[],
    );
    assert_eq!(session.output, ["load"]);
    assert_eq!(call(&mut session, "t.value"), "9");
    assert!(session.step(vec![]));
    assert!(!session.step(vec![]));
    assert!(
        session
            .snapshot()
            .contains(r#""output":["load","call","frame"]"#)
    );
}
