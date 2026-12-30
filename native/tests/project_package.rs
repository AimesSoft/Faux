//! 发布目录固定一份可编辑的当前工程。基础图只用来复核原生镜像。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile, Publication};
use faux_pipeline::release::Release;
use serde_json::{Value, json};
use std::{fs, path::Path};

fn manifest(dir: &Path) -> Value {
    serde_json::from_slice(&fs::read(dir.join("release.json")).unwrap()).unwrap()
}

fn check(dir: &Path, expected: &Release) {
    let data = manifest(dir);
    let base = Release::decode(data["base"].as_str().unwrap()).unwrap();
    assert_eq!(base.project_revision(), None);
    if let Some(s) = expected.project_revision() {
        assert_eq!(
            data["project"],
            json!({"version":expected.version(),"projectRevision":s})
        );
    } else {
        assert!(data.get("project").is_none());
    }
    let current = Publication::read(dir).unwrap().release;
    assert_eq!(current.encode().unwrap(), expected.encode().unwrap());
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe = Executable::load(dir, profile).unwrap();
        assert_eq!(exe.release().encode().unwrap(), expected.encode().unwrap());
        let report = exe.report();
        assert_eq!(
            report.project_revision.as_deref(),
            expected.project_revision()
        );
        assert!(report.aot.contains("service::step"));
        assert!(report.bytecode.is_empty() && report.compiled.is_empty());
        assert_eq!(
            Instance::new(exe)
                .unwrap()
                .invoke("service::step", &[json!(7)])
                .unwrap(),
            14
        );
    }
}

#[test]
fn the_same_image_serves_independent_text_revisions_and_a_detached_archive() {
    let root = std::env::temp_dir().join(format!("faux-project-package-{}", std::process::id()));
    let cache = root.join("cache");
    let dir = root.join("published");
    let first = Release::compile_project(&[SourceFile {
        path: "service.fox".into(),
        text: "module service : sim\n// 初次提交\nfn step(n:i32)->i32 { n*2 }\n".into(),
        is_mod: false,
    }])
    .unwrap();
    let mut draft = first.project_files().unwrap();
    draft[0].text = draft[0].text.replace("初次提交", "修订说明");
    let second = first
        .with_project_files(&draft, &Default::default(), &json!([]))
        .unwrap();
    assert_eq!(first.version(), second.version());
    assert_ne!(first.project_revision(), second.project_revision());

    let base = Executable::build_program(
        first.clone(),
        Default::default(),
        &cache,
        Profile::Interpreter,
    )
    .unwrap();
    base.export(&dir).unwrap();
    let old = manifest(&dir);
    let app = Executable::load(&dir, Profile::Jit).unwrap();
    let edited = app.prepare(second.clone()).unwrap();
    assert_eq!(app.report().execution_id, edited.report().execution_id);
    // 记录替换前的候选和中断留下的临时文件对打开者不可见。
    fs::write(dir.join(".release.json.tmp.0.0"), second.encode().unwrap()).unwrap();
    check(&dir, &first);
    edited.export(&dir).unwrap();
    check(&dir, &second);
    let now = manifest(&dir);
    assert_eq!(old["library"], now["library"]);
    assert_eq!(old["base"], now["base"]);
    assert!(!now.to_string().contains("初次提交"));

    // 复制任一旧字段，或漏记工程，都要在离线读取和原生装载时拒绝。
    for field in ["project", "current", "missing", "version", "detached"] {
        let mut mixed = now.clone();
        match field {
            "missing" => {
                mixed.as_object_mut().unwrap().remove("project");
            }
            "version" => mixed["project"]["version"] = json!("other"),
            "detached" => mixed["current"] = json!(second.without_project().encode().unwrap()),
            _ => mixed[field] = old[field].clone(),
        }
        fs::write(
            dir.join("release.json"),
            serde_json::to_vec(&mixed).unwrap(),
        )
        .unwrap();
        assert!(
            Publication::read(&dir).err().unwrap().contains("工程修订"),
            "{field}"
        );
        for profile in [Profile::Interpreter, Profile::Jit] {
            assert!(
                Executable::load(&dir, profile)
                    .err()
                    .unwrap()
                    .contains("工程修订"),
                "{field}"
            );
        }
    }

    // 替换原路径并逐出缓存，两个已经打开的版本仍按各自的工程再次导出。
    fs::remove_dir_all(&dir).unwrap();
    fs::remove_dir_all(&cache).unwrap();
    app.export(&root.join("old")).unwrap();
    check(&root.join("old"), &first);
    edited.export(&dir).unwrap();
    check(&dir, &second);
    let rebuilt = root.join("rebuilt");
    Publication::read(&dir)
        .unwrap()
        .republish(&rebuilt, &cache, Profile::Jit)
        .unwrap();
    check(&rebuilt, &second);

    let detached = second.without_project();
    let plain = root.join("plain");
    edited
        .prepare(detached.clone())
        .unwrap()
        .export(&plain)
        .unwrap();
    check(&plain, &detached);
    let text = fs::read_to_string(plain.join("release.json")).unwrap();
    assert!(!text.contains("初次提交") && !text.contains("修订说明"));
    let reopened =
        Executable::load_revision(&plain, Profile::Interpreter, Some(second.clone())).unwrap();
    assert_eq!(
        reopened.release().encode().unwrap(),
        second.encode().unwrap()
    );
    fs::remove_dir_all(root).unwrap();
}
