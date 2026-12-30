//! 归因报告的金标：每种补丁形态取一个公开的模组（一致性用例或本目录 `fixtures/attribution` 下的
//! 用例），按本体构建共享世界镜像、对带模组的会话选版，三类归因报告与提交的期望 JSON 逐项相等，
//! 且没有"无直接补丁记录"。
//! 每个用例同时与 exec 逐帧对照，保证选出的版本是对的。
//!
//! 设 `FAUX_BLESS=1` 时改为写出期望文件（只在补丁形态集合变化时用，写出后须逐项审过）。

#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::SourceFile;
use faux_exec::{
    model::{Place, Root},
    reference::{FrameMeter, Session as Oracle},
};
use faux_native::{
    aot::{AotModule, infer_domains},
    program::publication::Report,
};
use faux_pipeline::{Script, load_modules};
use std::{fs, path::Path};

/// 补丁形态 → 用例目录（相对仓库根）。
const CASES: &[(&str, &str)] = &[
    ("constant", "conformance/patches/constant-adjust"),
    ("inlined_constant", "native/tests/fixtures/attribution/inlined_constant"),
    ("return_adjust", "conformance/patches/return-adjust"),
    ("anchor_map", "conformance/patches/anchor"),
    ("around_chain", "conformance/patches/chain"),
    ("call_replace", "conformance/patches/nth-call"),
    ("init_map", "conformance/patches/init"),
    ("selector_after", "conformance/patches/selector-statement"),
    ("lambda_adjust", "conformance/patches/lambda-body"),
    ("record_extension", "conformance/patches/extension-field"),
    ("enum_extension", "conformance/patches/enabled-case"),
    ("registry_entries", "native/tests/fixtures/attribution/registry_entries"),
    ("stage_generator", "native/tests/fixtures/attribution/stage_generator"),
    ("std_function", "conformance/patches/extern-boundary"),
    ("interface_method", "conformance/functions/interface-impl-patch"),
    ("injected_yield", "conformance/patches/injected-yield-1"),
    ("new_system", "conformance/domains/view-read"),
];

const FRAMES: u64 = 3;

fn module_name(source: &SourceFile) -> String {
    source
        .text
        .lines()
        .find_map(|line| line.strip_prefix("module "))
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap()
        .to_owned()
}

fn source(path: &Path, is_mod: bool) -> SourceFile {
    SourceFile {
        path: path.to_str().unwrap().into(),
        text: fs::read_to_string(path).unwrap(),
        is_mod,
    }
}

fn report(shape: &str, case: &str) -> Report {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let dir = root.join(case);
    let host = source(&dir.join("host.fox"), false);
    let mut mods = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name().unwrap().to_str().unwrap().starts_with("mod_")
        })
        .collect::<Vec<_>>();
    mods.sort();
    let mods = mods.iter().map(|path| source(path, true)).collect::<Vec<_>>();
    let out = std::env::temp_dir().join(format!("faux-attribution-{shape}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&out);
    let mut hosts = vec![support::runner(), host.clone()];
    if faux::emit::write(&hosts, &out.join("probe")).is_err() {
        hosts = ["std/core.fox", "std/shell.fox"]
            .iter()
            .map(|path| source(&root.join(path), false))
            .chain([support::runner(), host])
            .collect();
    }
    faux::emit::write(&hosts, &out.join("base")).unwrap();
    let all = hosts.iter().chain(&mods).cloned().collect::<Vec<_>>();
    faux::emit::write(&all, &out.join("mod")).unwrap();
    let artifacts = |sub: &str, sources: &[SourceFile]| {
        sources
            .iter()
            .map(|source| {
                let text = fs::read_to_string(out.join(sub).join(format!("{}.json", module_name(source))));
                faux::core::decode(&text.unwrap()).unwrap()
            })
            .collect::<Vec<_>>()
    };
    let script: Script = serde_json::from_value(serde_json::json!({"frames": FRAMES})).unwrap();
    let baseline = load_modules(artifacts("base", &hosts), hosts.len(), &script).unwrap();
    let mut current = load_modules(artifacts("mod", &all), hosts.len(), &script).unwrap();
    let domains = infer_domains(&current);
    let (module, audit) =
        AotModule::compile_with_mods(&baseline, &mut current, None, &domains, &out.join("cache"))
            .unwrap();
    let mut mixed = module.session(None).unwrap();
    let mut oracle = Oracle::new(&current.program).unwrap();
    let meter = || FrameMeter { budget: 1 << 24, fuel: 1 << 22 };
    let systems = current.systems().to_vec();
    for frame in 0..FRAMES {
        let expected = oracle.step(&systems, vec![], meter()).unwrap();
        let actual = mixed.step(&systems, vec![], meter()).unwrap();
        assert_eq!(
            actual.as_ref().err().map(|failure| (failure.kind.clone(), failure.site.to_string())),
            expected.as_ref().err().map(|failure| (failure.kind.clone(), failure.site.to_string())),
            "{case} 第 {frame} 帧故障不同"
        );
        let snapshot = mixed.snapshot();
        for (resource, value) in &snapshot.resources {
            let place = Place { root: Root::Resource(resource.clone()), path: vec![] };
            assert_eq!(*value, oracle.world.read(&place).unwrap(), "{case} 第 {frame} 帧资源 {resource}");
        }
        assert_eq!(snapshot.entities, oracle.world.entity_snapshot(), "{case} 第 {frame} 帧实体");
    }
    drop(mixed);
    drop(module);
    fs::remove_dir_all(out).unwrap();
    audit.report
}

#[test]
fn attribution_reports_match_the_committed_expectations() {
    let expected_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/expected/attribution");
    let bless = std::env::var("FAUX_BLESS").is_ok_and(|value| value == "1");
    for (shape, case) in CASES {
        let report = report(shape, case);
        for item in &report.attributions {
            assert!(!item.patches.is_empty(), "{case}：{} 的归因没有补丁记录", item.function);
        }
        let path = expected_dir.join(format!("{shape}.json"));
        let actual = serde_json::to_value(&report).unwrap();
        if bless {
            fs::create_dir_all(&expected_dir).unwrap();
            fs::write(&path, serde_json::to_string_pretty(&actual).unwrap() + "\n").unwrap();
            continue;
        }
        let expected: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(actual["placement"], expected["placement"], "{case} 的版本选择不同");
        let (actual, expected) = (
            actual["attributions"].as_array().unwrap(),
            expected["attributions"].as_array().unwrap(),
        );
        assert_eq!(actual.len(), expected.len(), "{case} 的归因条数不同：{actual:#?}");
        for (left, right) in actual.iter().zip(expected) {
            for field in ["function", "version", "cause", "facts", "through", "patches"] {
                assert_eq!(left[field], right[field], "{case} {} 的 {field} 不同", left["function"]);
            }
        }
    }
}
