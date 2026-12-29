use faux::SourceFile;
use faux_exec::model::Projection;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{
    evolution::{Error, Migration, Revision},
    release::{Change, Release},
};
use serde_json::json;

const OLD: &str = include_str!("../../examples/evolving/sensor.fx");
const NEXT: &str = include_str!("../../examples/evolving/sensor_update.fx");

fn versions() -> (Release, Change, Release) {
    let sources = faux::library::complete(vec![
        SourceFile {
            path: "base.fx".into(),
            text: "module base : sim\nuse std.game.*\nfn ready()->bool { true }".into(),
            is_mod: false,
        },
        SourceFile {
            path: "sensor.fx".into(),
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
        assert!(
            matches!(live.prepare(next.clone(),Migration::default()),Err(Error::Blocked(paths)) if paths[0].contains("同名异源"))
        );
        assert!(matches!(
            reference.prepare_change(&base, &change, &revision, Migration::default()),
            Err(Error::Blocked(_))
        ));
        let valid = migrate("sensor::scale").discard(tag);
        for migration in [
            migrate("sensor::scale"),
            valid.clone().relocate(marker, label),
            valid.clone().relocate(reading, label),
            valid.clone().discard(marker),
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
        assert!(live.resolve(&callback).is_ok());
        let json_mapping = json!([
            {"convert":[reading,reading,"sensor::scale"]},{"relocate":[marker,label]},{"discard":tag}
        ]);
        let mut plan = live
            .prepare(next.clone(), serde_json::from_value(json_mapping).unwrap())
            .unwrap();
        let prepared = reference
            .prepare_change(&base, &change, &revision, valid)
            .unwrap();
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
        assert_eq!(live.resolve(&value), Err(Error::Stale));
        assert_eq!(reference.resolve(&prior), Err(Error::Stale));
        assert_eq!(live.resolve(&callback), Err(Error::Stale));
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
