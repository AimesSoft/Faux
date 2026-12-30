//! 区域 C 替换钩子与计数/上界变体生成脚本验收测试。

use faux::SourceFile;
use faux_native::program::lower_all_native_auto;
use faux_pipeline::{Script, load_modules};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn bench_program(name: &str) -> (faux_exec::ir::Program, Vec<String>) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let sources = ["std/game.fox", "bench/faux/common.fox", name]
        .iter()
        .map(|path| SourceFile {
            path: (*path).into(),
            text: fs::read_to_string(root.join(path)).unwrap(),
            is_mod: false,
        })
        .collect::<Vec<_>>();
    let artifacts = faux::emit_artifacts(&sources).unwrap();
    let script: Script = serde_json::from_value(json!({"frames": 1, "inputs": [[]]})).unwrap();
    let hosts = artifacts.len();
    let loaded = load_modules(artifacts, hosts, &script).unwrap();
    let roots = vec!["kernel::tick".to_owned()];
    (loaded.program, roots)
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("faux-region-probe-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn variants_compile_and_do_not_overcount_conditional_host_calls() {
    let (program, roots) = bench_program("bench/faux/query.fox");
    let (image, _) = lower_all_native_auto(&program, &roots).unwrap();
    let (header, source) = image.hosted_source().expect("query 样例应生成托管区域 C");
    let dir = temp_dir("query");
    let hosted = dir.join("hosted.c");
    let variants = dir.join("variants");
    fs::write(&hosted, &source).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("region_probe/variants.py");
    let python = if cfg!(windows) { "python" } else { "python3" };
    let status = Command::new(python)
        .args([&script, &hosted, &variants])
        .status()
        .expect("无法运行 variants.py");
    assert!(status.success(), "variants.py 失败");
    fs::write(variants.join("n3.h"), header).unwrap();

    // 验证计数版不在条件分支外误计宿主回调：`if (active != ...) { N6_HOST(2, ...); }`
    // 之前不应插 `probe_counts[9]++;`，计数自增只出现在 `N6_HOST`/`N6_HOST_IN` 宏定义体内。
    let count_c = fs::read_to_string(variants.join("count.c")).unwrap();
    assert!(
        !count_c.contains("probe_counts[9]++;\nif (active !="),
        "条件宿主调用前不应无条件自增 host_call"
    );
    assert!(
        count_c.contains("probe_counts[9]++; \\\n    N6_STATUS(n3_region_v2_host("),
        "N6_HOST/N6_HOST_IN 宏体内应包含 host_call 自增"
    );

    // 所有派生的变体（计数版 + 全部上界消融版）必须都能被 clang 编译通过。
    let mut files: Vec<PathBuf> = fs::read_dir(&variants)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("c"))
        .collect();
    files.sort();
    assert_eq!(files.len(), 7, "应生成 1 份计数版与 6 份上界变体：{files:?}");
    for variant in files {
        let object = dir.join(format!("{}.o", variant.file_stem().unwrap().to_str().unwrap()));
        let output = Command::new("clang")
            .args(["-std=c11", "-O2", "-I"])
            .arg(&variants)
            .arg("-c")
            .arg(&variant)
            .arg("-o")
            .arg(&object)
            .output()
            .expect("无法启动 clang");
        assert!(
            output.status.success(),
            "clang 拒绝 {}：\n{}",
            variant.display(),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    fs::remove_dir_all(dir).unwrap();
}
