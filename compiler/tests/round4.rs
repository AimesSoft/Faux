mod support;

use faux::code::Value;
use faux::run::{Session, quote};
use faux::{Built, SourceFile, build};

#[path = "../web/src/handler.rs"]
mod web;

const CORE: &str = include_str!("../../std/core.fox");

fn sources(text: &str, patches: &[&str]) -> Vec<SourceFile> {
    let mut sources = vec![
        support::runner(),
        SourceFile { path: "core.fox".into(), text: CORE.into(), is_mod: false },
        SourceFile { path: "t.fox".into(), text: text.into(), is_mod: false },
    ];
    sources.extend(patches.iter().enumerate().map(|(index, text)| SourceFile {
        path: format!("mod{index}.fox"), text: (*text).into(), is_mod: true,
    }));
    sources
}

fn compile(text: &str, patches: &[&str]) -> Built {
    build(&sources(text, patches)).unwrap_or_else(|errors| panic!("{}", errors.join("\n")))
}

fn program(text: &str, patches: &[&str]) -> Session {
    Session::new(compile(text, patches).code, &[]).unwrap()
}

fn rejected(text: &str, patches: &[&str], message: &str) {
    let diagnostics = build(&sources(text, patches)).err().expect("程序应当在编译时被拒绝").join("\n");
    assert!(diagnostics.contains(message), "{diagnostics}");
}

fn step(session: &mut Session) {
    assert!(session.step(vec![]), "{:?}", session.fault());
}

fn snapshot_has(session: &Session, expected: &str) {
    let snapshot = session.snapshot();
    assert!(snapshot.contains(expected), "{snapshot}");
}

macro_rules! fixture {
    ($name:literal) => { include_str!(concat!("round4/", $name, ".fox")) };
}

#[test]
fn failed_load_keeps_the_session_and_ready_retry_does_not_step() {
    let load = |text: &str, setup: &str| web::handle(&format!(
        r#"{{"op":"load","files":[{{"path":"core.fox","text":{}}},{{"path":"t.fox","text":{}}}],"setup":{}}}"#,
        quote(CORE), quote(text), quote(setup),
    ));
    let ready = load("module t : sim\nstruct OutState { n: i32 = 7 }; var out: OutState = default", "");
    assert!(ready.contains(r#""out":{"n":7}"#), "{ready}");
    assert_eq!(web::handle(r#"{"op":"retry"}"#), ready);
    for (text, setup, error) in [
        ("module t : sim\nresource", "", "errors"),
        ("module t : sim\nconst Bad: i32 = 1 / 0", "", "装载时出了故障"),
        ("module t : sim\nfn begin() { let bad = 1 / 0 }", "t.begin", "开局时出了故障"),
    ] {
        let reply = load(text, setup);
        assert!(reply.contains(error), "{reply}");
        assert_eq!(web::handle(r#"{"op":"snapshot"}"#), ready);
    }
}

#[test]
fn faulted_retry_uses_the_same_inputs() {
    let mut session = program(r#"
module t : sim; use std.game.*
phase p
struct In { divisor: i32 }
struct OutState { n: i32 = 7 }; var out: OutState = default
system s in p { for x in inputs::<In>() { out.n = 7; out.n = 1 / x.divisor } }
"#, &[]);
    let bad = session.input("In", r#"{"divisor":0}"#).unwrap();
    assert!(!session.step(vec![bad]));
    let first = session.snapshot();
    assert!(!session.retry());
    assert_eq!(session.snapshot(), first);
    assert_eq!(session.frame(), 0);
    assert_eq!(session.fault().unwrap().message, "整数除以零");
}

#[test]
fn input_numbers_preserve_width_sign_and_original_digits() {
    let mut session = program(fixture!("input"), &[]);
    let good = session.input("In", r#"{"small":3,"big":9007199254740993,"arr":[7,8]}"#).unwrap();
    assert!(session.step(vec![good]));
    snapshot_has(&session, r#""out":{"small":3,"big":9007199254740993,"arr":[7,8]}"#);
    for (input, reason) in [
        (r#"{"small":300,"big":0,"arr":[7,8]}"#, "`u8`"),
        (r#"{"small":-1,"big":0,"arr":[7,8]}"#, "`u8`"),
        (r#"{"small":3,"big":18446744073709551616,"arr":[7,8]}"#, "`u64`"),
        (r#"{"small":3,"big":9007199254740993.1,"arr":[7,8]}"#, "整数"),
        (r#"{"small":3,"big":0,"arr":[7]}"#, "应有 2 项"),
        (r#"{"small":3,"big":0,"arr":[7,8,9]}"#, "应有 2 项"),
        (r#"{"small":3,"big":0,"arr":[7 8]}"#, "逗号"),
    ] {
        let error = session.input("In", input).unwrap_err();
        assert!(error.contains(reason), "{error}");
    }
    let max = session.input("In", r#"{"small":255,"big":18446744073709551615,"arr":[-2147483648,2147483647]}"#).unwrap();
    assert!(session.step(vec![max]));
    snapshot_has(&session, r#""big":18446744073709551615"#);
}

#[test]
fn fixed_input_checks_both_ends_without_float_rounding() {
    let session = program("module t : sim\nstruct In { x: fix }", &[]);
    for (text, raw) in [("-2147483648", i64::MIN), ("2147483647.99999999976716935634613037109375", i64::MAX), ("-1e-1", -429_496_730)] {
        let Value::Record(_, values) = session.input("In", &format!(r#"{{"x":{text}}}"#)).unwrap() else { panic!("需要一条记录") };
        assert_eq!(values, [Value::Fix(raw)]);
    }
    for text in ["-2147483648.00000000001", "2147483648", "1e9999"] {
        assert!(session.input("In", &format!(r#"{{"x":{text}}}"#)).unwrap_err().contains("`fix`"));
    }
}

#[test]
fn deferred_parameters_must_be_values() {
    for kind in ["task", "action"] {
        for mode in ["ref", "inout"] {
            rejected(&format!("module t : sim\n{kind} f(x: {mode} i32) {{}}"), &[], "参数必须是值");
        }
    }
    let mut session = program(r#"
module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
task later(x: own i32) { out.n += x }
action also(x: own i32) { out.n += x }
fn begin() { let first = 3; let second = 4; start later(move first); schedule(also(move second), frames: 1) }
"#, &[]);
    session.call("t.begin", vec![]).unwrap();
    step(&mut session);
    step(&mut session);
    snapshot_has(&session, r#""n":7"#);
}

#[test]
fn explicit_and_tail_returns_both_enter_adjustment() {
    let mut session = program(r#"
module t : sim; use std.game.*
phase p
struct OutState { early: i32, tail: i32 }; var out: OutState = default
fn f(x: bool) -> i32 { if x { return 3 }; 4 }
system s in p { out.early = f(true); out.tail = f(false) }
"#, &["module m : sim\nuse t.*\npatch change on f { add 2 }"]);
    step(&mut session);
    snapshot_has(&session, r#""early":5,"tail":6"#);
}

#[test]
fn cases_respect_guards_before_fallback() {
    for (condition, expected) in [("false", 3), ("true", 9)] {
        let patch = fixture!("guardmod").replace("when false", &format!("when {condition}"));
        let mut session = program(fixture!("guard"), &[&patch]);
        step(&mut session);
        snapshot_has(&session, &format!(r#""n":{expected}"#));
    }
}

#[test]
fn extern_boundary_runs_inside_call_step_at_every_call() {
    let mut session = program(r#"
module t : sim; use std.game.*
phase p
struct OutState { first: fix, second: fix }; var out: OutState = default
fn f() -> fix { floor(1.5) }
system s in p { out.first = f(); out.second = floor(3.5) }
"#, &[r#"
module m : sim
use t.*
patch boundary on std.core.floor { around(x) { next(x) + host.x } }
patch call_step on f at call std.core.floor { map(result) { result + 1.0 } }
"#]);
    step(&mut session);
    snapshot_has(&session, r#""first":3.5,"second":6.5"#);
}

#[test]
fn integer_adjustments_remain_exact_until_narrowed() {
    let text = r#"
module t : sim; use std.game.*
phase p
struct OutState { n: Wrap<i64>, clipped: i64 }; var out: OutState = default
fn f() -> Wrap<i64> { 3 }
fn g() -> i64 { 3 }
system s in p { out.n = f(); out.clipped = g() }
"#;
    let mut session = program(text, &[r#"
module m : sim
use t.*
patch exact on f { scale 4611686018427387904, scale 4611686018427387904, scale 4611686018427387904 }
patch clamp on g { scale 9223372036854775807, scale 9223372036854775807, at_most 7 }
"#]);
    step(&mut session);
    snapshot_has(&session, r#""n":0,"clipped":7"#);
}

#[test]
fn generic_extern_integer_result_is_narrowed() {
    let mut session = program(r#"
module t : sim; use std.game.*
phase p
struct OutState { n: i8 = 7 }; var out: OutState = default
system s in p { let a: i8 = -128; out.n = abs(a) }
"#, &[]);
    assert!(!session.step(vec![]));
    assert_eq!(session.fault().unwrap().message, "整数越界");
    snapshot_has(&session, r#""n":7"#);
}

#[test]
fn out_of_range_literals_are_compile_errors_even_for_wrap_and_sat() {
    for (ty, literal) in [
        ("i8", "128"), ("i8", "-129"), ("u8", "-1"), ("u64", "18446744073709551616"),
        ("Sat<i8>", "200"), ("Wrap<i8>", "200"), ("fix", "2147483648.0"), ("fix", "-2147483648.00000000001"),
        ("u64", "999999999999999999999999999999999999999999999999"),
    ] {
        rejected(&format!("module t : sim\nconst N: {ty} = {literal}"), &[], "字面量");
    }
    rejected("module t : sim\nfn unused(x: i8 = 128) {}", &[], "字面量");
    rejected("module t : sim\nstruct Unused { x: fix = 2147483648.0 }", &[], "字面量");
    let session = program("module t : sim\nstruct OutState { lo: i8 = -128, hi: u64 = 18446744073709551615, min_fix: fix = -2147483648.0 }; var out: OutState = default", &[]);
    snapshot_has(&session, r#""lo":-128,"hi":18446744073709551615,"min_fix":-2147483648"#);
}

#[test]
fn constants_run_once_on_demand_and_resource_defaults_use_them() {
    let session = program(r#"
module t : sim
struct Entry { n: i32 }
registry Entries: Entry
stage content
const A: i32 = B + B
const B: i32 = size() + 1
fn size() -> i32 { var count = 0; for (id, entry) in Entries { count += 1 }; count }
define Entries.first = Entry { n: A }
define Entries.second = Entry { n: 4 }
struct OutState { n: i32 = A, zero: i32 }; var out: OutState = default
"#, &[]);
    snapshot_has(&session, r#""out":{"n":2,"zero":0}"#);
    snapshot_has(&session, r#""first":{"n":2}"#);
    let cycle = compile("module t : sim\nconst A: i32 = B\nconst B: i32 = A", &[]);
    assert_eq!(Session::new(cycle.code, &[]).err().unwrap().message, "常量初值循环依赖");
}

#[test]
fn constants_reject_transitive_world_reads_and_writes() {
    for operation in ["out.n", "{ out.n += 1; 0 }", "{ for x in inputs::<In>() {}; 0 }"] {
        let text = format!(r#"
module t : sim; use std.game.*
struct OutState {{ n: i32 }}; var out: OutState = default
struct In {{ n: i32 }}
fn relay() -> i32 {{ read() }}
fn read() -> i32 {{ {operation} }}
const K: i32 = relay()
"#);
        rejected(&text, &[], "常量的初值不能读写世界");
    }
    rejected(r#"
module t : sim
struct OutState { n: i32 }; var out: OutState = default
const K: i32 = 3
"#, &["module m : sim\nuse t.*\npatch read on K { replace() { out.n } }"], "常量的初值不能读写世界");
}

#[test]
fn when_allows_world_reads_and_local_mutation() {
    let text = r#"
module t : sim; use std.game.*
phase p
struct OutState { n: i32 = 2 }; var out: OutState = default
fn increment(x: inout i32) { x += 1 }
fn condition() -> bool { var local = 0; increment(&local); out.n == local + 1 }
fn f() -> i32 { 3 }
system s in p { out.n = f() }
"#;
    let built = compile(text, &["module m : sim\nuse t.*\npatch yes when condition() on f { add 2 }"]);
    for (name, reads) in [("condition", true), ("increment", false), ("f", true)] {
        let index = built.resolution.symbols.iter().position(|symbol| symbol.module == "t" && symbol.name == name).unwrap();
        let effect = built.checked.effects[&faux::resolve::SymId(index)];
        assert_eq!((effect.reads_world, effect.writes_world), (reads, false));
    }
    let mut session = Session::new(built.code, &[]).unwrap();
    step(&mut session);
    snapshot_has(&session, r#""n":5"#);
}

#[test]
fn all_when_guards_reject_writes_through_recursion_aliases_and_patches() {
    let text = r#"
module t : sim
struct OutState { n: i32 }; var out: OutState = default
fn change(x: inout i32) { alias alias_x = x; alias_x += 1 }
fn helper(x: inout i32, n: i32) { if n > 0 { relay(&x, n - 1) } else { change(&x) } }
fn relay(x: inout i32, n: i32) { helper(&x, n) }
fn impure() -> bool { alias alias_n = out.n; relay(&alias_n, 1); true }
fn pure() -> bool { true }
fn f() -> i32 { 3 }
"#;
    for advice in ["add 1", "replace() { 4 }", "before {}"] {
        let patch = format!("module m : sim\nuse t.*\npatch bad when impure() on f {{ {advice} }}");
        rejected(text, &[&patch], "`when` 不能改世界");
    }
    rejected(text, &[r#"
module m : sim
use t.*
patch writer on pure { before { out.n = 1 } }
patch bad when pure() on f { replace() { 4 } }
"#], "`when` 不能改世界");
    let guarded_case = fixture!("guardmod").replace("when false", "when impure()");
    let match_text = format!("{}\nfn impure() -> bool {{ out.n = 1; true }}", fixture!("guard"));
    rejected(&match_text, &[&guarded_case], "`when` 不能改世界");
}

#[test]
fn effects_follow_replaced_call_positions_and_implicit_defaults() {
    let text = r#"
module t : sim
struct OutState { n: i32 }; var out: OutState = default
fn noop(x: inout i32) {}
fn condition() -> bool { var local = 0; noop(&local); true }
fn f() -> i32 { 3 }
"#;
    rejected(text, &[r#"
module outer : sim
use t.*
patch swap on condition at call noop { around(x) { next(&out.n) } }
patch bad when condition() on f { before {} }
"#, r#"
module inner : sim
use t.*
patch write on condition at call noop { replace(x) { x += 1 } }
"#], "`when` 不能改世界");

    rejected(r#"
module t : sim
struct OutState { n: i32 }; var out: OutState = default
struct Item { n: i32 = out.n }
fn from_default(x: Item = Item {}) -> i32 { x.n }
const K: i32 = from_default()
"#, &[], "常量的初值不能读写世界");
}

#[test]
fn defaults_read_preceding_arguments_and_restore_recursive_bindings() {
    let mut session = program(r#"
module t : sim; use std.game.*
phase p
struct OutState { n: i32, trace: i32 }; var out: OutState = default
fn mark(x: i32) -> i32 { out.trace = out.trace * 10 + x; x }
fn f(a: i32, b: i32 = mark(a + 1), c: i32 = b + 1) -> i32 {
    if a == 1 { let sub = f(0); return a * 100 + b * 10 + c + sub }
    a * 100 + b * 10 + c
}
system s in p { out.n = f(mark(1)) }
"#, &[]);
    step(&mut session);
    snapshot_has(&session, r#""n":135,"trace":121"#);
}

#[test]
fn setup_events_commit_and_failed_host_calls_publish_nothing() {
    let mut session = program(r#"
module t : sim; use std.game.*
struct Ping { n: i32 }; impl Event for Ping {}
fn begin() { emit(Ping { n: 5 }) }
fn bad() { emit(Ping { n: 99 }); let bad = 1 / 0 }
"#, &[]);
    session.call("t.begin", vec![]).unwrap();
    assert!(session.call("t.bad", vec![]).is_err());
    session.call("t.begin", vec![]).unwrap();
    snapshot_has(&session, r#""events":[{"type":"Ping","data":{"n":5}},{"type":"Ping","data":{"n":5}}]"#);
    step(&mut session);
    assert!(session.events.is_empty());
}

#[test]
fn chain() {
    let mut session = program(fixture!("chain"), &[fixture!("chain1"), fixture!("chain2")]);
    step(&mut session);
    snapshot_has(&session, r#""n":16,"calls":4"#);
}

#[test]
fn full() {
    let mut session = program(fixture!("full"), &[fixture!("fullmod")]);
    step(&mut session);
    snapshot_has(&session, r#""trace":12345"#);
}

#[test]
fn early() {
    let mut session = program(fixture!("early"), &[fixture!("earlymod")]);
    step(&mut session);
    snapshot_has(&session, r#""n":4"#);
}

#[test]
fn jump() {
    let mut session = program(fixture!("jump"), &[fixture!("jumpmod")]);
    step(&mut session);
    snapshot_has(&session, r#""n":44"#);
}

#[test]
fn opts() {
    let mut session = program(fixture!("opts"), &[fixture!("optsmod")]);
    step(&mut session);
    snapshot_has(&session, r#""n":8"#);
}

#[test]
fn tmp() {
    let mut session = program(fixture!("tmp"), &[]);
    step(&mut session);
    snapshot_has(&session, r#""n":4"#);
}

#[test]
fn qyield() {
    let mut session = program(fixture!("qyield"), &[]);
    session.call("t.begin", vec![]).unwrap();
    step(&mut session);
    assert!(!session.step(vec![]));
    let fault = session.fault().unwrap();
    assert_eq!((fault.frame, fault.message.as_str()), (1, "读写的位置不存在"));
    snapshot_has(&session, r#""H":{"n":1}"#);
}

#[test]
fn order() {
    let mut session = program(fixture!("order"), &[]);
    step(&mut session);
    snapshot_has(&session, r#""n":21,"trace":12"#);
}

#[test]
fn old_container_positions_do_not_revive() {
    for text in [fixture!("aba"), fixture!("alias")] {
        let mut session = program(text, &[]);
        assert!(!session.step(vec![]));
        assert_eq!(session.fault().unwrap().message, "读写的位置不存在");
        assert_eq!(session.frame(), 0);
    }
}

#[test]
fn direct_map_assignment_inserts_but_alias_assignment_does_not() {
    let mut session = program(fixture!("map"), &[]);
    assert!(!session.step(vec![]));
    assert_eq!(session.fault().unwrap().kind, "MissingKey");
    let direct = fixture!("map").replace("alias old = out.xs[3]; old = 9", "out.xs[3] = 9");
    let mut session = program(&direct, &[]);
    step(&mut session);
    snapshot_has(&session, r#""xs":[[3,9]]"#);
}

#[test]
fn next_and_scheduled_actions_inherit_metering() {
    for (text, patch, frame) in [(fixture!("fuel"), fixture!("fuelmod"), 0), (fixture!("timer"), fixture!("timermod"), 1)] {
        let mut session = program(text, &[patch]);
        for _ in 0..frame { step(&mut session); }
        assert!(!session.step(vec![]));
        let fault = session.fault().unwrap();
        assert_eq!((fault.frame, fault.message.as_str()), (frame, "模组的代码用完了这一帧的燃料"));
        snapshot_has(&session, r#""n":0"#);
    }
}

#[test]
fn integers_round_to_f32_before_comparison() {
    let mut session = program(fixture!("f32"), &[]);
    step(&mut session);
    snapshot_has(&session, r#""equal":true"#);
}
