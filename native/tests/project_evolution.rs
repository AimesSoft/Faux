//! 同一份工程依次演化八代：追加类型和方法、增删字段、改签名、改名、删除、同名重写。参考执行、
//! 原生加解释器和原生加 JIT 三条路径从第一代的活动实例一路采用，每一代的结果、状态、补丁和无关
//! 模块都相同。检查点由写下它的那一代恢复，被拒绝的变更不影响当前程序。
use faux::SourceFile;
use faux_native::delivery::{Checkpoint, Executable, Instance, Profile};
use faux_pipeline::{
    evolution::{Error, Migration},
    release::Release,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path, rc::Rc};

const STORE: &str = "module store : sim
struct Item { qty:i32=2, old:i32=5 }
var item:Item = default
var log:i32 = 0
fn spare(n:i32)->i32 { n + 1 }
fn fee(n:i32)->i32 { n * 2 }
fn Item.worth(self:Item)->i32 { self.qty * 10 }
fn sell(n:i32)->i32 { item.qty += n; log += #pay fee(n); item.worth() + log }
fn read()->i32 { log }
task slow() { yield; log += 1000 }
";
const LAYER: &str = "module layer : sim
var hits:i32 = 0
patch extra on store.fee { map(v) { v + 1 } }
patch watch on store.sell at #pay { around(n) { hits += 1; next(n) } }
fn count()->i32 { hits }
";
// 与上面两个模块无关，始终没有改动。
const CLOCK: &str = "module clock : sim
struct Tick { n:i32=1 }
var tick:Tick = default
fn step(n:i32)->i32 { let f = fn(x:i32) { x * 3 }; tick.n += f(n); tick.n }
patch late on clock.step { map(v) { v + 7 } }
";

fn sources() -> Vec<SourceFile> {
    let files = [("store", STORE), ("layer", LAYER), ("clock", CLOCK)];
    let files = files.into_iter().enumerate();
    files
        .map(|(at, (name, text))| SourceFile {
            path: format!("{name}.fox"),
            text: text.into(),
            is_mod: at > 0,
        })
        .collect()
}

fn edited(base: &Release, edits: &[(usize, &str, &str)]) -> Vec<SourceFile> {
    let mut files = base.project_files().unwrap();
    for (at, from, to) in edits {
        assert_eq!(files[*at].text.matches(from).count(), 1, "{from}");
        files[*at].text = files[*at].text.replace(from, to);
    }
    files
}

fn origins(release: &Release, module: &str) -> BTreeMap<String, Value> {
    let info = release.project_info().unwrap();
    let files = info["files"].as_array().unwrap().iter();
    let items = files.flat_map(|file| file["definitions"].as_object().unwrap());
    let items = items.filter(|(name, _)| name.starts_with(&format!("{module}::")));
    items
        .map(|(name, item)| (name.clone(), item["origin"].clone()))
        .collect()
}

/// 派生、从归档重开，并核对工程谱系。无关模块的来源逐项不变。
fn derive(base: &Release, edits: &[(usize, &str, &str)], extra: Value) -> Release {
    let next = base.with_project_files(&edited(base, edits), &Default::default(), &extra);
    let next = next.unwrap_or_else(|why| panic!("{why}"));
    next.check_project_base(base).unwrap();
    let source = Release::decode_project(&next.encode_project().unwrap()).unwrap();
    assert_eq!(source.encode().unwrap(), next.encode().unwrap());
    assert_eq!(origins(&source, "clock"), origins(base, "clock"));
    source
}

fn versions() -> Vec<Release> {
    let mut all = vec![Release::compile_project(&sources()).unwrap()];
    let mut add = |edits: &[(usize, &str, &str)], extra: Value| {
        let next = derive(all.last().unwrap(), edits, extra);
        all.push(next);
    };
    // 1：追加类型、方法和使用它们的函数体。
    add(
        &[
            (
                0,
                "fn read",
                "struct Bonus { rate:i32=3 }\nfn Bonus.of(self:Bonus,n:i32)->i32 { self.rate * n }\nfn read",
            ),
            (
                0,
                "item.worth() + log",
                "item.worth() + log + Bonus{}.of(n)",
            ),
        ],
        json!([]),
    );
    // 2：给原有类型和追加的类型加字段，改名并撤下字段。
    add(
        &[
            (
                0,
                "{ qty:i32=2, old:i32=5 }",
                "{ tag:i32=4, amount was qty:i32=2 }",
            ),
            (0, "self.qty * 10", "self.amount * 10 + self.tag"),
            (0, "item.qty += n", "item.amount += n"),
            (0, "{ rate:i32=3 }", "{ rate:i32=3, base:i32=100 }"),
            (0, "self.rate * n", "self.rate * n + self.base"),
        ],
        json!([]),
    );
    // 3：末尾加有默认值的形参，旧调用和补丁沿用。
    add(
        &[
            (
                0,
                "fn fee(n:i32)->i32 { n * 2 }",
                "fn fee(n:i32,by:i32=2)->i32 { n * by }",
            ),
            (
                1,
                "around(n) { hits += 1; next(n) }",
                "around(n,by) { hits += 1; next(n,by) }",
            ),
        ],
        json!([]),
    );
    // 4：函数和方法改名，引用、补丁目标一起换写法。
    add(
        &[
            (0, "fn fee(", "was fee fn charge("),
            (0, "#pay fee(n)", "#pay charge(n)"),
            (0, "fn Item.worth", "was Item.worth fn Item.value"),
            (0, "item.worth()", "item.value()"),
            (1, "on store.fee", "on store.charge"),
        ],
        json!([]),
    );
    // 5：删去没有使用的函数。
    add(&[(0, "fn spare(n:i32)->i32 { n + 1 }\n", "")], json!([]));
    // 6：改名后的函数再改签名，两条补丁由作者确认。
    add(
        &[
            (
                0,
                "charge(n:i32,by:i32=2)->i32 { n * by }",
                "charge(by:i32,n:i32)->i32 { n * by }",
            ),
            (0, "charge(n);", "charge(n:n,by:2);"),
            (
                1,
                "around(n,by) { hits += 1; next(n,by) }",
                "around(by,n) { hits += 1; next(by,n) }",
            ),
        ],
        json!([
            {"retarget":"layer::extra","target":"store::charge","key":"$entry"},
            {"retarget":"layer::watch","target":"store::sell","key":"pay"}
        ]),
    );
    // 7：以原来的名字重写函数，与第一代的那个声明无关。
    add(
        &[(0, "fn read", "fn spare(n:i32)->i32 { n + 100 }\nfn read")],
        json!([]),
    );
    // charge 用过的名字在它还在时不能给别的声明。
    let last = all.last().unwrap();
    let files = edited(last, &[(0, "fn read", "fn fee(n:i32)->i32 { n }\nfn read")]);
    let error = last
        .with_project_files(&files, &Default::default(), &json!([]))
        .err()
        .unwrap();
    assert!(
        error.contains("store::fee") && error.contains("用过的名字"),
        "{error}"
    );
    all
}

// 第 2 代撤下的 old 由采用者确认丢弃。
fn migration(at: usize) -> Migration {
    match at {
        2 => Migration::default().discard_field("store::Item", "old"),
        _ => Migration::default(),
    }
}

/// 每一代依次调用 sell(1)、read、count 和 step(1) 的结果。fee(1) 加补丁每次给 log 加 3。
fn expected(at: usize) -> [i32; 4] {
    let turn = at as i32 + 1;
    let (amount, log) = (2 + turn, 3 * turn);
    let worth = amount * 10 + if at >= 2 { 4 } else { 0 };
    let bonus = match at {
        0 => 0,
        1 => 3,
        _ => 103,
    };
    [worth + log + bonus, log, turn, 1 + 3 * turn + 7]
}

const CALLS: [&str; 4] = ["store::sell", "store::read", "layer::count", "clock::step"];

fn args(call: &str) -> Vec<Value> {
    match call {
        "store::sell" | "clock::step" => vec![json!(1)],
        _ => vec![],
    }
}

// 各代都要拒绝的变更：仍在使用的函数、找不到来源的改名、没有确认的签名，以及类型错误。
fn rejected(release: &Release) -> Vec<String> {
    let fee = match release.syntax()[0]
        .1
        .decls
        .iter()
        .any(|decl| json!(decl).to_string().contains("\"charge\""))
    {
        true => "charge",
        false => "fee",
    };
    let text = &release.project_files().unwrap()[0].text;
    let line = |prefix: &str| {
        let mut lines = text.split_inclusive('\n');
        lines.find(|line| line.contains(prefix)).unwrap().to_owned()
    };
    let fee = line(&format!("fn {fee}("));
    let drafts = [
        text.replace(&fee, ""),
        text.replace("fn read(", "was missing fn read_all("),
        text.replace(&fee, "fn wrong(n:i64)->i64 { n }\n"),
        text.replace("fn read()->i32 { log }", "fn read()->i32 { true }"),
    ];
    let errors = drafts.into_iter().map(|draft| {
        let mut files = release.project_files().unwrap();
        files[0].text = draft;
        let result = release.with_project_files(&files, &Default::default(), &json!([]));
        result.err().expect("应当拒绝")
    });
    errors.collect()
}

fn reference(versions: &[Release]) {
    let mut live = versions[0].instantiate().unwrap();
    for (at, release) in versions.iter().enumerate() {
        if at > 0 {
            let plan = live.prepare_project(&versions[at - 1], release, migration(at));
            live.adopt(&plan.unwrap()).unwrap();
        }
        for (call, value) in CALLS.iter().zip(expected(at)) {
            assert_eq!(
                live.invoke(call, &args(call)).unwrap(),
                value,
                "{at} {call}"
            );
        }
        let before = (
            live.json_snapshot().unwrap(),
            release.encode_project().unwrap(),
        );
        assert_eq!(rejected(release).len(), 4);
        assert_eq!(live.json_snapshot().unwrap(), before.0);
        assert_eq!(release.encode_project().unwrap(), before.1);
    }
}

fn run(root: &Path, profile: Profile, versions: &[Release]) {
    let exe = Rc::new(Executable::load(&root.join("base"), profile).unwrap());
    let mut live = Instance::shared(exe.clone()).unwrap();
    let mut entries = vec![];
    for name in ["store::spare", "store::fee", "store::read", "clock::step"] {
        entries.push((name, live.register_entry(name).unwrap()));
    }
    let dir = root.join(format!("{profile:?}"));
    fs::create_dir_all(&dir).unwrap();
    let first = dir.join("first.checkpoint");
    live.checkpoint().unwrap().write(&first).unwrap();
    for (at, release) in versions.iter().enumerate() {
        if at > 0 {
            let old = &versions[at - 1];
            // 第 2 代没有写明 old 的去处时不能采用，实例仍按原来的版本运行。
            if at == 2 {
                let before = live.snapshot().resources;
                let plan = live.prepare_project(old, release, Migration::default());
                let plan = plan.and_then(|plan| live.adopt(plan));
                assert!(matches!(plan, Err(Error::Blocked(_))));
                assert_eq!(live.snapshot().resources, before);
                assert_eq!(live.current_release().version(), old.version());
            }
            // 在途任务结束之前不能换版。
            if at == 5 {
                live.work("store::slow", &[]).unwrap();
                let plan = live.prepare_project(old, release, migration(at)).unwrap();
                assert!(matches!(live.adopt(&plan), Err(Error::Blocked(_))));
                assert_eq!(live.current_release().version(), old.version());
                live.drain_once().unwrap();
                live.drain_once().unwrap();
                assert_eq!(
                    live.invoke("store::read", &[]).unwrap(),
                    1000 + 3 * at as i32
                );
            }
            let plan = live.prepare_project(old, release, migration(at)).unwrap();
            live.adopt(plan).unwrap();
        }
        // 完成的任务给 log 加过 1000。
        let waited = if at >= 5 { 1000 } else { 0 };
        for (call, value) in CALLS.iter().zip(expected(at)) {
            let value = value
                + if call.starts_with("store::") {
                    waited
                } else {
                    0
                };
            assert_eq!(
                live.invoke(call, &args(call)).unwrap(),
                value,
                "{profile:?} {at} {call}"
            );
        }
        for (name, entry) in &entries {
            let args = if *name == "store::read" {
                vec![]
            } else {
                vec![json!(0)]
            };
            let delivered = live.deliver(entry, &args).is_ok();
            // spare 在第 5 代删去，第 7 代的同名函数是另一个声明。fee 在第 4 代改名，旧名字的登记
            // 随之失效。
            let valid = match *name {
                "store::spare" => at < 5,
                "store::fee" => at < 4,
                _ => true,
            };
            assert_eq!(delivered, valid, "{profile:?} {at} {name}");
        }
    }
    // 投递 step(0) 每代加 0，count 与 fee 的投递无关。
    assert_eq!(live.invoke("store::spare", &[json!(1)]).unwrap(), 101);
    assert!(live.invoke("store::fee", &[json!(1)]).is_err());
    assert_eq!(
        live.snapshot().resources["store::item"],
        json!({"tag":4,"amount":10})
    );

    // 现在的程序可以导出、重新发布并从检查点恢复，恢复后从随附的工程继续编辑。
    live.executable().export(&dir.join("live")).unwrap();
    let republished = live
        .executable()
        .republish(&dir.join("published"), &root.join("cache"));
    republished.unwrap();
    let saved = live.checkpoint().unwrap().encode().unwrap();
    let state = live.snapshot().resources;
    for name in ["live", "published"] {
        let exe = Rc::new(Executable::load(&dir.join(name), profile).unwrap());
        let mut restored =
            Instance::restore(exe, Checkpoint::decode(saved.as_bytes()).unwrap()).unwrap();
        assert_eq!(restored.snapshot().resources, state);
        let current = restored.current_release().clone();
        assert_eq!(
            current.encode_project().unwrap(),
            versions.last().unwrap().encode_project().unwrap()
        );
        let edits = [(
            0,
            "fn read()->i32 { log }",
            "was read fn total()->i32 { log - 1000 }",
        )];
        let next = derive(&current, &edits, json!([]));
        let plan = restored
            .prepare_project(&current, &next, Default::default())
            .unwrap();
        restored.adopt(plan).unwrap();
        assert_eq!(restored.invoke("store::total", &[]).unwrap(), 24);
        assert!(restored.invoke("store::read", &[]).is_err());
    }
    // 第一代的检查点由第一代恢复，再逐代采用，也得到同样的程序。
    let mut early =
        Instance::restore(exe, Checkpoint::decode(&fs::read(&first).unwrap()).unwrap()).unwrap();
    for (at, pair) in versions.windows(2).enumerate() {
        let plan = early
            .prepare_project(&pair[0], &pair[1], migration(at + 1))
            .unwrap();
        early.adopt(plan).unwrap();
    }
    assert_eq!(
        early.invoke("store::sell", &[json!(1)]).unwrap(),
        3 * 10 + 4 + 3 + 103
    );
}

#[test]
fn eight_generations_agree_in_the_reference_and_both_delivery_profiles() {
    let root = std::env::temp_dir().join(format!("faux-project-evolution-{}", std::process::id()));
    let versions = versions();
    assert_eq!(versions.len(), 8);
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
