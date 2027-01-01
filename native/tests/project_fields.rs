//! 已有类型加入字段后，活动实例的根、组件、容器和已提交事件都补上默认值。旧版检查点先按
//! 旧版恢复再采用。撤下和改名在两种交付配置中都要写明旧值的去处。
#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::SourceFile;
use faux_exec::model::Projection;
use faux_native::delivery::{Checkpoint, Executable, Instance, Profile};
use faux_pipeline::{
    evolution::{Error, Migration},
    release::Release,
};
use serde_json::{Value, json};
use std::{fs, path::Path, rc::Rc};

const HOST: &str = "module depot : sim
use std.game.*
struct Part { size:i32=3 }
struct Crate { part:Part, weight:i32=4 }
impl Component for Crate {}
struct Moved { crate:Crate }
impl Event for Moved {}
var held:[Crate;2] = [Crate{part:Part{size:5}}, Crate{part:Part{}, weight:6}]
var names:OrderedMap<Text,Crate> = OrderedMap()
var steps:i32 = 0
fn build(n:i32)->Entity { names[\"last\"] = Crate{part:Part{size:n}}; spawn(Crate{part:Part{size:n}}) }
fn step()->i32 { steps += 1; held[1].weight += 1; held[1].weight + steps }
fn send() { emit(Moved{crate:held[0]}) }
task slow() { yield; steps += 100 }
fn weigh()->i32 { var total=0; for (_,item) in query1::<&Crate>() { total += item.weight * item.part.size }; total }
";
const LAYER: &str = "module layer : sim
patch heavy on depot.Crate.weight { map(v) { v * 10 } }
fn label()->i32 { depot.held[0].part.size }
";

fn sources() -> Vec<SourceFile> {
    let own = [("depot", HOST, false), ("layer", LAYER, true)];
    let own = own.map(|(name, text, is_mod)| SourceFile {
        path: format!("{name}.fox"),
        text: text.into(),
        is_mod,
    });
    std::iter::once(support::runner()).chain(own).collect()
}

fn derive(base: &Release, edits: &[(&str, &str, &str)]) -> Release {
    let mut files = base.project_files().unwrap();
    for (path, from, to) in edits {
        let file = files.iter_mut().find(|file| file.path == *path).unwrap();
        assert_eq!(file.text.matches(from).count(), 1, "{from}");
        file.text = file.text.replace(from, to);
    }
    let next = base
        .with_project_files(&files, &Default::default(), &json!([]))
        .unwrap();
    let source = Release::decode_project(&next.encode_project().unwrap()).unwrap();
    assert_eq!(source.encode().unwrap(), next.encode().unwrap());
    source
}

fn versions() -> [Release; 3] {
    let first = Release::compile_project(&sources()).unwrap();
    // 嵌套在组件里的类型和组件自身各加字段，其中一个的类型同批追加，另一个模块用到新字段。
    let second = derive(
        &first,
        &[
            (
                "depot.fox",
                "{ size:i32=3 }",
                "{ unit:Text=\"cm\", size:i32=3 }",
            ),
            (
                "depot.fox",
                "weight:i32=4 }",
                "weight:i32=4, stamp:i64=grow(7), tag:Tag=Tag{} }",
            ),
            (
                "depot.fox",
                "fn step",
                "fn grow(n:i64)->i64 { n * 3 }\nstruct Tag { code:i32=6 }\nfn step",
            ),
            (
                "layer.fox",
                "patch heavy",
                "patch marked on depot.Crate.stamp { map(v) { v + 1 } }\npatch heavy",
            ),
        ],
    );
    let third = derive(
        &second,
        &[
            ("depot.fox", "weight:i32=4", "mass was weight:i32=4"),
            ("depot.fox", "weight:6", "mass:6"),
            // 追加的类型同样可以再加字段。
            ("depot.fox", "code:i32=6", "code:i32=6, level:i64=8"),
            (
                "depot.fox",
                "held[1].weight += 1; held[1].weight",
                "held[1].mass += 1; held[1].mass",
            ),
            ("depot.fox", "item.weight", "item.mass"),
            ("layer.fox", "depot.Crate.weight", "depot.Crate.mass"),
        ],
    );
    let withdrawn = json!(["depot::Crate.weight"]);
    for (base, next, removed) in [(&first, &second, json!([])), (&second, &third, withdrawn)] {
        let impact = base.impact(next);
        // 新写或改选补丁的模块按重交处理，类型所在的模块不受影响。
        let reintroduced = impact["reintroduced"].as_array().unwrap();
        let mut names = reintroduced.iter().map(|name| name.as_str().unwrap());
        assert!(names.all(|name| name.starts_with("layer::")), "{impact}");
        assert_eq!(impact["members"]["removed"], removed);
    }
    [first, second, third]
}

fn blocked<T>(result: Result<T, Error>) -> String {
    match result {
        Err(Error::Blocked(why)) => why.join("\n"),
        Err(other) => panic!("{other:?}"),
        Ok(_) => panic!("应当阻塞"),
    }
}

fn run(root: &Path, profile: Profile, versions: &[Release; 3]) {
    let exe = Rc::new(Executable::load(&root.join("base"), profile).unwrap());
    let mut live = Instance::shared(exe.clone()).unwrap();
    let mut reference = versions[0].instantiate().unwrap();
    let mut both = |live: &mut Instance, entry: &str, args: &[Value]| {
        let value = live.invoke(entry, args).unwrap();
        assert_eq!(reference.invoke(entry, args).unwrap(), value, "{entry}");
        value
    };
    let first = both(&mut live, "depot::build", &[json!(2)])
        .as_u64()
        .unwrap();
    both(&mut live, "depot::build", &[json!(9)]);
    assert_eq!(both(&mut live, "depot::step", &[]), 8);
    assert_eq!(both(&mut live, "depot::weigh", &[]), 40 * 11);
    let path = ["part", "size"].map(|name| Projection::Field(name.into()));
    let handle = live.component_handle(first, "depot::Crate", &path).unwrap();
    let old = live.checkpoint().unwrap();

    // 挂起的旧任务按旧布局运行，排空之前不能换版。
    live.work("depot::slow", &[]).unwrap();
    let plan = live
        .prepare_project(&versions[0], &versions[1], Default::default())
        .unwrap();
    blocked(live.adopt(&plan));
    live.drain_once().unwrap();
    live.invoke("depot::send", &[]).unwrap();
    live.adopt(plan).unwrap();
    assert_eq!(live.generation(), 1);
    let state = live.snapshot();
    let item = |unit: i32, weight: i32| json!({"part":{"unit":"cm","size":unit},"weight":weight,"stamp":22,"tag":{"code":6}});
    assert_eq!(
        state.resources["depot::held"],
        json!([item(5, 40), item(3, 7)])
    );
    assert_eq!(state.resources["depot::names"], json!({"last":item(9, 40)}));
    assert_eq!(state.resources["depot::steps"], 101);
    assert_eq!(state.entities[&first]["depot::Crate"], item(2, 40));
    assert_eq!(live.resolve(&handle).unwrap(), 2);
    assert_eq!(live.invoke("depot::weigh", &[]).unwrap(), 440);
    assert_eq!(
        live.snapshot().events[0].value,
        json!({"crate":item(5, 40)})
    );
    live.drain_once().unwrap();
    assert!(live.snapshot().events.is_empty());

    // 旧版写到磁盘的检查点只交给旧版恢复，恢复后同样可以采用。
    let dir = root.join(format!("{profile:?}"));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("old.checkpoint");
    old.write(&path).unwrap();
    let stored = || Checkpoint::decode(&fs::read(&path).unwrap()).unwrap();
    let mut restored = Instance::restore(exe, stored()).unwrap();
    let plan = restored
        .prepare_project(&versions[0], &versions[1], Default::default())
        .unwrap();
    restored.adopt(plan).unwrap();
    assert_eq!(
        restored.snapshot().entities[&first]["depot::Crate"],
        item(2, 40)
    );
    assert_eq!(restored.snapshot().resources["depot::steps"], 1);
    let saved = restored.checkpoint().unwrap().encode().unwrap();
    let wrong = Rc::new(Executable::load(&root.join("base"), profile).unwrap());
    assert!(Instance::restore(wrong, Checkpoint::decode(saved.as_bytes()).unwrap()).is_err());

    // 源码写明的改名沿用旧值。相反方向没有说明，须由采用者写明。
    let plan = live
        .prepare_project(&versions[1], &versions[2], Default::default())
        .unwrap();
    live.adopt(plan).unwrap();
    let held = live.snapshot().resources["depot::held"][1].clone();
    assert_eq!(held["mass"], 7);
    assert_eq!(held["tag"], json!({"code":6,"level":8}));
    assert_eq!(live.invoke("depot::step", &[]).unwrap(), 8 + 102);
    assert_eq!(live.resolve(&handle).unwrap(), 2);
    let back = |migration: Migration, live: &mut Instance| {
        let plan = live.prepare_release(versions[0].clone(), migration)?;
        live.adopt(plan)
    };
    let before = live.snapshot().resources;
    let why = blocked(back(Migration::default(), &mut live));
    assert!(
        why.contains("mass") && why.contains("relocateField"),
        "{why}"
    );
    assert_eq!(live.snapshot().resources, before);
    let mapping = Migration::default()
        .relocate_field("depot::Crate", "mass", "weight")
        .discard_field("depot::Crate", "stamp")
        .discard_field("depot::Crate", "tag");
    let why = blocked(back(mapping.clone(), &mut live));
    assert!(
        why.contains("unit") && why.contains("discardField"),
        "{why}"
    );
    live.executable()
        .republish(&dir.join("published"), &root.join("cache"))
        .unwrap();
    let saved = live.checkpoint().unwrap();
    back(mapping.discard_field("depot::Part", "unit"), &mut live).unwrap();
    assert_eq!(
        live.snapshot().resources["depot::held"],
        json!([
            {"part":{"size":5},"weight":40},
            {"part":{"size":3},"weight":8}
        ])
    );
    assert_eq!(live.invoke("depot::weigh", &[]).unwrap(), 440);

    // 重发后全部进入基础镜像，仍能恢复状态并继续加字段。
    let exe = Rc::new(Executable::load(&dir.join("published"), profile).unwrap());
    assert!(exe.report().compiled.is_empty() && exe.report().bytecode.is_empty());
    // 新版不能直接读入旧版的检查点。
    assert!(Instance::restore(exe.clone(), stored()).is_err());
    let mut resumed = Instance::restore(exe, saved).unwrap();
    assert_eq!(resumed.invoke("depot::weigh", &[]).unwrap(), 440);
    let current = resumed.current_release().clone();
    let next = derive(
        &current,
        &[("depot.fox", "size:i32=3 }", "size:i32=3, color:i32=1 }")],
    );
    let plan = resumed
        .prepare_project(&current, &next, Default::default())
        .unwrap();
    resumed.adopt(plan).unwrap();
    assert_eq!(
        resumed.snapshot().entities[&first]["depot::Crate"]["part"],
        json!({"unit":"cm","size":2,"color":1})
    );
}

#[test]
fn added_fields_fill_live_values_in_both_profiles_and_survive_checkpoints() {
    let root = std::env::temp_dir().join(format!("faux-project-fields-{}", std::process::id()));
    let versions = versions();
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
