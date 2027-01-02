//! 活动实例采用改过签名的工程。累计状态、已注册的入口和检查点都继续使用，两种交付
//! 配置与参考执行得到相同的结果。
use faux::SourceFile;
use faux_native::delivery::{Checkpoint, Executable, Instance, Profile};
use faux_pipeline::{evolution::Error, release::Release};
use serde_json::{Value, json};
use std::{fs, path::Path, rc::Rc};

const METER: &str = "module meter : sim
struct Total { n:i32, last:i32 }
var total:Total = default
fn weigh(n:i32)->i32 { n * 2 }
fn add(n:i32)->i32 { total.last = n; total.n += #w weigh(n); total.n }
fn Total.sum(self:Total)->i32 { self.n + self.last }
fn read()->i32 { total.sum() }
";
const LAYER: &str = "module layer : sim
var hits:i32 = 0
patch more on meter.weigh { map(v) { v + 1 } }
patch outer on meter.add at call weigh { around(n) { hits += 1; next(n) + 100 } }
fn count()->i32 { hits }
";
// 接口、实现和登记的回调各改各的签名，计数与表都保留。
const TABLE: &str = "module table : sim
struct Action { apply:sim fn(i32)->i32 }
registry Actions:Action
form act for Actions { body:apply }
var runs:i32 = 0
interface Scale { fn scale(self, by:i32)->i32 }
struct Row { n:i32 }
impl Scale for Row { fn scale(self, by:i32)->i32 { self.n * by } }
act twice(n:i32)->i32 { Row{n:n}.scale(2) }
fn all(n:i32)->i32 { runs += 1; var t = runs * 1000; for (_, row) in Actions { let g = row.apply; t += g(n) }; t }
";

fn files(meter: &str, layer: &str, table: &str) -> [SourceFile; 3] {
    [
        ("meter.fox", meter, false),
        ("table.fox", table, false),
        ("layer.fox", layer, true),
    ]
    .map(|(path, text, is_mod)| SourceFile {
        path: path.into(),
        text: text.into(),
        is_mod,
    })
}

fn edit(base: &Release, files: &[SourceFile], extra: Value) -> Release {
    let next = base
        .with_project_files(files, &Default::default(), &extra)
        .unwrap();
    let source = Release::decode_project(&next.encode_project().unwrap()).unwrap();
    assert_eq!(source.encode().unwrap(), next.encode().unwrap());
    source
}

fn versions() -> [Release; 3] {
    let first = Release::compile_project(&files(METER, LAYER, TABLE)).unwrap();
    // 三处签名在末尾新增可选形参，包住调用的通知同时改写。
    let meter = METER
        .replace(
            "weigh(n:i32)->i32 { n * 2 }",
            "weigh(n:i32, by:i32 = 3)->i32 { n * by }",
        )
        .replace("add(n:i32)->i32", "add(n:i32, step:i32 = 10)->i32")
        .replace("#w weigh(n);", "#w weigh(n) + step;")
        .replace(
            "sum(self:Total)->i32 { self.n + self.last }",
            "sum(self:Total, k:i32 = 2)->i32 { self.n + self.last * k }",
        );
    let layer = LAYER.replace(
        "around(n) { hits += 1; next(n)",
        "around(n, by) { hits += 1; next(n, by + 1)",
    );
    let table = TABLE
        .replace("scale(self, by:i32)", "scale(self, by:i32, plus:i32)")
        .replace("self.n * by", "self.n * by + plus")
        .replace("scale(2)", "scale(2, 1)");
    let second = edit(&first, &files(&meter, &layer, &table), json!([]));
    assert_eq!(
        first.impact(&second)["reintroduced"],
        json!(["table::$impl.5.scale", "table::Scale"])
    );
    // weigh 的次序和类型都变了，调用处写明实参名，两条补丁由作者确认。
    let meter = meter
        .replace(
            "weigh(n:i32, by:i32 = 3)->i32 { n * by }",
            "weigh(by:i64, n:i32)->i32 { n * 5 }",
        )
        .replace("weigh(n) + step", "weigh(n: n, by: 1) + step");
    let layer = layer.replace(
        "around(n, by) { hits += 1; next(n, by + 1)",
        "around(by, n) { hits += 1; next(by, n)",
    );
    // 回调的形参改名，接口方法的形参换序。没有改写的旧调用由作者确认按新签名解释。
    let table = table
        .replace(
            "twice(n:i32)->i32 { Row{n:n}",
            "twice(v:i32)->i32 { Row{n:v}",
        )
        .replace(
            "scale(self, by:i32, plus:i32)",
            "scale(self, plus:i32, by:i32)",
        );
    let key = second.inspect("layer::outer").unwrap()["editableTarget"]["key"].clone();
    let third = edit(
        &second,
        &files(&meter, &layer, &table),
        json!([
            {"confirm":"table::Scale.#interface.scale","callers":["table::twice"]},
            {"retarget":"layer::more","target":"meter::weigh","key":"$entry"},
            {"retarget":"layer::outer","target":"meter::add","key":key}
        ]),
    );
    assert_eq!(
        second.impact(&third)["reintroduced"],
        json!([
            "meter::weigh",
            "table::$impl.5.scale",
            "table::Scale",
            "table::twice"
        ])
    );
    [first, second, third]
}

// 依次采用三版，每版投递一次旧消息，再读回累计值、补丁的计数和表中回调的结果。
const EXPECTED: [[i32; 4]; 3] = [
    [103, 104, 1, 1010],
    [218, 220, 2, 2011],
    [334, 336, 3, 3007],
];

fn reference(versions: &[Release; 3]) {
    let mut live = versions[0].instantiate().unwrap();
    let entry = live.register_entry("meter::add").unwrap();
    for (i, expected) in EXPECTED.iter().enumerate() {
        if i > 0 {
            let plan = live
                .prepare_project(&versions[i - 1], &versions[i], Default::default())
                .unwrap();
            live.adopt(&plan).unwrap();
        }
        assert_eq!(live.deliver(&entry, &[json!(1)]).unwrap(), expected[0]);
        assert_eq!(live.invoke("meter::read", &[]).unwrap(), expected[1]);
        assert_eq!(live.invoke("layer::count", &[]).unwrap(), expected[2]);
        assert_eq!(live.invoke("table::all", &[json!(5)]).unwrap(), expected[3]);
    }
}

fn run(root: &Path, profile: Profile, versions: &[Release; 3]) {
    let exe = Executable::load(&root.join("base"), profile).unwrap();
    let mut live = Instance::new(exe).unwrap();
    let entry = live.register_entry("meter::add").unwrap();
    for (i, expected) in EXPECTED.iter().enumerate() {
        if i > 0 {
            let plan = live
                .prepare_project(&versions[i - 1], &versions[i], Default::default())
                .unwrap();
            live.adopt(plan).unwrap();
        }
        assert_eq!(live.deliver(&entry, &[json!(1)]).unwrap(), expected[0]);
        assert_eq!(live.invoke("meter::read", &[]).unwrap(), expected[1]);
        assert_eq!(live.invoke("layer::count", &[]).unwrap(), expected[2]);
        assert_eq!(live.invoke("table::all", &[json!(5)]).unwrap(), expected[3]);
    }
    // 同一代再投递一次仍补齐实参，个数不符时不截断。
    assert_eq!(live.deliver(&entry, &[json!(0)]).unwrap(), 445);
    assert!(live.deliver(&entry, &[json!(0), json!(0)]).is_err());

    let dir = root.join(format!("{profile:?}"));
    live.executable().export(&dir.join("live")).unwrap();
    live.executable()
        .republish(&dir.join("published"), &root.join("cache"))
        .unwrap();
    let saved = dir.join("saved.json");
    live.checkpoint().unwrap().write(&saved).unwrap();
    // 不能用旧签名的注册项进入重新引入过的函数。
    let weigh = live.register_entry("meter::weigh").unwrap();
    let plan = live
        .prepare_release(versions[1].clone(), Default::default())
        .unwrap();
    live.adopt(plan).unwrap();
    assert_eq!(
        live.deliver(&weigh, &[json!(1), json!(1)]),
        Err(Error::Stale)
    );
    assert_eq!(live.deliver(&entry, &[json!(1)]).unwrap(), 560);
    drop(live);

    let exe = Rc::new(Executable::load(&dir.join("live"), profile).unwrap());
    let saved = Checkpoint::decode(&fs::read(&saved).unwrap()).unwrap();
    let mut restored = Instance::restore(exe, saved).unwrap();
    assert_eq!(
        restored
            .invoke("meter::add", &[json!(1), json!(10)])
            .unwrap(),
        561
    );
    let exe = Executable::load(&dir.join("published"), profile).unwrap();
    let mut fresh = Instance::new(exe).unwrap();
    assert_eq!(
        fresh.current_release().encode().unwrap(),
        versions[2].encode().unwrap()
    );
    assert_eq!(
        fresh.invoke("meter::add", &[json!(1), json!(10)]).unwrap(),
        116
    );
}

#[test]
fn changed_signatures_keep_state_and_registered_entries_in_both_profiles() {
    let root = std::env::temp_dir().join(format!("faux-project-signatures-{}", std::process::id()));
    let versions = versions();
    reference(&versions);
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
