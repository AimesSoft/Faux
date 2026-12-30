#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::SourceFile;
use faux_exec::model::Projection;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{
    evolution::{Error, Hold, Migration},
    release::Release,
};
use serde_json::json;

fn profiles(name: &str, base: &str, edit: &str, run: impl Fn(&mut Instance, &Release, &Release)) {
    run_profiles(name, vec![], base, edit, run)
}

fn run_profiles(
    name: &str,
    mut source: Vec<SourceFile>,
    base: &str,
    edit: &str,
    run: impl Fn(&mut Instance, &Release, &Release),
) {
    source.push(SourceFile {
        path: "base.fox".into(),
        text: base.into(),
        is_mod: false,
    });
    let base = Release::compile(&faux::library::complete(source)).unwrap();
    let next = base.edit(&json!([{"add":edit}])).unwrap();
    let dir = std::env::temp_dir().join(format!("faux-data-{name}-{}", std::process::id()));
    for mode in [Profile::Interpreter, Profile::Jit] {
        let exe = Executable::build(
            base.clone(),
            serde_json::from_value(json!({"frames":0})).unwrap(),
            &dir,
            mode,
        )
        .unwrap();
        let mut instance = Instance::new(exe).unwrap();
        run(&mut instance, &base, &next);
    }
    std::fs::remove_dir_all(dir).unwrap();
}
fn field(name: &str) -> Projection {
    Projection::Field(name.into())
}

#[test]
fn nested_handles_follow_shared_growth_and_never_revive_after_deletion() {
    profiles(
        "growth",
        r#"
module storage : sim
struct Point { value:i32 = 7 }
struct Batch { live:Point, history:[Point] = [], entries: OrderedMap<i32,i32> }
var data:Batch = Batch { live:Point { value:7 }, history:[], entries:OrderedMap() }
fn append() { data.live.value += 1; data.history.push(data.live); data.entries[1]=3 }
fn reset() { data.history.clear(); data.entries.remove(1); append() }
"#,
        r#"
module quality : sim
use storage.*
extend Point { confidence:i32 = 9 }
fn rate() { data.live.confidence += 1 }
"#,
        |i, base, next| {
            let root = "storage::data";
            let other = Instance::shared(i.executable().clone()).unwrap();
            let a = i.handle(root, &[field("live")]).unwrap();
            let b = i.handle(root, &[field("live")]).unwrap();
            assert_eq!(other.resolve(&a), Err(Error::Invalid));
            let plan = i.prepare(next.clone(), Migration::default()).unwrap();
            i.invoke("storage::append", &[]).unwrap();
            let first = i
                .handle(
                    root,
                    &[field("history"), Projection::Index(0), field("value")],
                )
                .unwrap();
            let entry = i
                .handle(root, &[field("entries"), Projection::Key("1".into())])
                .unwrap();
            let borrow = i.hold(Hold::Borrow, "device → storage::data.live");
            assert!(
                matches!(i.adopt(&plan),Err(Error::Blocked(paths)) if paths[0].contains("data.live"))
            );
            drop(borrow);
            i.adopt(&plan).unwrap();
            assert_eq!(i.resolve(&first).unwrap(), 8);
            assert_eq!(i.resolve(&entry).unwrap(), 3);
            i.invoke("quality::rate", &[]).unwrap();
            let score = i
                .handle(root, &[field("live"), field("confidence")])
                .unwrap();
            i.invoke("storage::append", &[]).unwrap();
            assert_eq!(i.resolve(&a).unwrap(), json!({"value":9,"confidence":10}));
            assert_eq!(i.resolve(&b), i.resolve(&a));
            assert_eq!(
                i.snapshot().resources[root]["history"],
                json!([{"value":8,"confidence":9},{"value":9,"confidence":10}])
            );
            let blocked = i.prepare(base.clone(), Migration::default()).unwrap();
            assert!(
                matches!(i.adopt(blocked),Err(Error::Blocked(paths)) if paths[0].contains("confidence"))
            );
            assert_eq!(i.resolve(&score).unwrap(), 10);
            i.invoke("storage::reset", &[]).unwrap();
            assert_eq!(i.resolve(&first), Err(Error::Stale));
            assert_eq!(i.resolve(&entry), Err(Error::Stale));
            let discard = Migration::default().discard_field("storage::Point", "confidence");
            i.adopt(i.prepare(base.clone(), discard).unwrap()).unwrap();
            assert_eq!(i.resolve(&score), Err(Error::Stale));
            i.adopt(i.prepare(next.clone(), Migration::default()).unwrap())
                .unwrap();
            assert_eq!(i.resolve(&b).unwrap(), json!({"value":10,"confidence":9}));
            for dead in [score, entry, first] {
                assert_eq!(i.resolve(&dead), Err(Error::Stale));
            }
        },
    );
}

#[test]
fn component_aliases_preserve_birth_and_installation_until_replaced() {
    run_profiles(
        "entities",
        vec![support::runner()],
        r#"
module links : sim
use std.game.*
struct Reading { value:i32 }
impl Component for Reading {}
struct Names { left:Entity, right:Entity }
var names:Names=default
fn build() { names.left=spawn(Reading { value:3 }); names.right=names.left }
fn replace() { names.left.remove::<Reading>(); names.left.add(Reading { value:4 }) }
"#,
        r#"
module edit : sim
use links.*
use std.game.*
extend Reading { confidence:i32=9 }
fn update() { for (id, r) in query1::<&Reading>() { if id==names.right {r.value+=10; r.confidence+=1} } }
"#,
        |i, _, next| {
            i.invoke("links::build", &[]).unwrap();
            let id = i.snapshot().resources["links::names"]["left"]
                .as_u64()
                .unwrap();
            let left = i.component_handle(id, "links::Reading", &[]).unwrap();
            let right = i
                .component_handle(id, "links::Reading", &[field("value")])
                .unwrap();
            i.adopt(i.prepare(next.clone(), Migration::default()).unwrap())
                .unwrap();
            i.invoke("edit::update", &[]).unwrap();
            assert_eq!(
                i.resolve(&left).unwrap(),
                json!({"value":13,"confidence":10})
            );
            assert_eq!(i.resolve(&right).unwrap(), 13);
            assert_eq!(i.snapshot().entities.len(), 1);
            let mut restored =
                Instance::restore(i.executable().clone(), i.checkpoint().unwrap()).unwrap();
            assert_eq!(restored.resolve(&right), Err(Error::Invalid));
            let loaded = restored
                .component_handle(id, "links::Reading", &[field("value")])
                .unwrap();
            restored.invoke("edit::update", &[]).unwrap();
            assert_eq!(restored.resolve(&loaded).unwrap(), 23);
            assert_eq!(i.resolve(&right).unwrap(), 13);
            i.invoke("links::replace", &[]).unwrap();
            assert_eq!(i.resolve(&left), Err(Error::Stale));
            assert_eq!(i.resolve(&right), Err(Error::Stale));
            let current = i.component_handle(id, "links::Reading", &[]).unwrap();
            assert_eq!(
                i.resolve(&current).unwrap(),
                json!({"value":4,"confidence":9})
            );
        },
    );
}

#[test]
fn old_closure_in_a_container_blocks_field_removal_until_detached() {
    profiles(
        "closure",
        r#"
module storage : sim
struct Point { value:i32=3 }
struct Callbacks { items:[escaping sim fn(i32)->i32] = [] }
var unit:Point=Point{value:3}
var hooks:Callbacks=default
fn invoke(x:i32)->i32 { let f=hooks.items[0]; f(x) }
fn remove() { hooks.items.clear() }
"#,
        r#"
module edit : sim
use storage.*
extend Point { confidence:i32=9 }
fn install(bias:i32) {
    let f: escaping sim fn(i32)->i32 = fn(x:i32) { x + bias + unit.confidence }
    hooks.items.push(f)
}
"#,
        |i, base, next| {
            i.adopt(i.prepare(next.clone(), Migration::default()).unwrap())
                .unwrap();
            let discard = Migration::default().discard_field("storage::Point", "confidence");
            let plan = i.prepare(base.clone(), discard.clone()).unwrap();
            i.invoke("edit::install", &[json!(7)]).unwrap();
            i.invoke("edit::install", &[json!(9)]).unwrap();
            let blockers = i.prepare(base.clone(), discard).unwrap();
            let paths = blockers.blockers();
            assert_eq!(paths.len(), 2, "{paths:?}");
            assert!(paths[0].contains("storage::hooks.items.0"));
            assert!(paths[1].contains("storage::hooks.items.1"));
            assert_eq!(i.adopt(&plan), Err(Error::Blocked(paths.to_owned())));
            assert_eq!(i.invoke("storage::invoke", &[json!(3)]).unwrap(), 19);
            let mut restored =
                Instance::restore(i.executable().clone(), i.checkpoint().unwrap()).unwrap();
            assert_eq!(restored.invoke("storage::invoke", &[json!(2)]).unwrap(), 18);
            assert_eq!(restored.adopt(&plan), Err(Error::Invalid));
            i.invoke("storage::remove", &[]).unwrap();
            i.adopt(plan).unwrap();
            assert_eq!(i.snapshot().resources["storage::unit"], json!({"value":3}));
        },
    );
}

#[test]
fn migrating_a_scalar_preserves_its_identity_only_on_unique_relocation() {
    profiles(
        "statistics",
        "module base : sim\nfn sample()->i32 { 3 }",
        "module sum : sim\nvar total:i32=4\nfn add(){total+=3}",
        |i, base, current| {
            i.adopt(i.prepare(current.clone(), Migration::default()).unwrap())
                .unwrap();
            let total = "sum::total";
            let points = "stats::samples";
            let count = "stats::total";
            let old = i.handle(total, &[]).unwrap();
            let next = base
                .edit(&json!([{"add":r#"
module stats : sim
var total:i32=0
var samples:[i32]=[]
fn fail(n:i32)->i32 { 1/(n-4) }
fn rescale(n:i32)->i32 { 100*n }
fn collect(n:i32) { total+=n; samples.push(n) }
"#}]))
                .unwrap();
            for migration in [
                Migration::default(),
                Migration::default().relocate(total, points),
                Migration::default()
                    .relocate(total, count)
                    .relocate(total, count),
            ] {
                let plan = i.prepare(next.clone(), migration).unwrap();
                assert!(matches!(i.adopt(plan), Err(Error::Blocked(_))));
                assert_eq!(i.resolve(&old).unwrap(), 4);
            }
            let bad = i
                .prepare(
                    next.clone(),
                    Migration::default().convert(total, count, "stats::fail"),
                )
                .unwrap();
            assert!(
                matches!(i.adopt(bad),Err(Error::Failed(reason)) if reason.contains("DivideZero"))
            );
            assert_eq!(i.resolve(&old).unwrap(), 4);
            let move_total = Migration::default()
                .relocate(total, count)
                .initialize(points);
            let plan = i.prepare(next.clone(), move_total).unwrap();
            i.invoke("sum::add", &[]).unwrap();
            i.adopt(plan).unwrap();
            assert_eq!(i.resolve(&old).unwrap(), 7);
            i.invoke("stats::collect", &[json!(11)]).unwrap();
            assert_eq!(i.snapshot().resources[points], json!([11]));
            assert_eq!(i.resolve(&old).unwrap(), 18);
            let unit = Migration::default().convert(count, count, "stats::rescale");
            let plan = i.prepare(next, unit).unwrap();
            i.adopt(plan).unwrap();
            assert_eq!(i.resolve(&old), Err(Error::Stale));
            assert_eq!(i.snapshot().resources[count], 1800);
        },
    );
}

#[test]
fn faux_requests_an_explicit_migration_after_the_last_old_write() {
    const DELTA: &str = r#"
module units : sim
use meter.*
fn fail(n:i32)->i32 { 1/(n-4) }
fn unsafe_change(n:i32)->i32 { total = 99; n }
fn scale(n:i32)->i32 { n*100 }
patch in_cents on meter.record { around(delta) { next(scale(delta)) } }
"#;
    profiles(
        "self-migration",
        include_str!("../../examples/evolving/units.fox"),
        DELTA,
        |i, base, next| {
            let edits = json!([{"add":DELTA}]).to_string();
            let root = "meter::total";
            let old = i.handle(root, &[]).unwrap();
            let steps = |entry| json!([{"convert":[root,root,entry]}]).to_string();
            for (migration, last, outcome) in [
                ("[{}]".to_owned(), 1, "Conflict"),
                (steps("units::unsafe_change"), 2, "Blocked"),
                (steps("units::fail"), 1, "Failed"),
                (steps("units::scale"), 3, "Adopted"),
            ] {
                let prior = i.resolve(&old).unwrap().as_i64().unwrap();
                let result = i
                    .invoke(
                        "meter::revise",
                        &[json!(edits), json!(migration), json!(last)],
                    )
                    .unwrap();
                assert_eq!(result, prior + last);
                assert_eq!(i.invoke("meter::status", &[]).unwrap(), outcome);
                if outcome != "Adopted" {
                    assert_eq!(i.current_release().version(), base.version());
                    assert_eq!(i.generation(), 0);
                    assert_eq!(i.resolve(&old).unwrap(), result);
                }
            }
            assert_eq!(i.resolve(&old), Err(Error::Stale));
            assert_eq!(i.current_release().version(), next.version());
            assert_eq!(i.snapshot().resources[root], 700);
            i.invoke("meter::record", &[json!(2)]).unwrap();
            assert_eq!(i.snapshot().resources[root], 900);
            assert_eq!(i.generation(), 1);
        },
    );
}

#[test]
fn migration_uses_the_selected_backend_and_requires_an_exact_old_input_schema() {
    profiles(
        "schema",
        r#"
module records : sim
struct Reading { n:i32 }
struct Batch { items:[Reading] }
var data:Batch = Batch { items:[] }
var count:i32 = 1
fn increment(n:i32)->i32 { n+1 }
fn append() { data.items.push(Reading{n:5}) }
"#,
        r#"
module update : sim
use records.*
extend Reading { weight:i32=7 }
struct LegacyReading { n:i32 }
struct LegacyBatch { items:[LegacyReading] }
fn incompatible(batch:Batch)->Batch { batch }
fn upgrade(old:LegacyBatch)->Batch {
    Batch { items:[Reading{n:old.items[0].n, weight:19}] }
}
"#,
        |i, _, next| {
            let root = "records::data";
            let count = "records::count";
            let handle = i.handle(root, &[]).unwrap();
            let transform = |entry| Migration::default().convert(root, root, entry);
            let bad = i
                .prepare(next.clone(), transform("update::incompatible"))
                .unwrap();
            // 空数组仅按值校验会通过，但新旧 Reading 的结构不同。
            assert!(
                matches!(i.adopt(&bad),Err(Error::Blocked(paths)) if paths[0].contains("旧布局"))
            );
            assert_eq!(i.resolve(&handle).unwrap(), json!({"items":[]}));
            i.invoke("records::append", &[]).unwrap();
            assert!(matches!(i.adopt(&bad), Err(Error::Blocked(_))));
            let mut plan = i
                .prepare(
                    next.clone(),
                    transform("update::upgrade").convert(count, count, "records::increment"),
                )
                .unwrap();
            assert!(plan.report().aot.contains("records::increment"));
            let profile = plan.report().profile;
            faux_vm::count::start();
            let preview = i.preview(&mut plan).unwrap();
            let stats = faux_vm::count::take();
            if faux_vm::count::ENABLED {
                match profile {
                    Profile::Jit => {
                        assert_eq!(stats.ops, 0, "{stats:?}");
                        assert_eq!(stats.native_calls, 2, "{stats:?}");
                    }
                    Profile::Interpreter => {
                        assert_eq!(stats.native_calls, 1, "{stats:?}");
                        assert!(
                            stats.ops > 0 && stats.regions.contains_key("update::upgrade"),
                            "{stats:?}"
                        );
                    }
                }
            }
            assert_eq!(i.resolve(&handle).unwrap(), json!({"items":[{"n":5}]}));
            i.adopt(plan).unwrap();
            assert_eq!(preview.resources, i.snapshot().resources);
            assert_eq!(i.resolve(&handle), Err(Error::Stale));
            assert_eq!(
                i.snapshot().resources[root],
                json!({"items":[{"n":5,"weight":19}]})
            );
            assert_eq!(i.snapshot().resources[count], 2);
        },
    );
}

#[test]
fn component_closure_masks_conversion_fault_until_its_last_binding_is_removed() {
    run_profiles(
        "entity-callbacks",
        vec![support::runner()],
        r#"
module events : sim
use std.game.*
struct Hook { f:escaping fn(i32)->i32 }
impl Component for Hook {}
var owner: Entity = default
var n:i32=2
fn attach(bias:i32) {
    let f:escaping fn(i32)->i32=fn(x:i32){x+bias}
    owner=spawn(Hook { f:f })
}
fn clear() { owner.remove::<Hook>() }
"#,
        "module update : sim\nfn fail(n:i32)->i32 { 1/(n-2) }",
        |i, base, next| {
            let root = "events::n";
            let migration = Migration::default().convert(root, root, "update::fail");
            let plan = i.prepare(next.clone(), migration.clone()).unwrap();
            assert!(plan.blockers().is_empty());
            i.invoke("events::attach", &[json!(3)]).unwrap();
            let birth = i.snapshot().resources["events::owner"].as_u64().unwrap();
            let path = format!("{birth}.events::Hook.f");
            let live = i.component_handle(birth, "events::Hook", &[]).unwrap();
            let diagnosis = i.prepare(next.clone(), migration.clone()).unwrap();
            assert!(diagnosis.blockers().iter().any(|s| s.contains(&path)));
            let asynchronous = i
                .prepare_async(next.clone(), migration.clone())
                .unwrap()
                .finish()
                .unwrap();
            assert_eq!(diagnosis.blockers(), asynchronous.blockers());
            assert!(
                matches!(i.adopt(&plan),Err(Error::Blocked(paths)) if paths[0].contains(&path))
            );
            i.invoke("events::clear", &[]).unwrap();
            assert_eq!(i.resolve(&live), Err(Error::Stale));
            assert!(
                matches!(i.adopt(plan),Err(Error::Failed(reason)) if reason.contains("DivideZero"))
            );
            assert_eq!(i.generation(), 0);
            use faux_pipeline::evolution::{Instance as Reference, Revision};
            let a = Revision::from_release(base).unwrap();
            let b = Revision::from_release(next).unwrap();
            let mut reference = Reference::new(&a).unwrap();
            reference.invoke("events::attach", &[json!(3)]).unwrap();
            let other = reference
                .component_handle(birth, "events::Hook", &[])
                .unwrap();
            let plan = reference.prepare_with(&b, migration).unwrap();
            assert!(plan.blockers().iter().any(|s| s.contains(&path)));
            assert!(
                matches!(reference.adopt(&plan),Err(Error::Blocked(paths)) if paths[0].contains(&path))
            );
            reference.call("events::clear").unwrap();
            assert_eq!(reference.resolve(&other), Err(Error::Stale));
            assert!(
                matches!(reference.adopt(&plan),Err(Error::Failed(reason)) if reason.contains("DivideZero"))
            );
        },
    );
}

#[test]
fn removing_base_roots_keeps_old_and_new_access_plans_at_their_own_ids() {
    let source = faux::library::complete(vec![
        support::runner(),
        SourceFile {
            path: "shared.fox".into(),
            text: r#"
module shared : sim
use std.game.*
struct Stable { n:i32 }
impl Component for Stable {}
var keeper:Entity=default
var total:i32 = 7
fn create() { keeper = spawn(Stable { n:3 }) }
fn add() { for (_, item) in query1::<&Stable>() { item.n += 1; total += item.n } }
"#
            .into(),
            is_mod: false,
        },
        SourceFile {
            path: "old.fox".into(),
            text: r#"
module aa : sim
use std.game.*
struct Gone { n:i32 }
impl Component for Gone {}
var obsolete:i32=0
fn make() { spawn(Gone { n:1 }) }
"#
            .into(),
            is_mod: true,
        },
    ]);
    let base = Release::compile(&source).unwrap();
    let next = base
        .edit(&json!([{"remove":"aa"},{"add":r#"
module bb : sim
use std.game.*
use shared.*
struct Fresh { x:i32, y:i32 }
impl Component for Fresh {}
struct Stats { score:i32, node:Entity }
var stats:Stats=default
fn create() { stats.node=spawn(Fresh { x:1, y:2 }) }
fn compute() {
    add()
    for (_, old) in query1::<&Stable>() { old.n += 2 }
    for (_, item) in query1::<&Fresh>() { item.y += total; stats.score += item.y }
}
"#}]))
        .unwrap();
    let cache = std::env::temp_dir().join(format!("faux-sparse-roots-{}", std::process::id()));
    for mode in [Profile::Interpreter, Profile::Jit] {
        let executable =
            Executable::build_program(base.clone(), Default::default(), &cache, mode).unwrap();
        let mut i = Instance::new(executable).unwrap();
        i.invoke("shared::create", &[]).unwrap();
        let stable = i.snapshot().resources["shared::keeper"].as_u64().unwrap();
        let handle = i
            .component_handle(stable, "shared::Stable", &[field("n")])
            .unwrap();
        let ids = i.runtime_ids().clone();
        let old = i.handle("aa::obsolete", &[]).unwrap();
        i.adopt(
            i.prepare(next.clone(), Migration::default().discard("aa::obsolete"))
                .unwrap(),
        )
        .unwrap();
        assert!(i.runtime_ids().keeps(&ids));
        assert_eq!(i.resolve(&old), Err(Error::Stale));
        i.invoke("bb::create", &[]).unwrap();
        let node = i.snapshot().resources["bb::stats"]["node"]
            .as_u64()
            .unwrap();
        let fresh = i.component_handle(node, "bb::Fresh", &[]).unwrap();
        i.invoke("bb::compute", &[]).unwrap();
        assert_eq!(i.resolve(&handle).unwrap(), 6);
        assert_eq!(i.resolve(&fresh).unwrap(), json!({"x":1,"y":13}));
        assert_eq!(i.snapshot().resources["shared::total"], 11);
        assert_eq!(i.snapshot().resources["bb::stats"]["score"], 13);
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn cyclic_graph_keeps_sparse_birth_ids_aliases_and_shared_updates_after_restart() {
    run_profiles(
        "cycle",
        vec![support::runner()],
        r#"
module graph : sim
use std.game.*
struct Node { edge:Entity, value:i32 }
impl Component for Node {}
var head:Entity=default
var tail:Entity=default
var cursor:Entity=default
fn build() {
    let dead=spawn()
    head=spawn()
    let gap=spawn()
    tail=spawn()
    destroy(dead)
    destroy(gap)
    head.add(Node { edge:tail, value:2 })
    tail.add(Node { edge:head, value:5 })
    cursor=head
}
fn remove() { destroy(head) }
"#,
        r#"
module walk : sim
use graph.*
use std.game.*
extend Node { visits:i32=9 }
fn step() -> i32 {
    let target=cursor
    var result:i32=0
    for (id, node) in query1::<&Node>() {
        if id == target {
            cursor=node.edge
            node.visits+=1
            node.value+=node.visits
            result=node.value
        }
    }
    result
}
"#,
        |i, base, next| {
            use faux_pipeline::evolution::{Instance as Reference, Revision};
            let a = Revision::from_release(base).unwrap();
            let b = Revision::from_release(next).unwrap();
            let mut r = Reference::new(&a).unwrap();
            i.invoke("graph::build", &[]).unwrap();
            r.call("graph::build").unwrap();
            let state = i.snapshot();
            let head = state.resources["graph::head"].as_u64().unwrap();
            let tail = state.resources["graph::tail"].as_u64().unwrap();
            assert!(head > 1 && tail > head + 1);
            assert_eq!(state.entities.len(), 2);
            assert_eq!(r.value("graph::head"), Some(json!(head)));
            assert_eq!(r.value("graph::tail"), Some(json!(tail)));
            let node = "graph::Node";
            let root = i.component_handle(head, node, &[]).unwrap();
            let alias = i
                .component_handle(
                    state.resources["graph::cursor"].as_u64().unwrap(),
                    node,
                    &[field("value")],
                )
                .unwrap();
            let back = i.component_handle(tail, node, &[field("edge")]).unwrap();
            let other = r.component_handle(head, node, &[]).unwrap();
            let plan = r.prepare(&b).unwrap();
            r.adopt(&plan).unwrap();
            i.adopt(i.prepare(next.clone(), Migration::default()).unwrap())
                .unwrap();
            assert_eq!(i.resolve(&back).unwrap(), head);
            assert_eq!(
                i.resolve(&root).unwrap(),
                json!({"edge":tail,"value":2,"visits":9})
            );
            assert_eq!(i.resolve(&root), r.resolve(&other));
            assert_eq!(i.invoke("walk::step", &[]).unwrap(), 12);
            assert_eq!(r.invoke("walk::step", &[]).unwrap(), 12);
            assert_eq!(i.resolve(&alias).unwrap(), 12);
            assert_eq!(i.snapshot().resources["graph::cursor"], tail);
            let mut restored =
                Instance::restore(i.executable().clone(), i.checkpoint().unwrap()).unwrap();
            let restored_root = restored.component_handle(head, node, &[]).unwrap();
            for (expected, cursor) in [(15, head), (23, tail), (26, head)] {
                assert_eq!(r.invoke("walk::step", &[]).unwrap(), expected);
                assert_eq!(i.invoke("walk::step", &[]).unwrap(), expected);
                assert_eq!(restored.invoke("walk::step", &[]).unwrap(), expected);
                assert_eq!(i.resolve(&root), r.resolve(&other));
                assert_eq!(restored.resolve(&restored_root), i.resolve(&root));
                assert_eq!(i.snapshot().entities, restored.snapshot().entities);
                assert_eq!(restored.snapshot().resources["graph::cursor"], cursor);
            }
            i.invoke("graph::remove", &[]).unwrap();
            r.call("graph::remove").unwrap();
            assert_eq!(i.resolve(&root), Err(Error::Stale));
            assert_eq!(i.resolve(&alias), Err(Error::Stale));
            assert_eq!(r.resolve(&other), Err(Error::Stale));
            assert_eq!(i.resolve(&back).unwrap(), head);
            assert_eq!(restored.resolve(&restored_root).unwrap()["value"], 23);
        },
    );
}

#[test]
fn cancelled_children_release_callbacks_but_a_worker_borrow_pins_the_checked_location() {
    profiles(
        "workers",
        r#"
module cache : sim
struct Counts { entries:OrderedMap<Text,i32> }
var store:Counts = default
fn seed() { store.entries["α"]=10 }
fn add(n:i32)->i32 { store.entries["α"] += n; store.entries["α"] }
fn reset() { store.entries.remove("α"); seed() }
"#,
        r#"
module update : sim
use cache.*
extend Counts { scale:i32=2 }
patch faster on add { around(n) { next(n*store.scale) } }
"#,
        |i, base, next| {
            use faux_pipeline::evolution::{Instance as Reference, Revision};
            use std::sync::mpsc;
            let a = Revision::from_release(base).unwrap();
            let b = Revision::from_release(next).unwrap();
            let mut r = Reference::new(&a).unwrap();
            let other = Instance::shared(i.executable().clone()).unwrap();
            i.invoke("cache::seed", &[]).unwrap();
            r.call("cache::seed").unwrap();
            let path = [field("entries"), Projection::Key("α".into())];
            let handle = i.handle("cache::store", &path).unwrap();
            let alias = r.handle("cache::store", &path).unwrap();
            assert!(matches!(
                other.borrow_handle(&handle, "owner"),
                Err(Error::Invalid)
            ));
            let parent = i.begin("request").unwrap();
            let child = parent.child("read").unwrap();
            let callback = child.submit("cache::add").unwrap();
            let reference_parent = r.begin("request").unwrap();
            let reference_callback = reference_parent
                .child("read")
                .unwrap()
                .submit("cache::add")
                .unwrap();
            let lease = i.borrow_handle(&handle, "worker").unwrap();
            let copy = lease.clone();
            let reference_lease = r.borrow_handle(&alias, "worker").unwrap();
            let (dispatch, receive) = mpsc::channel();
            let (release, wait) = mpsc::channel();
            let (released, ready) = mpsc::channel();
            let worker = std::thread::spawn(move || {
                let reply = callback.complete(callback.id()).unwrap();
                let reference_reply = reference_callback
                    .complete(reference_callback.id())
                    .unwrap();
                dispatch.send((reply, reference_reply)).unwrap();
                wait.recv().unwrap();
                drop(copy);
                drop(reference_lease);
                released.send(()).unwrap();
                wait.recv().unwrap();
                (handle, alias)
            });
            let (reply, reference_reply) = receive.recv().unwrap();
            parent.cancel();
            reference_parent.cancel();
            drop(parent);
            drop(child);
            drop(reference_parent);
            drop(lease);
            assert_eq!(reply.resume(i, &[json!(5)]), Err(Error::Cancelled));
            assert_eq!(
                reference_reply.resume(&mut r, &[json!(5)]),
                Err(Error::Cancelled)
            );
            let plan = i.prepare(next.clone(), Migration::default()).unwrap();
            let other_plan = r.prepare(&b).unwrap();
            assert_eq!(i.blockers(), r.blockers());
            assert_eq!(
                plan.blockers(),
                &["Borrow → worker → cache::store.entries[\"α\"]"]
            );
            assert!(matches!(i.adopt(&plan), Err(Error::Blocked(_))));
            assert!(matches!(r.adopt(&other_plan), Err(Error::Blocked(_))));
            assert!(matches!(i.checkpoint(), Err(Error::Blocked(_))));
            release.send(()).unwrap();
            ready.recv().unwrap();
            // 工作线程仍持有唯一的句柄。借用已经结束，原实例可以重绑句柄并采用。
            i.adopt(plan).unwrap();
            r.adopt(&other_plan).unwrap();
            release.send(()).unwrap();
            let (handle, alias) = worker.join().unwrap();
            assert_eq!(i.resolve(&handle).unwrap(), 10);
            assert_eq!(i.resolve(&handle), r.resolve(&alias));
            assert_eq!(i.invoke("cache::add", &[json!(3)]).unwrap(), 16);
            assert_eq!(r.invoke("cache::add", &[json!(3)]).unwrap(), 16);
            assert_eq!(i.resolve(&handle).unwrap(), 16);
            assert_eq!(i.resolve(&handle), r.resolve(&alias));
            i.invoke("cache::reset", &[]).unwrap();
            r.call("cache::reset").unwrap();
            assert!(matches!(
                i.borrow_handle(&handle, "late"),
                Err(Error::Stale)
            ));
            assert!(matches!(r.borrow_handle(&alias, "late"), Err(Error::Stale)));
            assert!(i.blockers().is_empty() && r.blockers().is_empty());
        },
    );
}

#[test]
fn conversion_cannot_copy_a_unique_input_or_invent_one_from_a_matching_record() {
    run_profiles(
        "unique-input",
        vec![support::runner()],
        r#"
module old : sim
use std.game.*
struct Row { n:i32 }
impl Component for Row {}
enum Batch { Empty, Item(Row) }
unique struct Permit { n:i32 }
var issued:[Permit]=[]
var record:Row=Row{n:7}
var rows:[Row]=[]
var choice:Batch=Batch.Empty
var table:OrderedMap<Row,i32> = OrderedMap()
fn create()->Entity { spawn(Row{n:9}) }
"#,
        r#"
module update : sim
use old.*
unique struct Claim { n:i32 }
enum Flag { Empty, Item(Claim) }
struct Legacy { n:i32 }
var total:i32=0
fn accept(x:own Claim)->i32 { x.n+1 }
fn many(x:own [Claim])->i32 { 19 }
fn variant(x:own Flag)->i32 { 20 }
fn keys(x:own OrderedMap<Claim,i32>)->i32 { 21 }
fn inspect(x:own [Legacy])->i32 { 22 }
fn rebuild(x:own Claim)->Row { Row{n:x.n+1} }
fn ordinary(x:own Legacy)->i32 { x.n+1 }
"#,
        |live, base, next| {
            let mut reference = base.instantiate().unwrap();
            let candidate = faux_pipeline::evolution::Revision::from_release(next).unwrap();
            let id = live.invoke("old::create", &[]).unwrap();
            assert_eq!(reference.invoke("old::create", &[]).unwrap(), id);
            let component = "old::Row";
            let row = live
                .component_handle(id.as_u64().unwrap(), component, &[])
                .unwrap();
            let record = live.handle("old::record", &[]).unwrap();
            let prior = live.snapshot();
            let convert = |root: &str, entry| {
                Migration::default()
                    .convert(root, "update::total", entry)
                    .initialize(root)
            };
            for (root, entry, unique) in [
                ("old::record", "update::accept", "update::Claim"),
                ("old::rows", "update::many", "update::Claim"),
                ("old::choice", "update::variant", "update::Claim"),
                ("old::table", "update::keys", "update::Claim"),
                ("old::issued", "update::inspect", "old::Permit"),
                (component, "update::rebuild", "update::Claim"),
            ] {
                let change = if root == component {
                    Migration::default().convert(component, component, entry)
                } else {
                    convert(root, entry)
                };
                let mut plan = live.prepare(next.clone(), change.clone()).unwrap();
                let mut other = reference.prepare_with(&candidate, change).unwrap();
                faux_vm::count::start();
                for result in [
                    live.preview(&mut plan).map(drop),
                    live.trial(&plan, None).map(drop),
                    live.adopt(&plan),
                    reference.preview(&mut other),
                    reference.trial(&other, None).map(drop),
                    reference.adopt(&other),
                ] {
                    assert!(
                        matches!(&result, Err(Error::Blocked(paths))
                            if paths[0].contains(entry) && paths[0].contains(unique)),
                        "{root}: {result:?}"
                    );
                }
                let stats = faux_vm::count::take();
                assert_eq!((stats.native_calls, stats.ops), (0, 0));
                assert_eq!((live.generation(), reference.generation()), (0, 0));
                assert_eq!(live.snapshot().resources, prior.resources);
                assert_eq!(live.snapshot().entities, prior.entities);
                assert_eq!(live.resolve(&record).unwrap(), json!({"n":7}));
                assert_eq!(live.resolve(&row).unwrap(), json!({"n":9}));
            }
            let change = convert("old::record", "update::ordinary");
            let mut plan = live.prepare(next.clone(), change.clone()).unwrap();
            let mut other = reference.prepare_with(&candidate, change).unwrap();
            let total = "update::total";
            assert_eq!(live.preview(&mut plan).unwrap().resources[total], 8);
            reference.preview(&mut other).unwrap();
            assert_eq!(
                live.trial(&plan, None).unwrap().snapshot().resources[total],
                8
            );
            assert_eq!(
                reference.trial(&other, None).unwrap().value(total),
                Some(json!(8))
            );
            live.adopt(plan).unwrap();
            reference.adopt(&other).unwrap();
            assert_eq!(live.snapshot().resources[total], 8);
            assert_eq!(reference.value(total), Some(json!(8)));
        },
    );
}

#[test]
fn all_root_mappings_are_checked_before_any_pure_converter_runs() {
    profiles(
        "root-check",
        "module goods : sim\nvar first:i32=4\nvar last:i32=5",
        r#"
module change : sim
use goods.*
fn trap(n:i32)->i32 { 1/(n-4) }
fn impure(n:i32)->i32 { last += 1; n }
fn scale(n:i32)->i32 { n*10 }
"#,
        |i, base, next| {
            let mut reference = base.instantiate().unwrap();
            let candidate = faux_pipeline::evolution::Revision::from_release(next).unwrap();
            let first = "goods::first";
            let last = "goods::last";
            let handle = i.handle(first, &[]).unwrap();
            let other = reference.handle(first, &[]).unwrap();
            let draft = Migration::default().convert(first, first, "change::trap");
            for table in [
                draft.clone().convert(last, last, "change::impure"),
                draft.clone().relocate(first, last),
            ] {
                let plan = i.prepare(next.clone(), table.clone()).unwrap();
                let old = reference.prepare_with(&candidate, table).unwrap();
                faux_vm::count::start();
                let outcome = i.adopt(plan);
                let stats = faux_vm::count::take();
                assert!(matches!(outcome, Err(Error::Blocked(_))), "{outcome:?}");
                assert_eq!((stats.native_calls, stats.ops), (0, 0));
                assert!(matches!(reference.adopt(&old), Err(Error::Blocked(_))));
                assert_eq!(i.generation(), 0);
                assert_eq!(i.resolve(&handle).unwrap(), 4);
                assert_eq!(reference.resolve(&other).unwrap(), 4);
            }
            let table = draft.convert(last, last, "change::scale");
            let plan = i.prepare(next.clone(), table.clone()).unwrap();
            let old = reference.prepare_with(&candidate, table).unwrap();
            assert!(matches!(i.adopt(plan),Err(Error::Failed(s)) if s.contains("DivideZero")));
            assert!(
                matches!(reference.adopt(&old),Err(Error::Failed(s)) if s.contains("DivideZero"))
            );
        },
    );
}

#[test]
fn the_last_live_component_can_block_an_earlier_root_conversion() {
    run_profiles(
        "component-check",
        vec![support::runner()],
        r#"
module goods : sim
use std.game.*
struct Item { n:i32 }
impl Component for Item {}
var first:i32=4
fn create() { spawn(Item { n:1 }) }
fn trap(n:i32)->i32 { 1/(n-4) }
"#,
        "module change : sim\nuse goods.*\nextend Item { price:i32=3 }",
        |i, base, next| {
            let mut reference = base.instantiate().unwrap();
            let a = faux_pipeline::evolution::Revision::from_release(base).unwrap();
            let b = faux_pipeline::evolution::Revision::from_release(next).unwrap();
            for _ in 0..2 {
                i.invoke("goods::create", &[]).unwrap();
                reference.call("goods::create").unwrap();
            }
            i.adopt(i.prepare(next.clone(), Migration::default()).unwrap())
                .unwrap();
            reference.adopt(&reference.prepare(&b).unwrap()).unwrap();
            let rollback =
                Migration::default().convert("goods::first", "goods::first", "goods::trap");
            let old = reference.prepare_rollback(&a, rollback.clone()).unwrap();
            let plan = i.prepare(base.clone(), rollback.clone()).unwrap();
            faux_vm::count::start();
            let result = i.adopt(plan);
            let stats = faux_vm::count::take();
            assert!(
                matches!(result,Err(Error::Blocked(ref reasons)) if reasons[0].contains(".price")),
                "{result:?}"
            );
            assert_eq!((stats.native_calls, stats.ops), (0, 0));
            assert!(
                matches!(reference.adopt(&old),Err(Error::Blocked(reasons)) if reasons[0].contains(".price"))
            );
            let table = rollback.discard_field("goods::Item", "price");
            let plan = i.prepare(base.clone(), table.clone()).unwrap();
            let old = reference.prepare_rollback(&a, table).unwrap();
            assert!(matches!(i.adopt(plan),Err(Error::Failed(s)) if s.contains("DivideZero")));
            assert!(
                matches!(reference.adopt(&old),Err(Error::Failed(s)) if s.contains("DivideZero"))
            );
            assert_eq!(reference.generation(), 1);
            assert_eq!(i.generation(), 1);
        },
    );
}

#[test]
fn compact_enum_checkpoints_restore_legacy_ordinals_only_for_the_same_execution() {
    profiles(
        "tag-checkpoint",
        "module inventory : sim\nenum Grade { Base, Plus }\nvar grade:Grade=Grade.Plus",
        "module extra : sim\nfn extra()->i32 { 1 }",
        |i, _, next| {
            let mut saved = serde_json::to_value(i.checkpoint().unwrap()).unwrap();
            let data = &mut saved["world"]["resources"][0]["value"];
            assert_eq!(data["Variant"]["variant"], "Plus");
            *data = json!({"Record":{"name":"inventory.Grade","fields":[["$tag",{"Int":"1"}]]}});
            let restore = |i: &Instance, v: serde_json::Value| {
                Instance::restore(i.executable().clone(), serde_json::from_value(v).unwrap())
            };
            let restored = restore(i, saved.clone()).unwrap();
            assert_eq!(
                restored.snapshot().resources["inventory::grade"],
                json!({"$tag":1})
            );
            let mut invalid = saved.clone();
            invalid["world"]["resources"][0]["value"]["Record"]["fields"][0][1]["Int"] = json!("2");
            assert!(matches!(restore(i, invalid), Err(Error::Failed(_))));
            i.adopt(i.prepare(next.clone(), Migration::default()).unwrap())
                .unwrap();
            assert!(matches!(restore(i, saved), Err(Error::Stale)));
        },
    );
}

#[test]
fn discarding_a_result_does_not_export_its_closures_or_block_the_callers_update() {
    let source = concat!(
        include_str!("../../examples/evolving/self_edit.fox"),
        r#"
struct Results { hooks:[escaping fn(i32)->i32] }
fn submit_and_return() -> Results {
    let f:escaping fn(i32)->i32 = fn(n:i32) { score(n) }
    revise(5)
    Results { hooks:[f] }
}
fn discard() { let ignored = submit_and_return() }
fn wait_for_result() -> Results { yield; submit_and_return() }
"#
    );
    let base = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "notebook.fox".into(),
        is_mod: false,
        text: source.into(),
    }]))
    .unwrap();
    let entry = "notebook::submit_and_return";
    let status = "notebook::status";
    let scheduled = "notebook::wait_for_result";
    let mut reference = base.instantiate().unwrap();
    assert!(reference.call(scheduled).is_err());
    assert!(reference.blockers().is_empty());
    reference.call(entry).unwrap();
    assert_eq!(reference.generation(), 1, "{:?}", reference.blockers());
    assert_eq!(reference.invoke(status, &[]).unwrap(), "Adopted");
    assert!(reference.closures().ids().is_empty());
    let updated = reference.current_release().unwrap().version();
    macro_rules! check_results {
        ($instance:expr) => {{
            let mut instance = $instance;
            assert!(instance.invoke(scheduled, &[]).is_err());
            assert!(instance.blockers().is_empty());
            for synchronous in [true, false] {
                let result = if synchronous {
                    instance.invoke(entry, &[]).unwrap()
                } else {
                    instance.work(entry, &[]).unwrap().unwrap()
                };
                let id = result["hooks"][0]["$closure"].as_u64().unwrap();
                assert_eq!(instance.closures().ids(), vec![id]);
                assert_eq!(instance.generation(), 0);
                assert_eq!(instance.invoke(status, &[]).unwrap(), "Blocked");
                instance.closures().release(id).unwrap();
                assert!(instance.blockers().is_empty());
            }
            instance.invoke("notebook::discard", &[]).unwrap();
            assert_eq!(instance.generation(), 1);
            assert_eq!(instance.invoke(status, &[]).unwrap(), "Adopted");
            assert_eq!(instance.invoke("notebook::score", &[json!(3)]).unwrap(), 9);
            assert!(instance.closures().ids().is_empty());
            instance
        }};
    }
    let other = check_results!(base.instantiate().unwrap());
    assert_eq!(other.current_release().unwrap().version(), updated);
    let cache = std::env::temp_dir().join(format!("faux-ignore-result-{}", std::process::id()));
    for mode in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &cache, mode).unwrap();
        let live = check_results!(Instance::new(exe).unwrap());
        assert_eq!(live.current_release().version(), updated);
    }
    std::fs::remove_dir_all(cache).unwrap();
}
