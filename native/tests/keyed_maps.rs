//! 任意键的表和集合：随机拼出的系统逐个执行，exec、字节码（原样与优化后）和原生会话的状态、
//! 故障种类与位点都一致；没有模组时还核对不带区域入口的两种镜像：封闭会话和共享世界的逐操作桥。
//! 跑完的世界存档后换一个会话读回来也一致。

#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::{SourceFile, library::complete};
use faux_exec::{abi::{Binding, Domain, EntryKey, EntryKind, Meter, SessionPlan}, ir::Program,
    model::{Place, Root}, reference::{FrameMeter, Session as Oracle}};
use faux_native::{aot::{AotModule, AotSession, compile_image, infer_domains},
    program::{Image, lower_all_native, lower_shared, run::{MixedTable, Session as Sealed}}};
use faux_pipeline::{Script, load_modules};
use std::fmt::Write;

const WORLD: &str = r#"module base : sim
use std.game.*
phase p
enum Season { winter, spring, autumn }
enum Shape { square(i32), dot, circle(Text, i32) }
struct Pair { b: i32, a: Text }
registry Kind: i32
define Kind.zinc = 1
define Kind.ash = 2
define Kind.gold = 3
struct Row { cells: [i32], mark: i32 }
struct Out { n: i64 }
var out: Out = default
struct Pack { dict: OrderedMap<(i32, bool), i32>, load: i32 }
impl Component for Pack {}

fn row(n: i32) -> Row { Row { cells: [n, 2, 3], mark: n } }
fn mix(k: i64) { out.n = (out.n * 31 + k) % 1000003 }
fn bump(v: inout i32, k: i32) { v += k; out.n += 1 }
fn total<K>(all: ref OrderedMap<K, i32>) -> i32 { var t = 0; for (_, v) in all { t = (t * 7 + v) % 10007 }; t }
"#;

/// 键类型和它的几个取值。次序故意不同于名字序、声明序或字面序。
const KEYS: &[(&str, &[&str])] = &[
    ("Text", &["\"b\"", "\"\"", "\"ab\"", "\"a\"", "\"月\""]),
    ("i32", &["3", "-7", "0", "100", "2"]),
    ("i64", &["5000000000", "-5000000000", "0", "-1", "1"]),
    ("u8", &["200", "3", "0", "255", "127"]),
    ("bool", &["true", "false"]),
    ("fix", &["0.5", "-1.25", "0.0", "2.0", "-0.5"]),
    ("Season", &["Season.winter", "Season.autumn", "Season.spring"]),
    ("Shape", &["Shape.square(4)", "Shape.dot", "Shape.circle(\"r\", 1)", "Shape.square(-4)", "Shape.circle(\"\", 9)"]),
    ("Pair", &["Pair { b: 2, a: \"x\" }", "Pair { b: 1, a: \"z\" }", "Pair { b: 2, a: \"a\" }", "Pair { b: -2, a: \"a\" }"]),
    ("(Text, i32)", &["(\"b\", 1)", "(\"a\", 9)", "(\"a\", -9)", "(\"ab\", 0)"]),
    ("i32?", &["none", "4", "-4", "0"]),
    ("Id<Kind>", &["Kind.gold", "Kind.ash", "Kind.zinc"]),
    ("[i32]", &["[2]", "[1, 5]", "[1]"]),
];

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides
    }
}

/// 一条语句：`W` 是这种键的表组，`@` 是要存下来的循环变量 `k`，`K`、`J` 换成键，`N` 换成小整数。
const STATEMENTS: &[&str] = &[
    "W.dict[K] = N",
    "W.dict[K] += N",
    "mix(i64(W.dict[K]))",
    "mix(i64(W.dict[K]? ?? 7))",
    "if W.dict.has(K) { out.n += 1 }",
    "if let x = W.dict.remove(K) { mix(i64(x)) }",
    "if W.held.insert(K%) { out.n += 1 }",
    "if W.held.remove(K) { out.n += 2 }",
    "if W.held.has(K) { out.n += i64(W.held.len()) }",
    "W.order[K] = N",
    "W.order[K] = N; W.order[J] = N",
    "for (k, v) in W.order { mix(i64(v)); v += N }",
    "for (k, v) in W.order { if k == K { W.order.remove(J); out.n += 1 }; out.n += 1 }",
    "for (k, v) in W.order { if k == K { W.order.remove(J); out.n += 1 }; v = N }",
    "for (k, v) in W.order { W.order[J] = N; if v > 6 { break }; mix(i64(W.order.len())) }",
    "for (k, _) in W.order { W.held.insert(@) }",
    "for (k, v) in W.order { if W.dict.has(k) { continue }; W.dict[@] = v }",
    "for k in W.held { W.dict[@] = N; W.held.remove(J) }",
    "for k in W.held { mix(i64(W.dict[k]? ?? N)); if k == K { break } }",
    "for (k, v) in W.order { W.order = W.spare.clone(); v += 1 }",
    "W.spare = W.order.clone()",
    "if W.order == W.spare { out.n += 5 }",
    "mix(i64(total(&W.order)))",
    "bump(&W.order[K], N)",
    "if alias v = W.order[K]? { v += N; W.order.remove(J); v += 1 }",
    "alias v = W.order[K]; W.order[J] = N; v = 2",
    "W.rows[K] = row(N)",
    "W.rows[K].cells.push(N)",
    "W.rows[K].cells[N] += 1",
    "W.rows[K].mark -= N",
    "for (k, r) in W.rows { r.mark += N; for c in r.cells { mix(i64(c)) } }",
    "for (k, r) in W.rows { r.cells.push(N); if k == K { W.rows.remove(J); out.n += 1 } }",
    "bump(&W.rows[K].cells[1], N)",
    "if let x = W.rows.remove(K) { mix(i64(x.mark)) }",
    "W.nest[K] = OrderedMap()",
    "W.nest[K][J] = N",
    "for (k, inner) in W.nest { for (j, v) in inner { v += N; mix(i64(v)) } }",
    "for (j, v) in W.nest[K] { W.nest.remove(J); mix(i64(v)) }",
    "if W.list.len() < 4 { W.list.push(W.order.clone()) }",
    "W.list[1][K] = N",
    "for one in W.list { for (k, v) in one { v += 1; if k == K { let gone = W.list.pop() } } }",
    "W.held = Set()",
    "if alias c = W.rows[K].cells[N]? { c += N; W.rows[K].cells.push(c) }",
    "if alias r = W.rows[K]? { r.mark += N; W.rows.remove(J); r.cells[1] += 1 }",
];

const PACKS: &[&str] = &[
    "for (_, pack) in query1::<&Pack>() { pack.dict[(N, true)] = pack.load; pack.load += 1 }",
    "for (_, pack) in query1::<&Pack>() { for (k, v) in pack.dict { let (n, side) = k; v += n; if side { pack.load += v } } }",
    "for (_, pack) in query1::<&Pack>() { if let x = pack.dict.remove((N, true)) { mix(i64(x)) } }",
    "for (who, pack) in query1::<&Pack>() { crowd[who] = pack.load + crowd.len() }",
    "for (who, n) in crowd { n += 1; mix(i64(n)) }",
];

fn statement(dice: &mut Dice) -> String {
    let small = |dice: &mut Dice| (1 + dice.roll(8)).to_string();
    if dice.roll(12) == 0 {
        return PACKS[dice.roll(PACKS.len() as u64) as usize].replace("(N", &format!("({}", small(dice)));
    }
    let kind = dice.roll(KEYS.len() as u64) as usize;
    let (ty, keys) = KEYS[kind];
    let template = STATEMENTS[dice.roll(STATEMENTS.len() as u64) as usize];
    let mut text = String::new();
    // 键先放进有类型的变量，空数组、`none` 这样的字面量才有类型。
    for name in ["K", "J"] {
        if !template.contains(name) { continue; }
        writeln!(text, "let {}: {ty} = {}", name.to_lowercase().repeat(2), keys[dice.roll(keys.len() as u64) as usize]).unwrap();
        text.push_str("        ");
    }
    let mut body = template.replace("W.", &format!("w{kind}."));
    // 数组键存下来前要复制，后面还用得到。
    body = body.replace("K%", if ty.starts_with('[') { "K.clone()" } else { "K" });
    body = body.replace('@', if ty.starts_with('[') { "k.clone()" } else { "k" });
    for name in ["K", "J"] {
        let variable = name.to_lowercase().repeat(2);
        for (open, close) in [("[", "]"), ("(", ")"), ("(", "."), ("== ", " ")] {
            body = body.replace(&format!("{open}{name}{close}"), &format!("{open}{variable}{close}"));
        }
    }
    while let Some(at) = body.find('N') { body.replace_range(at..=at, &small(dice)); }
    text + &body
}

fn program(seed: u64, systems: usize) -> (String, Vec<String>) {
    let mut dice = Dice(seed * 0x9E37_79B9 + 1);
    let mut source = WORLD.to_owned();
    let (mut names, mut setup) = (vec![], String::new());
    for (kind, (ty, keys)) in KEYS.iter().enumerate() {
        writeln!(source, "struct Tables{kind} {{ dict: Map<{ty}, i32>, order: OrderedMap<{ty}, i32>, spare: OrderedMap<{ty}, i32>, held: Set<{ty}>, rows: OrderedMap<{ty}, Row>, nest: OrderedMap<{ty}, OrderedMap<{ty}, i32>>, list: [OrderedMap<{ty}, i32>] }}\nvar w{kind}: Tables{kind} = default").unwrap();
        for (n, key) in keys.iter().enumerate() {
            writeln!(setup, "    w{kind}.dict[{key}] = {n}; w{kind}.order[{key}] = {n}; w{kind}.held.insert({key}); w{kind}.rows[{key}] = row({n})").unwrap();
        }
        writeln!(setup, "    w{kind}.nest[{0}] = w{kind}.order.clone(); w{kind}.list.push(w{kind}.order.clone()); w{kind}.list.push(OrderedMap())", keys[0]).unwrap();
    }
    write!(source, "var crowd: OrderedMap<Entity, i32> = OrderedMap()\nsystem setup in p {{\n{setup}    for n in 0..3 {{ spawn(Pack {{ dict: OrderedMap(), load: n }}) }}\n}}\n").unwrap();
    for number in 0..systems {
        writeln!(source, "system s{number} in p {{").unwrap();
        for _ in 0..1 + dice.roll(3) {
            writeln!(source, "    if out.n >= 0 {{\n        {}\n        out.n += 0\n    }}", statement(&mut dice)).unwrap();
        }
        writeln!(source, "}}").unwrap();
        names.push(format!("base::s{number}"));
    }
    (source, names)
}

/// 给枚举和记录键加内容的模组：键的布局变宽，已有键的次序不变。
const ADDON: &str = r#"module addon : sim
use std.game.*
use base.*
extend Season { monsoon(i32) else Season.spring }
extend Shape { line(Pair) else Shape.dot }
extend Pair { layer: i32 = 3 }
patch more on mix { before { if host.k % 5 == 0 { w6.dict[Season.monsoon(i32(host.k % 3))] = 1; w6.order[Season.monsoon(2)] = 4; w7.held.insert(Shape.line(Pair { b: 1, a: "z" })) } } }
patch less on row { after { w8.order[Pair { b: host.n, a: "a", layer: 1 }] = host.n } }
"#;

fn body(source: &str, system: &str) -> String {
    let name = system.rsplit("::").next().unwrap();
    source.split("\nsystem ").find(|text| text.starts_with(&format!("{name} "))).unwrap_or_default().to_owned()
}

/// 每个区域都绑定原生符号、没有区域入口的会话：表操作全部经逐操作桥执行。
fn bridge_plan(program: &Program, image: &Image) -> SessionPlan {
    let entries = image.symbols.iter().map(|(region, index)| (
        EntryKey { region: region.clone(), instance: vec![], domain: Domain::Sim, kind: EntryKind::Call, meter: Meter::Base },
        Binding::Signed(format!("region{index}")),
    )).collect();
    SessionPlan { session: program.config.session.clone(), entries }
}

fn check(seed: u64, patched: bool) {
    let (source, names) = program(seed, 60);
    if let Some(path) = std::env::var_os("KEYED_SOURCE") { std::fs::write(path, &source).unwrap(); }
    let name = format!("keyed-{seed}{}", if patched { "-patched" } else { "" });
    let dir = std::env::temp_dir().join(format!("faux-{name}-{}", std::process::id()));
    let base = complete(vec![support::runner(), SourceFile { path: "base.fox".into(), text: source.clone(), is_mod: false }]);
    let script: Script = serde_json::from_value(serde_json::json!({"frames": 1})).unwrap();
    let mut all = base.clone();
    if patched { all.push(SourceFile { path: "addon.fox".into(), text: ADDON.into(), is_mod: true }); }
    let artifacts = |files: &[SourceFile]| faux::emit_artifacts(files).unwrap_or_else(|errors| {
        for error in errors.iter().take(20) { eprintln!("{error}"); }
        for (n, line) in source.lines().enumerate().skip(30) { eprintln!("{} {line}", n + 1); }
        panic!("源码有错")
    });
    let baseline = load_modules(artifacts(&base), base.len(), &script).unwrap();
    let mut current = load_modules(artifacts(&all), base.len(), &script).unwrap();
    let domains = infer_domains(&current);
    let (module, _) = AotModule::compile_with_mods(&baseline, &mut current, None, &domains, &dir).unwrap();
    let plain = faux_vm::compile(&current.program).unwrap();
    let (optimized, _) = faux_vm::compile_optimized(&current.program, faux_vm::Passes::ALL, Default::default()).unwrap();
    let mut native = module.session(None).unwrap();
    let mut roots = names.clone();
    roots.push("base::setup".into());
    let [mut bridged, sealed] = [lower_shared(&current.program, &roots, false).unwrap(), lower_all_native(&current.program, &roots).unwrap()];
    bridged.attach_region_fields();
    let [bridged_library, sealed_library] = [&bridged, &sealed].map(|image| {
        compile_image(image, &dir, &image.symbols.values().copied().collect::<Vec<_>>(), true).unwrap().library
    });
    let table = MixedTable { program: &current.program, image: &bridged, library: bridged_library, sites: bridged.sites.clone().into() };
    let mut bridge_code = faux_vm::compile(&current.program).unwrap();
    bridge_code.set_base_ids(bridged.base_ids().unwrap().clone());
    let mut bridge = (!patched).then(|| {
        AotSession::from_mixed(unsafe { table.session(&bridge_code, &bridge_plan(&current.program, &bridged)) }.unwrap())
    });
    let mut closed = (!patched).then(|| unsafe { Sealed::new(&current.program, &sealed, &sealed_library) }.unwrap());
    let mut oracle = Oracle::new(&current.program).unwrap();
    let mut fast = [("字节码", plain.simulation()), ("优化字节码", optimized.simulation())];
    let mut dice = Dice(seed + 77);
    let (mut faults, mut steps) = (0, 0);
    let mut sequence = vec!["base::setup".to_owned()];
    sequence.extend((0..240).map(|_| names[dice.roll(names.len() as u64) as usize].clone()));
    for (frame, system) in sequence.iter().enumerate() {
        let context = || format!("{name} 第 {frame} 步 {system}\n{}", body(&source, system));
        // 时而给很小的预算：耗尽的位点也要一致。
        let budget = if frame > 0 && dice.roll(6) == 0 { 1 + dice.roll(120) } else { 1 << 22 };
        let meter = || FrameMeter { budget, fuel: 1 << 22 };
        let system = std::slice::from_ref(system);
        let expected = oracle.step(system, vec![], meter()).unwrap().err().map(|fault| (fault.kind, fault.site));
        let mut resources = faux_exec::abi::Names::new();
        for resource in current.program.config.resources.keys() {
            let place = Place { root: Root::Resource(resource.clone()), path: vec![] };
            resources.insert(resource.clone(), oracle.world.read(&place).unwrap());
        }
        let entities = oracle.world.entity_snapshot();
        for (engine, session) in &mut fast {
            let actual = session.step::<true>(system, vec![], meter()).unwrap().err().map(|fault| (fault.kind, fault.site));
            assert_eq!(actual, expected, "{engine}故障不同：{}", context());
            assert_eq!(session.resources(), resources, "{engine}资源不同：{}", context());
            assert_eq!(session.entities(), entities, "{engine}实体不同：{}", context());
        }
        for (engine, session) in [("原生", Some(&mut native)), ("逐操作桥", bridge.as_mut())] {
            let Some(session) = session else { continue };
            let actual = session.step(system, vec![], meter()).unwrap().err().map(|fault| (fault.kind, fault.site));
            assert_eq!(actual, expected, "{engine}故障不同：{}", context());
            let snapshot = session.snapshot();
            for (resource, value) in &snapshot.resources { assert_eq!(*value, resources[resource], "{engine}资源 {resource} 不同：{}", context()); }
            assert_eq!(snapshot.entities, entities, "{engine}实体不同：{}", context());
        }
        if let Some(session) = &mut closed {
            let input = session.prepare_inputs(&[]);
            let actual = session.step_prepared(system, &input, meter().budget, meter().fuel).err().map(|fault| (fault.kind, fault.site));
            assert_eq!(actual, expected, "封闭会话故障不同：{}", context());
            for (resource, value) in &resources { assert_eq!(session.resource(resource), *value, "封闭会话资源 {resource} 不同：{}", context()); }
            assert_eq!(session.entities(), entities, "封闭会话实体不同：{}", context());
        }
        steps += 1;
        faults += usize::from(expected.is_some());
    }
    assert!(faults * 20 > steps && faults * 10 < steps * 8, "{name} 故障太少或太多：{faults}/{steps}");
    // 存档先变成文本，再由另一种引擎读进新会话；读回后接着跑仍然一致。
    let text = serde_json::to_string(&fast[0].1.export_save().unwrap()).unwrap();
    assert_eq!(serde_json::to_string(&native.export_save().unwrap().resources).unwrap(), serde_json::to_string(&fast[0].1.export_save().unwrap().resources).unwrap(), "{name} 两种引擎的存档不同");
    let save = serde_json::from_str(&text).unwrap();
    let mut loaded = optimized.simulation();
    loaded.import_save(&save).unwrap();
    assert_eq!(loaded.resources(), fast[0].1.resources(), "{name} 读档后的资源不同");
    assert_eq!(loaded.entities(), fast[0].1.entities(), "{name} 读档后的实体不同");
    let mut reopened = module.session(None).unwrap();
    reopened.import_save(&save).unwrap();
    for system in &names {
        let system = std::slice::from_ref(system);
        let meter = || FrameMeter { budget: 1 << 22, fuel: 1 << 22 };
        let expected = fast[0].1.step::<true>(system, vec![], meter()).unwrap().err().map(|fault| (fault.kind, fault.site));
        let continued = loaded.step::<true>(system, vec![], meter()).unwrap().err().map(|fault| (fault.kind, fault.site));
        let compiled = reopened.step(system, vec![], meter()).unwrap().err().map(|fault| (fault.kind, fault.site));
        assert_eq!((&continued, &compiled), (&expected, &expected), "{name} 读档后故障不同");
        assert_eq!(loaded.resources(), fast[0].1.resources(), "{name} 读档后接着跑的资源不同：{}", body(&source, &system[0]));
        for (resource, value) in &reopened.snapshot().resources { assert_eq!(*value, loaded.resources()[resource], "{name} 原生读档后接着跑的资源不同"); }
    }
    drop((native, reopened, bridge, closed));
    drop(module);
    std::fs::remove_dir_all(dir).unwrap();
}

fn check_seeds(patched: bool) {
    let seeds: Vec<u64> = match std::env::var("KEYED_SEED") {
        Ok(seed) => vec![seed.parse().unwrap()],
        Err(_) => (1..=5).collect(),
    };
    std::thread::scope(|scope| for seed in seeds { scope.spawn(move || check(seed, patched)); });
}

#[test]
fn random_keyed_programs_match_the_reference() { check_seeds(false); }

#[test]
fn random_keyed_programs_match_with_extended_key_types() { check_seeds(true); }

/// 存档里容器的 `gen` 和数组项前面的编号是引擎内部的戳，比较前归零。
fn without_stamps(save: &impl serde::Serialize) -> serde_json::Value {
    fn clear(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(fields) => {
                for (name, field) in fields {
                    if name == "gen" { *field = 0.into(); }
                    if name == "Array" { for item in field["items"].as_array_mut().unwrap() { item[0] = 0.into(); } }
                    clear(field);
                    // 注册表键在两边的书写次序不同；读回后都按键重新排。
                    if let ("entries" | "items", Some(rows)) = (name.as_str(), field.as_array_mut())
                        && rows.iter().all(|row| row[0]["Id"].is_object() || row["Id"].is_object()) { rows.sort_by_key(|row| row.to_string()); }
                }
            }
            serde_json::Value::Array(items) => items.iter_mut().for_each(clear),
            _ => {}
        }
    }
    let mut value = serde_json::to_value(save).unwrap()["resources"].take();
    clear(&mut value);
    value.as_array_mut().unwrap().sort_by_key(|resource| resource["name"].to_string());
    value
}

/// 解释器和字节码互读对方写的存档，各种键都不丢、不变，接着跑的结果也相同。
#[test]
fn saves_with_every_key_type_interchange_with_the_interpreter() {
    let (mut source, _) = program(1, 0);
    source = source.replace("system setup in p {", "system setup in p {\n    if out.n != 0 { return }\n    out.n = 1");
    source.push_str("system walk in p {\n");
    for kind in 0..KEYS.len() {
        writeln!(source, "    for (k, v) in w{kind}.order {{ v += 3; mix(i64(v)); if w{kind}.held.has(k) {{ w{kind}.dict[k] += v }} }}").unwrap();
    }
    source.push_str("}\n");
    let files = complete(vec![support::runner(), SourceFile { path: "base.fox".into(), text: source, is_mod: false }]);
    let built = faux::build(&files).unwrap_or_else(|errors| panic!("{}", errors.iter().map(|error| format!("{error}\n")).collect::<String>()));
    let mut interpreter = faux::run::Session::new(built.code, &[]).unwrap();
    let script: Script = serde_json::from_value(serde_json::json!({"frames": 1})).unwrap();
    let loaded = load_modules(faux::emit_artifacts(&files).unwrap(), files.len(), &script).unwrap();
    let code = faux_vm::compile(&loaded.program).unwrap();
    let mut fast = code.simulation();
    fast.set_save_meta(faux_vm::save::SaveMeta { mods: vec![], unit_enums: loaded.unit_enums() });
    let meter = || FrameMeter { budget: 1 << 22, fuel: 1 << 22 };
    for _ in 0..3 {
        assert!(interpreter.step(vec![]));
        fast.step::<true>(loaded.systems(), vec![], meter()).unwrap().unwrap();
        let (theirs, ours) = (interpreter.export_save().unwrap(), fast.export_save().unwrap());
        assert_eq!(without_stamps(&theirs), without_stamps(&ours));
        fast.import_save(&serde_json::from_value(serde_json::to_value(&theirs).unwrap()).unwrap()).unwrap();
        interpreter.import_save(&serde_json::from_value(serde_json::to_value(&ours).unwrap()).unwrap()).unwrap();
    }
}
