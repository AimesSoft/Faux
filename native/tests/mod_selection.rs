//! 装模组后的选版：模组改了某个版本依赖的事实（常量、布局、被调者、区域形状，含经内联带进来的），
//! 该版本必须落选、退到仍然正确的版本，报告指到那条修改；依赖仍成立的版本留在全速版。
//! 每个用例都把本体加模组的共享世界与 exec 逐帧对照。

use faux::SourceFile;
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
    let host = SourceFile { path: "base.fx".into(), text: host.into(), is_mod: false };
    let addon = SourceFile { path: "addon.fx".into(), text: addon.into(), is_mod: true };
    faux::emit::write(std::slice::from_ref(&host), &dir.join("base")).unwrap();
    faux::emit::write(&[host, addon], &dir.join("mod")).unwrap();
    let artifact = |sub: &str, file: &str| {
        faux::core::decode(&fs::read_to_string(dir.join(sub).join(file)).unwrap()).unwrap()
    };
    let script: Script = serde_json::from_value(serde_json::json!({"frames": frames})).unwrap();
    let baseline = load_modules(vec![artifact("base", "base.json")], 1, &script).unwrap();
    let mut current = load_modules(
        vec![artifact("base", "base.json"), artifact("mod", "addon.json")],
        1,
        &script,
    )
    .unwrap();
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
            actual.err().map(|failure| failure.kind),
            expected.err().map(|failure| failure.kind)
        );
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
    drop(module);
    fs::remove_dir_all(dir).unwrap();
    Outcome { audit }
}

#[test]
fn a_constant_change_deselects_the_callers_that_inlined_it() {
    let outcome = run(
        "inline-constant",
        "module base : sim\nphase p\nconst step: i32 = 2\nresource out { n: i32, m: i32 }\nfn leaf() -> i32 { step }\nfn top() -> i32 { leaf() + 1 }\nsystem tick in p { world.out.n = world.out.n + top() }\nsystem other in p { world.out.m = world.out.m + 5 }",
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
        "module base : sim\nphase p\nstruct Inner { a: i32 }\nstruct Outer { inner: Inner, x: i32 }\nresource out { n: i32, k: i32 }\nfn pick(o: Outer) -> i32 { o.x + o.inner.a }\nsystem tick in p { world.out.n = pick(Outer { inner: Inner { a: 2 }, x: 5 }) }\nsystem keep in p { world.out.k = world.out.k + 1 }",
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
        "module base : sim\nphase p\nenum Shape { Dot(i32), Gap }\nresource out { n: i32 }\nfn size(s: Shape) -> i32 { match s { Shape.Dot(v) => v, Shape.Gap => 0 } }\nsystem tick in p { world.out.n = world.out.n + size(Shape.Dot(4)) }",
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
        "module base : sim\nphase p\nstruct Extended { z_value: i32 }\nresource out { n: i32 }\nfn read(e: Extended) -> i32 { e.z_value }\nsystem tick in p { world.out.n = read(Extended { z_value: 7 }) }",
        "module addon : sim\nuse base.*\nextend Extended { a_extension: i32 = 100 }",
        2,
    );
    assert!(!record.full_speed("base::read"));
    assert!(record.interpreted("base::read"));
    assert!(record.blamed("base::read", &Fact::Whole("base::Extended".into()), "addon::$extend(base::Extended)"));

    let sum = run(
        "wider-branch",
        "module base : sim\nphase p\nenum Choice { Narrow(i32), Empty }\nresource out { n: i32 }\nfn read(c: Choice) -> i32 { match c { Choice.Narrow(v) => v, Choice.Empty => 1 } }\nsystem tick in p { world.out.n = read(Choice.Narrow(9)) }",
        "module addon : sim\nuse base.*\nextend Choice { Wide(i64) else Choice.Empty }",
        2,
    );
    assert!(!sum.full_speed("base::read"));
    assert!(sum.interpreted("base::read"));
    assert!(sum.blamed("base::read", &Fact::Whole("base::Choice".into()), "addon::$extend(base::Choice)"));
}

/// 读表版的常量从字表取，但值的平铺照样按本体布局烘进代码：函数经可写参数投影一个局部记录，
/// 模组既改它读的常量（全速版落选），又给记录加一个排在前面的字段，读表版也必须落选。
#[test]
fn a_read_table_version_is_rejected_when_a_value_layout_moves() {
    let outcome = run(
        "table-layout",
        "module base : sim\nphase p\nconst bonus: i32 = 1\nstruct Pair { z: i32 }\nresource out { n: i32 }\nfn bump(p: inout Pair) { p.z = p.z + bonus }\nsystem tick in p {\n    var local = Pair { z: 10 }\n    bump(&local)\n    world.out.n = world.out.n + local.z\n}",
        "module addon : sim\nuse base.*\nextend Pair { a: i32 = 50 }\npatch more on bonus { add 2 }",
        3,
    );
    assert!(!outcome.full_speed("base::bump"));
    assert!(outcome.interpreted("base::bump"), "{:?}", outcome.binding("base::bump"));
    assert!(outcome.blamed("base::bump", &Fact::Whole("base::Pair".into()), "addon::$extend(base::Pair)"));
    assert!(outcome.blamed("base::bump", &Fact::Constant("base::bonus".into()), "addon::more"));
    assert!(!summary_has_debt(&outcome));
}

fn summary_has_debt(outcome: &Outcome) -> bool {
    outcome.audit.rejections.iter().any(|item| item.changes.iter().all(|change| change.patch.is_empty()))
}
