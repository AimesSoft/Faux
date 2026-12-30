use faux::SourceFile;
use faux_exec::model::Projection;
use faux_pipeline::evolution::{Change, Error, Hold, Instance, Migration, Revision};
use serde_json::json;

fn pair(host: &str, edits: &str) -> (Revision, Revision) {
    let sources = [
        ("std/core.fox", include_str!("../../std/core.fox"), false),
        ("host.fox", host, false),
        ("delta.fox", edits, true),
    ]
    .map(|(path, text, is_mod)| SourceFile {
        path: path.into(),
        text: text.into(),
        is_mod,
    });
    let base = Revision::compile(&sources[..2]).unwrap();
    let next = base.derive(&Change::compile(&sources).unwrap()).unwrap();
    (base, next)
}

const DATA: &str = r#"
module storage : sim
struct Point { value: i32 = 7 }
struct Batch { live: Point, history: [Point] = [] }
var data: Batch = Batch { live: Point { value: 7 }, history: [] }
fn append() { data.live.value += 1; data.history.push(data.live) }
"#;

const FIELDS: &str = r#"
module quality : sim
use storage.*
extend Point { confidence: i32 = 9 }
fn rate() { data.live.confidence += 1 }
"#;

#[test]
fn shared_locations_survive_nested_growth_and_new_members_are_initialized_once() {
    let (p, q) = pair(DATA, FIELDS);
    let mut i = Instance::new(&p).unwrap();
    let field = |name: &str| Projection::Field(name.into());
    let alias = i.handle("storage::data", &[field("live")]).unwrap();
    let duplicate = i.handle("storage::data", &[field("live")]).unwrap();
    let plan = i.prepare(&q).unwrap();
    i.call("storage::append").unwrap();
    i.call("storage::append").unwrap();
    let historical = i
        .handle(
            "storage::data",
            &[field("history"), Projection::Index(0), field("value")],
        )
        .unwrap();
    let borrow = i.hold(Hold::Borrow, "device → storage::data.live");
    let copy = borrow.clone();
    drop(borrow);
    assert!(
        matches!(i.adopt(&plan),Err(Error::Blocked(paths)) if paths[0].contains("storage::data.live"))
    );
    assert_eq!(i.resolve(&alias).unwrap(), json!({"value":9}));
    drop(copy);
    i.adopt(&plan).unwrap();
    assert_eq!(i.resolve(&historical).unwrap(), 8);
    i.call("quality::rate").unwrap();
    i.call("storage::append").unwrap();
    assert_eq!(
        i.resolve(&alias).unwrap(),
        json!({"value":10,"confidence":10})
    );
    assert_eq!(i.resolve(&duplicate).unwrap(), i.resolve(&alias).unwrap());
    assert_eq!(
        i.value("storage::data").unwrap()["history"],
        json!([
            {"value":8,"confidence":9}, {"value":9,"confidence":9}, {"value":10,"confidence":10}
        ])
    );
    let score = i
        .handle("storage::data", &[field("live"), field("confidence")])
        .unwrap();
    let undo = i.prepare_rollback(&p, Migration::default()).unwrap();
    assert!(matches!(i.adopt(&undo),Err(Error::Blocked(paths)) if paths[0].contains("confidence")));
    assert_eq!(i.resolve(&score).unwrap(), 10);
    let drop_field = Migration::default().discard_field("storage::Point", "confidence");
    let undo = i.prepare_rollback(&p, drop_field).unwrap();
    i.adopt(&undo).unwrap();
    assert_eq!(i.resolve(&score), Err(Error::Stale));
    assert_eq!(i.resolve(&duplicate).unwrap(), json!({"value":10}));
    i.adopt(&i.prepare(&q).unwrap()).unwrap();
    assert_eq!(i.resolve(&score), Err(Error::Stale));
    assert_eq!(
        i.resolve(&alias).unwrap(),
        json!({"value":10,"confidence":9})
    );
}

const COUNTER: &str = r#"
module storage : sim
var total: i32 = 4
fn one() { total += 1 }
"#;

const CONVERSION: &str = r#"
module units : sim
use storage.*
fn scale(n: i32) -> i32 { n * 100 }
fn bad(n: i32) -> i32 { 1 / (n - 4) }
fn invalid(n: i32) -> i32 { total = 99; n }
"#;

#[test]
fn a_faux_migration_has_isolated_effects_and_failure_preserves_the_complete_instance() {
    let (p, q) = pair(COUNTER, CONVERSION);
    let mut i = Instance::new(&p).unwrap();
    let name = "storage::total";
    let previous = i.handle(name, &[]).unwrap();
    let conversion = |entry| Migration::default().convert(name, name, entry);
    let blocked = i.prepare_with(&q, conversion("units::invalid")).unwrap();
    assert!(matches!(i.adopt(&blocked), Err(Error::Blocked(_))));
    let fault = i.prepare_with(&q, conversion("units::bad")).unwrap();
    assert!(matches!(i.adopt(&fault),Err(Error::Failed(why)) if why.contains("DivideZero")));
    assert_eq!(i.resolve(&previous).unwrap(), 4);
    assert_eq!(i.generation(), 0);
    assert!(i.revision().same_program(&p));
    let plan = i.prepare_with(&q, conversion("units::scale")).unwrap();
    i.call("storage::one").unwrap();
    i.adopt(&plan).unwrap();
    assert_eq!(i.generation(), 1);
    assert_eq!(i.resolve(&previous), Err(Error::Stale));
    assert_eq!(i.value(name), Some(json!(500)));
}

#[test]
fn conversion_never_enters_a_service_through_a_layer_or_a_pure_callback() {
    let (base, next) = pair(COUNTER, r#"
        module converter : sim
        extern fn clock()->i32
        extern fn trusted(n:i32)->i32 pure
        fn step(n:i32)->i32 pure { n*2 }
        fn wrapped(n:i32)->i32 pure { step(n) }
        patch trace on wrapped at call step { around(n) { next(n)+clock() } }
        fn apply(n:i32,cb:fn(i32)->i32)->i32 pure { cb(n) }
        fn indirect(n:i32)->i32 pure { apply(n, fn(x:i32) { trusted(x) }) }
    "#);
    let name = "storage::total";
    let mut instance = Instance::new(&base).unwrap();
    for entry in ["converter::wrapped", "converter::indirect"] {
        let plan = instance.prepare_with(&next, Migration::default().convert(name, name, entry)).unwrap();
        let error = instance.adopt(&plan).unwrap_err();
        assert!(matches!(&error, Error::Blocked(paths) if paths.iter().any(|p| p.contains("迁移禁止执行"))), "{error:?}");
        assert_eq!(instance.generation(), 0);
        assert_eq!(instance.value(name), Some(json!(4)));
        assert!(instance.revision().same_program(&base));
    }
    let safe = instance.prepare_with(&next, Migration::default().convert(name, name, "converter::step")).unwrap();
    instance.adopt(&safe).unwrap();
    assert_eq!(instance.value(name), Some(json!(8)));
}

#[test]
fn only_an_explicit_preview_depends_on_the_observed_state_revision() {
    let (p, q) = pair(COUNTER, CONVERSION);
    let mut i = Instance::new(&p).unwrap();
    let mut other = Instance::new(&p).unwrap();
    let mut plan = i.prepare(&q).unwrap().into_owned();
    let fresh = i.prepare(&q).unwrap().into_owned();
    drop(q);
    let preview = i.json_preview(&mut plan).unwrap();
    assert_eq!(preview["resources"]["storage::total"], 4);
    assert_eq!(i.check_plan(&plan), Ok(()));
    i.call("storage::one").unwrap();
    assert_eq!(i.check_plan(&plan), Err(Error::Stale));
    let operation = i.hold(Hold::Callback, "store completion");
    assert_eq!(other.adopt(&plan), Err(Error::Invalid));
    assert_eq!(i.adopt(&plan), Err(Error::Stale));
    assert!(matches!(i.adopt(&fresh), Err(Error::Blocked(_))));
    drop(operation);
    i.adopt(&fresh).unwrap();
    assert_eq!(i.value("storage::total"), Some(json!(5)));
}

#[test]
fn persistent_captured_functions_block_at_the_exact_location_until_unbound() {
    let source = r#"
        module storage : sim
        struct Callbacks { items: [escaping fn(i32) -> i32] = [] }
        var hooks: Callbacks = default
        fn install(bias: i32) {
            let f: escaping fn(i32) -> i32 = fn(x: i32) { x + bias }
            hooks.items.push(f)
        }
        fn invoke(x: i32) -> i32 { let f = hooks.items[0]; f(x) }
        fn remove() { hooks.items.clear() }
    "#;
    let (p, q) = pair(source, "module delta : sim\nfn extra() -> i32 { 5 }");
    let mut i = Instance::new(&p).unwrap();
    let plan = i.prepare(&q).unwrap();
    assert!(plan.blockers().is_empty());
    i.invoke("storage::install", &[json!(7)]).unwrap();
    i.invoke("storage::install", &[json!(8)]).unwrap();
    let blocked = i.prepare(&q).unwrap();
    let paths = blocked.blockers();
    assert_eq!(paths.len(), 2, "{paths:?}");
    assert!(paths[0].contains("storage::hooks.items.0"));
    assert!(paths[1].contains("storage::hooks.items.1"));
    assert_eq!(i.adopt(&plan), Err(Error::Blocked(paths.to_owned())));
    assert_eq!(i.invoke("storage::invoke", &[json!(3)]).unwrap(), 10);
    i.call("storage::remove").unwrap();
    i.adopt(&plan).unwrap();
}

#[test]
fn ambiguous_root_moves_and_unavailable_history_are_not_silently_invented() {
    let (p, q) = pair(
        COUNTER,
        r#"
        module statistics : sim
        var samples: [i32] = []
        var count: i32 = 0
    "#,
    );
    let mut i = Instance::new(&p).unwrap();
    i.call("storage::one").unwrap();
    let ambiguous = Migration::default().relocate("storage::total", "statistics::count");
    let bad = i.prepare_with(&q, ambiguous).unwrap();
    assert!(matches!(i.adopt(&bad), Err(Error::Blocked(_))));
    let impossible = Migration::default().relocate("storage::total", "statistics::samples");
    let bad = i.prepare_with(&q, impossible).unwrap();
    assert!(matches!(i.adopt(&bad), Err(Error::Blocked(_))));
    let fresh = Migration::default().initialize("statistics::samples");
    i.adopt(&i.prepare_with(&q, fresh).unwrap()).unwrap();
    assert_eq!(i.value("statistics::samples"), Some(json!([])));
    assert_eq!(i.value("storage::total"), Some(json!(5)));
}

#[test]
fn only_real_pins_keep_retired_versions_and_images_alive() {
    let (p, q) = pair(COUNTER, CONVERSION);
    let mut i = Instance::new(&p).unwrap();
    let pin = i.pin("debugger");
    let watch = p.watch();
    drop(p);
    i.adopt(&i.prepare(&q).unwrap()).unwrap();
    assert!(watch.alive());
    assert_eq!(i.pins(), vec![(0, "debugger".to_owned())]);
    assert!(!pin.revision.same_program(i.revision()));
    drop(pin);
    assert!(!watch.alive());
    assert!(i.pins().is_empty());
    for iteration in 0..20 {
        let next = Revision::from_modules(q.modules()[..2].to_vec(), 2).unwrap();
        let watch = next.watch();
        i.adopt(&i.prepare_rollback(&next, Migration::default()).unwrap())
            .unwrap();
        drop(next);
        assert!(watch.alive());
        i.adopt(&i.prepare(&q).unwrap()).unwrap();
        assert!(!watch.alive());
        assert_eq!(i.generation(), 3 + iteration * 2);
    }
}

#[test]
fn branch_uses_mock_and_promotion_rechecks_the_live_state() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let (p, q) = pair(
        COUNTER,
        r#"
        module io : sim
        use storage.*
        extern fn receive() -> i32
        fn read() { total += receive() }
    "#,
    );
    let mut i = Instance::new(&p).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let track = calls.clone();
    i.set_extern_handler(Some(Arc::new(move |name, _| {
        assert_eq!(name, "io::receive");
        track.fetch_add(1, Ordering::SeqCst);
        Some(Ok(json!(7)))
    })));
    let mut plan = i.prepare(&q).unwrap();
    i.preview(&mut plan).unwrap();
    let mut no_io = i.trial(&plan, None).unwrap();
    assert!(matches!(
        no_io.invoke("io::read", &[]),
        Err(Error::Unavailable(_))
    ));
    assert!(matches!(i.promote(&no_io), Err(Error::Unavailable(_))));
    let mut trial = i
        .trial(&plan, Some(Arc::new(|_, _| Some(Ok(json!(100))))))
        .unwrap();
    trial.invoke("io::read", &[]).unwrap();
    assert_eq!(trial.value("storage::total"), Some(json!(104)));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    i.call("storage::one").unwrap();
    i.promote(&trial).unwrap();
    assert_eq!(i.value("storage::total"), Some(json!(5)));
    i.call("io::read").unwrap();
    assert_eq!(i.value("storage::total"), Some(json!(12)));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(i.promote(&trial), Err(Error::Stale));
}

#[test]
fn non_prefix_changes_validate_origins_before_reusing_live_roots_and_extended_fields() {
    use faux_pipeline::release::Release;
    let files = faux::library::complete(vec![
        SourceFile {
            path: "base.fox".into(),
            text: DATA.into(),
            is_mod: false,
        },
        SourceFile {
            path: "fields.fox".into(),
            text: FIELDS.into(),
            is_mod: true,
        },
    ]);
    let release = Release::compile(&files).unwrap();
    let original = Revision::from_release(&release).unwrap();
    let mut i = Instance::new(&original).unwrap();
    i.call("quality::rate").unwrap();
    let change = release
        .change(&json!([
            {"remove":"quality"},
            {"add":FIELDS.replace("= 9","= 27"),"path":"new-origin.fox"}
        ]))
        .unwrap();
    let target = release.derive(&change).unwrap();
    let next = Revision::from_release(&target).unwrap();
    assert!(
        matches!(i.prepare_change(&release,&change,&next,Migration::default()),Err(Error::Blocked(why)) if why[0].contains("confidence"))
    );
    assert_eq!(i.value("storage::data").unwrap()["live"]["confidence"], 10);
    let reset = Migration::default().initialize("storage::data");
    let plan = i.prepare_change(&release, &change, &next, reset).unwrap();
    i.adopt(&plan).unwrap();
    assert_eq!(i.value("storage::data").unwrap()["live"]["confidence"], 27);
}

#[test]
fn same_root_text_with_a_replaced_transitive_dependency_requires_a_mapping() {
    use faux_pipeline::release::Release;
    let release = |factor| {
        Release::compile(&[
        SourceFile { path:"unit.fox".into(), text:format!("module unit : sim\nfn factor() -> i32 {{ {factor} }}"), is_mod:false },
        SourceFile { path:"reading.fox".into(), text:"module reading : sim\nuse unit.*\nfn count() -> i32 { factor() }".into(), is_mod:false },
        SourceFile { path:"ledger.fox".into(), text:"module ledger : sim\nuse reading.*\nvar total:i32 = 0\nfn collect() { total += count() }".into(), is_mod:false },
    ]).unwrap()
    };
    let old = release(1);
    let next = release(100);
    let key = "ledger::total";
    let old_origin = old.inspect(key).unwrap()["origin"]["change"].clone();
    assert_ne!(old_origin, next.inspect(key).unwrap()["origin"]["change"]);
    assert!(
        matches!(Migration::default().validate_origins(&old,&next), Err(Error::Blocked(why)) if why[0].contains(key))
    );
    Migration::default()
        .initialize(key)
        .validate_origins(&old, &next)
        .unwrap();
}

#[test]
fn relocated_root_keeps_nested_handles_but_a_new_homonym_does_not() {
    use faux_pipeline::release::Release;
    let source = SourceFile {
        path: "base.fox".into(),
        text: "module storage : sim\nstruct Point { value:i32 }".into(),
        is_mod: false,
    };
    let base = Release::compile(&[source]).unwrap();
    let field = Projection::Field("value".into());
    let original = "module first : sim\nuse storage.*\nvar point:Point=Point { value:4 }";
    let first = base.edit(&json!([{"add":original}])).unwrap();
    let change = first.change(&json!([
        {"remove":"first"},
        {"add":"module second : sim\nuse storage.*\nvar point:Point=default\nfn add(){point.value+=1}"}
    ])).unwrap();
    let second = first.derive(&change).unwrap();
    let a = Revision::from_release(&first).unwrap();
    let b = Revision::from_release(&second).unwrap();
    let mut instance = Instance::new(&a).unwrap();
    let old = instance.handle("first::point", &[field]).unwrap();
    let migration = Migration::default().relocate("first::point", "second::point");
    let plan = instance
        .prepare_change(&first, &change, &b, migration)
        .unwrap();
    instance.adopt(&plan).unwrap();
    instance.call("second::add").unwrap();
    assert_eq!(instance.resolve(&old).unwrap(), 5);
    let change = second.change(&json!([{"add":original}])).unwrap();
    let third = Revision::from_release(&second.derive(&change).unwrap()).unwrap();
    let plan = instance
        .prepare_change(&second, &change, &third, Migration::default())
        .unwrap();
    instance.adopt(&plan).unwrap();
    assert_eq!(instance.value("first::point"), Some(json!({"value":4})));
    assert_eq!(instance.resolve(&old).unwrap(), 5);
}

#[test]
fn a_converter_must_bind_the_original_meaning_of_a_compact_enum_tag() {
    let (base, next) = pair(
        r#"
module inventory : sim
enum Grade { Base, Plus }
var grade:Grade=Grade.Base
"#,
        r#"
module units : sim
use inventory.*
enum Wrong { Plus, Base }
enum Legacy { Base, Plus }
fn wrong(g:Wrong)->Grade { match g { Wrong.Base => Grade.Base, Wrong.Plus => Grade.Plus } }
fn upgrade(g:Legacy)->Grade { match g { Legacy.Base => Grade.Plus, Legacy.Plus => Grade.Base } }
"#,
    );
    let mut i = Instance::new(&base).unwrap();
    let name = "inventory::grade";
    let plan = |entry| Migration::default().convert(name, name, entry);
    assert_eq!(i.value(name).unwrap(), json!({"$tag":0}));
    let invalid = i.prepare_with(&next, plan("units::wrong")).unwrap();
    let result = i.adopt(&invalid);
    assert!(matches!(result, Err(Error::Blocked(_))), "{result:?}");
    assert_eq!(i.value(name).unwrap(), json!({"$tag":0}));
    let valid = i.prepare_with(&next, plan("units::upgrade")).unwrap();
    i.adopt(&valid).unwrap();
    assert_eq!(i.value(name).unwrap(), json!({"$tag":1}));
}

#[test]
fn module_only_revisions_keep_the_event_origins_supplied_with_a_change() {
    use faux_pipeline::release::Release;
    let notice = r#"module notice : sim
use std.game.*
struct Mark { id:i32 }
impl Event for Mark {}
fn send() { emit(Mark {id:8}) }"#;
    let base = Release::compile(&[
        SourceFile {
            path: "protocol.fox".into(),
            text: "module std.game : sim\ninterface Event {}\nextern fn emit<T: Event>(value:T)"
                .into(),
            is_mod: false,
        },
        SourceFile {
            path: "notice.fox".into(),
            text: notice.into(),
            is_mod: true,
        },
    ])
    .unwrap();
    let change = base
        .change(&json!([
            {"remove":"notice"},
            {"add":notice.replace("id:8", "id:80")}
        ]))
        .unwrap();
    let next = base.derive(&change).unwrap();
    let bare = |release: &Release| {
        Revision::from_modules(release.modules().to_vec(), release.hosts()).unwrap()
    };
    let previous = bare(&base);
    let conflict = |p: &String| p.contains("notice::Mark") && p.contains("同名异源");
    for candidate in [bare(&next), Revision::from_release(&next).unwrap()] {
        let mut live = Instance::new(&previous).unwrap();
        let before = live
            .prepare_change(&base, &change, &candidate, Migration::default())
            .unwrap()
            .into_owned();
        assert!(before.blockers().is_empty());
        let branch = live.trial(&before, None).unwrap();
        live.call("notice::send").unwrap();
        assert_eq!(live.events()[0].value["id"], 8);
        let mut pending = live
            .prepare_change(&base, &change, &candidate, Migration::default())
            .unwrap();
        assert!(
            pending.blockers().iter().any(conflict),
            "{:?}",
            pending.blockers()
        );
        for result in [
            live.preview(&mut pending),
            live.trial(&before, None).map(drop),
            live.promote(&branch),
            live.adopt(&before),
        ] {
            assert!(
                matches!(&result, Err(Error::Blocked(reasons)) if reasons.iter().any(conflict)),
                "{result:?}"
            );
            assert_eq!(live.generation(), 0);
            assert_eq!(live.events()[0].value["id"], 8);
        }
        live.drain_and_adopt(
            &before,
            std::time::Instant::now() + std::time::Duration::from_secs(5),
            |_| Ok(()),
        )
        .unwrap();
        assert!(live.events().is_empty());
        live.call("notice::send").unwrap();
        assert_eq!(live.events()[0].value["id"], 80);
    }
}
