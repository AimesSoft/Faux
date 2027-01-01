//! 已有模块新增结构和枚举后，活动实例沿用原来的状态、任务、补丁和已注册入口。
//! 新类型的值可以存进后来加入的模块，重发和检查点恢复后仍是同一个类型。
use faux::SourceFile;
use faux_native::delivery::{Checkpoint, Executable, Instance, Profile};
use faux_pipeline::{evolution::Error, release::Release};
use serde_json::{Value, json};
use std::{fs, path::Path, rc::Rc};

const METER: &str = "module meter : sim
struct Row { n:i32=2, seen:i32=0 }
var row:Row=default
fn unit()->i32 { 1 }
fn step(by:i32)->i32 { row.seen += 1; row.n += by * unit(); row.n }
task later() { row.n += 100; yield; row.n += unit() * 1000 }
fn report(item:Row)->i32 { item.n + unit() }
";
const LAYER: &str = "module layer : sim
patch raised on meter.step at call meter.unit { map(v) { v + 1 } }
";
const TYPES: &str = "struct Band { floor:i32=3, ceiling:i32=({ let f=fn(x:i32){ x*2 }; f(4) }) }
enum Level { Low, High(Band) }
fn Level.width(self:Level)->i32 { match self { Level.Low => 1, Level.High(b) => b.ceiling - b.floor } }
";
// 没有状态的模块。其中的类型删除后写回，只影响存着它的值的模块。
const SHAPE: &str = "module shape : sim
fn unit()->i32 { 1 }
";
const TAG: &str = "struct Tag { n:i32=1 }\n";
const STORE: &str = "module store : sim
var tag:shape.Tag=default
var kept:meter.Level = meter.Level.Low
var all:[meter.Band] = []
fn raise()->i32 { let band=meter.Band{}; all=[band, meter.Band{}]; kept=meter.Level.High(band); kept.width() }
fn read()->i32 { var n=kept.width() * 100; for band in all { n += band.floor }; n }
";

fn file(name: &str, text: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        path: format!("{name}.fox"),
        text: text.into(),
        is_mod,
    }
}

fn derive(base: &Release, files: &[SourceFile]) -> Release {
    let next = base
        .with_project_files(files, &Default::default(), &json!([]))
        .unwrap();
    let source = Release::decode_project(&next.encode_project().unwrap()).unwrap();
    assert_eq!(source.encode().unwrap(), next.encode().unwrap());
    source
}

fn kept(base: &Release, next: &Release) {
    let impact = base.impact(next);
    assert_eq!(impact["reintroduced"], json!([]));
    assert_eq!(impact["removed"], json!([]));
    assert_eq!(impact["members"]["removed"], json!([]));
}

fn versions() -> [Release; 4] {
    let mut files = vec![
        file("meter", METER, false),
        file("shape", SHAPE, false),
        file("layer", LAYER, true),
    ];
    let first = Release::compile_project(&files).unwrap();
    // 类型插在已有声明之间，旧函数体同时开始使用它。
    files[0].text = METER.replace(
        "fn unit()->i32 { 1 }",
        &format!("{TYPES}fn unit()->i32 {{ Level.High(Band{{}}).width() }}"),
    );
    files[1].text = format!("{SHAPE}{TAG}");
    let second = derive(&first, &files);
    files.push(file("store", STORE, true));
    let third = derive(&second, &files);
    // 修订默认值，又插入一个嵌套引用前者的类型。
    files[0].text = files[0].text.replace("floor:i32=3", "floor:i32=4").replace(
        "enum Level",
        "struct Pair { left:Band=Band{}, right:Band=Band{} }\nfn pair()->i32 { let p=Pair{}; p.left.floor + p.right.ceiling }\nenum Level",
    );
    let fourth = derive(&third, &files);
    kept(&first, &second);
    kept(&second, &third);
    kept(&third, &fourth);
    [first, second, third, fourth]
}

/// 删除 Tag 和使用它的模块，再写回逐字相同的原文。
fn recreated(base: &Release) -> Release {
    let files = base.project_files().unwrap();
    let mut without = files.clone();
    without[1].text = SHAPE.into();
    without.pop();
    let removed = derive(base, &without);
    let again = derive(&removed, &files);
    assert_eq!(again.project_files().unwrap(), files);
    again
}

fn run(root: &Path, profile: Profile, versions: &[Release; 4], again: &Release) {
    let exe = Executable::load(&root.join("base"), profile).unwrap();
    let mut live = Instance::new(exe).unwrap();
    let entry = live.register_entry("meter::report").unwrap();
    let row = [json!({"n": 7, "seen": 0})];
    assert_eq!(live.invoke("meter::step", &[json!(1)]).unwrap(), 4);
    assert_eq!(live.deliver(&entry, &row).unwrap(), 8);
    // 挂起的任务按旧程序做完，之后才换版。
    assert!(live.work("meter::later", &[]).unwrap().is_none());
    let plan = live
        .prepare_project(&versions[0], &versions[1], Default::default())
        .unwrap();
    assert!(live.adopt(&plan).is_err());
    live.drain_once().unwrap();
    live.adopt(&plan).unwrap();
    // 4 + 100 + 1000，再加 1 * (5 + 1)。
    assert_eq!(live.invoke("meter::step", &[json!(1)]).unwrap(), 1110);
    assert_eq!(live.deliver(&entry, &row).unwrap(), 12);

    let adopt = |live: &mut Instance, at: usize| {
        let plan = live
            .prepare_project(&versions[at], &versions[at + 1], Default::default())
            .unwrap();
        live.adopt(plan).unwrap();
    };
    adopt(&mut live, 1);
    assert_eq!(live.invoke("store::read", &[]).unwrap(), 100);
    assert_eq!(live.invoke("store::raise", &[]).unwrap(), 5);
    assert_eq!(live.invoke("store::read", &[]).unwrap(), 506);
    // 写回的同名类型不是存着的那一个。
    let error = live
        .prepare_release(again.clone(), Default::default())
        .and_then(|plan| live.adopt(plan))
        .unwrap_err();
    assert!(
        matches!(&error, Error::Blocked(why) if why.iter().any(|w| w.contains("store::") && w.contains("同名异源"))),
        "{error}"
    );
    adopt(&mut live, 2);
    // 已经存下的值保留旧默认值，新造的值使用新默认值。
    assert_eq!(live.invoke("store::read", &[]).unwrap(), 506);
    assert_eq!(live.invoke("store::raise", &[]).unwrap(), 4);
    assert_eq!(live.invoke("store::read", &[]).unwrap(), 408);
    assert_eq!(live.invoke("meter::pair", &[]).unwrap(), 12);
    assert_eq!(live.invoke("meter::step", &[json!(1)]).unwrap(), 1115);
    assert_eq!(live.deliver(&entry, &row).unwrap(), 11);

    let dir = root.join(format!("{profile:?}"));
    live.executable().export(&dir.join("live")).unwrap();
    live.executable()
        .republish(&dir.join("published"), &root.join("cache"))
        .unwrap();
    let saved = live.checkpoint().unwrap();
    let path = dir.join("saved.json");
    saved.write(&path).unwrap();
    drop(live);
    let exe = Rc::new(Executable::load(&dir.join("live"), profile).unwrap());
    let saved = Checkpoint::decode(&fs::read(&path).unwrap()).unwrap();
    let mut restored = Instance::restore(exe, saved).unwrap();
    assert_eq!(restored.invoke("store::read", &[]).unwrap(), 408);
    // 重发的程序全部进入基础镜像，还可以再加类型。
    let exe = Executable::load(&dir.join("published"), profile).unwrap();
    assert!(exe.report().aot.contains("meter::Level.width"));
    assert!(exe.report().compiled.is_empty() && exe.report().bytecode.is_empty());
    let mut fresh = Instance::new(exe).unwrap();
    assert_eq!(fresh.invoke("store::raise", &[]).unwrap(), 4);
    let current = fresh.current_release().clone();
    let mut files = current.project_files().unwrap();
    files[3].text += "enum Side { Left, Right(meter.Pair) }\nfn side()->i32 { match Side.Right(meter.Pair{}) { Side.Left => 0, Side.Right(p) => p.left.floor + read() } }\n";
    let next = derive(&current, &files);
    kept(&current, &next);
    let plan = fresh
        .prepare_project(&current, &next, Default::default())
        .unwrap();
    fresh.adopt(plan).unwrap();
    assert_eq!(fresh.invoke("store::side", &[]).unwrap(), 412);
}

#[test]
fn added_types_keep_state_tasks_and_patches_in_both_profiles() {
    let root = std::env::temp_dir().join(format!("faux-project-types-{}", std::process::id()));
    let versions = versions();
    let again = recreated(&versions[2]);
    Executable::build_program(
        versions[0].clone(),
        Default::default(),
        &root.join("cache"),
        Profile::default(),
    )
    .unwrap()
    .export(&root.join("base"))
    .unwrap();
    // 参考执行给出同样的结果。
    let mut live = versions[0].instantiate().unwrap();
    assert_eq!(live.invoke("meter::step", &[json!(1)]).unwrap(), 4);
    for at in 0..3 {
        let plan = live
            .prepare_project(&versions[at], &versions[at + 1], Default::default())
            .unwrap();
        live.adopt(&plan).unwrap();
        let expected: Value = match at {
            0 => json!(10),
            1 => json!(16),
            _ => json!(21),
        };
        assert_eq!(live.invoke("meter::step", &[json!(1)]).unwrap(), expected);
    }
    for profile in [Profile::Interpreter, Profile::Jit] {
        run(&root, profile, &versions, &again);
    }
    fs::remove_dir_all(root).unwrap();
}
