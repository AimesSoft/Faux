//! 泛型模板没有自己的存储，每个实际根分别核对声明和实参身份。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{
    evolution::{Error, Migration, Revision},
    release::Release,
};
use serde_json::json;

const STORAGE: &str = r#"module bucket : sim
interface Item {}
var table<T:Item>: Map<i32,T> = Map()
var total<T:Item>:i32=1
"#;
const ENTRY: &str = r#"module unit : sim
use bucket.*
struct Reading { n:i32 }
impl Item for Reading {}
fn seed() { table<Reading>[1]=Reading{n:7} }
fn read()->i32 { if let reading=table<Reading>[1]? { reading.n } else { 0 } }
fn charge(n:i32)->i32 { total<Reading>+=n; total<Reading> }
"#;
const STABLE: &str = r#"module fixed : sim
use bucket.*
struct Entry { n:i32 }
impl Item for Entry {}
fn add(n:i32)->i32 { total<Entry>+=n; total<Entry> }
"#;
const TABLE: &str = "bucket::table<unit.Reading>";
const TOTAL: &str = "bucket::total<unit.Reading>";
const OTHER: &str = "bucket::total<fixed.Entry>";

fn source(text: &str) -> SourceFile {
    SourceFile {
        path: format!("{}.fox", text.split_whitespace().nth(1).unwrap()),
        text: text.into(),
        is_mod: false,
    }
}

fn blocked<T>(result: Result<T, Error>, root: &str, cause: &str) {
    let error = result.err().expect("unexpectedly accepted");
    assert!(
        matches!(&error,Error::Blocked(paths) if paths.iter().any(|p|p.contains(root)&&p.contains(cause))),
        "{error:?}"
    );
}

fn reopen(release: Release) -> Release {
    Release::decode(&release.encode().unwrap()).unwrap()
}

#[test]
fn projected_state_uses_the_chosen_associated_type_and_tracks_its_origin() {
    let host = r#"module lattice : sim
interface Key { type Out }
struct Slot {}
var table<T:Key>:Map<i32,T.Out> = Map()
var total<T:Key>:i32=1
"#;
    let binding = r#"module mapping : sim
use lattice.*
struct Reading { n:i32 }
impl Key for Slot { type Out=Reading }
fn seed() { table<Slot>[1]=Reading{n:4} }
fn get()->i32 { if let item=table<Slot>[1]? { item.n } else { 0 } }
fn charge(n:i32)->i32 { total<Slot>+=n; total<Slot> }
"#;
    let base = reopen(Release::compile(&[source(host), source(binding)]).unwrap());
    let change = base
        .change(&json!([{"remove":"mapping"},{"add":binding.replace("n:4","n:9")}]))
        .unwrap();
    let next = reopen(base.derive(&change).unwrap());
    let table = "lattice::table<lattice.Slot>";
    let counter = "lattice::total<lattice.Slot>";
    let reset = Migration::default().initialize(table);
    let candidate = Revision::from_release(&next).unwrap();
    let mut reference = base.instantiate().unwrap();
    reference.invoke("mapping::seed", &[]).unwrap();
    assert_eq!(reference.invoke("mapping::charge", &[json!(8)]).unwrap(), 9);
    blocked(
        reference.prepare_change(&base, &change, &candidate, Migration::default()),
        table,
        "mapping::Reading",
    );
    assert_eq!(reference.invoke("mapping::get", &[]).unwrap(), 4);
    let plan = reference
        .prepare_change(&base, &change, &candidate, reset.clone())
        .unwrap();
    reference.adopt(&plan).unwrap();
    assert_eq!(reference.invoke("mapping::get", &[]).unwrap(), 0);
    assert_eq!(reference.value(counter), Some(json!(9)));
    let dir = std::env::temp_dir().join(format!("faux-assoc-state-{}", std::process::id()));
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &dir, profile).unwrap();
        let mut live = Instance::new(exe).unwrap();
        live.invoke("mapping::seed", &[]).unwrap();
        assert_eq!(live.invoke("mapping::charge", &[json!(8)]).unwrap(), 9);
        let before = live.handle(table, &[]).unwrap();
        let stable = live.handle(counter, &[]).unwrap();
        blocked(
            live.prepare_async(next.clone(), Migration::default()),
            table,
            "mapping::Reading",
        );
        assert_eq!(live.generation(), 0);
        assert_eq!(live.invoke("mapping::get", &[]).unwrap(), 4);
        live.adopt(live.prepare(next.clone(), reset.clone()).unwrap())
            .unwrap();
        assert_eq!(live.resolve(&before), Err(Error::Stale));
        assert_eq!(live.resolve(&stable).unwrap(), 9);
        assert_eq!(live.invoke("mapping::get", &[]).unwrap(), 0);
        live.invoke("mapping::seed", &[]).unwrap();
        assert_eq!(live.invoke("mapping::get", &[]).unwrap(), 9);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_exact_rule_reselects_the_state_type_and_invalidates_its_generic_users() {
    let host = r#"module labels : sim
interface Key { type Out }
impl<T> Key for T as General { type Out=i32 }
struct Slot {}
var table<T:Key>:Map<i32,T.Out> = Map()
fn size<T:Key>(s:T)->i32 { table<T>.len() }
fn sample()->i32 { size(Slot{}) }
"#;
    let addon = r#"module exact : sim
use labels.*
impl Key for Slot as Local { type Out=bool }
fn seed() { table<Slot>[0]=true }
"#;
    let root = "labels::table<labels.Slot>";
    let base = reopen(Release::compile(&faux::library::complete(vec![source(host)])).unwrap());
    let changed = reopen(base.edit(&json!([{"add":addon}])).unwrap());
    for (before, after, choice, generic) in [
        (&base, &changed, "exact::Local", false),
        (&changed, &base, "labels::General", true),
    ] {
        let table = after.inspect("labels::table").unwrap();
        let selected = &table["stateRoots"][0];
        assert_eq!(selected["name"], root);
        assert_eq!(selected["projections"][0]["requiresNoExact"], generic);
        assert_eq!(selected["projections"][0]["item"], "Out");
        for name in [choice, "labels::Key", "labels::Slot"] {
            assert_eq!(after.inspect(name).unwrap()["stateRoots"][0], *selected);
        }
        let affected = before.impact(after)["affected"].as_array().unwrap().clone();
        for name in ["labels::table", "labels::size", "labels::sample"] {
            assert!(affected.contains(&json!(name)), "{name} in {affected:?}");
        }
        let trace = before.revision_diff(after).unwrap().paths("labels::sample");
        assert!(
            trace.contains(&vec![
                "labels::sample".to_owned(),
                "labels::size".to_owned(),
                "labels::table".to_owned(),
                "exact::Local".to_owned(),
            ]),
            "{trace:?}"
        );
    }
    let dir = std::env::temp_dir().join(format!("faux-assoc-change-{}", std::process::id()));
    let fresh =
        Executable::build_program(changed.clone(), Default::default(), &dir, Profile::Jit).unwrap();
    let mut oracle = Instance::new(fresh).unwrap();
    oracle.invoke("exact::seed", &[]).unwrap();
    assert_eq!(oracle.invoke("labels::sample", &[]).unwrap(), 1);
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &dir, profile).unwrap();
        let mut live = Instance::new(exe).unwrap();
        assert_eq!(live.invoke("labels::sample", &[]).unwrap(), 0);
        let plan = live.prepare(changed.clone(), Migration::default()).unwrap();
        blocked(live.adopt(plan), root, "map<bool>");
        assert_eq!(live.generation(), 0);
        let reset = Migration::default().initialize(root);
        live.adopt(live.prepare(changed.clone(), reset.clone()).unwrap())
            .unwrap();
        let report = live.executable().report();
        let path = &report.revision_paths["labels::size"];
        assert_eq!(path[0], ["labels::size", "labels::table", "exact::Local"]);
        let frames = live.executable().frames("labels::sample").unwrap();
        let trace = &frames["invalidation"]["paths"]["labels::size"][0];
        assert_eq!(trace["revision"], "exact::Local");
        assert_eq!(trace["links"][2]["sites"][0]["kind"], "stateType");
        assert_eq!(trace["links"][2]["sites"][0]["key"], root);
        live.invoke("exact::seed", &[]).unwrap();
        assert_eq!(live.invoke("labels::sample", &[]).unwrap(), 1);
        assert_eq!(live.snapshot().resources, oracle.snapshot().resources);
        let plan = live.prepare(base.clone(), Migration::default()).unwrap();
        blocked(live.adopt(plan), root, "map<i32>");
        live.adopt(live.prepare(base.clone(), reset).unwrap())
            .unwrap();
        assert_eq!(live.invoke("labels::sample", &[]).unwrap(), 0);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn replacing_an_argument_requires_a_mapping_only_for_its_concrete_roots() {
    let base = reopen(Release::compile(&[source(STORAGE), source(ENTRY), source(STABLE)]).unwrap());
    let change = base
        .change(&json!([
            {"remove":"unit"},
            {"add":ENTRY.replace("n:7","n:9")}
        ]))
        .unwrap();
    let next = reopen(base.derive(&change).unwrap());
    assert_ne!(
        base.inspect("unit::Reading").unwrap()["origin"],
        next.inspect("unit::Reading").unwrap()["origin"]
    );
    let table_only = Migration::default().initialize(TABLE);
    let reset = table_only.clone().initialize(TOTAL);
    let candidate = Revision::from_release(&next).unwrap();
    let mut reference = base.instantiate().unwrap();
    reference.invoke("unit::seed", &[]).unwrap();
    assert_eq!(reference.invoke("unit::charge", &[json!(6)]).unwrap(), 7);
    assert_eq!(reference.invoke("fixed::add", &[json!(12)]).unwrap(), 13);
    let first = reference.handle(TABLE, &[]).unwrap();
    let second = reference.handle(TOTAL, &[]).unwrap();
    let stable = reference.handle(OTHER, &[]).unwrap();
    blocked(
        reference.prepare_change(&base, &change, &candidate, Migration::default()),
        TABLE,
        "unit::Reading",
    );
    // total 的布局始终是 i32。只对表做出明确处置仍不能把累计和交给同名的新类型。
    blocked(
        reference.prepare_change(&base, &change, &candidate, table_only.clone()),
        TOTAL,
        "unit::Reading",
    );
    assert_eq!(reference.generation(), 0);
    assert_eq!(reference.invoke("unit::read", &[]).unwrap(), 7);
    assert_eq!(reference.resolve(&second).unwrap(), 7);
    let valid = reference
        .prepare_change(&base, &change, &candidate, reset.clone())
        .unwrap();
    reference.adopt(&valid).unwrap();
    assert_eq!(reference.invoke("unit::read", &[]).unwrap(), 0);
    assert_eq!(reference.invoke("unit::charge", &[json!(0)]).unwrap(), 1);
    assert_eq!(reference.resolve(&first), Err(Error::Stale));
    assert_eq!(reference.resolve(&second), Err(Error::Stale));
    assert_eq!(reference.resolve(&stable).unwrap(), 13);

    let dir = std::env::temp_dir().join(format!("faux-generic-state-{}", std::process::id()));
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &dir, profile).unwrap();
        let mut live = Instance::new(exe).unwrap();
        live.invoke("unit::seed", &[]).unwrap();
        live.invoke("unit::charge", &[json!(6)]).unwrap();
        live.invoke("fixed::add", &[json!(12)]).unwrap();
        let first = live.handle(TABLE, &[]).unwrap();
        let second = live.handle(TOTAL, &[]).unwrap();
        let stable = live.handle(OTHER, &[]).unwrap();
        blocked(
            live.prepare(next.clone(), Migration::default()),
            TABLE,
            "unit::Reading",
        );
        blocked(
            live.prepare_async(next.clone(), table_only.clone()),
            TOTAL,
            "unit::Reading",
        );
        assert_eq!(live.generation(), 0);
        assert_eq!(live.invoke("unit::read", &[]).unwrap(), 7);
        assert_eq!(live.resolve(&second).unwrap(), 7);
        let plan = live
            .prepare_async(next.clone(), reset.clone())
            .unwrap()
            .finish()
            .unwrap();
        live.adopt(plan).unwrap();
        assert_eq!(live.invoke("unit::read", &[]).unwrap(), 0);
        assert_eq!(live.invoke("unit::charge", &[json!(0)]).unwrap(), 1);
        assert_eq!(live.resolve(&first), Err(Error::Stale));
        assert_eq!(live.resolve(&second), Err(Error::Stale));
        assert_eq!(live.resolve(&stable).unwrap(), 13);
        live.invoke("unit::seed", &[]).unwrap();
        assert_eq!(live.invoke("unit::read", &[]).unwrap(), 9);
        // 仅修订函数时身份稳定，同一模板的两个具体根和原句柄都保留。
        let keep = live.handle(TABLE, &[]).unwrap();
        let revised = next.edit(&json!([{"revise":"unit::read","body":"{ if let reading=table<Reading>[1]? { reading.n+1 } else { 0 } }"}])).unwrap();
        live.adopt(live.prepare(revised, Migration::default()).unwrap())
            .unwrap();
        assert_eq!(live.invoke("unit::read", &[]).unwrap(), 10);
        assert_eq!(live.resolve(&stable).unwrap(), 13);
        assert_eq!(live.resolve(&keep).unwrap(), json!({"1":{"n":9}}));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_reintroduced_template_blocks_concrete_roots_but_has_no_state_itself() {
    let source_a = "module bucket : sim\nvar count<T>:i32=1";
    let source_b = &source_a.replace("=1", "=3");
    let user = "module user : sim\nuse bucket.*\nfn read()->i32 { count<i32> }";
    let migration = Migration::default();
    let program = |storage: &str| Release::compile(&[source(storage), source(user)]).unwrap();
    let (before, after) = (program(source_a), program(source_b));
    blocked(
        migration.validate_origins(&before, &after),
        "bucket::count<i32>",
        "bucket::count",
    );
    Migration::default()
        .initialize("bucket::count<i32>")
        .validate_origins(&before, &after)
        .unwrap();
    let unused = |storage: &str| Release::compile(&[source(storage)]).unwrap();
    migration
        .validate_origins(&unused(source_a), &unused(source_b))
        .unwrap();
}

#[test]
fn specialized_roots_reopen_with_their_fully_qualified_type_arguments() {
    let base = reopen(Release::compile(&[source(STORAGE), source(ENTRY), source(STABLE)]).unwrap());
    let next = reopen(base.edit(&json!([
        {"revise":"unit::read","body":"{ if let reading=table<Reading>[1]? { reading.n+1 } else { 0 } }"}
    ])).unwrap());
    let dir = std::env::temp_dir().join(format!("faux-generic-restore-{}", std::process::id()));
    for (profile, reload) in [
        (Profile::Interpreter, Profile::Jit),
        (Profile::Jit, Profile::Interpreter),
    ] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &dir, profile).unwrap();
        let mut live = Instance::new(exe).unwrap();
        live.invoke("unit::seed", &[]).unwrap();
        assert_eq!(live.invoke("unit::charge", &[json!(6)]).unwrap(), 7);
        assert_eq!(live.invoke("fixed::add", &[json!(12)]).unwrap(), 13);
        live.adopt(live.prepare(next.clone(), Migration::default()).unwrap())
            .unwrap();
        let saved = live.checkpoint().unwrap().encode().unwrap();
        let state: serde_json::Value = serde_json::from_str(&saved).unwrap();
        let names: Vec<_> = state["world"]["resources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|root| root["name"].as_str().unwrap())
            .collect();
        for name in [
            "bucket.table<unit.Reading>",
            "bucket.total<unit.Reading>",
            "bucket.total<fixed.Entry>",
        ] {
            assert!(names.contains(&name), "{names:?}");
        }
        let app = dir.join(format!("{profile:?}"));
        let resources = live.snapshot().resources;
        live.executable().export(&app).unwrap();
        drop(live);
        let exe = Executable::load(&app, reload).unwrap();
        assert_eq!(exe.release().version(), next.version());
        let mut restored = Instance::restore(
            std::rc::Rc::new(exe),
            faux_native::delivery::Checkpoint::decode(saved.as_bytes()).unwrap(),
        )
        .unwrap();
        assert_eq!(restored.snapshot().resources, resources);
        assert_eq!(restored.generation(), 1);
        assert_eq!(restored.invoke("unit::read", &[]).unwrap(), 8);
        assert_eq!(restored.invoke("unit::charge", &[json!(1)]).unwrap(), 8);
        assert_eq!(restored.invoke("fixed::add", &[json!(2)]).unwrap(), 15);
        restored
            .adopt(
                restored
                    .prepare(base.clone(), Migration::default())
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(restored.invoke("unit::read", &[]).unwrap(), 7);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn typed_jobs_finish_on_their_original_body_before_adoption() {
    let program = r#"module jobs : sim
struct Request {}
var count<T>: i32 = 0
task process<T>(tag:T,n:i32) { count<T> += n; yield; count<T> += n }
action charge<T>(tag:T,n:i32) { count<T> += n }
fn enqueue<U>(tag:U,n:i32) { start process(tag,n); schedule(charge(tag,n), frames:2) }
fn queue() { enqueue(Request {},3); enqueue(true,5) }
"#;
    let base = reopen(Release::compile(&[source(program)]).unwrap());
    let next = reopen(
        base.edit(&json!([
            {"revise":"jobs::charge","body":"{ count<T> += 10*n }"}
        ]))
        .unwrap(),
    );
    let dir = std::env::temp_dir().join(format!("faux-generic-work-{}", std::process::id()));
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &dir, profile).unwrap();
        let mut live = Instance::new(exe).unwrap();
        live.invoke("jobs::queue", &[]).unwrap();
        let plan = live.prepare(next.clone(), Migration::default()).unwrap();
        for factor in [1, 2, 3] {
            assert!(matches!(live.adopt(&plan), Err(Error::Blocked(_))));
            live.drain_once().unwrap();
            let resources = live.snapshot().resources;
            assert_eq!(resources["jobs::count<jobs.Request>"], 3 * factor);
            assert_eq!(resources["jobs::count<bool>"], 5 * factor);
        }
        live.adopt(plan).unwrap();
        live.invoke("jobs::queue", &[]).unwrap();
        for _ in 0..3 {
            live.drain_once().unwrap();
        }
        let resources = live.snapshot().resources;
        assert_eq!(resources["jobs::count<jobs.Request>"], 45);
        assert_eq!(resources["jobs::count<bool>"], 75);
        assert!(live.blockers().is_empty());
    }
    std::fs::remove_dir_all(dir).unwrap();
}
