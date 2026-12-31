//! 已有类型新增方法后，活动实例沿用原来的状态、补丁和已注册入口。新方法出错、
//! 候选有冲突时旧程序照常运行。重发和检查点恢复后仍可继续编辑。
use faux::SourceFile;
use faux_native::delivery::{Checkpoint, Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::{Value, json};
use std::{fs, path::Path, rc::Rc};

const METER: &str = "module meter : sim
interface Score { fn score(self)->i32 }
struct Row { n:i32=2, seen:i32=0 }
var row:Row=default
impl Score for Row { fn score(self)->i32 { self.n * 10 } }
fn step(by:i32)->i32 { row.seen += 1; row.n += by; row.score() + row.seen }
fn fresh()->i32 { Row{}.n }
fn report(item:Row)->i32 { item.n }
";
const LAYER: &str = "module layer : sim
patch raised on meter.Row.n { map(v) { v + 100 } }
patch tip on meter.step at call meter.Score.score { map(v) { v + 5 } }
";
const FIELD: &str = "meter::Row.#member.n";
const METHOD: &str = "meter::Row.n";

fn sources() -> Vec<SourceFile> {
    [("meter", METER, false), ("layer", LAYER, true)]
        .map(|(name, text, is_mod)| SourceFile {
            path: format!("{name}.fox"),
            text: text.into(),
            is_mod,
        })
        .to_vec()
}

fn derive(base: &Release, edits: &[(usize, &str, &str)], extra: Value) -> Result<Release, String> {
    let mut files = base.project_files()?;
    for (at, from, to) in edits {
        assert_eq!(files[*at].text.matches(from).count(), 1, "{from}");
        files[*at].text = files[*at].text.replace(from, to);
    }
    let next = base.with_project_files(&files, &Default::default(), &extra)?;
    let source = Release::decode_project(&next.encode_project()?)?;
    assert_eq!(source.encode()?, next.encode()?);
    Ok(source)
}

fn kept(base: &Release, next: &Release) {
    let impact = base.impact(next);
    assert_eq!(impact["reintroduced"], json!([]));
    assert_eq!(impact["removed"], json!([]));
    assert_eq!(impact["members"]["added"], json!([]));
    assert_eq!(impact["members"]["removed"], json!([]));
}

fn versions() -> [Release; 3] {
    let first = Release::compile_project(&sources()).unwrap();
    // 方法与补丁选中的字段同名，另一个模块再给同一类型加一个方法。
    let added: [(usize, &str, &str); 2] = [
        (
            0,
            "fn fresh",
            "fn Row.n(self:Row)->i32 { 1000 / self.seen }\nfn fresh",
        ),
        (
            1,
            "patch tip",
            "fn meter.Row.twice(self:meter.Row)->i32 { self.n * 2 }\nfn both()->i32 { meter.row.twice() + meter.row.n() }\npatch tip",
        ),
    ];
    let error = derive(&first, &added, json!([])).err().unwrap();
    let report: Value = serde_json::from_str(&error).unwrap();
    let candidate = &report["selectors"][0]["candidates"][0];
    assert_eq!(candidate["valid"], true, "{error}");
    let second = derive(&first, &added, json!([candidate["operation"]])).unwrap();
    assert_eq!(candidate["version"], second.version());
    let third = derive(
        &second,
        &[
            (0, "n:i32=2", "n:i32=3"),
            (0, "1000 /", "2000 /"),
            (1, "self.n * 2", "self.n * 3"),
        ],
        json!([]),
    )
    .unwrap();
    kept(&first, &second);
    kept(&second, &third);
    [first, second, third]
}

fn run(root: &Path, profile: Profile, versions: &[Release; 3]) {
    let exe = Executable::load(&root.join("base"), profile).unwrap();
    let mut live = Instance::new(exe).unwrap();
    let entry = live.register_entry("meter::report").unwrap();
    let row = [json!({"n": 7, "seen": 0})];
    // 初值 102，step 得到 103 * 10 + 5 + 1。
    assert_eq!(live.invoke("meter::step", &[json!(1)]).unwrap(), 1036);
    assert_eq!(live.deliver(&entry, &row).unwrap(), 7);
    let plan = live
        .prepare_project(&versions[0], &versions[1], Default::default())
        .unwrap();
    live.adopt(plan).unwrap();
    assert_eq!(live.deliver(&entry, &row).unwrap(), 7);
    assert_eq!(live.invoke("layer::both", &[]).unwrap(), 1206);
    // 新方法遇到除零，本次工作作废，已采用的程序和状态不受影响。
    let empty = [json!({"n": 1, "seen": 0})];
    assert!(live.invoke(METHOD, &empty).is_err());
    assert_eq!(live.invoke("meter::step", &[json!(1)]).unwrap(), 1047);
    // 会接管旧调用的方法在派生时就被拒绝，运行中的程序照旧。
    let taken = [(0, "fn fresh", "fn Row.score(self:Row)->i32 { 0 }\nfn fresh")];
    let error = derive(live.current_release(), &taken, json!([]))
        .err()
        .unwrap();
    // 补丁按接口方法选中了那处调用，先由选择器指出它不再命中。
    assert!(
        error.contains("layer.fox:5:1") && error.contains("选择器"),
        "{error}"
    );
    assert_eq!(live.current_release().version(), versions[1].version());

    let plan = live
        .prepare_project(&versions[1], &versions[2], Default::default())
        .unwrap();
    live.adopt(plan).unwrap();
    assert_eq!(live.generation(), 2);
    assert_eq!(live.invoke("layer::both", &[]).unwrap(), 104 * 3 + 1000);
    assert_eq!(live.invoke("meter::fresh", &[]).unwrap(), 103);
    // 相对基础镜像的报告按现在的地址区分字段和方法。
    let report = live.executable().report();
    let revisions = &report.revisions;
    assert!(revisions[FIELD]["before"].is_object() && revisions[FIELD]["after"].is_object());
    assert!(revisions[METHOD]["before"].is_null() && revisions[METHOD]["after"].is_object());
    for rejection in &report.rejected {
        assert_ne!(rejection.revision_source.as_deref(), Some(METHOD));
    }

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
    assert_eq!(restored.invoke("layer::both", &[]).unwrap(), 1312);
    // 重发的程序全部进入基础镜像，还可以再加方法。
    let exe = Executable::load(&dir.join("published"), profile).unwrap();
    assert!(exe.report().aot.contains(METHOD));
    assert!(exe.report().compiled.is_empty() && exe.report().bytecode.is_empty());
    let mut fresh = Instance::new(exe).unwrap();
    assert_eq!(fresh.invoke("meter::step", &[json!(1)]).unwrap(), 1046);
    let current = fresh.current_release().clone();
    let next = derive(
        &current,
        &[
            (
                0,
                "fn fresh",
                "fn Row.sum(self:Row)->i32 { self.n + self.n() }\nfn fresh",
            ),
            (1, "meter.row.twice() +", "meter.row.sum() +"),
        ],
        json!([]),
    )
    .unwrap();
    kept(&current, &next);
    let plan = fresh
        .prepare_project(&current, &next, Default::default())
        .unwrap();
    fresh.adopt(plan).unwrap();
    assert_eq!(fresh.invoke("layer::both", &[]).unwrap(), 104 + 2000 + 2000);
}

#[test]
fn added_methods_keep_state_and_patches_in_both_profiles() {
    let root = std::env::temp_dir().join(format!("faux-project-methods-{}", std::process::id()));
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
    // 参考执行给出同样的结果。
    let mut live = versions[0].instantiate().unwrap();
    assert_eq!(live.invoke("meter::step", &[json!(1)]).unwrap(), 1036);
    let plan = live
        .prepare_project(&versions[0], &versions[1], Default::default())
        .unwrap();
    live.adopt(&plan).unwrap();
    assert_eq!(live.invoke("layer::both", &[]).unwrap(), 1206);
    for profile in [Profile::Interpreter, Profile::Jit] {
        run(&root, profile, &versions);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_removed_field_is_reported_apart_from_the_method_that_shared_its_name() {
    let root = std::env::temp_dir().join(format!("faux-removed-member-{}", std::process::id()));
    let text = "module meter : sim
struct Row { n:i32=2, seen:i32=5 }
fn Row.n(self:Row)->i32 { 1 }
fn get(r:inout Row)->i32 { r.n }
fn read()->i32 { var r=Row{}; get(&r) }
";
    let base = Release::compile_project(&[SourceFile {
        path: "meter.fox".into(),
        text: text.into(),
        is_mod: false,
    }])
    .unwrap();
    let removed = [
        (0, "n:i32=2, ", ""),
        (0, "fn Row.n(self:Row)->i32 { 1 }\n", ""),
        (0, "{ r.n }", "{ r.seen }"),
    ];
    let next = derive(&base, &removed, json!([])).unwrap();
    let exe = Executable::build_program(
        base.clone(),
        Default::default(),
        &root.join("cache"),
        Profile::Interpreter,
    )
    .unwrap();
    let prepared = exe.prepare(next).unwrap();
    let report = prepared.report();
    assert!(!report.rejected.is_empty());
    let sources = report
        .rejected
        .iter()
        .filter_map(|item| item.revision_source.as_deref())
        .collect::<Vec<_>>();
    assert!(sources.contains(&FIELD), "{sources:?}");
    assert!(!sources.contains(&METHOD), "{sources:?}");
    drop(prepared);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_removed_method_is_traced_apart_from_the_field_that_takes_its_address() {
    let root = std::env::temp_dir().join(format!("faux-removed-method-{}", std::process::id()));
    let text = "module rates : sim
struct Row { n:i32=2 }
fn price(x:i32)->i32 { x*3 }
fn quote(x:i32)->i32 { price(x)+price(x+1) }
";
    let first = Release::compile_project(&[SourceFile {
        path: "rates.fox".into(),
        text: text.into(),
        is_mod: false,
    }])
    .unwrap();
    let added = [
        (0, "{ x*3 }", "{ Row.n(x)*3 }"),
        (0, "fn quote", "fn Row.n(x:i32)->i32 { x+1 }\nfn quote"),
    ];
    let base = derive(&first, &added, json!([])).unwrap();
    let exe = Executable::build_program(
        base,
        Default::default(),
        &root.join("cache"),
        Profile::Interpreter,
    )
    .unwrap();
    let prepared = exe.prepare(first).unwrap();
    let report = prepared.report();
    let gone = "rates::#method.Row.n";
    assert!(
        report.revisions[gone]["before"].is_object() && report.revisions[gone]["after"].is_null()
    );
    let of = |entry: &str| {
        let items = report.rejected.iter();
        let items = items.filter(|item| item.entry.region == entry);
        items
            .filter_map(|item| item.revision_source.clone())
            .collect::<Vec<_>>()
    };
    assert!(
        of("rates::quote").iter().any(|name| name == gone),
        "{:?}",
        report.rejected
    );
    assert_eq!(report.revision_paths[gone], [[gone]]);
    assert!(!report.revision_paths.contains_key("rates::Row.n"));
    drop(prepared);
    fs::remove_dir_all(root).unwrap();
}
