//! 活动实例依次采用改名、删除和同名重写的版本。状态、补丁和其余入口沿用，旧登记入口
//! 不接到同名的新函数上。检查点恢复和全量重发后仍可继续编辑。
use faux::SourceFile;
use faux_native::delivery::{Checkpoint, Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::json;
use std::{fs, path::Path, rc::Rc};

const METER: &str = "module meter : sim
struct Row { n:i32=2 }
var row:Row=default
fn spare(x:i32)->i32 { x + 1 }
fn weight(x:i32)->i32 { x * 2 }
fn step(by:i32)->i32 { let scale = fn(x:i32) { weight(x) }; row.n += scale(by); row.n }
fn read()->i32 { row.n }
";
const LAYER: &str = "module layer : sim
patch tip on meter.weight { map(v) { v + 5 } }
";

fn derive(base: &Release, edits: &[(usize, &str, &str)]) -> Release {
    let mut files = base.project_files().unwrap();
    for (at, from, to) in edits {
        assert!(files[*at].text.contains(from), "{from}");
        files[*at].text = files[*at].text.replace(from, to);
    }
    let next = base.with_project_files(&files, &Default::default(), &json!([]));
    let next = next.unwrap_or_else(|why| panic!("{why}"));
    let source = Release::decode_project(&next.encode_project().unwrap()).unwrap();
    assert_eq!(source.encode().unwrap(), next.encode().unwrap());
    assert_eq!(base.impact(&next)["reintroduced"], json!([]));
    source
}

fn run(root: &Path, profile: Profile, versions: &[Release; 4]) {
    let exe = Executable::load(&root.join("base"), profile).unwrap();
    let mut live = Instance::new(exe).unwrap();
    let spare = live.register_entry("meter::spare").unwrap();
    let read = live.register_entry("meter::read").unwrap();
    let mut total = 2;
    // step(1) 每次加上 weight(1) = 1 * 2 + 5，改名和删除邻居都不影响它。
    let mut step = |live: &mut Instance| {
        total += 7;
        assert_eq!(live.invoke("meter::step", &[json!(1)]).unwrap(), total);
        assert_eq!(live.deliver(&read, &[]).unwrap(), total);
    };
    step(&mut live);
    assert_eq!(live.deliver(&spare, &[json!(1)]).unwrap(), 2);
    for (at, pair) in versions.windows(2).enumerate() {
        let plan = live
            .prepare_project(&pair[0], &pair[1], Default::default())
            .unwrap();
        live.adopt(plan).unwrap();
        step(&mut live);
        // 改名后还在，删除后失效，同名重写也不会让旧登记复活。
        let delivered = live.deliver(&spare, &[json!(1)]);
        assert_eq!(delivered.is_ok(), at == 0, "{at}");
    }
    assert_eq!(live.invoke("meter::spare", &[json!(1)]).unwrap(), 101);
    assert_eq!(live.invoke("meter::grade", &[json!(1)]).unwrap(), 7);
    assert!(live.invoke("meter::weight", &[json!(1)]).is_err());

    let dir = root.join(format!("{profile:?}"));
    live.executable().export(&dir.join("live")).unwrap();
    live.executable()
        .republish(&dir.join("published"), &root.join("cache"))
        .unwrap();
    let saved = dir.join("saved.json");
    live.checkpoint().unwrap().write(&saved).unwrap();
    drop(live);
    let saved = fs::read(&saved).unwrap();
    for name in ["live", "published"] {
        let exe = Rc::new(Executable::load(&dir.join(name), profile).unwrap());
        let mut restored = Instance::restore(exe, Checkpoint::decode(&saved).unwrap()).unwrap();
        assert_eq!(restored.invoke("meter::read", &[]).unwrap(), 30);
        let current = restored.current_release().clone();
        let next = derive(&current, &[(0, "fn spare(x:i32)->i32 { x + 100 }\n", "")]);
        let plan = restored
            .prepare_project(&current, &next, Default::default())
            .unwrap();
        restored.adopt(plan).unwrap();
        assert_eq!(restored.invoke("meter::step", &[json!(1)]).unwrap(), 37);
        assert!(restored.invoke("meter::spare", &[json!(1)]).is_err());
    }
}

#[test]
fn renamed_and_removed_functions_keep_state_and_patches_in_both_profiles() {
    let root = std::env::temp_dir().join(format!("faux-project-removal-{}", std::process::id()));
    let files =
        [("meter", METER, false), ("layer", LAYER, true)].map(|(name, text, is_mod)| SourceFile {
            path: format!("{name}.fox"),
            text: text.into(),
            is_mod,
        });
    let first = Release::compile_project(&files).unwrap();
    let renamed = derive(
        &first,
        &[
            (0, "fn weight", "was weight fn grade"),
            (0, "{ weight(x) }", "{ grade(x) }"),
            (1, "meter.weight", "meter.grade"),
        ],
    );
    let spare = "fn spare(x:i32)->i32 { x + 1 }\n";
    let removed = derive(&renamed, &[(0, spare, "")]);
    let restored = derive(
        &removed,
        &[(0, "fn read", "fn spare(x:i32)->i32 { x + 100 }\nfn read")],
    );
    let versions = [first, renamed, removed, restored];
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
        run(&root, profile, &versions);
    }
    fs::remove_dir_all(root).unwrap();
}
