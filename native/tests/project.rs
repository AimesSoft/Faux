//! 同一工程先由编辑器保存，再由运行中的 Faux 修订，最后在另一份副本继续编辑。
use faux::SourceFile;
use faux_native::delivery::{Checkpoint, Executable, Instance, Profile, Publication};
use faux_pipeline::{
    evolution::Error,
    release::{ProjectStore, Release},
};
use serde_json::{Value, json};
use std::{fs, path::Path, rc::Rc};

const MESSAGE: &str = "service::receive";
const WEIGHT: &str = "rule::weight";
const RULE: &str = include_str!("../../examples/evolving/rule.fox");

fn sources() -> Vec<SourceFile> {
    [
        (
            "service.fox",
            include_str!("../../examples/evolving/service.fox"),
            false,
        ),
        (
            "source_project.fox",
            include_str!("../../examples/evolving/source_project.fox"),
            false,
        ),
        ("rule.fox", RULE, true),
        (
            "correction.fox",
            include_str!("../../examples/evolving/correction.fox"),
            true,
        ),
    ]
    .into_iter()
    .map(|(path, text, is_mod)| SourceFile {
        path: path.into(),
        text: text.into(),
        is_mod,
    })
    .collect()
}

fn edit_file(base: &Release, dir: &Path, before: u8, after: u8) -> Release {
    ProjectStore::checkout_release(base, dir).unwrap();
    let path = dir.join("rule.fox");
    let text = fs::read_to_string(&path).unwrap();
    let edited = text.replace(&format!("value * {before}"), &format!("value * {after}"));
    assert_ne!(text, edited);
    fs::write(path, edited).unwrap();
    let (checked_out, files) = ProjectStore::open_draft(dir).unwrap();
    same_project(&checked_out, base);
    let next = checked_out
        .with_project_files(&files, &Default::default(), &json!([]))
        .unwrap();
    assert_ne!(base.version(), next.version());
    assert_ne!(base.project_revision(), next.project_revision());
    next
}

// 不预设生成的节点号。按调用查出的键必须就是 premium 的选择器和织入点。
fn binding(release: &Release) -> Value {
    let weight = release.inspect(WEIGHT).unwrap();
    let wrapper = release.inspect("rule::double").unwrap();
    let correction = release.inspect("correction::premium").unwrap();
    let site = &weight["uses"][0];
    assert_eq!(site["owner"], "rule::double");
    assert!(site["key"].is_string());
    assert_eq!(
        correction["definition"]["target"],
        json!({
            "decl":{"pkg":"rule","name":"double"}, "key":site["key"]
        })
    );
    assert_eq!(wrapper["layers"][0]["id"], "correction::premium");
    assert_eq!(wrapper["layers"][0]["key"], site["key"]);
    let rule = release.inspect("rule::*").unwrap();
    let premium = release.inspect("correction::*").unwrap();
    assert_eq!(premium["bindings"]["rule"], rule["origin"]);
    json!([
        weight["origin"],
        wrapper["origin"],
        correction["origin"],
        site["key"],
        rule["bindings"],
        premium["bindings"],
        release.inspect("service::connection").unwrap()["origin"]
    ])
}

fn verify_project(release: &Release, original: &Value, factor: u8) {
    assert!(release.project_revision().is_some());
    assert_eq!(binding(release), *original);
    let mut expected = faux::library::complete(sources());
    expected
        .iter_mut()
        .find(|file| file.path == "rule.fox")
        .unwrap()
        .text = RULE.replace("value * 2", &format!("value * {factor}"));
    assert_eq!(release.project_files().unwrap(), expected);
    assert_eq!(release.hosts(), expected.len() - 2);
    assert!(
        release
            .syntax()
            .iter()
            .map(|(path, _)| path)
            .eq(expected.iter().map(|f| &f.path))
    );
}

fn same_project(actual: &Release, expected: &Release) {
    assert_eq!(actual.version(), expected.version());
    assert_eq!(actual.project_revision(), expected.project_revision());
    assert_eq!(
        actual.project_info().unwrap(),
        expected.project_info().unwrap()
    );
    assert_eq!(
        actual.project_files().unwrap(),
        expected.project_files().unwrap()
    );
    assert_eq!(binding(actual), binding(expected));
}

fn failed_edit() -> [Value; 3] {
    [json!(WEIGHT), json!("6"), json!(0)]
}

fn reference(first: &Release, second: &Release) -> (Release, Error) {
    let mut live = first.instantiate().unwrap();
    assert_eq!(live.invoke(MESSAGE, &[json!("two")]).unwrap(), 5);
    let plan = live
        .prepare_project(first, second, Default::default())
        .unwrap();
    live.adopt(&plan).unwrap();
    assert_eq!(live.invoke(MESSAGE, &[json!("two")]).unwrap(), 12);
    let fault = live
        .work("source_project::try_edit", &failed_edit())
        .unwrap_err();
    assert_eq!(fault.diagnostic()["fault"]["kind"], "DivideZero");
    assert_eq!(
        live.invoke("source_project::status", &[]).unwrap(),
        "Unknown"
    );
    assert_eq!(live.generation(), 1);
    same_project(live.current_release().unwrap(), second);
    assert_eq!(
        live.invoke("source_project::edit", &[json!(WEIGHT), json!("6")])
            .unwrap(),
        "Pending"
    );
    assert_eq!(
        live.invoke("source_project::status", &[]).unwrap(),
        "Adopted"
    );
    assert_eq!(live.invoke(MESSAGE, &[json!("two")]).unwrap(), 21);
    assert_eq!(live.generation(), 2);
    let third = live.current_release().unwrap().clone();
    assert_eq!(
        live.invoke("source_project::target", &[]).unwrap(),
        third.version()
    );
    assert_ne!(third.version(), second.version());
    assert_ne!(third.project_revision(), second.project_revision());
    (third, fault)
}

fn selected(exe: &Executable, edited: bool) {
    let report = exe.report();
    assert!(report.aot.contains(MESSAGE));
    if !edited {
        assert!(report.aot.contains(WEIGHT));
        assert!(
            report.compiled.is_empty()
                && report.bytecode.is_empty()
                && report.reused_jit.is_empty()
        );
    } else if report.profile == Profile::Interpreter {
        assert!(report.bytecode.contains_key(WEIGHT) && report.compiled.is_empty());
    } else {
        assert!(report.compiled.contains(WEIGHT) || report.reused_jit.contains(WEIGHT));
        assert!(report.bytecode.is_empty());
    }
}

fn publish(root: &Path, profile: Profile, versions: &[Release; 3], fault: &Error) {
    let base = Executable::load(&root.join("base"), profile).unwrap();
    let mut live = Instance::new(base).unwrap();
    let dir = root.join(format!("{profile:?}"));
    for (i, total) in [5, 12, 21].into_iter().enumerate() {
        if i == 1 {
            let plan = live
                .prepare_project(&versions[0], &versions[1], Default::default())
                .unwrap();
            live.adopt(plan).unwrap();
        } else if i == 2 {
            let failed = live
                .work("source_project::try_edit", &failed_edit())
                .unwrap_err();
            assert_eq!(&failed, fault);
            assert_eq!(
                live.invoke("source_project::status", &[]).unwrap(),
                "Unknown"
            );
            assert_eq!(live.generation(), 1);
            same_project(live.current_release(), &versions[1]);
            assert_eq!(
                live.invoke("source_project::edit", &[json!(WEIGHT), json!("6")])
                    .unwrap(),
                "Pending"
            );
            assert_eq!(
                live.invoke("source_project::status", &[]).unwrap(),
                "Adopted"
            );
            assert_eq!(
                live.invoke("source_project::target", &[]).unwrap(),
                versions[2].version()
            );
        }
        assert_eq!(live.generation(), i as u64);
        same_project(live.current_release(), &versions[i]);
        selected(live.executable(), i != 0);
        assert_eq!(live.invoke(MESSAGE, &[json!("two")]).unwrap(), total);
        live.executable().export(&dir.join(i.to_string())).unwrap();
    }
    live.checkpoint()
        .unwrap()
        .write(&dir.join("saved.json"))
        .unwrap();
}

fn reopen(root: &Path, profile: Profile, versions: &[Release; 3]) {
    let dir = root.join(format!("{profile:?}"));
    for (i, expected) in [5, 7, 9].into_iter().enumerate() {
        let application = dir.join(i.to_string());
        let archive = dir.join(format!("{i}.json"));
        let project = dir.join(format!("source-{i}.json"));
        Publication::read(&application)
            .unwrap()
            .archive(&archive)
            .unwrap();
        {
            let exe = Rc::new(Executable::load(&application, profile).unwrap());
            selected(&exe, i != 0);
            same_project(exe.release(), &versions[i]);
            let mut fresh = Instance::shared(exe.clone()).unwrap();
            assert_eq!(fresh.invoke(MESSAGE, &[json!("two")]).unwrap(), expected);
            if i == 2 {
                let saved = Checkpoint::decode(&fs::read(dir.join("saved.json")).unwrap()).unwrap();
                let mut restored = Instance::restore(exe, saved).unwrap();
                assert_eq!(restored.generation(), 2);
                assert_eq!(restored.invoke(MESSAGE, &[json!("two")]).unwrap(), 30);
            }
        }
        {
            let exported = Release::decode(&fs::read_to_string(&archive).unwrap()).unwrap();
            same_project(&exported, &versions[i]);
            fs::write(&project, exported.encode_project().unwrap()).unwrap();
        }
        // 只留源码及其对应记录。接收端无当前语法图、类型图、签名库和原缓存。
        fs::remove_dir_all(application).unwrap();
        fs::remove_file(archive).unwrap();
        let text = fs::read_to_string(project).unwrap();
        let record: Value = serde_json::from_str(&text).unwrap();
        assert!(record.get("modules").is_none() && record.get("files").is_none());
        let source = Release::decode_project(&text).unwrap();
        same_project(&source, &versions[i]);
        assert_eq!(source.modules(), versions[i].modules());
        assert_eq!(
            source
                .instantiate()
                .unwrap()
                .invoke(MESSAGE, &[json!("two")])
                .unwrap(),
            expected
        );
        let cache = dir.join("receiver-cache");
        let exe = Rc::new(
            Executable::build_program(source.clone(), Default::default(), &cache, profile).unwrap(),
        );
        selected(&exe, false);
        assert_eq!(
            Instance::shared(exe.clone())
                .unwrap()
                .invoke(MESSAGE, &[json!("two")])
                .unwrap(),
            expected
        );
        if i == 2 {
            let next = edit_file(&source, &dir.join("checkout"), 6, 8);
            verify_project(&next, &binding(&versions[0]), 8);
            let mut fresh = Instance::shared(exe.clone()).unwrap();
            let plan = fresh
                .prepare_project(&source, &next, Default::default())
                .unwrap();
            fresh.adopt(plan).unwrap();
            selected(fresh.executable(), true);
            assert_eq!(fresh.invoke(MESSAGE, &[json!("two")]).unwrap(), 11);
            assert_eq!(
                next.instantiate()
                    .unwrap()
                    .invoke(MESSAGE, &[json!("two")])
                    .unwrap(),
                11
            );
            let rebuilt =
                Executable::build_program(next, Default::default(), &cache, profile).unwrap();
            selected(&rebuilt, false);
            assert_eq!(
                Instance::new(rebuilt)
                    .unwrap()
                    .invoke(MESSAGE, &[json!("two")])
                    .unwrap(),
                11
            );
        }
        drop(exe);
        fs::remove_dir_all(cache).unwrap();
    }
}

#[test]
fn source_and_program_edits_publish_independent_editable_versions() {
    let root = std::env::temp_dir().join(format!("faux-source-project-{}", std::process::id()));
    let original = root.join("original");
    let cache = root.join("cache");
    let first = Release::compile_project(&sources()).unwrap();
    let initial = binding(&first);
    Executable::build_program(
        first.clone(),
        Default::default(),
        &cache,
        Profile::default(),
    )
    .unwrap()
    .export(&root.join("base"))
    .unwrap();
    let second = edit_file(&first, &original, 2, 4);
    let (third, fault) = reference(&first, &second);
    let versions = [first, second, third];
    for (release, factor) in versions.iter().zip([2, 4, 6]) {
        verify_project(release, &initial, factor);
    }
    let profiles = [Profile::Interpreter, Profile::Jit];
    for profile in profiles {
        publish(&root, profile, &versions, &fault);
    }
    for path in [original, cache, root.join("base")] {
        fs::remove_dir_all(path).unwrap();
    }
    for profile in profiles {
        reopen(&root, profile, &versions);
    }
    fs::remove_dir_all(root).unwrap();
}
