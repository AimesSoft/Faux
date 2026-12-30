//! 不能修改并行测试进程的 LLVM 环境。只对子进程指定无效库。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{evolution::Error, release::Release};
use serde_json::json;
use std::process::Command;

#[test]
fn missing_llvm_never_changes_the_selected_backend_or_the_old_instance() {
    let dir = std::env::temp_dir().join(format!("faux-no-llvm-{}", std::process::id()));
    if std::env::var_os("FAUX_JIT_UNAVAILABLE_TEST").is_none() {
        let status = Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("missing_llvm_never_changes_the_selected_backend_or_the_old_instance")
            .env("FAUX_JIT_UNAVAILABLE_TEST", "1")
            .env("FAUX_LLVM", dir.join("missing"))
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let base = Release::compile(&[SourceFile {
        path: "unit.fox".into(),
        text: "module basic : sim
var total:i32=0
fn advance()->i32 { total += 1; total }"
            .into(),
        is_mod: false,
    }])
    .unwrap();
    let next = base
        .edit(&json!([{"add":"module newstep : sim
patch extra on basic.advance { around() { basic.total += 5; next() } }"}]))
        .unwrap();
    let executable = Executable::build(
        base.clone(),
        serde_json::from_value(json!({"frames":0})).unwrap(),
        &dir.join("cache"),
        Profile::Jit,
    )
    .unwrap();
    assert!(executable.report().bytecode.is_empty());
    assert!(executable.report().compiled.is_empty());
    executable.export(&dir).unwrap();
    let mut online = Instance::new(Executable::load(&dir, Profile::Jit).unwrap()).unwrap();
    assert_eq!(online.invoke("basic::advance", &[]).unwrap(), 1);
    assert!(
        matches!(online.prepare(next.clone(),Default::default()),Err(Error::Unavailable(e)) if e.contains("LLVM"))
    );
    assert_eq!(online.current_release().version(), base.version());
    assert_eq!(online.generation(), 0);
    assert_eq!(online.snapshot().resources["basic::total"], 1);
    assert_eq!(online.invoke("basic::advance", &[]).unwrap(), 2);
    let mut offline = Instance::new(Executable::load(&dir, Profile::Interpreter).unwrap()).unwrap();
    let plan = offline.prepare(next, Default::default()).unwrap();
    offline.adopt(plan).unwrap();
    assert_eq!(offline.invoke("basic::advance", &[]).unwrap(), 6);
    std::fs::remove_dir_all(dir).unwrap();
}
