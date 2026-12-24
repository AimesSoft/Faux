//! 整条链路的验收：从源码到运行结果。

use faux::run::Session;
use faux::{SourceFile, build};

#[path = "../web/src/tidegarden.rs"]
mod tidegarden;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

fn read(dir: &str, is_mod: bool, only: &[&str]) -> Vec<SourceFile> {
    let mut paths: Vec<_> = std::fs::read_dir(format!("{ROOT}/../{dir}")).unwrap().map(|e| e.unwrap().path()).collect();
    paths.sort();
    paths
        .into_iter()
        .filter(|path| only.is_empty() || only.contains(&path.file_stem().unwrap().to_str().unwrap()))
        .map(|path| SourceFile { path: path.display().to_string(), text: std::fs::read_to_string(&path).unwrap(), is_mod })
        .collect()
}

/// 本体加上指定的模组，已经开局。
fn game(mods: &[&str]) -> Session {
    let mut sources = read("std", false, &[]);
    sources.extend(read("demo/src/game", false, &[]));
    if !mods.is_empty() {
        sources.extend(read("demo/src/mods", true, mods));
    }
    let built = build(&sources).unwrap_or_else(|errors| panic!("{}", errors.join("\n")));
    let mut session = Session::new(built.code, tidegarden::NATIVES).unwrap();
    session.call("tidegarden.setup.new_game", vec![]).unwrap();
    session
}

/// 一段独立的程序，模块名 `t`。
fn program(text: &str, patch: &str) -> Session {
    let mut sources = read("std", false, &["core"]);
    sources.push(SourceFile { path: "t.fx".into(), text: format!("module t : sim; use std.game.*\nphase p\n{text}"), is_mod: false });
    if !patch.is_empty() {
        sources.push(SourceFile { path: "m.fx".into(), text: format!("module m : sim; use std.game.*\nuse t.*\n{patch}"), is_mod: true });
    }
    let built = build(&sources).unwrap_or_else(|errors| panic!("{}", errors.join("\n")));
    Session::new(built.code, &[]).unwrap()
}

fn field(session: &Session, resource: &str, name: &str) -> String {
    let snapshot = session.snapshot();
    let at = snapshot.find(&format!("\"{resource}\":{{")).unwrap();
    let rest = &snapshot[at..];
    let at = rest.find(&format!("\"{name}\":")).unwrap() + name.len() + 3;
    rest[at..].split([',', '}']).next().unwrap().to_string()
}

#[test]
fn the_game_runs_and_is_deterministic() {
    let run = || {
        let mut session = game(&[]);
        for _ in 0..1200 {
            assert!(session.step(vec![]), "{:?}", session.fault());
        }
        session.snapshot()
    };
    let (first, second) = (run(), run());
    assert_eq!(first, second);
    assert!(first.contains("\"cycle\":2"));
}

#[test]
fn commutative_patches_merge_regardless_of_order() {
    // 强度原本是 2 + n。逆潮 +1，风暴纪元 +2 再 ×2：(2 + n + 3) × 2。
    for mods in [["ebbtide", "stormage"], ["stormage", "ebbtide"]] {
        let mut session = game(&mods);
        while field(&session, "storm", "count") == "0" {
            assert!(session.step(vec![]), "{:?}", session.fault());
        }
        assert_eq!(field(&session, "storm", "level"), "12");
        // 间隔从 4 个周期压到了 2 个。
        assert_eq!(field(&session, "tide", "cycle"), "2");
    }
}

#[test]
fn generated_content_sees_other_mods_content() {
    let session = game(&["deepcurrent", "concentrate"]);
    let snapshot = session.snapshot();
    assert!(snapshot.contains("\"inkweed_dense\""));
    assert!(snapshot.contains("\"浓缩墨藻\""));
}

#[test]
fn a_faulting_mod_stops_the_session_at_the_frame_start() {
    let mut sources = read("std", false, &[]);
    sources.extend(read("demo/src/game", false, &[]));
    sources.extend(read("demo/src/mods", true, &["buggy"]));
    let mut session = Session::new(build(&sources).unwrap().code, tidegarden::NATIVES).unwrap();
    // 场上没有游鳐：除以零。
    assert!(!session.step(vec![]));
    let record = session.fault().cloned().unwrap();
    assert_eq!((record.message.as_str(), record.module.as_str(), record.is_mod), ("整数除以零", "buggy", true));
    assert_eq!(session.frame(), 0);
    // 这一帧里本体已经做过的事（潮汐推进）也不算数。
    assert_eq!(field(&session, "tide", "phase"), "0");
    // 原样重试，在同一处再次失败。
    assert!(!session.retry());
    let again = session.fault().cloned().unwrap();
    assert_eq!((again.line, again.col, again.frame), (record.line, record.col, 0));
}

#[test]
fn a_ticket_only_authorizes_its_own_slot() {
    let mut session = game(&["overreach"]);
    let save = session.input("Command", r#"{"Save":["slot1"]}"#).unwrap();
    assert!(session.step(vec![save]));
    assert!(session.log[0].contains("拒绝存档"), "{:?}", session.log);

    let mut session = game(&[]);
    let save = session.input("Command", r#"{"Save":["slot1"]}"#).unwrap();
    assert!(session.step(vec![save]));
    assert!(session.log[0].contains("已存档到「slot1」"));
}

#[test]
fn an_injected_yield_suspends_the_host_and_resumes_in_place() {
    // act 是普通函数。补丁在它的匹配里加了一个会让出的分支；
    // 调用它的任务跟着挂起，三帧之后从原处接着走，实参不重新求值。
    let mut session = program(
        "enum Mood { Idle, Busy }
         struct LogState { args: i32, steps: i32, after: i32 }; var log: LogState = default
         fn pick() -> Mood { log.args += 1\n Mood.Idle }
         fn act(mood: Mood) -> i32 { match mood { Mood.Idle => 1\n Mood.Busy => 2 } }
         task life() { let result = act(pick())\n log.after = result }
         fn begin() { start life() }",
        "extend Mood { Tend else Mood.Idle }
         patch choose on pick { map(mood) { Mood.Tend } }
         patch tending on act at match Mood { case Mood.Tend { for _ in 0..3 { log.steps += 1\n yield }\n 7 } }",
    );
    session.call("t.begin", vec![]).unwrap();
    for expected in [1, 2, 3] {
        assert!(session.step(vec![]));
        assert_eq!((field(&session, "log", "steps"), field(&session, "log", "after")), (expected.to_string(), "0".into()));
    }
    assert!(session.step(vec![]));
    assert_eq!((field(&session, "log", "args"), field(&session, "log", "after")), ("1".into(), "7".into()));
}

#[test]
fn unknown_variants_fall_back_where_nobody_handles_them() {
    let mut session = program(
        "enum Mood { Idle, Busy }
         struct OutState { seen: i32 }; var out: OutState = default
         fn make() -> Mood { Mood.Idle }
         fn act(mood: Mood) -> i32 { match mood { Mood.Idle => 1\n Mood.Busy => 2 } }
         system s in p { out.seen = act(make()) }",
        "extend Mood { Tend(n: i32) else Mood.Busy }
         patch choose on make { replace() { Mood.Tend(5) } }",
    );
    assert!(session.step(vec![]));
    assert_eq!(field(&session, "out", "seen"), "2");
}

#[test]
fn a_reinstalled_component_is_not_the_old_one() {
    let mut session = program(
        "struct Hp { n: i32 }; impl Component for Hp {}
         struct OutState { n: i32 }; var out: OutState = default
         system s in p {
             let e = spawn(Hp { n: 1 })
             alias hp = e[Hp]
             e.remove::<Hp>()
             e.add(Hp { n: 2 })
             out.n = e[Hp].n
             hp.n = 9
         }",
        "",
    );
    assert!(!session.step(vec![]));
    assert_eq!(session.fault().unwrap().message, "读写的位置不存在");
}

#[test]
fn writable_arguments_must_not_overlap_at_run_time() {
    let mut session = program(
        "struct OutState { items: [i32; 4] }; var out: OutState = default
         fn swap(a: inout i32, b: inout i32) { let t = a\n a = b\n b = t }
         fn pick(i: u32, j: u32) { swap(&out.items[i], &out.items[j]) }
         system s in p { out.items[1] = 5\n pick(0, 1)\n pick(2, 2) }",
        "",
    );
    assert!(!session.step(vec![]));
    assert_eq!(session.fault().unwrap().message, "同一次调用的两个可写实参指向了同一个位置");
}

#[test]
fn around_can_change_arguments_and_skip_downstream() {
    let mut session = program(
        "struct OutState { a: i32, b: i32, calls: i32 }; var out: OutState = default
         fn cost(n: i32) -> i32 { out.calls += 1\n n * 10 }
         system s in p { out.a = cost(1)\n out.b = cost(100) }",
        "patch cap on cost { around(n) { if n > 50 { return -1 }\n next(n + 1) + next(n) } }",
    );
    assert!(session.step(vec![]));
    assert_eq!((field(&session, "out", "a"), field(&session, "out", "b"), field(&session, "out", "calls")), ("30".into(), "-1".into(), "2".into()));
}

#[test]
fn a_runaway_mod_runs_out_of_fuel() {
    let mut session = program("struct OutState { n: i32 }; var out: OutState = default\n system s in p { out.n = 1 }", "system spin in p { loop { } }");
    assert!(!session.step(vec![]));
    assert_eq!(session.fault().unwrap().message, "模组的代码用完了这一帧的燃料");
    assert_eq!(field(&session, "out", "n"), "0");
}
