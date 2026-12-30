#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::SourceFile;
use faux_exec::model::Projection;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{
    evolution::{Error, Migration, Revision},
    release::{Change, Release},
};
use serde_json::json;

const OLD: &str = include_str!("../../examples/evolving/sensor.fox");
const NEXT: &str = include_str!("../../examples/evolving/sensor_update.fox");

fn versions() -> (Release, Change, Release) {
    let sources = faux::library::complete(vec![
        // 迁移实验显式提供组件协议，编译器无需内嵌它。
        support::runner(),
        SourceFile {
            path: "base.fox".into(),
            text: "module base : sim\nuse std.game.*\nfn ready()->bool { true }".into(),
            is_mod: false,
        },
        SourceFile {
            path: "sensor.fox".into(),
            text: OLD.into(),
            is_mod: true,
        },
    ]);
    let base = Release::compile(&sources).unwrap();
    let change = base
        .change(&json!([{"remove":"sensor"},{"add":NEXT}]))
        .unwrap();
    let next = base.derive(&change).unwrap();
    (base, change, next)
}

#[test]
fn relocating_into_a_discarded_component_name_only_preserves_the_source_installation() {
    let (base, _, _) = versions();
    let change = base
        .change(&json!([{"remove":"sensor"},{"add":r#"
module sensor : sim
use std.game.*
struct Reading { rank:i32 }
impl Component for Reading {}
"#}]))
        .unwrap();
    let next = base.derive(&change).unwrap();
    let revision = Revision::from_release(&next).unwrap();
    let cache = std::env::temp_dir().join(format!("faux-component-reuse-{}", std::process::id()));
    let source = "sensor::Marker";
    let target = "sensor::Reading";
    let move_only = Migration::default()
        .discard("sensor::Tag")
        .relocate(source, target);
    for profile in [Profile::Interpreter, Profile::Jit] {
        let executable =
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap();
        let mut live = Instance::new(executable).unwrap();
        let mut reference = base.instantiate().unwrap();
        let id = live.invoke("sensor::create", &[json!(6)]).unwrap();
        assert_eq!(reference.invoke("sensor::create", &[json!(6)]).unwrap(), id);
        let id = id.as_u64().unwrap();
        let from = live.component_handle(id, source, &[]).unwrap();
        let retired = live.component_handle(id, target, &[]).unwrap();
        let old_from = reference.component_handle(id, source, &[]).unwrap();
        let old_retired = reference.component_handle(id, target, &[]).unwrap();
        let ambiguous = live.prepare(next.clone(), move_only.clone()).unwrap();
        let other = reference
            .prepare_change(&base, &change, &revision, move_only.clone())
            .unwrap();
        assert!(matches!(live.adopt(ambiguous), Err(Error::Blocked(_))));
        assert!(matches!(reference.adopt(&other), Err(Error::Blocked(_))));
        assert_eq!(live.resolve(&retired).unwrap(), json!({"value":6}));
        assert_eq!(live.resolve(&retired), reference.resolve(&old_retired));
        let migration = move_only.clone().discard(target);
        let plan = live.prepare(next.clone(), migration.clone()).unwrap();
        let other = reference
            .prepare_change(&base, &change, &revision, migration)
            .unwrap();
        live.adopt(plan).unwrap();
        reference.adopt(&other).unwrap();
        assert_eq!(live.resolve(&from).unwrap(), json!({"rank":7}));
        assert_eq!(live.resolve(&from), reference.resolve(&old_from));
        assert_eq!(live.resolve(&retired), Err(Error::Stale));
        assert_eq!(reference.resolve(&old_retired), Err(Error::Stale));
        assert_eq!(live.root_index(), reference.root_index());
        assert_eq!(
            live.root_index()["entities"][id.to_string()],
            json!({target:target})
        );
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn batch_conversion_reads_every_installation_at_the_publish_boundary() {
    const ROWS: u64 = 128;
    let (base, change, next) = versions();
    let revision = Revision::from_release(&next).unwrap();
    let cache = std::env::temp_dir().join(format!("faux-component-batch-{}", std::process::id()));
    let reading = "sensor::Reading";
    let migration = Migration::default()
        .convert(reading, reading, "sensor::scale")
        .relocate("sensor::Marker", "sensor::Label")
        .discard("sensor::Tag");
    let mut reference = base.instantiate().unwrap();
    let plan = reference
        .prepare_change(&base, &change, &revision, migration.clone())
        .unwrap();
    let inputs: Vec<_> = (0..ROWS)
        .map(|n| {
            let id = reference.invoke("sensor::create", &[json!(n)]).unwrap();
            (n, id.as_u64().unwrap())
        })
        .collect();
    let started = std::time::Instant::now();
    reference.adopt(&plan).unwrap();
    eprintln!("reference {ROWS} rows {:?}", started.elapsed());
    for profile in [Profile::Interpreter, Profile::Jit] {
        let executable =
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap();
        let mut live = Instance::new(executable).unwrap();
        let plan = live.prepare(next.clone(), migration.clone()).unwrap();
        for &(n, id) in &inputs {
            assert_eq!(live.invoke("sensor::create", &[json!(n)]).unwrap(), id);
        }
        faux_vm::count::start();
        let started = std::time::Instant::now();
        live.adopt(&plan).unwrap();
        let elapsed = started.elapsed();
        let stats = faux_vm::count::take();
        eprintln!("{profile:?} {ROWS} rows {elapsed:?}");
        if faux_vm::count::ENABLED {
            match profile {
                Profile::Interpreter => {
                    assert_eq!(stats.regions["sensor::scale"], stats.ops);
                    assert!(stats.ops >= ROWS && stats.ops % ROWS == 0);
                }
                Profile::Jit => assert!(stats.ops == 0 && stats.native_calls == ROWS, "{stats:?}"),
            }
        }
        for &(n, id) in &inputs {
            let value = live.component_handle(id, reading, &[]).unwrap();
            let other = reference.component_handle(id, reading, &[]).unwrap();
            assert_eq!(live.resolve(&value), reference.resolve(&other));
            assert_eq!(live.resolve(&value).unwrap(), json!({"value": n * 100}));
        }
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn component_relocations_keep_aliases_conversions_renew_installations_and_discard_drops_closures() {
    let (base, change, next) = versions();
    let revision = Revision::from_release(&next).unwrap();
    let cache = std::env::temp_dir().join(format!("faux-component-changes-{}", std::process::id()));
    let reading = "sensor::Reading";
    let marker = "sensor::Marker";
    let label = "sensor::Label";
    let tag = "sensor::Tag";
    let migrate = |entry| {
        Migration::default()
            .convert(reading, reading, entry)
            .relocate(marker, label)
    };
    for profile in [Profile::Interpreter, Profile::Jit] {
        let executable =
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap();
        let mut live = Instance::new(executable).unwrap();
        let mut reference = base.instantiate().unwrap();
        let mut create = |n| {
            let id = live.invoke("sensor::create", &[json!(n)]).unwrap();
            assert_eq!(reference.invoke("sensor::create", &[json!(n)]).unwrap(), id);
            id.as_u64().unwrap()
        };
        let first = create(2);
        let second = create(5);
        let original = live.snapshot().entities;
        let value = live.component_handle(first, reading, &[]).unwrap();
        let prior = reference.component_handle(first, reading, &[]).unwrap();
        let rank = [Projection::Field("rank".into())];
        let alias = live.component_handle(first, marker, &rank).unwrap();
        let old_alias = reference.component_handle(first, marker, &rank).unwrap();
        let callback = live.component_handle(second, tag, &[]).unwrap();
        let old_callback = reference.component_handle(second, tag, &[]).unwrap();
        let roots = live.root_index();
        assert_eq!(roots, reference.root_index());
        assert_eq!(roots["version"], base.version());
        assert_eq!(roots["generation"], 0);
        for birth in [first, second] {
            assert_eq!(
                roots["entities"][birth.to_string()],
                json!({reading:reading, marker:marker, tag:tag})
            );
        }
        for instance in [
            live.stored_blockers(&Migration::default()),
            reference.stored_blockers(&Migration::default()),
        ] {
            assert_eq!(instance.len(), 2);
            for (path, id) in instance.iter().zip([first, second]) {
                assert!(path.starts_with(&format!("{id}.{tag}.notify → ")), "{path}");
            }
        }
        assert!(live.closures().ids().is_empty() && reference.closures().ids().is_empty());
        assert!(
            matches!(live.prepare(next.clone(),Migration::default()),Err(Error::Blocked(paths)) if paths[0].contains("同名异源"))
        );
        assert!(matches!(
            reference.prepare_change(&base, &change, &revision, Migration::default()),
            Err(Error::Blocked(_))
        ));
        let valid = migrate("sensor::scale").discard(tag);
        assert!(live.stored_blockers(&valid).is_empty());
        assert!(reference.stored_blockers(&valid).is_empty());
        for migration in [
            migrate("sensor::scale"),
            valid.clone().relocate(marker, label),
            valid.clone().relocate(reading, label),
            valid.clone().discard(marker),
            valid.clone().discard_field(marker, "rank"),
            Migration::default()
                .convert(reading, reading, "sensor::scale")
                .discard(tag),
            Migration::default()
                .convert(reading, reading, "sensor::scale")
                .relocate(marker, reading)
                .discard(tag),
        ] {
            let plan = live.prepare(next.clone(), migration.clone()).unwrap();
            let other = reference
                .prepare_change(&base, &change, &revision, migration)
                .unwrap();
            assert!(matches!(live.adopt(plan), Err(Error::Blocked(_))));
            assert!(matches!(reference.adopt(&other), Err(Error::Blocked(_))));
            assert_eq!(live.snapshot().entities, original);
        }
        // 第二行故障，第一行已经成功转换，但不能部分发布。
        let failure = migrate("sensor::fail").discard(tag);
        let bad = live.prepare(next.clone(), failure.clone()).unwrap();
        let other = reference
            .prepare_change(&base, &change, &revision, failure)
            .unwrap();
        let path = format!("{second}.{reading}");
        assert!(
            matches!(live.adopt(bad),Err(Error::Failed(why)) if why.contains(&path)&&why.contains("DivideZero"))
        );
        assert!(
            matches!(reference.adopt(&other),Err(Error::Failed(why)) if why.contains(&path)&&why.contains("DivideZero"))
        );
        assert_eq!(live.generation(), 0);
        assert_eq!(live.snapshot().entities, original);
        assert_eq!(live.resolve(&value), reference.resolve(&prior));
        assert_eq!(live.resolve(&alias).unwrap(), 3);
        let retained = live.resolve(&callback).unwrap()["notify"]["$closure"]
            .as_u64()
            .unwrap();
        let other = reference.resolve(&old_callback).unwrap()["notify"]["$closure"]
            .as_u64()
            .unwrap();
        let json_mapping = json!([
            {"convert":[reading,reading,"sensor::scale"]},{"relocate":[marker,label]},{"discard":tag}
        ]);
        let mut plan = live
            .prepare(next.clone(), serde_json::from_value(json_mapping).unwrap())
            .unwrap();
        let prepared = reference
            .prepare_change(&base, &change, &revision, valid)
            .unwrap();
        // 丢弃组件不能回收已交给宿主的闭包。释放后可重试同一计划。
        let pinned = |paths: &[String]| {
            paths
                .iter()
                .any(|p| p.contains("Closure") && p.contains(&format!("{second}.{tag}.notify → ")))
        };
        assert!(matches!(live.preview(&mut plan), Err(Error::Blocked(paths)) if pinned(&paths)));
        assert!(matches!(reference.adopt(&prepared), Err(Error::Blocked(paths)) if pinned(&paths)));
        assert_eq!(live.snapshot().entities, original);
        live.closures().release(retained).unwrap();
        reference.closures().release(other).unwrap();
        faux_vm::count::start();
        let preview = live.preview(&mut plan).unwrap();
        let stats = faux_vm::count::take();
        if faux_vm::count::ENABLED {
            match profile {
                Profile::Interpreter => {
                    assert!(stats.regions.contains_key("sensor::scale") && stats.ops > 0)
                }
                Profile::Jit => assert!(stats.ops == 0 && stats.native_calls == 2, "{stats:?}"),
            }
        }
        assert_eq!(live.snapshot().entities, original);
        live.adopt(plan).unwrap();
        reference.adopt(&prepared).unwrap();
        assert_eq!(live.snapshot().entities, preview.entities);
        let updated = live.root_index();
        assert_eq!(updated, reference.root_index());
        assert_eq!(updated["version"], next.version());
        assert_eq!(updated["generation"], 1);
        for birth in [first, second] {
            assert_eq!(
                updated["entities"][birth.to_string()],
                json!({reading:reading,label:label})
            );
        }
        assert_eq!(live.resolve(&value), Err(Error::Stale));
        assert_eq!(reference.resolve(&prior), Err(Error::Stale));
        assert_eq!(live.resolve(&callback), Err(Error::Stale));
        assert_eq!(reference.resolve(&old_callback), Err(Error::Stale));
        {
            let lease = live.borrow_handle(&alias, "stream").unwrap();
            let other = reference.borrow_handle(&old_alias, "stream").unwrap();
            assert_eq!(lease.origin(), format!("stream → {first}.{label}.rank"));
            assert_eq!(lease.origin(), other.origin());
        }
        for (birth, n) in [(first, 2), (second, 5)] {
            let live_value = live.component_handle(birth, reading, &[]).unwrap();
            let old_value = reference.component_handle(birth, reading, &[]).unwrap();
            assert_eq!(live.resolve(&live_value), reference.resolve(&old_value));
            assert_eq!(live.resolve(&live_value).unwrap(), json!({"value":n*100}));
            let tag = live.component_handle(birth, label, &[]).unwrap();
            assert_eq!(live.resolve(&tag).unwrap(), json!({"rank":n+1,"weight":9}));
            assert_eq!(live.snapshot().entities[&birth].len(), 2);
        }
        let mut restored =
            Instance::restore(live.executable().clone(), live.checkpoint().unwrap()).unwrap();
        live.invoke("sensor::advance", &[]).unwrap();
        reference.call("sensor::advance").unwrap();
        restored.invoke("sensor::advance", &[]).unwrap();
        assert_eq!(live.snapshot().entities, restored.snapshot().entities);
        assert_eq!(live.resolve(&alias).unwrap(), 12);
        assert_eq!(live.resolve(&alias), reference.resolve(&old_alias));
        let remove = next.change(&json!([{"remove":"sensor"}])).unwrap();
        let empty = next.derive(&remove).unwrap();
        let empty_revision = Revision::from_release(&empty).unwrap();
        let drop_all = Migration::default().discard(label).discard(reading);
        live.adopt(live.prepare(empty.clone(), drop_all.clone()).unwrap())
            .unwrap();
        let unload = reference
            .prepare_change(&next, &remove, &empty_revision, drop_all)
            .unwrap();
        reference.adopt(&unload).unwrap();
        assert_eq!(live.resolve(&alias), Err(Error::Stale));
        assert_eq!(reference.resolve(&old_alias), Err(Error::Stale));
        assert_eq!(live.snapshot().entities.len(), 2);
        assert!(
            live.snapshot()
                .entities
                .values()
                .all(|parts| parts.is_empty())
        );
        live.adopt(live.prepare(base.clone(), Migration::default()).unwrap())
            .unwrap();
        assert_eq!(live.resolve(&alias), Err(Error::Stale));
        assert_eq!(live.resolve(&callback), Err(Error::Stale));
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn cancellation_during_conversion_or_immediately_before_publication_keeps_live_objects() {
    const ROWS: u64 = 12;
    let (base, change, next) = versions();
    let revision = Revision::from_release(&next).unwrap();
    let roots = revision.loaded().program.config.resources.len() as u64;
    let reading = "sensor::Reading";
    let migration = Migration::default()
        .convert(reading, reading, "sensor::scale")
        .relocate("sensor::Marker", "sensor::Label")
        .discard("sensor::Tag");
    let mut reference = base.instantiate().unwrap();
    let mut plan = reference
        .prepare_change(&base, &change, &revision, migration.clone())
        .unwrap();
    let mut ids = Vec::new();
    for n in 1..=ROWS {
        ids.push(
            reference
                .invoke("sensor::create", &[json!(n)])
                .unwrap()
                .as_u64()
                .unwrap(),
        );
    }
    let handle = reference.component_handle(ids[0], reading, &[]).unwrap();
    let stop = |checks_before_cancel: u64| {
        let checks = std::cell::Cell::new(0u64);
        move || checks.replace(checks.get() + 1) >= checks_before_cancel
    };
    // 前半段只核对组件与根，后半段按每个实际安装各调用一次转换。
    let prepared = ROWS + roots;
    let points = [
        (0, 0),
        (ROWS / 2, 0),
        (prepared, 0),
        (prepared + ROWS / 2, ROWS / 2),
        (prepared + ROWS, ROWS),
    ];
    for (at, _) in points {
        assert_eq!(
            reference.adopt_cancellable(&plan, stop(at)),
            Err(Error::Cancelled)
        );
        assert_eq!(reference.generation(), 0);
        assert_eq!(reference.resolve(&handle).unwrap(), json!({"value":1}));
    }
    reference.preview(&mut plan).unwrap();
    assert_eq!(
        reference.adopt_cancellable(&plan, || true),
        Err(Error::Cancelled)
    );
    reference.adopt(&plan).unwrap();
    assert_eq!(
        reference.adopt_cancellable(&plan, || true),
        Err(Error::Stale)
    );
    let dir = std::env::temp_dir().join(format!("faux-component-stop-{}", std::process::id()));
    for mode in [Profile::Interpreter, Profile::Jit] {
        let exe = Executable::build_program(base.clone(), Default::default(), &dir, mode).unwrap();
        let mut instance = Instance::new(exe).unwrap();
        let plan = instance.prepare(next.clone(), migration.clone()).unwrap();
        let mut other = Instance::shared(instance.executable().clone()).unwrap();
        assert_eq!(other.adopt_cancellable(&plan, || true), Err(Error::Invalid));
        for n in 1..=ROWS {
            assert_eq!(
                instance.invoke("sensor::create", &[json!(n)]).unwrap(),
                ids[n as usize - 1]
            );
        }
        let handle = instance.component_handle(ids[0], reading, &[]).unwrap();
        let old = instance.snapshot();
        let lease = instance.borrow_handle(&handle, "pending").unwrap();
        assert!(matches!(
            instance.adopt_cancellable(&plan, || true),
            Err(Error::Blocked(_))
        ));
        drop(lease);
        let mut half = 0;
        for (at, after) in points {
            faux_vm::count::start();
            let result = instance.adopt_cancellable(&plan, stop(at));
            let stats = faux_vm::count::take();
            assert_eq!(result, Err(Error::Cancelled));
            assert_eq!(instance.generation(), 0);
            assert_eq!(instance.snapshot().entities, old.entities);
            assert_eq!(instance.resolve(&handle).unwrap(), json!({"value":1}));
            if faux_vm::count::ENABLED {
                match mode {
                    Profile::Jit => assert_eq!(stats.native_calls, after),
                    Profile::Interpreter if after == 0 => assert_eq!(stats.ops, 0),
                    Profile::Interpreter if after == ROWS => assert_eq!(stats.ops, 2 * half),
                    Profile::Interpreter => {
                        assert!(stats.ops > 0);
                        half = stats.ops;
                    }
                }
            }
        }
        instance.adopt(&plan).unwrap();
        assert_eq!(
            instance.adopt_cancellable(&plan, || true),
            Err(Error::Stale)
        );
        assert_eq!(instance.resolve(&handle), Err(Error::Stale));
        for &id in &ids {
            let h = instance.component_handle(id, reading, &[]).unwrap();
            let r = reference.component_handle(id, reading, &[]).unwrap();
            assert_eq!(instance.resolve(&h), reference.resolve(&r));
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn edited_column_checks_evaluate_the_receiver_once_and_treat_stale_entities_as_missing() {
    use faux::{code::Value, library, run::Session};

    let sources = |body: &str| {
        library::complete(vec![
            support::runner(),
            SourceFile {
                path: "sales.fox".into(),
                is_mod: false,
                text: format!(
                    r#"module sales : sim
                use std.game
                struct Entity {{ n:i32 }}
                fn Entity.has(self:Entity)->bool pure {{ self.n > 0 }}
                struct Cost {{ n:i32 }}
                impl game.Component for Cost {{}}
                var probes:i32 = 0
                fn sample(id:game.Entity)->game.Entity touches probes {{ probes += 1; id }}
                fn present(id:game.Entity)->bool touches probes,Cost {body}
                fn run()->i32 {{
                    let row = Entity {{ n:7 }}
                    if not row.has() {{ return -1 }}
                    let id = game.spawn()
                    if present(id) {{ return -2 }}
                    id.add(Cost {{ n:2 }})
                    if not present(id) {{ return -3 }}
                    id.remove::<Cost>()
                    if present(id) {{ return -4 }}
                    id.add(Cost {{ n:4 }})
                    game.destroy(id)
                    if present(id) {{ return -5 }}
                    probes
                }}"#
                ),
            },
        ])
    };
    let body = "{ sample(id).has::<Cost>() }";
    let mut legacy = Session::new(faux::build(&sources(body)).unwrap().code, &[]).unwrap();
    assert_eq!(legacy.call("sales.run", vec![]).unwrap(), Value::Int(4));
    let base = Release::compile(&sources("{ false }")).unwrap();
    let edited = base
        .edit(&json!([{"revise":"sales::present", "body":body}]))
        .unwrap();
    let next = Release::decode(&edited.encode().unwrap()).unwrap();
    let mut reference = next.instantiate().unwrap();
    let cache = std::env::temp_dir().join(format!("faux-optional-column-{}", std::process::id()));
    let build = |program, profile| {
        Instance::new(
            Executable::build_program(program, Default::default(), &cache, profile).unwrap(),
        )
        .unwrap()
    };
    let mut full = build(next.clone(), Profile::Interpreter);
    let mut changed = [Profile::Interpreter, Profile::Jit].map(|profile| {
        let mut instance = build(base.clone(), profile);
        let plan = instance.prepare(next.clone(), Default::default()).unwrap();
        match profile {
            Profile::Interpreter => assert!(plan.report().bytecode.contains_key("sales::present")),
            Profile::Jit => assert!(plan.report().compiled.contains("sales::present")),
        }
        instance.adopt(plan).unwrap();
        instance
    });
    for expected in [4, 8] {
        assert_eq!(reference.invoke("sales::run", &[]).unwrap(), expected);
        assert_eq!(full.invoke("sales::run", &[]).unwrap(), expected);
        for live in &mut changed {
            assert_eq!(live.invoke("sales::run", &[]).unwrap(), expected);
            assert_eq!(live.snapshot().entities, full.snapshot().entities);
        }
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn each_installed_value_is_checked_before_a_converter_reads_a_registry_id() {
    let catalogue = r#"module catalogue : sim
use std.game.*
registry Price:i32
define Price.basic=1
struct Item { id:Id<Price> }
impl Component for Item {}
fn record(id:Id<Price>)->Entity { spawn(Item{id:id}) }
fn read()->i32 { var cost=0; for (_,item) in query1::<&Item>() { cost+=Price[item.id] }; cost }
"#;
    let registration = "module second : sim\nuse catalogue.*\ndefine Price.special=7";
    let base = Release::compile(&faux::library::complete(vec![
        support::runner(),
        SourceFile {
            path: "base.fox".into(),
            text: catalogue.into(),
            is_mod: false,
        },
        SourceFile {
            path: "second.fox".into(),
            text: registration.into(),
            is_mod: true,
        },
    ]))
    .unwrap();
    let change = base
        .change(&json!([
            {"remove":"second"},
            {"add":registration.replace("=7", "=9")},
            {"add":"module upgrade : sim\nuse catalogue.*\nfn copy(item:Item)->Item { item }"}
        ]))
        .unwrap();
    let next = base.derive(&change).unwrap();
    let revision = Revision::from_release(&next).unwrap();
    let item = "catalogue::Item";
    let migration = Migration::default().convert(item, item, "upgrade::copy");
    let dir = std::env::temp_dir().join(format!("faux-item-registry-{}", std::process::id()));
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &dir, profile).unwrap();
        let mut live = Instance::new(exe).unwrap();
        let mut reference = base.instantiate().unwrap();
        let plan = live.prepare(next.clone(), migration.clone()).unwrap();
        let other = reference
            .prepare_change(&base, &change, &revision, migration.clone())
            .unwrap();
        let mut id = 0;
        for key in ["basic", "special"] {
            let value = live.invoke("catalogue::record", &[json!(key)]).unwrap();
            assert_eq!(
                reference
                    .invoke("catalogue::record", &[json!(key)])
                    .unwrap(),
                value
            );
            id = value.as_u64().unwrap();
        }
        let handle = live.component_handle(id, item, &[]).unwrap();
        faux_vm::count::start();
        let result = live.adopt(plan);
        let stats = faux_vm::count::take();
        assert_eq!(result, reference.adopt(&other));
        assert!(
            matches!(&result, Err(Error::Blocked(why)) if why.iter().any(|s|
            s.contains(&format!("{id}.{item}.id")) && s.contains("special"))),
            "{result:?}"
        );
        assert_eq!((stats.native_calls, stats.ops), (0, 0));
        assert_eq!(live.resolve(&handle).unwrap()["id"], "special");
        assert_eq!(live.invoke("catalogue::read", &[]).unwrap(), 8);
        assert_eq!(reference.invoke("catalogue::read", &[]).unwrap(), 8);
    }
    std::fs::remove_dir_all(dir).unwrap();
}
