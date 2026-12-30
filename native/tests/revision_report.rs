use faux::SourceFile;
use faux_exec::abi::Fact;
use faux_native::delivery::{Executable, Profile};
use faux_pipeline::release::Release;
use serde_json::json;

#[test]
fn reloading_a_delta_rebinds_live_code_to_the_new_library_and_releases_old_revisions() {
    use faux_native::delivery::Instance;
    use faux_pipeline::{ExecutionLimits, evolution::Error};
    use std::{fs, rc::Rc};

    let dir = std::env::temp_dir().join(format!("faux-reload-code-{}", std::process::id()));
    let mut prior_dir = dir.join("build");
    let initial = Release::compile(&[SourceFile {
        path: "app.fox".into(),
        text: "module app : sim
var total:i32=0
fn advance()->i32 { total+=1; total }"
            .into(),
        is_mod: false,
    }])
    .unwrap();
    let mut target = initial
        .edit(&json!([{"add":"module calc : sim
fn scale(x:i32)->i32 { x*10 }
fn call()->i32 { scale(app.advance()) }"}]))
        .unwrap();
    let first = target.version().to_owned();
    let archive = target.encode().unwrap();
    let call = "calc::call";
    let scale = "calc::scale";
    let build = |release, limits, cache: &std::path::Path| {
        Executable::build_program(release, limits, cache, Profile::Jit).unwrap()
    };
    let mut app = Instance::new(build(initial.clone(), Default::default(), &prior_dir)).unwrap();
    let mut history = Vec::new();
    for n in 10..=21 {
        if n > 10 {
            target = target
                .edit(&json!([{"revise":scale,"body":format!("{{ x*{n} }}")}]))
                .unwrap();
        }
        let plan = app.prepare(target.clone(), Default::default()).unwrap();
        if n > 10 {
            assert_eq!(plan.report().reused_from[call], first);
            assert!(
                plan.report()
                    .compiled
                    .iter()
                    .map(String::as_str)
                    .eq([scale])
            );
        }
        app.adopt(plan).unwrap();
        let current = dir.join(n.to_string());
        app.executable().export(&current).unwrap();
        let decoded = Release::decode(&target.encode().unwrap()).unwrap();
        let full = build(decoded, Default::default(), &dir.join("full"));
        let vm = Executable::load(&current, Profile::Interpreter).unwrap();
        let reopened = Executable::load(&current, Profile::Jit).unwrap();
        for candidate in [&full, &vm, &reopened] {
            assert_eq!(
                candidate.report().execution_id,
                app.executable().report().execution_id
            );
            assert!(candidate.report().compiled.is_empty());
        }
        assert!(full.report().bytecode.is_empty());
        assert!(vm.report().bytecode.contains_key(call));
        assert!(vm.report().reused_jit.is_empty());
        assert_eq!(reopened.report().reused_from[call], first);
        assert_eq!(reopened.report().reused_from[scale], target.version());
        assert_eq!(reopened.report().compile_ns, 0);
        if n == 10 {
            let mut limits = ExecutionLimits::default();
            limits.budget += 1;
            let separate = build(initial.clone(), limits, &dir.join("different"));
            let mismatched = separate.prepare(target.clone()).unwrap();
            assert!(mismatched.report().compiled.contains(scale));
            assert!(matches!(
                Instance::restore(Rc::new(mismatched), app.checkpoint().unwrap()),
                Err(Error::Stale)
            ));
        }
        let mut reference = Instance::restore(Rc::new(full), app.checkpoint().unwrap()).unwrap();
        let mut interpreted = Instance::restore(Rc::new(vm), app.checkpoint().unwrap()).unwrap();
        history.push(app.watch());
        app = Instance::restore(Rc::new(reopened), app.checkpoint().unwrap()).unwrap();
        fs::remove_dir_all(&prior_dir).unwrap();
        prior_dir = current;
        assert!(history.iter().all(|w| !w.alive()));
        // 第一批仍提供 call。后续批次中只有本轮的 scale 仍被需要。
        assert!(
            history[..history.len() - 1]
                .iter()
                .all(|w| w.live_batches() == 1)
        );
        faux_vm::count::start();
        let value = app.invoke(call, &[]).unwrap();
        let counts = faux_vm::count::take();
        if faux_vm::count::ENABLED {
            assert_eq!((counts.ops, counts.jit_to_aot), (0, 1));
        }
        assert_eq!(value, n * (n - 9));
        assert_eq!(value, reference.invoke(call, &[]).unwrap());
        assert_eq!(value, interpreted.invoke(call, &[]).unwrap());
    }
    // 第一批的 scale 随 call 一直留存。回到当初的归档时无需再编译它。
    let rollback = app
        .prepare(Release::decode(&archive).unwrap(), Default::default())
        .unwrap();
    assert_eq!(rollback.report().compile_ns, 0);
    assert_eq!(rollback.report().reused_from[call], first);
    assert_eq!(rollback.report().reused_from[scale], first);
    app.adopt(rollback).unwrap();
    assert_eq!(app.invoke(call, &[]).unwrap(), 130);
    let removed = app
        .current_release()
        .edit(&json!([{"remove":"calc"}]))
        .unwrap();
    assert_eq!(removed.encode().unwrap(), initial.encode().unwrap());
    app.adopt(app.prepare(removed, Default::default()).unwrap())
        .unwrap();
    assert!(history.iter().all(|w| !w.alive() && w.live_batches() == 0));
    assert!(app.executable().report().compiled.is_empty());
    assert!(app.executable().report().reused_jit.is_empty());
    assert_eq!(app.invoke("app::advance", &[]).unwrap(), 14);
    drop(app);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn lost_aot_candidates_trace_back_to_the_original_edit_after_another_edit_and_reload() {
    let root = std::env::temp_dir().join(format!("faux-revised-candidate-{}", std::process::id()));
    let initial = Release::compile(&[SourceFile {
        path: "rates.fox".into(),
        text: "module rates : sim
fn unit(x:i32)->i32 { x+1 }
fn price(x:i32)->i32 { unit(x)*3 }
fn unrelated(x:i32)->i32 { x+41 }
fn quote(x:i32)->i32 { price(x)+price(x+1) }"
            .into(),
        is_mod: false,
    }])
    .unwrap();
    let unit = "rates::unit";
    let one = initial
        .edit(&json!([{"revise":unit,"body":"{ x * 2 }"}]))
        .unwrap();
    let two = one
        .edit(&json!([{"revise":"rates::unrelated","body":"{ 41 - x }"}]))
        .unwrap();
    let package = root.join("app");
    for profile in [Profile::Interpreter, Profile::Jit] {
        let base =
            Executable::build_program(initial.clone(), Default::default(), &root, profile).unwrap();
        let first = base.prepare(one.clone()).unwrap();
        let next = first.prepare(two.clone()).unwrap();
        next.export(&package).unwrap();
        let restarted = Executable::load(&package, profile).unwrap();
        for app in [&first, &next, &restarted] {
            let report = app.report();
            assert_eq!(report.baseline, initial.version());
            assert_eq!(
                report.revisions[unit]["before"]["revision"],
                initial.inspect(unit).unwrap()["revision"]
            );
            assert_eq!(
                report.revisions[unit]["after"]["revision"],
                one.inspect(unit).unwrap()["revision"]
            );
            assert_eq!(
                report.revisions.contains_key("rates::unrelated"),
                report.version == two.version()
            );
            let frames = app.frames("rates::quote").unwrap();
            let why = &frames["invalidation"];
            assert_eq!(why["baseline"], initial.version());
            assert_eq!(why["revisions"][unit], report.revisions[unit]);
            assert!(why["revisions"].get("rates::unrelated").is_none());
            for side in ["before", "after"] {
                let trace = why["paths"][unit]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|t| t["side"] == side && t["revision"] == unit)
                    .unwrap();
                let hops = trace["links"].as_array().unwrap();
                assert_eq!(hops.len(), 2);
                assert_eq!(hops[0]["owner"], "rates::quote");
                assert_eq!(hops[0]["target"], "rates::price");
                let sites = hops[0]["sites"].as_array().unwrap();
                assert_eq!(sites.len(), 2);
                assert_ne!(sites[0]["key"], sites[1]["key"]);
                for site in sites {
                    assert_eq!(site["kind"], "call");
                    assert_eq!(site["source"]["line"], 5);
                }
                assert_eq!(hops[1]["owner"], "rates::price");
                assert_eq!(hops[1]["target"], unit);
                assert_eq!(hops[1]["sites"][0]["source"]["line"], 3);
            }
            let rejected = report
                .rejected
                .iter()
                .filter(|item| item.entry.region == "rates::quote")
                .collect::<Vec<_>>();
            for kind in ["region", "direct"] {
                let item = rejected
                    .iter()
                    .find(|item| match &item.fact {
                        Fact::Region(name) => kind == "region" && name == unit,
                        Fact::Direct(entry) => kind == "direct" && entry.region == "rates::price",
                        _ => false,
                    })
                    .unwrap_or_else(|| panic!("{kind} {rejected:?}"));
                let paths = &report.revision_paths[item.revision_source.as_ref().unwrap()];
                assert_eq!(paths.len(), 1);
                assert_eq!(paths[0].last().unwrap(), unit);
                assert_eq!(paths[0].len(), if kind == "direct" { 2 } else { 1 });
            }
        }
        let rollback = next.prepare(initial.clone()).unwrap();
        assert!(rollback.report().revision_paths.is_empty());
        assert!(rollback.report().revisions.is_empty());
        assert!(rollback.report().rejected.is_empty());
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn independent_additions_and_retirements_keep_revision_and_code_origins_separate() {
    use faux_native::delivery::Instance;
    let cache = std::env::temp_dir().join(format!("faux-code-origin-{}", std::process::id()));
    let source = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "ledger.fox".into(),
        text: "module ledger : sim
use std.program.*
fn cost(n:i32)->i32 { n+2 }
fn version_of(name:Text)->Text {
    read_property(inspect_frames(name), \"/implementationVersion\")
}"
        .into(),
        is_mod: false,
    }]))
    .unwrap();
    let increase = "price::increase";
    let quote = "price::quote";
    let one = source
        .edit(&json!([{"add":"module price : sim
use ledger.*
fn increase(n:i32)->i32 { n*2 }
fn quote(n:i32)->i32 { increase(cost(n)) }"}]))
        .unwrap();
    let two = one
        .edit(&json!([{"revise":increase,"body":"{ n*3 }"}]))
        .unwrap();
    // 第三个版本保留增加的两个实现。它们来自不同批次。
    let three = two
        .edit(&json!([{"add":"module extra : sim\nfn discount()->i32 { 1 }"}]))
        .unwrap();
    let query = |app: &mut Instance, name: &str| {
        let origin = app.invoke("ledger::version_of", &[json!(name)]).unwrap();
        let view = app.executable().frames(name).unwrap();
        assert_eq!(view["version"], app.current_release().version());
        assert_eq!(view["implementationVersion"], origin);
        origin
    };
    for profile in [Profile::Interpreter, Profile::Jit] {
        let jit = profile == Profile::Jit;
        let base =
            Executable::build_program(source.clone(), Default::default(), &cache, profile).unwrap();
        let mut app = Instance::new(base).unwrap();
        for (next, expected) in [(&one, 12), (&two, 18), (&three, 18)] {
            let old = app.watch();
            let plan = app
                .prepare_async(next.clone(), Default::default())
                .unwrap()
                .finish()
                .unwrap();
            let report = plan.report();
            assert!(report.rejected.is_empty() && report.revision_paths.is_empty());
            for name in [increase, quote] {
                let revision = &report.revisions[name];
                assert!(revision["before"].is_null());
                assert_eq!(
                    revision["after"]["revision"],
                    next.inspect(name).unwrap()["revision"]
                );
            }
            assert!(report.reused_jit.iter().eq(report.reused_from.keys()));
            if jit && next.version() == three.version() {
                assert_eq!(report.reused_from[quote], one.version());
                assert_eq!(report.reused_from[increase], two.version());
                assert_eq!(
                    report.compiled.iter().collect::<Vec<_>>(),
                    ["extra::discount"]
                );
            }
            app.adopt(plan).unwrap();
            assert!(!old.alive());
            assert_eq!(app.invoke(quote, &[json!(4)]).unwrap(), expected);
            assert_eq!(query(&mut app, "ledger::cost"), source.version());
            assert_eq!(
                query(&mut app, quote),
                if jit { one.version() } else { next.version() }
            );
            assert_eq!(
                query(&mut app, increase),
                if jit && next.version() == three.version() {
                    two.version()
                } else {
                    next.version()
                }
            );
        }
        // 同一发布线程上的独立装载可以继续使用已核验、尚未释放的批次。
        let delta = cache.join("delta");
        app.executable().export(&delta).unwrap();
        let mut reopened = Instance::new(Executable::load(&delta, profile).unwrap()).unwrap();
        let report = reopened.executable().report();
        assert_eq!(report.execution_id, app.executable().report().execution_id);
        assert_eq!(report.compile_ns, 0);
        assert!(report.compiled.is_empty());
        if jit {
            assert_eq!(report.reused_from[quote], one.version());
            assert_eq!(report.reused_from[increase], two.version());
            assert_eq!(report.reused_from["extra::discount"], three.version());
        } else {
            assert!(report.reused_from.is_empty());
        }
        assert_eq!(
            query(&mut reopened, quote),
            if jit { one.version() } else { three.version() }
        );
        assert_eq!(query(&mut reopened, "ledger::cost"), source.version());
        let dir = cache.join("full");
        app.executable().republish(&dir, &cache).unwrap();
        let mut full = Instance::new(Executable::load(&dir, profile).unwrap()).unwrap();
        assert!(full.executable().report().revisions.is_empty());
        assert_eq!(query(&mut full, "ledger::cost"), three.version());
        assert_eq!(full.invoke(quote, &[json!(4)]).unwrap(), 18);
        let removed = full.prepare(source.clone(), Default::default()).unwrap();
        assert!(removed.report().rejected.is_empty());
        assert_eq!(
            removed.report().revisions[increase]["before"]["revision"],
            three.inspect(increase).unwrap()["revision"]
        );
        assert!(removed.report().revisions[increase]["after"].is_null());
        full.adopt(removed).unwrap();
        assert!(full.invoke(quote, &[json!(4)]).is_err());
        let active = app.watch();
        app.adopt(app.prepare(source.clone(), Default::default()).unwrap())
            .unwrap();
        assert!(!active.alive());
        assert_eq!(active.live_batches(), if jit { 3 } else { 0 });
        assert_eq!(reopened.invoke(quote, &[json!(4)]).unwrap(), 18);
        drop(reopened);
        assert_eq!(active.live_batches(), 0);
        assert!(app.executable().report().revisions.is_empty());
        // 清空全部活动批次后，重启必须按当前版本重建。
        let mut cold = Instance::new(Executable::load(&delta, profile).unwrap()).unwrap();
        assert!(cold.executable().report().reused_from.is_empty());
        assert_eq!(cold.executable().report().compiled.contains(quote), jit);
        assert_eq!(query(&mut cold, quote), three.version());
        assert_eq!(query(&mut cold, "ledger::cost"), source.version());
    }
    std::fs::remove_dir_all(cache).unwrap();
}
