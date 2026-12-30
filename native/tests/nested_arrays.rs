//! 世界里嵌套在数组元素中的位置：随机拼出的系统逐个执行，状态、故障种类与位点都与 exec 一致，
//! 而且这些系统真的走原生入口。

#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::{SourceFile, library::complete};
use faux_exec::{model::{Place, Root}, reference::{FrameMeter, Session as Oracle}};
use faux_native::aot::{AotModule, infer_domains};
use faux_pipeline::{Script, load_modules};
use std::fmt::Write;

const WORLD: &str = r#"module base : sim
use std.game.*
use std.list.*
phase p
struct Pair { a: i32, b: fix }
enum Held { nothing, count(i32), many(Array<i32>) }
struct Row { cells: Array<i32>, mark: i32, label: Text, pairs: Array<Pair>, held: Held, at: Pair }
struct Group { tag: i32, rows: Array<Row>, grid: Array<Array<i32>> }
struct Board { groups: Array<Group>, rows: Array<Row>, flats: Array<Pair>, turn: i32 }
var board: Board = default
struct Out { n: i64, t: Text }
var out: Out = default
struct Pack { items: Array<i32>, rows: Array<Row>, load: i32, pairs: Array<Pair> }
impl Component for Pack {}

fn numbers(n: i32, seed: i32) -> Array<i32> { var all: Array<i32> = []; for i in 0..n { all.push(i * seed + 1) }; all.clone() }
fn row(n: i32, seed: i32) -> Row {
    Row { cells: numbers(n, seed), mark: seed, label: "r{seed}", pairs: [Pair { a: seed, b: 0.5 }, Pair { a: 2, b: 1.25 }], held: Held.many([seed, 7]), at: Pair { a: seed, b: 2.0 } }
}
fn bump(r: inout Row, k: i32) { r.mark += k; r.cells[0] += r.mark; r.at.b += 0.25 }
fn grow(cells: inout Array<i32>, k: i32) { cells.push(k); cells[cells.len() - 1] += 1 }
fn trade(a: inout i32, b: inout i32) { let c = a; a = b; b = c }
fn wipe(mark: inout i32, k: i32) { board.rows.clear(); mark = k }
fn shrink(cell: inout i32, at: i32) { let gone = board.rows[at].cells.pop(); cell += 1 }
fn recycle(mark: inout i32, k: i32) { let gone = board.rows.pop(); board.rows.push(row(k, k)); mark = k }
fn refill(cell: inout i32, at: i32) { let gone = board.rows[at].cells.pop(); board.rows[at].cells.push(9); cell += 1 }
fn total(cells: ref Array<i32>) -> i64 { var t: i64 = 0; for c in cells { t += i64(c) }; t }

system setup in p {
    for y in 0..4 { board.rows.push(row(3 + y * 31, y + 1)) }
    for n in 0..2 { board.groups.push(Group { tag: n, rows: [row(3, 1), row(66, 2), row(4, 3)], grid: [numbers(4, n), numbers(70, 2)] }) }
    board.flats = [Pair { a: 1, b: 0.5 }, Pair { a: 2, b: 0.25 }]
    for n in 0..3 { spawn(Pack { items: numbers(66, n), rows: [row(2, n), row(70, n)], load: n, pairs: [Pair { a: n, b: 0.0 }] }) }
}
"#;

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides
    }
}

/// 一条语句。`rows` 是当前的行数组，`I`、`J` 换成行号，`C` 换成行内下标，`K` 换成小整数。
const STATEMENTS: &[&str] = &[
    "R[I].cells[C] += K",
    "for x in 0..R[I].cells.len() { R[I].cells[x] += x }",
    "for x in 0..3 { R[I].cells[x] = R[J].cells[x] + R[I].cells[x] }",
    "out.n += i64(R[I].cells[C])",
    "R[I].mark = R[J].mark + K",
    "R[I].at.b += R[J].pairs[0].b",
    "R[I].at = R[J].pairs[1]",
    "R[I].pairs[E].a += K",
    "R[I].pairs[E] = Pair { a: K, b: R[J].at.b }",
    "R[I].cells.push(K)",
    "if let x = R[I].cells.pop() { out.n += i64(x) }",
    "R[I].cells.clear()",
    "R[I].label = \"l{R[J].mark}\"",
    "out.t = R[I].label",
    "out.n += i64(R[I].cells.len() + R.len())",
    "if R.len() < 6 { R.push(row(K, K)) }",
    "if R.len() > 2 { let gone = R.pop() }",
    "for r in R { out.n += i64(r.mark) + i64(r.cells.len()) }",
    "for c in R[I].cells { out.n += i64(c) }",
    "for y in 0..R.len() { R[y].mark += K; R[y].pairs[0].a = R[y].mark }",
    "if R[I].cells.len() > 2 { R[I].cells[2] -= K; R[I].cells[1] = R[I].cells[2] }",
    "for c in R[I].cells { if c == K { R[J].cells.push(c) } }",
    "bump(&R[I], K)",
    "grow(&R[I].cells, K)",
    "trade(&R[I].mark, &R[J].mark)",
    "trade(&R[I].cells[0], &R[J].cells[C])",
    "trade(&R[I].mark, &R[J].at.a)",
    "wipe(&board.rows[I].mark, K)",
    "shrink(&board.rows[I].cells[C], J)",
    "recycle(&board.rows[board.rows.len() - 1].mark, K)",
    "refill(&board.rows[1].cells[board.rows[1].cells.len() - 1], 1)",
    "refill(&board.rows[1].cells[0], 1)",
    "out.n += total(&R[I].cells)",
    "R[I].cells = numbers(K, 3)",
    "R[I].cells = R[J].cells.clone()",
    "R[I] = row(K, 5)",
    "if R[I].cells.contains(K) { out.n += 1 }",
    "if let x = R[I].cells.first() { out.n += i64(x) }",
    "R[I].held = Held.count(K)",
    "R[I].held = Held.many(R[J].cells.clone())",
    "match R[I].held { Held.many(all) => { out.n += i64(all.len()) }, Held.count(n) => { out.n += i64(n) }, _ => {} }",
    "board.flats[E].a += R[I].cells[0]",
    "board.flats.push(R[I].at)",
    "R[I].cells.swap(0, C)",
    "R[I].cells.remove_at(C)",
    "R[I].cells.sort()",
];
const PACK: &[&str] = &["pack.items[C] += pack.load", "pack.load += pack.items.len()", "pack.items.push(K)", "pack.pairs[E].b += 0.5",
    "for x in 0..pack.items.len() { pack.items[x] += 1 }", "if let x = pack.items.pop() { pack.load += x }"];

const GROUP: &[&str] = &["board.groups[E].grid[E][C] += K", "for line in board.groups[E].grid { out.n += total(&line) }", "board.groups[E].tag += R[I].mark",
    "board.groups[0].grid[E] = board.groups[E].grid[0].clone()", "board.groups[E].grid.push([ K, 2, 3])", "trade(&board.groups[E].tag, &board.groups[1].tag)",
    "for g in board.groups { out.n += i64(g.tag + g.rows.len()) }", "if board.groups.len() < 3 { board.groups.push(Group { tag: K, rows: [row(K, 1)], grid: [] }) }",
    "if board.groups.len() > 2 { let gone = board.groups.pop() }"];

fn statement(dice: &mut Dice, rows: &str, templates: &[&str]) -> String {
    let mut text = templates[dice.roll(templates.len() as u64) as usize].to_owned();
    // 大多落在界内，偶尔越界或为负。
    let row = |dice: &mut Dice| match dice.roll(24) { 0 => -1, 1 => 9, n => (n % if rows == "pack.rows" { 2 } else { 3 }) as i32 };
    let cell = |dice: &mut Dice| match dice.roll(24) { 0 => -1, 1 => 500, 2..=5 => 64, n => (n % 3) as i32 };
    text = text.replace("[I]", &format!("[{}]", row(dice))).replace(", J)", &format!(", {})", row(dice))).replace("[J]", &format!("[{}]", row(dice)));
    text = text.replace("[C]", &format!("[{}]", cell(dice))).replace("C)", &format!("{})", dice.roll(3)));
    while text.contains("[E]") { text = text.replacen("[E]", &format!("[{}]", dice.roll(12) / 5), 1); }
    let k = 1 + dice.roll(9);
    text = text.replace(" K", &format!(" {k}")).replace("(K", &format!("({k}")).replace("R[", &format!("{rows}[")).replace("R.", &format!("{rows}."));
    for (from, to) in [("in R ", "in ")] { text = text.replace(from, &format!("{to}{rows} ")); }
    text
}

fn program(seed: u64, systems: usize) -> (String, Vec<String>) {
    let mut dice = Dice(seed * 0x9E37_79B9 + 1);
    let mut source = WORLD.to_owned();
    let mut names = vec![];
    for number in 0..systems {
        writeln!(source, "system s{number} in p {{").unwrap();
        let pack = dice.roll(3) == 0;
        if pack { writeln!(source, "    for (_, pack) in query1::<&Pack>() {{").unwrap(); }
        for _ in 0..2 + dice.roll(4) {
            let line = if pack && dice.roll(2) == 0 { statement(&mut dice, "pack.rows", PACK) }
                else if !pack && dice.roll(8) == 0 { statement(&mut dice, "board.rows", GROUP) }
                else {
                    let rows = if pack { "pack.rows" } else if dice.roll(3) == 0 { "board.groups[1].rows" } else { "board.rows" };
                    statement(&mut dice, rows, STATEMENTS)
                };
            writeln!(source, "        {line}").unwrap();
        }
        if pack { writeln!(source, "    }}").unwrap(); }
        writeln!(source, "}}").unwrap();
        names.push(format!("base::s{number}"));
    }
    (source, names)
}

/// 模组给带位置参数的函数打的补丁：改参数本身、改参数所在的数组、多调一次、整段替换。
const PATCHES: &[(&str, &[&str])] = &[
    ("bump", &["before { host.r.cells.push(host.k) }", "after { host.r.label = \"p{host.k}\"; host.r.at.a += 1 }",
        "around(r, k) { next(&r, k + 1); if k > 5 { next(&r, k) } }", "after { board.rows.push(row(2, host.k)); host.r.mark += 1 }"]),
    ("grow", &["before { if host.k > 6 { host.cells.clear() } }", "replace(cells, k) { cells.push(k * 2) }"]),
    ("trade", &["after { host.a += host.b }", "around(a, b) { next(&b, &a); a += 3 }", "before { if host.a == 4 { board.rows.clear() } }"]),
    ("wipe", &["before { host.mark += 1 }", "replace(mark, k) { mark += k }"]),
    ("shrink", &["after { host.cell += 2 }"]),
    ("recycle", &["before { host.mark = 3 }", "after { out.n += i64(host.mark) }"]),
    ("refill", &["before { host.cell *= 2 }"]),
    ("total", &["map(t) { t + i64(host.cells.len()) }", "before { out.n += 1 }"]),
];

fn addon(seed: u64) -> String {
    let mut dice = Dice(seed * 0x5851_F42D + 9);
    let mut text = "module addon : sim\nuse base.*\nuse std.game.*\nuse std.list.*\n".to_owned();
    for (number, (target, advice)) in PATCHES.iter().enumerate() {
        if number as u64 != seed % PATCHES.len() as u64 && dice.roll(2) == 0 { continue; }
        writeln!(text, "patch p{number} on {target} {{ {} }}", advice[dice.roll(advice.len() as u64) as usize]).unwrap();
    }
    text
}

/// 出错时只列当步系统的源码。
fn body(source: &str, system: &str) -> String {
    let name = system.rsplit("::").next().unwrap();
    source.split("\nsystem ").find(|text| text.starts_with(&format!("{name} "))).unwrap_or_default().to_owned()
}

fn check(seed: u64, patched: bool) {
    let (source, names) = program(seed, 40);
    let name = format!("nested-{seed}{}", if patched { "-patched" } else { "" });
    let dir = std::env::temp_dir().join(format!("faux-{name}-{}", std::process::id()));
    let base = complete(vec![support::runner(), SourceFile { path: "base.fox".into(), text: source.clone(), is_mod: false }]);
    let script: Script = serde_json::from_value(serde_json::json!({"frames": 1})).unwrap();
    let mut all = base.clone();
    if patched { all.push(SourceFile { path: "addon.fox".into(), text: addon(seed), is_mod: true }); }
    let artifacts = |files: &[SourceFile]| faux::emit_artifacts(files).unwrap_or_else(|errors| {
        for error in &errors { eprintln!("{error}"); }
        for (n, line) in source.lines().enumerate().skip(30) { eprintln!("{} {line}", n + 1); }
        eprintln!("{}", addon(seed));
        panic!("源码有错")
    });
    let baseline = load_modules(artifacts(&base), base.len(), &script).unwrap();
    let mut current = load_modules(artifacts(&all), base.len(), &script).unwrap();
    let domains = infer_domains(&current);
    if std::env::var_os("NEST_SOURCE").is_some() { eprintln!("{source}\n{}", addon(seed)); }
    let (module, _) = AotModule::compile_with_mods(&baseline, &mut current, None, &domains, &dir).unwrap();
    let hosted = module.hosted_entries();
    let missing: Vec<_> = names.iter().filter(|name| !hosted.contains(&name.as_str())).collect();
    assert!(missing.is_empty(), "{name} 没走原生入口：{missing:?}\n{}{}", body(&source, missing[0]), if patched { addon(seed) } else { String::new() });
    let mut native = module.session(None).unwrap();
    let mut oracle = Oracle::new(&current.program).unwrap();
    let mut dice = Dice(seed + 77);
    let (mut faults, mut steps) = (0, 0);
    let mut sequence = vec!["base::setup".to_owned()];
    sequence.extend((0..160).map(|_| names[dice.roll(names.len() as u64) as usize].clone()));
    for (frame, system) in sequence.iter().enumerate() {
        // 时而给很小的预算：耗尽的位点也要一致。
        let budget = if frame > 0 && dice.roll(6) == 0 { 1 + dice.roll(400) } else { 1 << 22 };
        let meter = || FrameMeter { budget, fuel: 1 << 22 };
        let expected = oracle.step(std::slice::from_ref(system), vec![], meter()).unwrap();
        let actual = native.step(std::slice::from_ref(system), vec![], meter()).unwrap();
        let kinds = (actual.as_ref().err().map(|f| (f.kind, f.site.clone())), expected.as_ref().err().map(|f| (f.kind, f.site.clone())));
        assert_eq!(kinds.0, kinds.1, "{name} 第 {frame} 步 {system} 故障不同\n{}", body(&source, system));
        steps += 1;
        faults += usize::from(kinds.0.is_some());
        let snapshot = native.snapshot();
        for (resource, value) in &snapshot.resources {
            let place = Place { root: Root::Resource(resource.clone()), path: vec![] };
            assert_eq!(*value, oracle.world.read(&place).unwrap(), "{name} 第 {frame} 步 {system} 资源 {resource} 不同\n{}", body(&source, system));
        }
        assert_eq!(snapshot.entities, oracle.world.entity_snapshot(), "{name} 第 {frame} 步 {system} 实体不同\n{}", body(&source, system));
    }
    assert!(faults * 10 > steps && faults * 10 < steps * 9, "{name} 故障太少或太多：{faults}/{steps}");
    drop(native);
    drop(module);
    std::fs::remove_dir_all(dir).unwrap();
}

fn check_seeds(patched: bool) {
    let seeds: Vec<u64> = match std::env::var("NEST_SEED") {
        Ok(seed) => vec![seed.parse().unwrap()],
        Err(_) => (1..=6).collect(),
    };
    std::thread::scope(|scope| for seed in seeds { scope.spawn(move || check(seed, patched)); });
}

#[test]
fn random_programs_match_the_reference() { check_seeds(false); }

/// 被改的函数由解释器执行，调用它们的系统仍走原生入口。
#[test]
fn random_programs_with_patched_functions_match_the_reference() { check_seeds(true); }
