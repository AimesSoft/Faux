//! 装模组后的选版：模组改了某个版本依赖的事实（常量、布局、被调者、区域形状，含经内联带进来的），
//! 该版本必须落选、退到仍然正确的版本，报告指到那条修改；依赖仍成立的版本留在全速版。
//! 每个用例都把本体加模组的共享世界与 exec 逐帧对照。

#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::{SourceFile, library::complete};
use faux_exec::{
    abi::{Binding, Fact},
    model::{Place, Root},
    reference::{FrameMeter, Session as Oracle},
};
use faux_native::{
    aot::{AotModule, infer_domains},
    program::publication::Audit,
};
use faux_pipeline::{Script, load_modules};
use std::fs;

struct Outcome {
    audit: Audit,
    /// 会话里走原生区域入口的函数。
    hosted: Vec<String>,
}

impl Outcome {
    fn binding(&self, region: &str) -> &Binding {
        &self
            .audit
            .plan
            .entries
            .iter()
            .find(|(entry, _)| entry.region == region)
            .unwrap_or_else(|| panic!("入口计划里没有 {region}"))
            .1
    }

    /// 绑定在本体全速版上：签了版、又不是读表版。
    fn full_speed(&self, region: &str) -> bool {
        matches!(self.binding(region), Binding::Signed(_))
            && !self.audit.table.iter().any(|entry| entry.region == region)
    }

    fn interpreted(&self, region: &str) -> bool {
        matches!(self.binding(region), Binding::CheckedCode(_))
    }

    /// 这个函数的落选记录里，指定事实不成立且归因到给定补丁。
    fn blamed(&self, region: &str, fact: &Fact, patch: &str) -> bool {
        self.audit.rejections.iter().any(|item| {
            item.entry.region == region
                && item.fact == *fact
                && item
                    .changes
                    .iter()
                    .any(|change| change.patch.split(',').any(|name| name == patch))
        })
    }

    /// 这个函数的某个候选版本里，指定事实是随哪个被内联者带进来的。
    fn through(&self, region: &str, fact: &Fact) -> Vec<Option<String>> {
        self.audit
            .versions
            .values()
            .filter(|version| version.entry.region == region)
            .flat_map(|version| {
                version
                    .requires
                    .iter()
                    .zip(&self.audit.sources[&version.symbol])
                    .filter(|(premise, _)| premise.key == *fact)
                    .map(|(_, through)| through.clone())
                    .collect::<Vec<_>>()
            })
            .collect()
    }
}

/// 编出本体与本体加模组，按本体构建共享世界镜像并对带模组的会话选版，然后与 exec 逐帧对照。
fn run(name: &str, host: &str, addon: &str, frames: u64) -> Outcome {
    let dir = std::env::temp_dir().join(format!("faux-mod-selection-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let host = SourceFile { path: "base.fox".into(), text: host.into(), is_mod: false };
    let addon = SourceFile { path: "addon.fox".into(), text: addon.into(), is_mod: true };
    let script: Script = serde_json::from_value(serde_json::json!({"frames": frames})).unwrap();
    let base = complete(vec![support::runner(), host.clone()]);
    let baseline = load_modules(faux::emit_artifacts(&base).unwrap(), base.len(), &script).unwrap();
    let mut both = base.clone();
    both.push(addon);
    let mut current = load_modules(faux::emit_artifacts(&both).unwrap(), base.len(), &script).unwrap();
    let domains = infer_domains(&current);
    let (module, audit) =
        AotModule::compile_with_mods(&baseline, &mut current, None, &domains, &dir.join("cache"))
            .unwrap();
    let mut mixed = module.session(None).unwrap();
    let mut oracle = Oracle::new(&current.program).unwrap();
    let meter = || FrameMeter { budget: 1 << 20, fuel: 1 << 20 };
    let systems = current.systems().to_vec();
    for frame in 0..frames {
        let expected = oracle.step(&systems, vec![], meter()).unwrap();
        let actual = mixed.step(&systems, vec![], meter()).unwrap();
        assert_eq!(
            actual.is_ok(),
            expected.is_ok(),
            "{name} 第 {frame} 帧故障不同：{:?} ≠ {:?}",
            actual.as_ref().err().map(|failure| failure.kind),
            expected.as_ref().err().map(|failure| failure.kind)
        );
        if let (Err(actual), Err(expected)) = (&actual, &expected) {
            assert_eq!((actual.kind, &actual.site), (expected.kind, &expected.site), "{name} 第 {frame} 帧故障位点不同");
        }
        let snapshot = mixed.snapshot();
        for (resource, value) in &snapshot.resources {
            let place = Place { root: Root::Resource(resource.clone()), path: vec![] };
            assert_eq!(
                *value,
                oracle.world.read(&place).unwrap(),
                "{name} 第 {frame} 帧资源 {resource} 与 exec 不同"
            );
        }
        assert_eq!(snapshot.entities, oracle.world.entity_snapshot(), "{name} 第 {frame} 帧实体不同");
    }
    drop(mixed);
    let hosted = module.hosted_entries().into_iter().map(str::to_owned).collect();
    drop(module);
    fs::remove_dir_all(dir).unwrap();
    Outcome { audit, hosted }
}

#[test]
fn a_constant_change_deselects_the_callers_that_inlined_it() {
    let outcome = run(
        "inline-constant",
        "module base : sim; use std.game.*\nphase p\nconst step: i32 = 2\nstruct OutState { n: i32, m: i32 }; var out: OutState = default\nfn leaf() -> i32 { step }\nfn top() -> i32 { leaf() + 1 }\nsystem tick in p { out.n = out.n + top() }\nsystem other in p { out.m = out.m + 5 }",
        "module addon : sim\nuse base.*\npatch faster on step { add 3 }",
        3,
    );
    let constant = Fact::Constant("base::step".into());
    // 被改常量的函数本身与内联了它的每一层调用者都落选全速版，各自归因到那条补丁。
    for region in ["base::leaf", "base::top", "base::tick"] {
        assert!(!outcome.full_speed(region), "{region} 不应留在全速版");
        assert!(
            outcome.blamed(region, &constant, "addon::faster"),
            "{region} 的落选没有指到 addon::faster：{:?}",
            outcome.audit.rejections
        );
    }
    // 上层调用者的常量前提是随被内联的 leaf 带进来的。
    assert_eq!(outcome.through("base::top", &constant), vec![Some("base::leaf".to_owned())]);
    assert_eq!(outcome.through("base::leaf", &constant), vec![None]);
    // 与此无关的函数留在全速版。
    assert!(outcome.full_speed("base::other"), "{:?}", outcome.binding("base::other"));
    assert!(!summary_has_debt(&outcome));
}

#[test]
fn an_extended_nested_member_is_attributed_to_the_extension() {
    let outcome = run(
        "nested-member",
        "module base : sim; use std.game.*\nphase p\nstruct Inner { a: i32 }\nstruct Outer { inner: Inner, x: i32 }\nstruct OutState { n: i32, k: i32 }; var out: OutState = default\nfn pick(o: Outer) -> i32 { o.x + o.inner.a }\nsystem tick in p { out.n = pick(Outer { inner: Inner { a: 2 }, x: 5 }) }\nsystem keep in p { out.k = out.k + 1 }",
        "module addon : sim\nuse base.*\nextend Inner { b: i64 = 7 }",
        2,
    );
    let whole = Fact::Whole("base::Outer".into());
    assert!(!outcome.full_speed("base::pick"));
    assert!(outcome.blamed("base::pick", &whole, "addon::$extend(base::Inner)"), "{:?}", outcome.audit.rejections);
    // 只按名字投影世界字段的函数不受记录扩展影响。
    assert!(outcome.full_speed("base::keep"), "{:?}", outcome.binding("base::keep"));
    assert!(!summary_has_debt(&outcome));
}

#[test]
fn a_new_sum_branch_is_attributed_to_the_extension() {
    let outcome = run(
        "sum-branch",
        "module base : sim; use std.game.*\nphase p\nenum Shape { Dot(i32), Gap }\nstruct OutState { n: i32 }; var out: OutState = default\nfn size(s: Shape) -> i32 { match s { Shape.Dot(v) => v, Shape.Gap => 0 } }\nsystem tick in p { out.n = out.n + size(Shape.Dot(4)) }",
        "module addon : sim\nuse base.*\nextend Shape { Wide(i64) else Shape.Gap }",
        2,
    );
    assert!(!outcome.full_speed("base::size"));
    assert!(
        outcome.blamed("base::size", &Fact::Whole("base::Shape".into()), "addon::$extend(base::Shape)"),
        "{:?}",
        outcome.audit.rejections
    );
    assert!(!summary_has_debt(&outcome));
}

/// 对抗用例集里的两个选版用例，换成真实的程序：值记录加一个名字排在前面的扩展字段、
/// 和型加一个更宽的分支，旧版本都必须被拒。
#[test]
fn old_versions_are_rejected_for_an_earlier_named_field_and_a_wider_branch() {
    let record = run(
        "earlier-field",
        "module base : sim; use std.game.*\nphase p\nstruct Extended { z_value: i32 }\nstruct OutState { n: i32 }; var out: OutState = default\nfn read(e: Extended) -> i32 { e.z_value }\nsystem tick in p { out.n = read(Extended { z_value: 7 }) }",
        "module addon : sim\nuse base.*\nextend Extended { a_extension: i32 = 100 }",
        2,
    );
    assert!(!record.full_speed("base::read"));
    assert!(record.interpreted("base::read"));
    assert!(record.blamed("base::read", &Fact::Whole("base::Extended".into()), "addon::$extend(base::Extended)"));

    let sum = run(
        "wider-branch",
        "module base : sim; use std.game.*\nphase p\nenum Choice { Narrow(i32), Empty }\nstruct OutState { n: i32 }; var out: OutState = default\nfn read(c: Choice) -> i32 { match c { Choice.Narrow(v) => v, Choice.Empty => 1 } }\nsystem tick in p { out.n = read(Choice.Narrow(9)) }",
        "module addon : sim\nuse base.*\nextend Choice { Wide(i64) else Choice.Empty }",
        2,
    );
    assert!(!sum.full_speed("base::read"));
    assert!(sum.interpreted("base::read"));
    assert!(sum.blamed("base::read", &Fact::Whole("base::Choice".into()), "addon::$extend(base::Choice)"));
}

/// 记录按声明序平铺，扩展字段接在末尾：函数经可写参数只投影排在前面的字段时，偏移不变，
/// 模组改了它读的常量（全速版落选）也只退到读表版，不进解释器。
#[test]
fn appending_a_field_keeps_versions_that_project_earlier_fields() {
    let outcome = run(
        "append-field",
        "module base : sim; use std.game.*\nphase p\nconst bonus: i32 = 1\nstruct Pair { z: i32 }\nstruct OutState { n: i32 }; var out: OutState = default\nfn bump(p: inout Pair) { p.z = p.z + bonus }\nsystem tick in p {\n    var local = Pair { z: 10 }\n    bump(&local)\n    out.n = out.n + local.z\n}",
        "module addon : sim\nuse base.*\nextend Pair { a: i32 = 50 }\npatch more on bonus { add 2 }",
        3,
    );
    assert!(!outcome.full_speed("base::bump"));
    assert!(matches!(outcome.binding("base::bump"), Binding::Signed(_)), "{:?}", outcome.binding("base::bump"));
    assert!(outcome.blamed("base::bump", &Fact::Constant("base::bonus".into()), "addon::more"));
    assert!(!outcome.audit.rejections.iter().any(|item| item.entry.region == "base::bump"
        && matches!(item.fact, Fact::Offset(..) | Fact::Whole(_))), "{:?}", outcome.audit.rejections);
    assert!(!summary_has_debt(&outcome));
}

/// 外层记录不变，排在被投影字段前面的内层成员被扩展：字段偏移移动，全速版与读表版都落选，
/// 归因到内层成员的扩展。
#[test]
fn extending_an_earlier_inner_member_rejects_offset_dependent_versions() {
    let outcome = run(
        "inner-member",
        "module base : sim; use std.game.*\nphase p\nconst bonus: i32 = 1\nstruct Inner { a: i32 }\nstruct Outer { inner: Inner, x: i32 }\nstruct OutState { n: i32 }; var out: OutState = default\nfn get(o: inout Outer) -> i32 { o.x + bonus }\nsystem tick in p {\n    var local = Outer { inner: Inner { a: 2 }, x: 5 }\n    out.n = out.n + get(&local)\n}",
        "module addon : sim\nuse base.*\nextend Inner { b: i64 = 7 }\npatch more on bonus { add 2 }",
        3,
    );
    let offset = Fact::Offset("base::Outer".into(), "x".into());
    assert!(outcome.interpreted("base::get"), "{:?}", outcome.binding("base::get"));
    assert!(outcome.blamed("base::get", &offset, "addon::$extend(base::Inner)"), "{:?}", outcome.audit.rejections);
    assert!(!summary_has_debt(&outcome));
}

/// 排在被投影字段前面的和型成员加了一个载荷更宽（两个字）的分支：字段偏移移动，旧版本被拒。
#[test]
fn widening_an_earlier_sum_member_rejects_offset_dependent_versions() {
    let outcome = run(
        "sum-member",
        "module base : sim; use std.game.*\nphase p\nconst bonus: i32 = 1\nstruct Two { a: i32, b: i32 }\nenum Choice { Narrow(i32), Empty }\nstruct Row { choice: Choice, x: i32 }\nstruct OutState { n: i32 }; var out: OutState = default\nfn get(r: inout Row) -> i32 { r.x + bonus }\nsystem tick in p {\n    var local = Row { choice: Choice.Narrow(3), x: 5 }\n    out.n = out.n + get(&local)\n}",
        "module addon : sim\nuse base.*\nextend Choice { Wide(Two) else Choice.Empty }\npatch more on bonus { add 2 }",
        3,
    );
    let offset = Fact::Offset("base::Row".into(), "x".into());
    assert!(outcome.interpreted("base::get"), "{:?}", outcome.binding("base::get"));
    assert!(outcome.blamed("base::get", &offset, "addon::$extend(base::Choice)"), "{:?}", outcome.audit.rejections);
    assert!(!summary_has_debt(&outcome));
}

fn summary_has_debt(outcome: &Outcome) -> bool {
    outcome.audit.rejections.iter().any(|item| item.changes.iter().all(|change| change.patch.is_empty()))
}

/// 局部数组里的记录元素：模组往元素记录上追加字段，元素步长变了，
/// 只按旧步长编出来的版本必须落选，结果与 exec 一致。
#[test]
fn extending_an_array_element_record_changes_the_stride() {
    let outcome = run(
        "array-stride",
        "module base : sim; use std.game.*\nphase p\nstruct Pair { x: i32, y: i32 }\nstruct OutState { n: i32 }; var out: OutState = default\nfn sum() -> i32 {\n    var xs = [Pair { x: 1, y: 2 }, Pair { x: 3, y: 4 }]\n    xs[1].x + xs[0].y + xs[1].y\n}\nsystem tick in p { out.n = out.n + sum() }",
        "module addon : sim\nuse base.*\nextend Pair { z: i32 = 9 }",
        3,
    );
    assert!(!outcome.full_speed("base::sum"), "{:?}", outcome.binding("base::sum"));
    assert!(!summary_has_debt(&outcome));
}

/// 成员声明顺序与字段名顺序不同的记录：构造、传参、返回、投影、写回世界，
/// 以及模组追加一个名字排在前面的字段后，结果都与 exec 一致。
#[test]
fn records_whose_declaration_order_differs_from_name_order_agree_with_exec() {
    let host = "module base : sim; use std.game.*\nphase p\n\
struct Pair { y: i32, x: i32 }\n\
struct Wide { b: i64, a: i64 }\n\
struct Mixed { z: i32, b: i64, a: i32 }\n\
struct Holder { second: Pair, first: Wide, tail: Mixed }\n\
struct OutState { n: i32, w: i64, m: i32, held: Holder }; var out: OutState = default\n\
fn make(a: i32, b: i32) -> Pair { Pair { y: a, x: b } }\n\
fn swap(p: Pair) -> Pair { Pair { y: p.x, x: p.y } }\n\
fn widen(n: i64) -> Wide { Wide { b: n + 1, a: n + 2 } }\n\
fn tail(m: Mixed) -> i64 { m.b - 3 }\nfn mix(m: Mixed) -> i32 { m.a * 10 + m.z }\n\
fn nudge(p: inout Pair) { p.y = p.y + 1; p.x = p.x * 2 }\n\
system tick in p {\n\
    var p = swap(make(out.n + 3, 5))\n\
    nudge(&p)\n\
    let w = widen(out.w)\n\
    let m = Mixed { z: 1, b: w.b, a: 7 }\n\
    out.n = p.y - p.x\n\
    out.w = tail(m) + w.a\n\
    out.m = mix(m) + p.x\n\
    out.held = Holder { second: p, first: w, tail: m }\n\
}";
    let addon = "module addon : sim\nuse base.*\nextend Pair { a_first: i32 = 100 }\nextend Wide { c: i64 = 1 }\nextend Mixed { aa: i32 = 3 }";
    let outcome = run("declaration-order", host, addon, 4);
    assert!(!summary_has_debt(&outcome));
    // 模组不碰这些记录时，本体编出的版本照旧使用，结果仍与 exec 一致。
    let untouched = "module addon : sim\nuse base.*\nconst unrelated: i32 = 1\npatch bump on unrelated { add 1 }";
    let outcome = run("declaration-order-untouched", host, untouched, 4);
    assert!(!summary_has_debt(&outcome));
    for region in ["base::make", "base::swap", "base::widen", "base::tail", "base::mix", "base::nudge", "base::tick"] {
        assert!(outcome.full_speed(region), "{region}: {:?}", outcome.binding(region));
    }
}

/// 模组只改了被调者：调用者仍跑原生代码，到调用处进解释器，返回后接着跑。
/// 参数和结果覆盖标量、记录、可选值、文本和数组；被调者改世界、出生和销毁实体、开自己的查询，
/// 再调回原生函数；调用者此时正开着查询、持有数组。
#[test]
fn native_callers_enter_patched_functions_and_continue() {
    let host = "module base : sim; use std.core.*; use std.game.*\nphase p\n\
struct Mark { v: i32, w: fix }\nimpl Component for Mark {}\n\
struct Vec { x: fix, y: fix, on: bool }\n\
struct OutState { n: i32, m: fix, t: Text, seen: i32, items: [Vec] }; var out: OutState = default\n\
fn long(v: Vec) -> fix { var s = 0.0\n for i in 0..6 { s += v.x * fix(i) - v.y }\n s }\n\
fn turn(v: Vec, k: i32) -> Vec { Vec { x: v.y * fix(k), y: v.x, on: not v.on } }\n\
fn pick(v: Vec, limit: fix?) -> i32? { if let l = limit { if v.x > l { return i32(v.x) } }\n none }\n\
fn label(name: Text, n: i32) -> Text { name + \"!\" }\n\
fn fold(items: [Vec], by: fix) -> [Vec] { var next: [Vec] = []\n for v in items { next.push(turn(v, 2)) }\n move next }\n\
fn count() -> i32 { var n = 0\n for (id, m) in query1::<Mark>() { n += m.v }\n n }\n\
fn grow(by: i32) -> i32 { spawn(Mark { v: by, w: 0.5 })\n count() }\n\
fn chain(v: Vec) -> Vec { let a = turn(v, 1)\n let b = turn(a, 2)\n Vec { x: long(b), y: a.y, on: b.on } }\n\
system start in p { if out.n == 0 { for i in 1..5 { spawn(Mark { v: i, w: fix(i) }) } } }\n\
system tick in p {\n\
    out.n += 1\n\
    var kept = [out.n, out.n * 2]\n\
    for (id, m) in query1::<&Mark>() {\n\
        let v = chain(Vec { x: m.w, y: fix(out.n), on: m.v > 2 })\n\
        kept.push(m.v)\n\
        out.m += v.x - v.y\n\
        if out.n < 4 and m.v == 2 { out.seen += grow(m.v + kept[2]) }\n\
        m.w += 0.25\n\
    }\n\
    if let k = pick(Vec { x: out.m, y: 1.0, on: true }, 2.0) { out.seen += k }\n\
    if let k = pick(Vec { x: out.m, y: 1.0, on: true }, none) { out.seen += k }\n\
    out.t = label(\"a\", kept.len())\n\
    out.items = fold([Vec { x: out.m, y: 2.0, on: false }, Vec { x: 1.0, y: out.m, on: true }], 1.5)\n\
    out.seen += kept[0] + kept.len() + out.items.len()\n\
}";
    let addon = "module addon : sim\nuse std.core.*\nuse std.game.*\nuse base.*\n\
patch turned on turn { around(v, k) { let r = next(v, k + 1)\n Vec { x: r.x + long(v) * 0.01, y: r.y, on: r.on } } }\n\
patch picked on pick { around(v, limit) { if let k = next(v, limit) { return k + 1 }\n 7 } }\n\
patch labelled on label { around(name, n) { next(name + \"~\", n) + name } }\n\
patch folded on fold { around(items, by) { var r = next(items, by)\n r.push(Vec { x: by, y: fix(items.len()), on: true })\n move r } }\n\
patch grown on grow { around(by) { spawn(Mark { v: 1, w: 9.0 })\n let n = next(by + 1)\n for (e, m) in query1::<Mark>() { if m.w == 9.0 { destroy(e) } }\n n + count() } }";
    let outcome = run("patched-callees", host, addon, 8);
    for region in ["base::turn", "base::pick", "base::label", "base::fold", "base::grow"] {
        assert!(outcome.interpreted(region), "{region}: {:?}", outcome.binding(region));
    }
    for region in ["base::chain", "base::tick", "base::long", "base::count"] {
        assert!(outcome.hosted.iter().any(|name| name == region), "{region} 没有留在原生区域：{:?}", outcome.hosted);
    }
}

/// 解释执行的被调者里出故障：种类和位点原样穿过原生调用者，整帧回滚。
#[test]
fn a_fault_inside_a_patched_callee_passes_through_its_native_caller() {
    let host = "module base : sim; use std.game.*\nphase p\n\
struct OutState { n: i32, m: i32 }; var out: OutState = default\n\
fn step(n: i32) -> i32 { n + 1 }\n\
fn twice(n: i32) -> i32 { step(step(n)) }\n\
system tick in p { out.n = twice(out.n)\n out.m += 1 }";
    let addon = "module addon : sim\nuse base.*\npatch burst on step { around(n) { if n == 5 { return 2147483647 + n }\n next(n) } }";
    let outcome = run("patched-callee-fault", host, addon, 5);
    assert!(outcome.hosted.iter().any(|name| name == "base::tick"), "{:?}", outcome.hosted);
}

const PLACES: &str = r#"module base : sim; use std.game.*
phase p
struct Pair { a: i32, b: fix }
struct Unit { hp: i32, name: Text, at: Pair, bag: Array<i32> }
impl Component for Unit {}
struct Squad { units: Array<Unit>, pairs: Array<Pair>, lead: Pair, hits: i32 }
var squad: Squad = default
struct Out { n: i64, t: Text }; var out: Out = default

fn hurt(unit: inout Unit, by: i32) -> i32 { unit.hp -= by; squad.hits += 1; unit.hp }
fn nudge(pair: inout Pair, by: i32) { pair.a += by; pair.b += 0.5 }
fn sum(pair: ref Pair) -> i32 { pair.a + 1 }
fn bump(cell: inout i32) { cell += 1 }
fn outer(unit: inout Unit) { nudge(&unit.at, 2); bump(&unit.bag[0]); unit.name = "{unit.name}." }
fn both(a: inout i32, b: inout i32) { a += 1; b += 2 }

system fill in p {
    if squad.units.len() > 0 { return }
    for n in 0..3 { squad.units.push(Unit { hp: 50, name: "u{n}", at: Pair { a: n, b: 0.0 }, bag: [n, 1] }); squad.pairs.push(Pair { a: n, b: 1.0 }) }
    for n in 0..2 { spawn(Unit { hp: 80, name: "e{n}", at: Pair { a: n, b: 0.0 }, bag: [n, 1] }) }
}
system fight in p {
    for (_, unit) in query1::<&Unit>() { out.n += i64(hurt(&unit, 3)); outer(&unit) }
    for y in 0..squad.units.len() { out.n += i64(hurt(&squad.units[y], y)); outer(&squad.units[y]) }
}
system flat in p {
    nudge(&squad.pairs[1], 4)
    bump(&squad.pairs[2].a)
    nudge(&squad.lead, 1)
    out.n += i64(sum(&squad.pairs[1]))
}
system local in p {
    var pair = Pair { a: 5, b: 0.25 }
    for n in 0..3 { nudge(&pair, n); bump(&pair.a) }
    var text = Pair { a: sum(&pair), b: pair.b }
    nudge(&text, 7)
    out.t = "{pair.a} {pair.b} {text.a}"
}
system cross in p {
    let last = out.n % 3
    both(&squad.pairs[0].a, &squad.pairs[i32(last)].a)
}
"#;

/// 调用者仍走原生入口，只有被改的函数由解释器执行；状态、故障与位点逐帧同 exec。
fn callers_stay_native(name: &str, addon: &str, frames: u64) {
    let outcome = run(name, PLACES, &format!("module addon : sim\nuse base.*\nuse std.game.*\n{addon}"), frames);
    for caller in ["base::fight", "base::flat", "base::local", "base::cross"] {
        assert!(outcome.hosted.iter().any(|entry| entry == caller), "{name}：{caller} 应留在原生");
    }
}

#[test]
fn a_patched_function_with_places_leaves_its_callers_native() {
    callers_stay_native("places-leaf", "patch p1 on nudge { before { host.pair.a += 10 }\n after { host.pair.b += 1.0; out.n += 1 } }", 8);
    callers_stay_native("places-method", "patch p1 on hurt { before { host.unit.name = \"hit\"; host.unit.bag.push(host.by * 2) } }", 8);
    callers_stay_native("places-outer", "patch p1 on outer { after { nudge(&host.unit.at, 100); squad.units[0].hp += 5 } }", 8);
    callers_stay_native("places-several", "patch p1 on bump { before { host.cell += 7 } }\npatch p2 on sum { map(r) { r + 1 } }\npatch p3 on both { after { host.a += host.b } }", 8);
}

#[test]
fn faults_and_moves_inside_a_patched_function_with_places_match() {
    // 被调者清掉自己所在的数组：之后再碰参数，位置已失效。
    callers_stay_native("places-lost", "patch p1 on hurt { before { if squad.hits > 6 { squad.units.clear() } } }", 6);
    callers_stay_native("places-spawn", "patch p1 on hurt { after { if squad.hits % 4 == 0 { spawn(Unit { hp: 9, name: \"new\", at: Pair { a: 0, b: 0.0 }, bag: [1] }) } } }", 8);
}
