//! 已运行的发布物可以在构建缓存被逐出、发布路径被换掉后重新导出。
#![cfg(unix)]
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn build(cache: &Path, value: i32) -> Executable {
    let release = Release::compile(&[SourceFile {
        path: "sample.fox".into(),
        text: format!("module sample : sim\nfn step(n:i32)->i32 {{ n+{value} }}"),
        is_mod: false,
    }])
    .unwrap();
    Executable::build_program(release, Default::default(), cache, Profile::Interpreter).unwrap()
}

fn image(dir: &Path) -> PathBuf {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.extension()
                .is_some_and(|s| s == std::env::consts::DLL_EXTENSION)
        })
        .unwrap()
}

fn check(package: &Path, profile: Profile, value: i32, delta: bool) {
    let executable = Executable::load(package, profile).unwrap();
    assert_eq!(
        !executable.report().compiled.is_empty(),
        delta && profile == Profile::Jit
    );
    assert_eq!(
        !executable.report().bytecode.is_empty(),
        delta && profile == Profile::Interpreter
    );
    let mut live = Instance::new(executable).unwrap();
    assert_eq!(live.invoke("sample::step", &[json!(1)]).unwrap(), value);
}

#[test]
fn cache_eviction_does_not_prevent_the_first_export() {
    let dir = std::env::temp_dir().join(format!("faux-evict-{}", std::process::id()));
    let cache = dir.join("cache");
    let app = build(&cache, 1);
    let original = fs::read(image(&cache)).unwrap();
    fs::remove_dir_all(cache).unwrap();
    let exported = dir.join("copy");
    app.export(&exported).unwrap();
    assert_eq!(fs::read(image(&exported)).unwrap(), original);
    check(&exported, Profile::Jit, 2, false);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_live_revision_stays_bound_to_the_image_it_loaded() {
    let dir = std::env::temp_dir().join(format!("faux-rotate-{}", std::process::id()));
    let source = dir.join("current");
    let other = dir.join("next");
    let copy = dir.join("copy");
    let cache = dir.join("cache");
    build(&cache, 1).export(&source).unwrap();
    build(&cache, 2).export(&other).unwrap();
    let original = fs::read(image(&source)).unwrap();
    let replacement = fs::read(image(&other)).unwrap();
    assert_ne!(original, replacement);
    let base = Executable::load(&source, Profile::Interpreter).unwrap();
    let next = base
        .release()
        .edit(&json!([{"add":
        "module add : sim\npatch bonus on sample.step { around(n) { next(n)+3 } }"}]))
        .unwrap();
    let edited = base.prepare(next).unwrap();
    drop(base);
    // 换掉原路径指向的文件，不能把另一版的机器码和本版的前提一起发布。
    let old_path = image(&source);
    fs::rename(image(&other), &old_path).unwrap();
    fs::remove_dir_all(cache).unwrap();
    edited.export(&copy).unwrap();
    let manifest: Value =
        serde_json::from_slice(&fs::read(copy.join("release.json")).unwrap()).unwrap();
    assert_eq!(
        manifest["library"],
        faux_pipeline::resume::digest(&original)
    );
    assert_eq!(fs::read(&old_path).unwrap(), replacement);
    for profile in [Profile::Jit, Profile::Interpreter] {
        check(&copy, profile, 5, true);
    }
    // 目标目录自身不同源时拒绝覆盖，并保持上一份清单不变。
    let manifest = fs::read(source.join("release.json")).unwrap();
    assert!(edited.export(&source).is_err());
    assert_eq!(fs::read(source.join("release.json")).unwrap(), manifest);
    assert_eq!(fs::read(&old_path).unwrap(), replacement);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_independent_export_cannot_link_back_to_the_build_cache() {
    let dir = std::env::temp_dir().join(format!("faux-not-linked-{}", std::process::id()));
    let source = dir.join("app");
    let cache = dir.join("cache");
    let app = build(&cache, 1);
    app.export(&source).unwrap();
    let file = image(&source);
    let manifest = fs::read(source.join("release.json")).unwrap();
    fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(image(&cache), &file).unwrap();
    assert!(app.export(&source).is_err());
    assert!(file.is_symlink());
    assert_eq!(fs::read(source.join("release.json")).unwrap(), manifest);
    fs::remove_dir_all(dir).unwrap();
}
