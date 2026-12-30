//! 执行形操作计数验收：按（区域、操作、位置形状）逐项确定，覆盖不带模组和带模组两种会话。
//!
//! 每个用例把仓库内样例从源码编到制品、装载、跑固定帧数的脚本，然后把计数和提交的
//! 期望文件逐项比较。期望文件是 `serde_json::to_string_pretty` 的输出，所以比较是
//! "序列化文本相等"，任何一项多一或少一都直接失败。
//!
//! 覆盖两条路径：不带模组的会话（`bench/faux/fields.fox`），和带模组的会话
//! （`bench/faux/patch.fox` 加三个透明 `around` 补丁）。

#![cfg(feature = "count")]

use faux::SourceFile;
use faux_pipeline::{Script, load_modules};
use serde_json::json;
use std::{fs, path::Path};

/// 把源码编成制品，不落盘。
fn artifacts(sources: &[SourceFile]) -> Vec<faux::core::Artifact> {
    faux::emit_artifacts(sources).unwrap()
}

/// 从仓库里读一个 `.fox`，`is_mod` 决定它是本体还是模组。
fn source(root: &Path, path: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        path: (*path).into(),
        text: fs::read_to_string(root.join(path)).unwrap(),
        is_mod,
    }
}

fn script(frames: u64) -> Script {
    let inputs = (0..frames)
        .map(|_| Vec::<serde_json::Value>::new())
        .collect::<Vec<_>>();
    serde_json::from_value(json!({"frames": frames, "inputs": inputs})).unwrap()
}

/// 装载、跑脚本、取计数，序列化成与期望文件同样的文本。
fn counts(root: &Path, hosts: &[&str], mods: &[&str], frames: u64) -> String {
    let mut sources = hosts
        .iter()
        .map(|path| source(root, path, false))
        .collect::<Vec<_>>();
    sources.extend(mods.iter().map(|path| source(root, path, true)));
    let host_count = hosts.len();
    let artifacts = artifacts(&sources);
    let script = script(frames);
    let mut loaded = load_modules(artifacts, host_count, &script).unwrap();
    let counts = loaded.count_operations(&script).unwrap();
    serde_json::to_string_pretty(&counts).unwrap()
}

fn expected(name: &str) -> String {
    let text = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/expected")
            .join(name),
    )
    .unwrap();
    text.trim_end().to_owned()
}

#[test]
fn bench_fields_counts_match_the_committed_expectation() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let actual = counts(
        &root,
        &["std/game.fox", "bench/faux/common.fox", "bench/faux/fields.fox"],
        &[],
        300,
    );
    assert_eq!(actual, expected("counts_bench_fields.json"));
}

#[test]
fn three_around_patch_session_counts_match_the_committed_expectation() {
    // 带模组的会话：三个透明 `around` 补丁各展开一层，计数里能看到三层的区域。
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let actual = counts(
        &root,
        &["std/game.fox", "bench/faux/common.fox", "bench/faux/patch.fox"],
        &[
            "bench/faux/first.fox",
            "bench/faux/second.fox",
            "bench/faux/third.fox",
        ],
        300,
    );
    assert_eq!(actual, expected("counts_bench_patch.json"));
}

#[test]
fn counts_are_repeatable_and_leave_the_switch_off() {
    // 同一份程序跑两次逐字节相同；取走计数后开关复位，后续执行不再计数。
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let first = counts(
        &root,
        &["std/game.fox", "bench/faux/common.fox", "bench/faux/fields.fox"],
        &[],
        17,
    );
    let second = counts(
        &root,
        &["std/game.fox", "bench/faux/common.fox", "bench/faux/fields.fox"],
        &[],
        17,
    );
    assert_eq!(first, second);
    assert!(!faux_exec::count::active());
}

#[test]
fn shape_reports_root_and_projection_kinds_not_identities() {
    // 位置形状只写根的种类和投影的种类：字段名、资源名、下标值都不进去。
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let actual = counts(
        &root,
        &["std/game.fox", "bench/faux/common.fox", "bench/faux/fields.fox"],
        &[],
        5,
    );
    let counts: serde_json::Value = serde_json::from_str(&actual).unwrap();
    let shapes = counts["bench::finish"]["Read"]
        .as_object()
        .unwrap()
        .keys()
        .collect::<Vec<_>>();
    assert!(shapes.contains(&&"R.f".to_owned()), "{shapes:?}");
    assert!(shapes.contains(&&"L".to_owned()), "{shapes:?}");
    // 没有位置类输入的操作记成 `-`。
    assert!(counts["bench::finish"]["Int"]["-"].as_u64().unwrap() > 0);
}

#[test]
fn steady_counts_subtract_the_kickoff() {
    // `count_steady_operations` 用 N 帧与 2N 帧相减：开局固定开销消掉，剩下正好是 N 帧的
    // 稳态计数。带开局调用的样例上，稳态计数必须比整条脚本的计数小（少了开局那一份），
    // 且逐项非负。
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let sources = ["std/game.fox", "bench/faux/common.fox", "bench/faux/fields.fox"]
        .iter()
        .map(|path| source(&root, path, false))
        .collect::<Vec<_>>();
    let artifacts = artifacts(&sources);
    let script: Script =
        serde_json::from_value(json!({"frames": 300, "call": "bench.seed",
            "inputs": (0..300).map(|_| Vec::<serde_json::Value>::new()).collect::<Vec<_>>()}))
        .unwrap();
    let mut loaded = load_modules(artifacts.clone(), 2, &script).unwrap();
    let whole = loaded.count_operations(&script).unwrap();
    let steady = loaded.count_steady_operations(&script).unwrap();
    assert!(steady.total() > 0);
    assert!(steady.total() < whole.total(), "稳态应比整条脚本少开局的计数");
    // 逐项相减不会留下负项（`minus` 已饱和），所以每一项都不超过整条脚本的对应项。
    for (region, ops) in &steady.0 {
        for (op, shapes) in ops {
            for (shape, times) in shapes {
                let before = whole.0[region][op][shape];
                assert!(*times <= before, "{region}/{op}/{shape}: 稳态 {times} > 整条 {before}");
            }
        }
    }
}
