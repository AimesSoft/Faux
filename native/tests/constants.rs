//! 字面量常量的两条性质：
//! 1. 只改一个 `fix` 常量的模组：读表版仍被选中，且全速版候选的前提里带
//!    `Fact::Constant(<该常量>)`（位点映射已改挂 `Const` 的位点），`changes` 指到该模组。
//! 2. 程序里不再出现 `$literal:` 资源（计数为零），字面量一律走 `Const`。

use faux_exec::abi::{Binding, Domain, EntryKey, EntryKind, Fact, Meter, Names};
use faux_native::program::{
    lower_patchable,
    publication::{audit_session_tables, lower_session_tables},
};
use faux_pipeline::{link::link_modules, load};
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;

fn emit(directory: &std::path::Path, sources: &[faux::SourceFile]) {
    faux::emit::write(sources, directory).unwrap();
}

fn artifact(directory: &std::path::Path, name: &str) -> faux::core::Artifact {
    faux::core::decode(&fs::read_to_string(directory.join(name)).unwrap()).unwrap()
}

fn table_entry() -> EntryKey {
    EntryKey {
        region: "base::tick".into(),
        instance: vec![],
        domain: Domain::Sim,
        meter: Meter::Base,
        kind: EntryKind::Call,
    }
}

fn host() -> faux::SourceFile {
    faux::SourceFile {
        path: "base.fx".into(),
        is_mod: false,
        text: "module base : sim\nconst step: fix = 0.5\nresource out { total: fix = 0.0 }\nfn tick() {\n    world.out.total = world.out.total + step\n}".into(),
    }
}

/// 和 `native/src/bin/program.rs`、`native/src/aot.rs` 同形：从本体链接结果里收集
/// `(声明, 节点) → (常量身份, 值)`。位点映射因此直接挂到 `Const` 的位点上。
fn folded_constants(
    artifacts: Vec<faux::core::Artifact>,
    hosts: usize,
) -> BTreeMap<(String, String), (String, String)> {
    let linked = link_modules(artifacts, hosts, None).unwrap();
    let mut folded = BTreeMap::new();
    for (name, decl) in &linked.decls {
        let nodes = decl
            .default_nodes
            .iter()
            .chain(decl.body.iter().flat_map(|body| &body.nodes));
        for node in nodes {
            let op = serde_json::to_value(&node.op).unwrap();
            if let (Some(pkg), Some(constant)) = (
                op["constant"]["id"]["pkg"].as_str(),
                op["constant"]["id"]["name"].as_str(),
            ) {
                let id = format!("{pkg}::{constant}");
                let initial = linked.decls[&id].initial.as_ref().unwrap();
                folded.insert((name.clone(), node.key.clone()), (id, initial.value.to_string()));
            }
        }
    }
    folded
}

#[test]
fn a_fix_constant_change_keeps_the_read_table_version_and_attributes_to_that_constant() {
    let directory = std::env::temp_dir().join(format!("faux-e1-const-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let addon = faux::SourceFile {
        path: "addon.fx".into(),
        is_mod: true,
        text: "module addon : sim\nuse base.*\npatch slower on step { at_most 0.25 }".into(),
    };
    emit(&directory, &[host(), addon]);
    let script = serde_json::from_value(json!({"frames": 0})).unwrap();
    let baseline = load(vec![artifact(&directory, "base.json")], &script).unwrap();
    let mut current = load(
        vec![artifact(&directory, "base.json"), artifact(&directory, "addon.json")],
        &script,
    )
    .unwrap();
    let roots = ["base::tick".to_owned()];
    // 读表版候选只从本体镜像降级；这里只关心它能否继续被选中、以及归因指到哪条补丁。
    let image = lower_patchable(&baseline.program, &roots).unwrap();
    let table = lower_session_tables(&baseline, &roots, &image).unwrap();
    let full_symbol = format!("region{}", image.symbols["base::tick"]);
    let folded = folded_constants(vec![artifact(&directory, "base.json")], 1);
    assert!(
        folded.values().any(|(constant, _)| constant == "base::step"),
        "折叠常量映射应包含 base::step：{:?}",
        folded.values().map(|(c, _)| c.clone()).collect::<Vec<_>>()
    );
    let report = audit_session_tables(
        &baseline,
        &mut current,
        &image,
        &table,
        &Names::new(),
        &folded,
    )
    .unwrap();

    // 1. 只改常量：这个入口的读表版仍被选中，不退解释器。
    assert!(
        report.table.contains(&table_entry()),
        "常量改动后读表版应仍被选中：{:?}",
        report.table
    );
    assert!(
        !report
            .interpreted_due_to_data
            .iter()
            .any(|entry| entry.region == "base::tick"),
        "常量改动不应把入口退到解释器"
    );

    // 2. 全速版候选的前提里出现这条常量的 `Fact::Constant`：位点映射挂在 `Const` 的位点上。
    let version = &report.versions[&full_symbol];
    let premise = version
        .requires
        .iter()
        .find(|premise| premise.key == Fact::Constant("base::step".into()))
        .unwrap_or_else(|| {
            panic!(
                "全速版缺 Fact::Constant(base::step)：{:?}",
                version.requires.iter().map(|p| p.key.clone()).collect::<Vec<_>>()
            )
        });
    assert_eq!(premise.expected, "0.5", "折叠常量映射记的是十进制原始值");
    // 3. 归因指到改常量的那条模组补丁。
    let change = current
        .changes
        .iter()
        .find(|change| change.key == Fact::Constant("base::step".into()))
        .expect("缺少常量变化记录");
    assert!(
        change.patch.contains("addon"),
        "常量变化的补丁名应指到模组：{:?}",
        change.patch
    );
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn lowered_programs_carry_no_literal_pseudo_resources() {
    let directory = std::env::temp_dir().join(format!("faux-e1-noliteral-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let host = faux::SourceFile {
        path: "base.fx".into(),
        is_mod: false,
        text: "module base : sim\nstruct Pair { a: i32, b: i32 = 7 }\nresource out { n: i32 = 0, ok: bool = false, txt: Text = \"\", pair: Pair }\nfn tick() {\n    world.out.n = 3\n    world.out.ok = true\n    world.out.txt = \"hello\"\n    world.out.pair = Pair { a: 1 }\n}".into(),
    };
    emit(&directory, &[host]);
    let script = serde_json::from_value(json!({"frames": 1})).unwrap();
    let loaded = load(vec![artifact(&directory, "base.json")], &script).unwrap();
    let literals = loaded
        .program
        .config
        .resources
        .keys()
        .filter(|name| name.starts_with("$literal:"))
        .count();
    assert_eq!(literals, 0, "配置里仍有 {literals} 条 $literal: 伪资源");
    for (region, body) in &loaded.program.regions {
        for step in &body.steps {
            if let faux_exec::ir::Op::Resource(_, key) = &step.op {
                assert!(
                    !key.starts_with("$literal:"),
                    "区域 {region} 仍引用字面量伪资源 {key}"
                );
            }
        }
    }
    // 常量操作确实出现，且覆盖非 i32 布局。
    let constants = loaded
        .program
        .regions
        .values()
        .flat_map(|body| body.steps.iter())
        .filter(|step| matches!(step.op, faux_exec::ir::Op::Const(..)))
        .count();
    assert!(constants > 0, "纯字面量程序里应当出现 Const");
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn selection_keeps_a_signed_version_when_no_patch_touches_the_program() {
    // 对照：不装模组时全速版应当有效并被选中；这确保上面"读表版仍被选中"的断言不是恒真。
    let directory = std::env::temp_dir().join(format!("faux-e1-control-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    emit(&directory, &[host()]);
    let script = serde_json::from_value(json!({"frames": 0})).unwrap();
    let baseline = load(vec![artifact(&directory, "base.json")], &script).unwrap();
    let mut current = load(vec![artifact(&directory, "base.json")], &script).unwrap();
    let roots = ["base::tick".to_owned()];
    let image = lower_patchable(&baseline.program, &roots).unwrap();
    let table = lower_session_tables(&baseline, &roots, &image).unwrap();
    let folded = folded_constants(vec![artifact(&directory, "base.json")], 1);
    let report = audit_session_tables(
        &baseline,
        &mut current,
        &image,
        &table,
        &Names::new(),
        &folded,
    )
    .unwrap();
    let binding = &report
        .plan
        .entries
        .iter()
        .find(|(key, _)| key.region == "base::tick")
        .unwrap()
        .1;
    assert!(
        matches!(binding, Binding::Signed(_)),
        "无补丁时应当签版，实得 {binding:?}"
    );
    assert!(report.rejections.is_empty(), "无补丁时不该有拒因");
    fs::remove_dir_all(directory).unwrap();
}
