#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::SourceFile;
use faux_exec::model::Projection::{self, Index, Key};
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{
    evolution::{Error, Migration, Revision},
    release::{Change, Release},
};
use serde_json::{Value, json};

fn versions(
    mut files: Vec<SourceFile>,
    host: &str,
    old: &str,
    new: &str,
) -> (Release, Change, Release) {
    for (path, text, is_mod) in [("host.fox", host, false), ("source.fox", old, true)] {
        files.push(SourceFile {
            path: path.into(),
            text: text.into(),
            is_mod,
        });
    }
    let base = Release::compile(&faux::library::complete(files)).unwrap();
    let change = base.change(&edit(new)).unwrap();
    let next = base.derive(&change).unwrap();
    (base, change, next)
}

fn edit(new: &str) -> Value {
    json!([{"remove":"source"},{"add":new}])
}

fn field(name: &str) -> Projection {
    Projection::Field(name.into())
}

const HOST: &str = r#"
module storage : sim
use std.program.*
struct Point { rank:i32=2 }
struct Batch { live:Point, history:[Point], entries:OrderedMap<Text,Point> }
var data:Batch=Batch{live:Point{rank:2}, history:[], entries:OrderedMap()}
var ticket:i64=0
fn status()->Text { read_property(adoption_result(ticket), "/status") }
"#;
const OLD: &str = r#"
module source : sim
use std.program.*
use storage.*
extend Point { qty:i32=7 }
fn seed() { data.live.qty+=4; data.history.push(data.live); data.entries["qty"]=data.live }
fn reset() { data.history.clear(); data.entries.remove("qty"); seed() }
fn propose(edits:Text, migration:Text)->i32 {
    ticket=request_migration(build_change(edits), migration)
    data.live.qty+=5
    data.live.qty
}
"#;
const NEW: &str = r#"
module target : sim
use storage.*
extend Point { amount:i32=99, label:Text="active" }
fn tick() { data.live.amount+=1; data.history[0].amount+=2; data.entries["qty"].amount+=3 }
"#;

const ROOT: &str = "storage::data";
const RECORD: &str = "storage::Point";

#[test]
fn relocating_a_root_cannot_change_ownership_through_a_same_named_replacement() {
    let source = |kind: &str, n| {
        format!(
            "module source : sim
             {kind} struct Row {{ n:i32={n} }}
             enum Batch {{ Empty, Item(Row) }}
             var record:Row=default
             var rows:[Row]=[]
             var table:OrderedMap<Row,i32> = default
             var choice:Batch=default"
        )
    };
    let roots = [
        "source::record",
        "source::rows",
        "source::table",
        "source::choice",
    ];
    let dir = std::env::temp_dir().join(format!("faux-move-ownership-{}", std::process::id()));
    for (old, new) in [("", "unique"), ("unique", "")] {
        let (base, change, next) = versions(
            vec![],
            "module host : sim\nfn ready()->bool { true }",
            &source(old, 7),
            &source(new, 9),
        );
        let revision = Revision::from_release(&next).unwrap();
        let same_kind = base.edit(&edit(&source(old, 9))).unwrap();
        for profile in [Profile::Interpreter, Profile::Jit] {
            let exe =
                Executable::build_program(base.clone(), Default::default(), &dir, profile).unwrap();
            let mut live = Instance::new(exe).unwrap();
            let mut reference = base.instantiate().unwrap();
            let handle = live.handle(roots[0], &[field("n")]).unwrap();
            let prior = live.snapshot().resources;
            for root in roots {
                let mut migration = Migration::default().relocate(root, root);
                for other in roots {
                    if other != root {
                        migration = migration.initialize(other);
                    }
                }
                let mut plan = live.prepare(next.clone(), migration.clone()).unwrap();
                let mut other = reference
                    .prepare_change(&base, &change, &revision, migration)
                    .unwrap();
                for outcome in [
                    live.preview(&mut plan).map(drop),
                    live.trial(&plan, None).map(drop),
                    live.adopt(&plan),
                    reference.preview(&mut other),
                    reference.trial(&other, None).map(drop),
                    reference.adopt(&other),
                ] {
                    assert!(
                        matches!(&outcome, Err(Error::Blocked(paths))
                            if paths[0].contains(root) && paths[0].contains("source::Row")),
                        "{root}: {outcome:?}"
                    );
                }
                assert_eq!((live.generation(), reference.generation()), (0, 0));
                assert_eq!(live.snapshot().resources, prior);
                assert_eq!(live.resolve(&handle).unwrap(), 7);
            }
            let keep = roots
                .into_iter()
                .fold(Migration::default(), |plan, root| plan.relocate(root, root));
            live.adopt(live.prepare(same_kind.clone(), keep).unwrap())
                .unwrap();
            assert_eq!(live.resolve(&handle).unwrap(), 7);
            let reset = roots
                .into_iter()
                .fold(Migration::default(), Migration::initialize);
            live.adopt(live.prepare(next.clone(), reset).unwrap())
                .unwrap();
            assert_eq!(live.resolve(&handle), Err(Error::Stale));
            assert_eq!(live.snapshot().resources[roots[0]]["n"], 9);
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_new_variant_can_use_the_old_name_of_a_moved_record() {
    let (base, change, next) = versions(
        vec![],
        "module host : sim\nfn ready()->bool { true }",
        r#"
module source : sim
struct Row { n:i32 }
enum Batch { Empty, Payload(Row) }
var record:Batch=Batch.Payload(Row{n:7})
"#,
        r#"
module source : sim
unique struct Row { n:i32 }
struct Legacy { n:i32 }
enum Batch { Empty, Payload(Legacy), Issued(Row) }
var record:Batch=default
"#,
    );
    let revision = Revision::from_release(&next).unwrap();
    let mut live = base.instantiate().unwrap();
    let root = "source::record";
    let migration = Migration::default()
        .relocate(root, root)
        .relocate("source::Row", "source::Legacy");
    let plan = live
        .prepare_change(&base, &change, &revision, migration)
        .unwrap();
    live.adopt(&plan).unwrap();
    assert_eq!(live.value(root), Some(json!({"Payload":{"n":7}})));
}

#[test]
fn moving_record_declarations_keeps_aliases_in_relocated_containers() {
    let (base, change, next) = versions(
        vec![],
        "module host : sim\nfn ready()->bool { true }",
        r#"
module source : sim
struct Point { qty:i32 }
struct Batch {
    items:[Point], entries:OrderedMap<Text,Point>, last:Point?, sample:[Point;2]
}
var data:Batch=default
fn seed() {
    data.items.push(Point { qty:7 })
    data.entries["qty"]=Point { qty:9 }
    data.last=Point { qty:6 }
    data.sample[1].qty=2
}
"#,
        r#"
module target : sim
struct Sample { amount:i32, active:bool=true }
struct Storage {
    rows:[Sample], entries:OrderedMap<Text,Sample>, last:Sample?, sample:[Sample;2]
}
var store:Storage=default
fn tick() { store.rows[0].amount+=3; store.entries["qty"].amount+=4 }
"#,
    );
    let revision = Revision::from_release(&next).unwrap();
    let migration: Migration = serde_json::from_value(json!([
        {"relocate":["source::data","target::store"]},
        {"relocate":["source::Batch","target::Storage"]},
        {"relocate":["source::Point","target::Sample"]},
        {"relocateField":["source::Batch","items","rows"]},
        {"relocateField":["source::Point","qty","amount"]}
    ]))
    .unwrap();
    let cache = std::env::temp_dir().join(format!("faux-move-nested-{}", std::process::id()));
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap();
        let mut live = Instance::new(exe).unwrap();
        let mut reference = base.instantiate().unwrap();
        let old = "source::data";
        for bad in [
            Migration::default()
                .relocate(old, "target::store")
                .relocate("source::Batch", "target::Storage")
                .relocate_field("source::Batch", "items", "rows"),
            migration
                .clone()
                .relocate("source::Point", "target::Sample"),
            migration
                .clone()
                .relocate("source::Point", "target::Storage"),
            migration
                .clone()
                .relocate("source::Batch", "target::Sample"),
        ] {
            let plan = live.prepare(next.clone(), bad.clone()).unwrap();
            let other = reference
                .prepare_change(&base, &change, &revision, bad)
                .unwrap();
            assert!(matches!(live.adopt(plan), Err(Error::Blocked(_))));
            assert!(matches!(reference.adopt(&other), Err(Error::Blocked(_))));
            assert_eq!((live.generation(), reference.generation()), (0, 0));
        }
        let plan = live.prepare(next.clone(), migration.clone()).unwrap();
        let other = reference
            .prepare_change(&base, &change, &revision, migration.clone())
            .unwrap();
        live.invoke("source::seed", &[]).unwrap();
        reference.call("source::seed").unwrap();
        let first = [field("items"), Index(0), field("qty")];
        let second = [field("entries"), Key("qty".into()), field("qty")];
        let last = [field("last"), Projection::Case("some".into()), field("qty")];
        let sample = [field("sample"), Index(1), field("qty")];
        let aliases = [&first, &first, &second, &last, &sample].map(|path| {
            (
                live.handle(old, path).unwrap(),
                reference.handle(old, path).unwrap(),
            )
        });
        live.adopt(plan).unwrap();
        reference.adopt(&other).unwrap();
        assert_eq!(
            live.snapshot().resources["target::store"]["rows"][0],
            json!({"amount":7,"active":true})
        );
        live.invoke("target::tick", &[]).unwrap();
        reference.call("target::tick").unwrap();
        for ((a, b), expected) in aliases.iter().zip([10, 10, 13, 6, 2]) {
            assert_eq!(live.resolve(a).unwrap(), expected);
            assert_eq!(reference.resolve(b).unwrap(), expected);
        }
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn failed_conversion_keeps_a_cycle_and_its_aliases_bound_to_the_original_graph() {
    let (base, change, next) = versions(
        vec![support::runner()],
        "module host : sim\nuse std.game.*\nfn ready()->bool {true}",
        r#"
module source : sim
use std.game.*
struct Edge { dest:Entity, value:i32 }
struct Vertex { link:Edge }
impl Component for Vertex {}
struct Cost { n:i32 }
impl Component for Cost {}
var head:Entity=default
var cursor:Entity=default
fn build()->Entity {
    let first=spawn()
    let hole=spawn()
    let last=spawn()
    destroy(hole)
    first.add(Vertex {link:Edge{dest:last,value:7}})
    last.add(Vertex {link:Edge{dest:first,value:10}})
    first.add(Cost {n:1})
    last.add(Cost {n:2})
    head=first
    cursor=first
    last
}
"#,
        r#"
module target : sim
use std.game.*
struct Link { to:Entity, score:i32, visits:i32=1 }
struct Node { edge:Link }
impl Component for Node {}
struct OldCost { n:i32 }
struct Price { n:i32 }
impl Component for Price {}
var first:Entity=default
var cursor:Entity=default
fn fail(c:OldCost)->Price { Price{n:20/(2-c.n)} }
fn scale(c:OldCost)->Price { Price{n:c.n*10} }
fn step()->i32 {
    let selected=cursor
    var n=0
    for (id,node) in query1::<&Node>() {
        if id==selected {
            node.edge.score+=node.edge.visits
            n=node.edge.score
            cursor=node.edge.to
        }
    }
    n
}
"#,
    );
    let revision = Revision::from_release(&next).unwrap();
    let old = "source::Vertex";
    let cost = "source::Cost";
    let plan = |converter| {
        Migration::default()
            .relocate("source::head", "target::first")
            .relocate("source::cursor", "target::cursor")
            .relocate(old, "target::Node")
            .relocate_field(old, "link", "edge")
            .relocate("source::Edge", "target::Link")
            .relocate_field("source::Edge", "dest", "to")
            .relocate_field("source::Edge", "value", "score")
            .convert(cost, "target::Price", converter)
    };
    let dir = std::env::temp_dir().join(format!("faux-move-cycle-{}", std::process::id()));
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &dir, profile).unwrap();
        let mut live = Instance::new(exe).unwrap();
        let mut reference = base.instantiate().unwrap();
        let last = live.invoke("source::build", &[]).unwrap().as_u64().unwrap();
        assert_eq!(reference.invoke("source::build", &[]).unwrap(), last);
        let before = live.snapshot();
        let first = before.resources["source::head"].as_u64().unwrap();
        assert!(last > first + 1);
        let aliases = [
            (first, old, vec![field("link"), field("value")]),
            (last, old, vec![field("link"), field("dest")]),
            (first, cost, vec![field("n")]),
        ]
        .map(|(id, name, path)| {
            (
                live.component_handle(id, name, &path).unwrap(),
                reference.component_handle(id, name, &path).unwrap(),
            )
        });
        for converter in ["target::fail", "target::scale"] {
            let migration = plan(converter);
            let other = reference
                .prepare_change(&base, &change, &revision, migration.clone())
                .unwrap();
            let ready = live
                .prepare_async(next.clone(), migration)
                .unwrap()
                .finish()
                .unwrap();
            let left = live.adopt(ready);
            let right = reference.adopt(&other);
            if converter == "target::fail" {
                for outcome in [left, right] {
                    assert!(
                        matches!(&outcome, Err(Error::Failed(why))
                            if why.contains("DivideZero") && why.contains(&format!("{last}.{cost}"))),
                        "{outcome:?}"
                    );
                }
                assert_eq!((live.generation(), reference.generation()), (0, 0));
                let after = live.snapshot();
                assert_eq!(before.resources, after.resources);
                assert_eq!(before.entities, after.entities);
                for ((a, b), v) in aliases.iter().zip([7, first, 1]) {
                    assert_eq!(live.resolve(a).unwrap(), v);
                    assert_eq!(reference.resolve(b).unwrap(), v);
                }
            } else {
                left.unwrap();
                right.unwrap();
            }
        }
        assert_eq!(live.resolve(&aliases[2].0), Err(Error::Stale));
        assert_eq!(reference.resolve(&aliases[2].1), Err(Error::Stale));
        assert_eq!(live.snapshot().entities[&last]["target::Price"]["n"], 20);
        let mut restarted =
            Instance::restore(live.executable().clone(), live.checkpoint().unwrap()).unwrap();
        for expected in [8, 11, 9] {
            assert_eq!(live.invoke("target::step", &[]).unwrap(), expected);
            assert_eq!(reference.invoke("target::step", &[]).unwrap(), expected);
            assert_eq!(restarted.invoke("target::step", &[]).unwrap(), expected);
        }
        for ((a, b), v) in aliases[..2].iter().zip([9, first]) {
            assert_eq!(live.resolve(a).unwrap(), v);
            assert_eq!(reference.resolve(b).unwrap(), v);
        }
        assert_eq!(live.snapshot().entities, restarted.snapshot().entities);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rename_preserves_references_in_records_lists_and_map_values() {
    let (base, change, next) = versions(vec![], HOST, OLD, NEW);
    let revision = Revision::from_release(&next).unwrap();
    let cache = std::env::temp_dir().join(format!("faux-field-move-{}", std::process::id()));
    let migration = Migration::default().relocate_field(RECORD, "qty", "amount");
    let paths = [
        vec![field("live"), field("qty")],
        vec![field("history"), Index(0), field("qty")],
        vec![field("entries"), Key("qty".into()), field("qty")],
    ];
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap();
        let mut live = Instance::new(exe).unwrap();
        let mut reference = base.instantiate().unwrap();
        let mut capture = |entry: &str| {
            live.invoke(entry, &[]).unwrap();
            reference.call(entry).unwrap();
            paths.each_ref().map(|path| {
                (
                    live.handle(ROOT, path).unwrap(),
                    reference.handle(ROOT, path).unwrap(),
                )
            })
        };
        let stale = capture("source::seed");
        let current = capture("source::reset");
        for bad in [
            Migration::default(),
            migration.clone().relocate_field(RECORD, "qty", "amount"),
            migration.clone().discard_field(RECORD, "qty"),
            Migration::default().relocate_field(RECORD, "rank", "amount"),
            Migration::default().relocate_field(RECORD, "qty", "rank"),
            Migration::default().relocate_field(RECORD, "qty", "label"),
            Migration::default().relocate_field(RECORD, "missing", "amount"),
            Migration::default().relocate_field(RECORD, "qty", "missing"),
        ] {
            let plan = live.prepare(next.clone(), bad.clone()).unwrap();
            let other = reference
                .prepare_change(&base, &change, &revision, bad)
                .unwrap();
            assert!(matches!(live.adopt(plan), Err(Error::Blocked(_))));
            assert!(matches!(reference.adopt(&other), Err(Error::Blocked(_))));
            assert_eq!(live.generation(), 0);
            assert_eq!(live.resolve(&current[0].0).unwrap(), 15);
            assert_eq!(reference.resolve(&current[0].1).unwrap(), 15);
        }
        let mut preview = live
            .prepare_async(next.clone(), migration.clone())
            .unwrap()
            .finish()
            .unwrap();
        let data = live.preview(&mut preview).unwrap();
        assert_eq!(
            data.resources[ROOT]["live"],
            json!({"rank":2,"amount":15,"label":"active"})
        );
        assert_eq!(
            live.snapshot().resources[ROOT]["live"],
            json!({"rank":2,"qty":15})
        );
        let other = reference
            .prepare_change(&base, &change, &revision, migration.clone())
            .unwrap();
        live.invoke("source::seed", &[]).unwrap();
        reference.call("source::seed").unwrap();
        assert_eq!(live.adopt(preview), Err(Error::Stale));
        let plan = live.prepare(next.clone(), migration.clone()).unwrap();
        live.adopt(plan).unwrap();
        reference.adopt(&other).unwrap();
        live.invoke("target::tick", &[]).unwrap();
        reference.call("target::tick").unwrap();
        for ((a, b), expected) in current.iter().zip([20, 17, 22]) {
            assert_eq!(live.resolve(a).unwrap(), expected);
            assert_eq!(reference.resolve(b).unwrap(), expected);
        }
        assert_eq!(live.resolve(&stale[0].0).unwrap(), 20);
        assert_eq!(reference.resolve(&stale[0].1).unwrap(), 20);
        for (a, b) in &stale[1..] {
            assert_eq!(live.resolve(a), Err(Error::Stale));
            assert_eq!(reference.resolve(b), Err(Error::Stale));
        }
        let lease = live.borrow_handle(&current[0].0, "device").unwrap();
        assert_eq!(lease.origin(), "device → storage::data.live.amount");
        assert_eq!(
            lease.origin(),
            reference
                .borrow_handle(&current[0].1, "device")
                .unwrap()
                .origin()
        );
        drop(lease);
        // 再次引入原来的拼写。旧位置仍指向 amount，新位置是独立的 qty。
        let add = next
            .change(&json!([{"add":
                "module fresh : sim\nuse storage.*\nextend Point { qty:i32=88 }"
            }]))
            .unwrap();
        let latest = next.derive(&add).unwrap();
        let revision = Revision::from_release(&latest).unwrap();
        live.adopt(live.prepare(latest, Migration::default()).unwrap())
            .unwrap();
        let other = reference
            .prepare_change(&next, &add, &revision, Migration::default())
            .unwrap();
        reference.adopt(&other).unwrap();
        let new = live.handle(ROOT, &paths[0]).unwrap();
        let fresh = reference.handle(ROOT, &paths[0]).unwrap();
        assert_eq!(live.resolve(&new).unwrap(), 88);
        assert_eq!(reference.resolve(&fresh).unwrap(), 88);
        assert_eq!(live.resolve(&current[0].0).unwrap(), 20);
        assert_eq!(reference.resolve(&current[0].1).unwrap(), 20);
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn faux_renames_a_field_after_the_last_old_write() {
    let (base, _, next) = versions(vec![], HOST, OLD, NEW);
    let cache = std::env::temp_dir().join(format!("faux-field-request-{}", std::process::id()));
    let edits = edit(NEW).to_string();
    let steps = json!([{"relocateField":[RECORD,"qty","amount"]}]).to_string();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap();
        let mut live = Instance::new(exe).unwrap();
        let old = live.handle(ROOT, &[field("live"), field("qty")]).unwrap();
        assert_eq!(
            live.invoke("source::propose", &[json!(edits), json!(steps)])
                .unwrap(),
            12
        );
        assert_eq!(live.invoke("storage::status", &[]).unwrap(), "Adopted");
        assert_eq!(live.current_release().version(), next.version());
        assert_eq!(live.snapshot().resources[ROOT]["live"]["amount"], 12);
        assert_eq!(live.resolve(&old).unwrap(), 12);
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn component_and_fields_move_together_only_after_stored_and_exported_closures_are_released() {
    let (base, change, next) = versions(
        vec![support::runner()],
        "module host : sim\nuse std.game.*\nfn ready()->bool {true}",
        r#"
module source : sim
use std.game.*
struct Marker { rank:i32, notify:[escaping fn(i32)->i32] }
impl Component for Marker {}
fn create(n:i32)->Entity {
    let f:escaping fn(i32)->i32=fn(x:i32){x+n}
    spawn(Marker {rank:n,notify:[f]})
}
fn clear() { for (_, marker) in query1::<&Marker>() { marker.notify.clear() } }
"#,
        r#"
module target : sim
use std.game.*
struct Label { hooks:[escaping fn(i32)->i32], weight:i32 }
impl Component for Label {}
fn tick() { for (_, label) in query1::<&Label>() { label.weight+=7 } }
"#,
    );
    let revision = Revision::from_release(&next).unwrap();
    let old = "source::Marker";
    let new = "target::Label";
    let migration = Migration::default()
        .relocate(old, new)
        .relocate_field(old, "rank", "weight")
        .relocate_field(old, "notify", "hooks");
    let cache = std::env::temp_dir().join(format!("faux-move-columns-{}", std::process::id()));
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap();
        let mut live = Instance::new(exe).unwrap();
        let mut reference = base.instantiate().unwrap();
        let id = live.invoke("source::create", &[json!(5)]).unwrap();
        assert_eq!(reference.invoke("source::create", &[json!(5)]).unwrap(), id);
        let id = id.as_u64().unwrap();
        let value = live.component_handle(id, old, &[field("rank")]).unwrap();
        let prior = reference
            .component_handle(id, old, &[field("rank")])
            .unwrap();
        let callbacks = live.component_handle(id, old, &[field("notify")]).unwrap();
        let old_callbacks = reference
            .component_handle(id, old, &[field("notify")])
            .unwrap();
        let plan = live.prepare(next.clone(), migration.clone()).unwrap();
        let other = reference
            .prepare_change(&base, &change, &revision, migration.clone())
            .unwrap();
        let path = format!("{id}.{old}.notify");
        let blocked = |r: Result<(), Error>| {
            assert!(
                matches!(&r,Err(Error::Blocked(paths)) if paths.iter().any(|s|s.contains(&path))),
                "{r:?}"
            )
        };
        blocked(live.adopt(&plan));
        blocked(reference.adopt(&other));
        let handle = live.resolve(&callbacks).unwrap()[0]["$closure"]
            .as_u64()
            .unwrap();
        let escaped = reference.resolve(&old_callbacks).unwrap()[0]["$closure"]
            .as_u64()
            .unwrap();
        live.invoke("source::clear", &[]).unwrap();
        reference.call("source::clear").unwrap();
        assert!(live.stored_blockers(&migration).is_empty());
        assert!(reference.stored_blockers(&migration).is_empty());
        blocked(live.adopt(&plan));
        blocked(reference.adopt(&other));
        live.closures().release(handle).unwrap();
        reference.closures().release(escaped).unwrap();
        live.adopt(plan).unwrap();
        reference.adopt(&other).unwrap();
        live.invoke("target::tick", &[]).unwrap();
        reference.call("target::tick").unwrap();
        assert_eq!(live.resolve(&value).unwrap(), 12);
        assert_eq!(reference.resolve(&prior).unwrap(), 12);
        assert_eq!(live.resolve(&callbacks).unwrap(), json!([]));
        assert_eq!(reference.resolve(&old_callbacks).unwrap(), json!([]));
        let lease = live.borrow_handle(&callbacks, "device").unwrap();
        assert_eq!(lease.origin(), format!("device → {id}.{new}.hooks"));
        assert_eq!(
            lease.origin(),
            reference
                .borrow_handle(&old_callbacks, "device")
                .unwrap()
                .origin()
        );
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn fields_on_pending_events_move_but_map_key_layouts_still_require_explicit_conversion() {
    let host = r#"
module notice : sim
use std.game.*
struct Mark { value:i32 }
impl Event for Mark {}
fn send() { emit(Mark {value:8}) }
"#;
    let source = "module source : sim\nuse notice.*\nextend Mark { code:i32=4 }";
    let target = "module target : sim\nuse notice.*\nextend Mark { number:i32=9 }";
    let migration = Migration::default().relocate_field("notice::Mark", "code", "number");
    let cache = std::env::temp_dir().join(format!("faux-move-events-{}", std::process::id()));
    for map in [false, true] {
        let mut host = host.to_string();
        if map {
            host.push_str("var prices:OrderedMap<Mark,i32> = OrderedMap()\n");
        }
        let (base, change, next) = versions(vec![support::runner()], &host, source, target);
        let revision = Revision::from_release(&next).unwrap();
        for profile in [Profile::Interpreter, Profile::Jit] {
            let exe = Executable::build_program(base.clone(), Default::default(), &cache, profile)
                .unwrap();
            let mut live = Instance::new(exe).unwrap();
            let mut reference = base.instantiate().unwrap();
            live.invoke("notice::send", &[]).unwrap();
            reference.call("notice::send").unwrap();
            let plan = live.prepare(next.clone(), migration.clone()).unwrap();
            let other = reference
                .prepare_change(&base, &change, &revision, migration.clone())
                .unwrap();
            for result in [live.adopt(plan), reference.adopt(&other)] {
                if map {
                    assert!(
                        matches!(&result,Err(Error::Blocked(paths)) if paths[0].contains("键布局")),
                        "{result:?}"
                    );
                } else {
                    result.unwrap();
                }
            }
            assert_eq!(live.snapshot().events, reference.events());
            assert_eq!(
                reference.events()[0].value,
                if map {
                    json!({"value":8,"code":4})
                } else {
                    json!({"value":8,"number":4})
                }
            );
        }
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn moving_an_installation_does_not_rename_values_of_the_same_type_kept_elsewhere() {
    let host = r#"
module storage : sim
use std.game.*
struct Marker { rank:i32, notify:[escaping fn(i32)->i32]=[] }
impl Component for Marker {}
struct Label { weight:i32 }
impl Component for Label {}
struct Pair { marker:Marker, label:Label }
var data:Pair=Pair { marker:Marker{rank:11}, label:Label{weight:17} }
fn install()->Entity {
    let f:escaping fn(i32)->i32=fn(x:i32){x+1}
    data.marker.notify.push(f)
    spawn(Marker{rank:5,notify:[f]})
}
fn clear() { data.marker.notify.clear() }
"#;
    let source = r#"
module source : sim
use storage.*
var archived:Marker=Marker{rank:29}
fn bind() {
    let f:escaping fn(i32)->i32=fn(x:i32){x+2}
    archived.notify.push(f)
}
"#;
    let target = r#"
module target : sim
use storage.*
extend Label { price:i32=3 }
var archived:Label=Label{weight:99}
"#;
    let (base, change, next) = versions(vec![support::runner()], host, source, target);
    let revision = Revision::from_release(&next).unwrap();
    let cache = std::env::temp_dir().join(format!("faux-mixed-owners-{}", std::process::id()));
    let old = "storage::Marker";
    let new = "storage::Label";
    let migration = Migration::default()
        .discard(new)
        .relocate("source::archived", "target::archived")
        .relocate(old, new)
        .relocate_field(old, "rank", "weight")
        .discard_field(old, "notify");
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap();
        let mut live = Instance::new(exe).unwrap();
        let mut reference = base.instantiate().unwrap();
        let id = live.invoke("storage::install", &[]).unwrap();
        assert_eq!(reference.invoke("storage::install", &[]).unwrap(), id);
        let id = id.as_u64().unwrap();
        live.invoke("source::bind", &[]).unwrap();
        reference.call("source::bind").unwrap();
        let archived = live.handle("source::archived", &[field("rank")]).unwrap();
        let old_archived = reference
            .handle("source::archived", &[field("rank")])
            .unwrap();
        let installation = live.component_handle(id, old, &[field("rank")]).unwrap();
        let prior = reference
            .component_handle(id, old, &[field("rank")])
            .unwrap();
        let embedded = [
            [field("marker"), field("rank")],
            [field("label"), field("weight")],
        ]
        .map(|path| {
            (
                live.handle(ROOT, &path).unwrap(),
                reference.handle(ROOT, &path).unwrap(),
            )
        });
        let plan = live.prepare(next.clone(), migration.clone()).unwrap();
        let other = reference
            .prepare_change(&base, &change, &revision, migration.clone())
            .unwrap();
        // 同名的安装字段已丢弃，另一份还留在模块根中，仍须报告其路径。
        assert_eq!(plan.blockers(), other.blockers());
        let asynchronous = live
            .prepare_async(next.clone(), migration.clone())
            .unwrap()
            .finish()
            .unwrap();
        assert_eq!(plan.blockers(), asynchronous.blockers());
        assert_eq!(plan.blockers().len(), 1);
        assert!(plan.blockers()[0].starts_with("storage::data.marker.notify.0 → "));
        assert!(matches!(live.adopt(&plan), Err(Error::Blocked(_))));
        assert!(matches!(reference.adopt(&other), Err(Error::Blocked(_))));
        live.invoke("storage::clear", &[]).unwrap();
        reference.call("storage::clear").unwrap();
        live.adopt(plan).unwrap();
        reference.adopt(&other).unwrap();
        assert_eq!(live.resolve(&archived).unwrap(), 29);
        assert_eq!(reference.resolve(&old_archived).unwrap(), 29);
        assert_eq!(live.resolve(&installation).unwrap(), 5);
        assert_eq!(reference.resolve(&prior).unwrap(), 5);
        for ((a, b), n) in embedded.iter().zip([11, 17]) {
            assert_eq!(live.resolve(a), Ok(json!(n)));
            assert_eq!(reference.resolve(b), Ok(json!(n)));
        }
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn discarding_an_event_callback_preserves_the_window_and_reports_any_other_copy() {
    let host = r#"
module notice : sim
use std.game.*
struct Mark { value:i32, pinned:[escaping fn(i32)->i32]=[] }
impl Event for Mark {}
"#;
    let source = r#"
module source : sim
use notice.*
use std.game.*
extend Mark { notify:[escaping fn(i32)->i32]=[] }
fn send(retain:bool) {
    let f:escaping fn(i32)->i32=fn(x:i32){x+5}
    var m=Mark{value:8}
    m.notify.push(f)
    if retain { m.pinned.push(f) }
    emit(m)
}
"#;
    let target = "module target : sim\nfn version()->i32 { 2 }";
    let (base, change, next) = versions(vec![support::runner()], host, source, target);
    let revision = Revision::from_release(&next).unwrap();
    let migration = Migration::default().discard_field("notice::Mark", "notify");
    let cache =
        std::env::temp_dir().join(format!("faux-move-event-callback-{}", std::process::id()));
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap();
        let mut live = Instance::new(exe).unwrap();
        let mut reference = base.instantiate().unwrap();
        for retained in [true, false] {
            live.invoke("source::send", &[json!(retained)]).unwrap();
            reference
                .invoke("source::send", &[json!(retained)])
                .unwrap();
            let plan = live
                .prepare_async(next.clone(), migration.clone())
                .unwrap()
                .finish()
                .unwrap();
            let other = reference
                .prepare_change(&base, &change, &revision, migration.clone())
                .unwrap();
            assert_eq!(plan.blockers(), other.blockers());
            assert_eq!(
                plan.blockers().len(),
                usize::from(retained),
                "{:?}",
                plan.blockers()
            );
            if retained {
                assert!(plan.blockers()[0].contains("notice::Mark.pinned.0"));
                assert!(matches!(live.adopt(&plan), Err(Error::Blocked(_))));
                assert!(matches!(reference.adopt(&other), Err(Error::Blocked(_))));
                live.drain_once().unwrap();
                reference.drain_once().unwrap();
            } else {
                live.adopt(plan).unwrap();
                reference.adopt(&other).unwrap();
                assert_eq!(live.snapshot().events, reference.events());
                assert_eq!(reference.events()[0].value, json!({"value":8,"pinned":[]}));
            }
        }
    }
    std::fs::remove_dir_all(cache).unwrap();
}
