mod support;

use faux::{SourceFile, build, run::Session};

fn sources(host: &str, modules: &[&str]) -> Vec<SourceFile> {
    let mut text = String::from("module t : sim; use std.game.*\n");
    let (imports, body) = host.rsplit_once("\n\n").filter(|(imports, _)| imports.starts_with("use "))
        .map_or(("", host), |parts| parts);
    text.push_str(imports);
    text.push_str("\nphase p\n");
    text.push_str(body);
    let mut files = vec![
        support::runner(),
        SourceFile { path: "core.fx".into(), text: include_str!("../../std/core.fx").into(), is_mod: false },
        SourceFile { path: "shell.fx".into(), text: include_str!("../../std/shell.fx").into(), is_mod: false },
        SourceFile { path: "host.fx".into(), text, is_mod: false },
    ];
    files.extend(modules.iter().enumerate().map(|(index, text)| SourceFile {
        path: format!("mod_{index}.fx"), text: (*text).into(), is_mod: true,
    }));
    files
}

fn load(host: &str, modules: &[&str]) -> Session {
    let built = build(&sources(host, modules)).unwrap_or_else(|errors| panic!("{}", errors.join("\n")));
    Session::new(built.code, &[]).unwrap()
}

fn reject(host: &str, modules: &[&str]) -> String {
    match build(&sources(host, modules)) {
        Ok(_) => panic!("应当拒绝"),
        Err(errors) => errors.join("\n"),
    }
}

fn call(session: &mut Session, name: &str) -> String {
    let value = session.call(name, vec![]).unwrap();
    session.value_json(&value)
}

#[test]
fn borrowed_collection_cannot_supply_an_owned_argument() {
    let errors = reject("fn take(items: own [i32]) {}\nfn bad(items: ref [i32]) { take(move items) }", &[]);
    assert!(errors.contains("只能移交整个自有集合槽"), "{errors}");
}

#[test]
fn conditional_fallback_checks_each_exit_and_effect() {
    let host = "enum Mood { Idle, Score(i32) }\nstruct OutState { n: i32 }; var out: OutState = default\nfn number() -> i32 { out.n }\nfn made() -> Mood { Mood.Idle }";
    let module = |expr: &str| format!("module m : sim\nuse t.*\nextend Mood {{ New(x: i32) else {expr} }}");
    load(host, &[&module("if x == 0 { Mood.Idle } else { match x { 1 => Mood.Idle, _ => Mood.Score(x) } }")]);
    load(host, &[&module("{ if x == 0 { return Mood.Idle }; Mood.Score(x) }")]);
    assert!(reject(host, &[&module("{ if x == 0 { return made() }; Mood.Score(x) }")]).contains("每个出口"));
    for exit in ["if x == 0 { Mood.Idle } else { Mood.New(x) }", "match x { 0 => Mood.Idle, _ => made() }"] {
        assert!(reject(host, &[&module(exit)]).contains("每个出口"));
    }
    assert!(reject(host, &[&module("Mood.Score(number())")]).contains("不能读写世界"));
}

#[test]
fn woven_exit_needs_value() {
    let patch = &["module m : sim\nuse t.*\npatch omit on f at #exit { replace {} }"];
    assert!(reject("fn f() -> i32 { #exit: return 4 }", patch).contains("织入后"));
    assert_eq!(call(&mut load("fn f() -> i32 { #exit: return 4; 7 }", patch), "t.f"), "7");
}

#[test]
fn whole_store_invalidates_nested_member() {
    let mut session = load("struct Box { items: [i32] }\nfn f() { var s = Box { items: [3] }; alias p = s.items[0]; let t = s; s = t; print(format(p)) }", &[]);
    assert!(session.call("t.f", vec![]).unwrap_err().message.contains("位置不存在"));
}

#[test]
fn overlap_gate_does_not_read_the_stale_argument() {
    let mut session = load("fn take(a:inout i32,b:inout i32,c:inout i32) {}\nfn f() { var xs = [0]; alias p = xs[0]; xs = [0]; let i = 0; take(&xs[0], &xs[i], &p) }", &[]);
    assert_eq!(session.call("t.f", vec![]).unwrap_err().kind, "Overlap");
    let mut session = load("fn take(a:inout i32,b:inout i32,c:ref i32) {}\nfn f() { var xs = [0]; alias p = xs[0]; xs = [0]; let i = 0; take(&xs[0], &xs[i], &p) }", &[]);
    assert_eq!(session.call("t.f", vec![]).unwrap_err().kind, "Overlap");
}

#[test]
fn events_use_actual_segment_positions() {
    let mut session = load(r#"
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
"#, &[r#"module view : view; use std.game.*
use t.*
system show in p { for event in events::<Ping>() { print(format(event.n)) } }
"#]);
    for _ in 0..3 { assert!(session.step(vec![])); }
    assert!(session.snapshot().contains(r#""out":{"early":3,"same":3,"late":3}"#));
    assert_eq!(session.output, ["3"]);
    assert!(reject("struct Ping { n: i32 }; impl Event for Ping {}\nfn bad() { events::<Ping>() }", &[]).contains("只能用在"));
}

#[test]
fn yielded_events_are_visible_but_faulting_frames_do_not_publish() {
    let mut session = load(r#"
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
"#, &[]);
    call(&mut session, "t.setup");
    assert!(session.step(vec![]));
    assert!(session.snapshot().contains(r#""out":{"n":1}"#));
    assert!(!session.step(vec![]));
    let snapshot = session.snapshot();
    assert!(snapshot.contains(r#""out":{"n":1}"#));
    assert!(snapshot.contains(r#""events":[{"type":"Ping","data":{"n":1}}]"#));
}

#[test]
fn generators_see_only_earlier_entries_and_explicit_predecessors() {
    let host = r#"
stage seed
struct Item { n: i32 }
registry Stock: Item
define Stock.seed = Item { n: 1 }
"#;
    let producer = r#"module producer : sim
use t.*
generate supply in seed { define Stock["supplied"] = Item { n: 6 } }
"#;
    let counter = r#"module counter : sim
use t.*
generate sample in seed {
    define Stock["own"] = Item { n: 2 }
    var total = 0
    for (_, item) in Stock { total += item.n }
    define Stock["isolated"] = Item { n: total }
}
"#;
    let follower = r#"module follower : sim
use t.*
generate sample in seed after producer.seed {
    var total = 0
    for (_, item) in Stock { total += item.n }
    define Stock["dependent"] = Item { n: total }
}
"#;
    for order in [[producer, counter, follower], [follower, counter, producer]] {
        let snap = load(host, &order).snapshot();
        assert!(snap.contains(r#""isolated":{"n":1}"#), "{snap}");
        assert!(snap.contains(r#""dependent":{"n":7}"#), "{snap}");
    }
    let clash = r#"module clash : sim
use t.*
generate again in seed { define Stock["seed"] = Item { n: 6 } }
"#;
    let failed = std::panic::catch_unwind(|| load(host, &[clash]).snapshot());
    assert!(failed.map_or(true, |snap| !snap.contains(r#""fault":null"#)), "重名登记应当失败");
}

#[test]
fn declaration_order_cycles_are_rejected() {
    for host in ["stage alpha after beta\nstage beta after alpha", "phase alpha after beta\nphase beta after alpha",
        "system alpha in p after beta {}\nsystem beta in p after alpha {}"] {
        let diagnostic = reject(host, &[]);
        assert!(diagnostic.contains("成环") && diagnostic.contains("alpha") && diagnostic.contains("beta"), "{diagnostic}");
    }
    assert!(reject("fn target() {}", &["module m : sim\nuse t.*\npatch alpha on target { order after beta, before {} }\npatch beta on target { order after alpha, before {} }"]).contains("成环"));
    assert!(reject("stage seed", &["module a : sim\nuse t.*\ngenerate alpha in seed after b.seed {}",
        "module b : sim\nuse t.*\ngenerate beta in seed after a.seed {}" ]).contains("成环"));
}

#[test]
fn optional_query_reads_the_component_when_reaching_the_row() {
    let mut session = load(r#"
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
"#, &[]);
    assert_eq!(call(&mut session, "t.sample"), "7");
}

#[test]
fn unique_values_cannot_escape_or_be_copied() {
    let prelude = "use std.shell.{SaveSlot, SaveTicket, save_ticket}\n\n";
    for (body, diagnostic) in [
        ("fn leak(slot: SaveSlot) -> SaveTicket { save_ticket(slot) }", "不能由有函数体的函数返回"),
        ("fn copy(slot: SaveSlot) { with ticket = save_ticket(slot) { let duplicate = ticket } }", "不能复制"),
        ("fn pack(slot: SaveSlot) { let items = [save_ticket(slot)] }", "`unique struct`"),
    ] {
        let errors = reject(&format!("{prelude}{body}"), &[]);
        assert!(errors.contains(diagnostic), "{errors}");
    }
}

#[test]
fn tuple_context_does_not_promote_existing_values() {
    let mut session = load(r#"
fn read(pair: (i32?, i32)) -> i32 { let (value, _) = pair; value! }
fn tail() -> (i32?, i32) { (7, 1) }
fn direct() -> i32 { read((8, 1)) }
"#, &[]);
    assert_eq!(call(&mut session, "t.tail"), "[7,1]");
    assert_eq!(call(&mut session, "t.direct"), "8");
    assert!(reject("fn wrong() -> (i32?, i32) { let pair = (7, 1); pair }", &[]).contains("实际"));
}

#[test]
fn expression_patches_wrap_reads_without_recursion() {
    let mut session = load("struct OutState { n: i32 = 2 }; var out: OutState = default\nfn amount(n: i32) -> i32 { (#gain n) + (#field out.n) }",
        &["module m : sim\nuse t.*\npatch gain on amount at expr #gain { map(value) { value * 2 } }\npatch field on amount at expr #field { map(value) { value + 1 } }"]);
    let value = session.call("t.amount", vec![faux::code::Value::Int(4)]).unwrap();
    assert_eq!(session.value_json(&value), "11");
}

#[test]
fn suspension_paths_include_woven_calls() {
    let errors = reject("fn helper() { yield }\nfn middle() {}\nfn boundary() nosuspend { middle() }",
        &["module m : sim\nuse t.*\npatch inject on middle { before { helper() } }"]);
    assert!(errors.contains("t.boundary → t.middle → m.inject → t.helper → yield"), "{errors}");
    assert!(reject("stage seed\nfn helper() { yield }\ngenerate data in seed { helper() }", &[]).contains("生成器不能让出"));
    assert!(reject("fn helper() -> bool { yield; true }\nconst value: bool = helper()", &[]).contains("初值不能让出"));
    assert!(reject("fn helper() -> bool { yield; true }\nfn target() {}",
        &["module m : sim\nuse t.*\npatch inject when helper() on target { before {} }"]).contains("`when`不能让出"));
    assert!(reject("", &["module m : view; use std.game.*\nuse t.*\nsystem render in p { yield }"]).contains("系统不能让出"));
}

#[test]
fn view_fault_records_the_start_of_the_frame() {
    let mut session = load("", &["module m : view; use std.game.*\nuse t.*\nsystem render in p { let zero = 0; let bad = 1 / zero }"]);
    assert!(session.step(vec![]));
    assert_eq!((session.frame(), session.view_errors[0].frame), (1, 0));
    assert!(session.step(vec![]));
    assert_eq!((session.frame(), session.view_errors[0].frame), (2, 1));
}

#[test]
fn next_and_host_are_ordinary_names_outside_patches() {
    let mut session = load("struct Holder { value: i32 }\nfn next(host: Holder) -> i32 { host.value }\nfn read() -> i32 { let host = Holder { value: 12 }; next(host) }", &[]);
    assert_eq!(call(&mut session, "t.read"), "12");
}

#[test]
fn statement_anchors_keep_let_bindings_in_scope() {
    let host = r#"struct OutState { n: i32 }; var out: OutState = default
fn run() -> i32 {
    #bind: let value = 4
    #change: out.n += value
    return out.n
}
"#;
    let mut session = load(host, &[r#"module m : sim
use t.*
patch binding on run at expr #bind { around { next() } }
patch change on run at #change {
    before { out.n = 1 }
    around { next(); next() }
    after { out.n += 2 }
}
"#]);
    assert_eq!(call(&mut session, "t.run"), "13");
    assert!(reject(host, &["module m : sim\nuse t.*\npatch binding on run at #bind { around { next(); next() } }"]).contains("at init"));
    assert!(reject(host, &["module m : sim\nuse t.*\npatch binding on run at #bind { replace { next() } }"]).contains("绑定整句不能使用 `replace`"));
    assert!(reject("fn bad() { #twice: let n = 2; #twice n }", &[]).contains("出现了两次"));
}

#[test]
fn defers_run_in_reverse_on_exit_but_not_on_yield_or_fault() {
    let mut session = load(r#"
task work() {
    defer { print("outer") }
    for index in 0..3 {
        defer { print(format(index)) }
        if index == 0 { continue }
        break
    }
    defer { print("inner") }
    yield
    return
}
fn start_work() { start work() }
fn fail() { defer { print("discarded") }; print("also discarded"); todo }
"#, &[]);
    call(&mut session, "t.start_work");
    assert!(session.step(vec![]));
    assert_eq!(session.output, ["0", "1"]);
    assert!(session.step(vec![]));
    assert_eq!(session.output, ["0", "1", "inner", "outer"]);
    assert!(session.call("t.fail", vec![]).is_err());
    assert_eq!(session.output.len(), 4);
    assert!(reject("fn nope() { defer { yield } }", &[]).contains("`defer` 块里不能写 `yield`"));
    assert!(reject("fn later() { yield }\nfn nope() { defer { later() } }", &[]).contains("`defer` 块不能让出"));
}

#[test]
fn collections_and_map_entry_installations() {
    let mut session = load(r#"
fn operations() -> (i32, i32, i32, i32, bool, bool) {
    var array = [1, 2]
    let contained = array.contains(1)
    let last = array.pop()!
    array.clear()
    var set: Set<i32> = Set()
    set.insert(2)
    set.insert(1)
    let duplicate = set.insert(2)
    var order = 0
    for item in set { order = order * 10 + item }
    set.remove(1)
    var map: Map<i32, i32> = Map()
    map[1] = 3
    map[2] = 4
    alias kept = map[2]
    map.remove(1)
    map[1] = 8
    (last + array.len(), order, set.len(), kept + map.len(), contained, duplicate)
}
fn stale() -> i32 {
    var map: OrderedMap<i32, i32> = OrderedMap()
    map[1] = 4
    alias old = map[1]
    map.remove(1)
    map[1] = 8
    old
}
"#, &[]);
    assert_eq!(call(&mut session, "t.operations"), "[2,12,1,6,true,false]");
    assert!(session.call("t.stale", vec![]).unwrap_err().message.contains("位置不存在"));
}

#[test]
fn printing_commits_with_load_and_frames() {
    let mut session = load(r#"
stage seed
generate init in seed { print("load") }
struct OutState { n: i32 }; var out: OutState = default
system say in p { print("frame"); out.n += 1 }
system fail in p { if out.n == 2 { todo } }
fn value() -> i32 { print("call"); 9 }
"#, &[]);
    assert_eq!(session.output, ["load"]);
    assert_eq!(call(&mut session, "t.value"), "9");
    assert!(session.step(vec![]));
    assert!(!session.step(vec![]));
    assert!(session.snapshot().contains(r#""output":["load","call","frame"]"#));
}

#[test]
fn missing_resource_import_names_the_module() {
    let errors = reject("fn read() -> i32 { remote.n }", &["module other : sim\nstruct RemoteState { n: i32 }; var remote: RemoteState = default"]);
    assert!(errors.contains("没有引入资源 `remote`；它在模块 `other` 中"), "{errors}");
}
