//! 检查和重新发布只读取逻辑定义，不装载原程序，也不要求发布机有原来的运行后端。
use faux::SourceFile;
use faux_native::delivery::{Executable, Profile};
use faux_pipeline::{ExecutionLimits, release::Release};
use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
fn inspect_edit_and_rebuild_a_derived_release_without_its_source_target_or_jit() {
    let dir = std::env::temp_dir().join(format!("faux-portable-{}", std::process::id()));
    let original = Release::compile(&[SourceFile {
        path: "base.fox".into(),
        text: "module base : sim; fn step(n:i32)->i32 { n+1 }".into(),
        is_mod: false,
    }])
    .unwrap();
    let edited = original
        .edit(&json!([{"add":"module extra : sim
fn scale(x:i32)->i32 { 2*x }
patch twice on base.step { around(n) { scale(next(n)) } }"}]))
        .unwrap();
    let baseline = Executable::build_program(
        original,
        ExecutionLimits {
            budget: 10_000,
            fuel: 500,
        },
        &dir.join("cache"),
        Profile::Interpreter,
    )
    .unwrap();
    let derived = baseline.prepare(edited.clone()).unwrap();
    let execution_id = derived.report().execution_id.clone();
    assert!(!derived.report().bytecode.is_empty());
    derived.export(&dir.join("app")).unwrap();
    drop(derived);
    drop(baseline);
    fs::remove_dir_all(dir.join("cache")).unwrap();
    let command = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_faux-live"))
            .current_dir(&dir)
            .args(["--cache", "rebuilt-cache", "--profile", "jit"])
            .args(args)
            .env("FAUX_LLVM", dir.join("absent"))
            .output()
            .unwrap()
    };
    let success = |args: &[&str]| -> Value {
        let out = command(args);
        assert!(
            out.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    };
    // 本机按执行计划打开派生版时确实需要 LLVM。查询同一版本则无需生成任何机器码。
    assert!(!command(&["report", "app"]).status.success());
    let expected = edited.inspect("extra::scale").unwrap();
    assert_eq!(success(&["inspect", "app", "extra::scale"]), expected);
    let bytes = fs::read(dir.join("app/release.json")).unwrap();
    let mut foreign: Value = serde_json::from_slice(&bytes).unwrap();
    foreign["arch"] = json!("other");
    foreign["catalog"]["abi_version"] = json!("foreign");
    fs::create_dir_all(dir.join("definitions")).unwrap();
    let file = dir.join("definitions/release.json");
    fs::write(&file, serde_json::to_vec(&foreign).unwrap()).unwrap();
    assert!(!command(&["report", "definitions"]).status.success());
    assert_eq!(
        success(&["inspect", "definitions", "extra::scale"]),
        expected
    );
    let receipt = success(&["archive", "definitions", "version.json"]);
    assert_eq!(receipt["version"], edited.version());
    let saved = fs::read_to_string(dir.join("version.json")).unwrap();
    assert_eq!(saved, edited.encode().unwrap());
    let next = Release::decode(&saved)
        .unwrap()
        .edit(&json!([
            {"revise":"extra::scale","body":"{ x*2+3 }"}
        ]))
        .unwrap();
    assert_eq!(
        next.instantiate()
            .unwrap()
            .invoke("base::step", &[json!(1)])
            .unwrap(),
        7
    );
    assert_eq!(
        success(&["republish", "definitions", "native"])["version"],
        edited.version()
    );
    let report = success(&["report", "native"]);
    assert_eq!(report["execution_id"], execution_id);
    assert_eq!(report["compiled"], json!([]));
    assert_eq!(report["bytecode"], json!({}));
    assert_eq!(fs::read(dir.join("app/release.json")).unwrap(), bytes);
    // 不完整的逻辑图不能覆盖已经导出的版本。
    for (field, bad) in [("current", json!("{}")), ("format", json!(999))] {
        let mut invalid = foreign.clone();
        invalid[field] = bad;
        fs::write(&file, serde_json::to_vec(&invalid).unwrap()).unwrap();
        assert!(
            !command(&["archive", "definitions", "version.json"])
                .status
                .success()
        );
        assert!(
            !command(&["republish", "definitions", "native"])
                .status
                .success()
        );
        assert_eq!(fs::read_to_string(dir.join("version.json")).unwrap(), saved);
        assert_eq!(success(&["report", "native"])["execution_id"], execution_id);
    }
    fs::remove_dir_all(dir).unwrap();
}
