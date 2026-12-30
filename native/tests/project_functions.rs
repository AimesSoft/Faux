//! 编辑器在已有模块里加函数，活动实例采用后继续累计。新函数随后由运行中的程序
//! 修订，重发和检查点恢复都沿用同一份来源。
use faux::SourceFile;
use faux_native::delivery::{Checkpoint, Executable, Instance, Profile};
use faux_pipeline::{
    evolution::Error,
    release::{ProjectStore, Release},
};
use serde_json::{Value, json};
use std::{fs, path::Path, rc::Rc};

const RECEIVE: &str = "service::receive";
const HELPER: &str = "rule::extra_helper";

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
        (
            "rule.fox",
            include_str!("../../examples/evolving/rule.fox"),
            true,
        ),
        (
            "correction.fox",
            include_str!("../../examples/evolving/correction.fox"),
            true,
        ),
    ]
    .map(|(path, text, is_mod)| SourceFile {
        path: path.into(),
        text: text.into(),
        is_mod,
    })
    .to_vec()
}

/// 在签出的目录里保存文件，由草稿派生并从源码工程重建。
fn edit(base: &Release, dir: &Path, edits: &[(&str, &str, &str)]) -> Release {
    ProjectStore::checkout_release(base, dir).unwrap();
    for (path, from, to) in edits {
        let path = dir.join(path);
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches(from).count(), 1, "{from}");
        fs::write(&path, text.replace(from, to)).unwrap();
    }
    let (opened, files) = ProjectStore::open_draft(dir).unwrap();
    let next = opened
        .with_project_files(&files, &Default::default(), &json!([]))
        .unwrap();
    let source = Release::decode_project(&next.encode_project().unwrap()).unwrap();
    assert_eq!(source.encode().unwrap(), next.encode().unwrap());
    source
}

fn origin(release: &Release, name: &str) -> Value {
    release.inspect(name).unwrap()["origin"].clone()
}

fn retained(base: &Release, next: &Release) {
    for name in base.inspect("").unwrap()["definitions"].as_array().unwrap() {
        let name = name.as_str().unwrap();
        assert_eq!(origin(base, name), origin(next, name), "{name}");
    }
    assert_eq!(base.impact(next)["reintroduced"], json!([]));
}

fn versions(root: &Path) -> [Release; 3] {
    let first = Release::compile_project(&sources()).unwrap();
    let second = edit(
        &first,
        &root.join("second"),
        &[
            (
                "service.fox",
                "fn decode",
                "fn accepted() -> i32 { connection.accepted }\n\nfn decode",
            ),
            (
                "rule.fox",
                "patch double",
                "fn extra_helper() -> i32 { 1 * 5 }\n\npatch double",
            ),
        ],
    );
    let third = edit(
        &second,
        &root.join("third"),
        &[("rule.fox", "value * 2", "value * extra_helper()")],
    );
    retained(&first, &second);
    retained(&second, &third);
    [first, second, third]
}

fn run(root: &Path, profile: Profile, versions: &[Release; 3], reissued: &Release) {
    let exe = Executable::load(&root.join("base"), profile).unwrap();
    let mut live = Instance::new(exe).unwrap();
    assert_eq!(live.invoke(RECEIVE, &[json!("two")]).unwrap(), 5);
    // 显式重交的同名模块仍不能接手活动状态。
    let error = live
        .prepare_project(&versions[0], reissued, Default::default())
        .and_then(|plan| live.adopt(plan))
        .unwrap_err();
    assert!(
        matches!(&error, Error::Blocked(why) if why.iter().any(|w| w.contains("service::connection"))),
        "{error}"
    );
    for (i, (message, total)) in [("one", 6), ("two", 14)].into_iter().enumerate() {
        let plan = live
            .prepare_project(&versions[i], &versions[i + 1], Default::default())
            .unwrap();
        live.adopt(plan).unwrap();
        assert_eq!(live.generation(), i as u64 + 1);
        assert_eq!(live.invoke(RECEIVE, &[json!(message)]).unwrap(), total);
        assert_eq!(live.invoke("service::accepted", &[]).unwrap(), i as i32 + 2);
    }
    // 程序查到新函数的当前体，自行修订它。
    assert_eq!(
        live.invoke("source_project::edit", &[json!(HELPER), json!("9")])
            .unwrap(),
        "Pending"
    );
    assert_eq!(
        live.invoke("source_project::status", &[]).unwrap(),
        "Adopted"
    );
    let current = live.current_release().clone();
    retained(&versions[2], &current);
    let files = current.project_files().unwrap();
    let rule = files.iter().find(|f| f.path == "rule.fox").unwrap();
    assert!(
        rule.text.contains("fn extra_helper() -> i32 { 1 * 9 }"),
        "{}",
        rule.text
    );
    assert_eq!(live.invoke(RECEIVE, &[json!("two")]).unwrap(), 26);

    let dir = root.join(format!("{profile:?}"));
    live.executable().export(&dir.join("live")).unwrap();
    live.executable()
        .republish(&dir.join("published"), &root.join("cache"))
        .unwrap();
    let saved = dir.join("saved.json");
    live.checkpoint().unwrap().write(&saved).unwrap();
    drop(live);
    let exe = Rc::new(Executable::load(&dir.join("live"), profile).unwrap());
    let saved = Checkpoint::decode(&fs::read(&saved).unwrap()).unwrap();
    let mut restored = Instance::restore(exe, saved).unwrap();
    assert_eq!(restored.generation(), 3);
    assert_eq!(restored.invoke(RECEIVE, &[json!("two")]).unwrap(), 38);
    // 重发的程序全部进入基础镜像，还可以再加函数。
    let exe = Executable::load(&dir.join("published"), profile).unwrap();
    assert!(exe.report().aot.contains(HELPER));
    assert!(exe.report().compiled.is_empty() && exe.report().bytecode.is_empty());
    let mut fresh = Instance::new(exe).unwrap();
    assert_eq!(
        fresh.current_release().encode().unwrap(),
        current.encode().unwrap()
    );
    assert_eq!(fresh.invoke(RECEIVE, &[json!("two")]).unwrap(), 12);
    let next = edit(
        &current,
        &dir.join("again"),
        &[
            (
                "rule.fox",
                "fn weight",
                "fn twice(n: i32) -> i32 { n * 2 }\nfn weight",
            ),
            ("rule.fox", "1 * 9", "twice(9)"),
        ],
    );
    retained(&current, &next);
    let plan = fresh
        .prepare_project(&current, &next, Default::default())
        .unwrap();
    fresh.adopt(plan).unwrap();
    assert_eq!(fresh.invoke(RECEIVE, &[json!("two")]).unwrap(), 33);
}

#[test]
fn added_functions_keep_state_in_both_profiles_and_remain_editable() {
    let root = std::env::temp_dir().join(format!("faux-project-functions-{}", std::process::id()));
    let versions = versions(&root);
    let files = versions[1].project_files().unwrap();
    let reissued =
        versions[0].with_project_files(&files, &Default::default(), &json!([{"remove":"service"}]));
    // rule 选中了 service.decode，单独重交 service 时要同时确认它的目标。
    assert!(reissued.is_err());
    let reissued = versions[0]
        .with_project_files(
            &files,
            &Default::default(),
            &json!([
                {"remove":"service"},
                {"retarget":"rule::double","target":"service::decode","key":"$entry"}
            ]),
        )
        .unwrap();
    Executable::build_program(
        versions[0].clone(),
        Default::default(),
        &root.join("cache"),
        Profile::default(),
    )
    .unwrap()
    .export(&root.join("base"))
    .unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        run(&root, profile, &versions, &reissued);
    }
    fs::remove_dir_all(root).unwrap();
}
