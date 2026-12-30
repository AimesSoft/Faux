use faux::SourceFile;
use faux_exec::reference::FrameMeter;
use faux_native::delivery::{Executable, Profile};
use faux_pipeline::release::Release;
use serde_json::json;

const BASE: &str = "module counter : sim
fn step(n: i32) -> i32 { n + 1 }
fn independent(n: i32) -> i32 { n * 3 }";
const A: &str = "module growth : sim
fn scale(x: i32) -> i32 { x * 2 }
patch wrap on counter.step { around(n) { scale(next(n)) } }";
const B: &str = "module bonus : sim
patch tip on growth.wrap at call scale { around(x) { next(x) + 3 } }";

fn invoke(exe: &Executable, id: &str, n: i32) -> i32 {
    let mut work = exe.session(None).unwrap();
    let meter = FrameMeter {
        budget: 1000,
        fuel: 1000,
    };
    work.invoke(id, &[json!(n)], meter)
        .unwrap()
        .unwrap()
        .unwrap()
        .as_i64()
        .unwrap() as i32
}

#[test]
fn separate_implementations_preserve_nested_clause_and_reuse() {
    let cache = std::env::temp_dir().join(format!("faux-delivery-{}", std::process::id()));
    let release = Release::compile(&[SourceFile {
        path: "c.fox".into(),
        text: BASE.into(),
        is_mod: false,
    }])
    .unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let base = Executable::build(
            release.clone(),
            serde_json::from_value(json!({"frames":0})).unwrap(),
            &cache,
            profile,
        )
        .unwrap();
        assert!(base.report().compiled.is_empty() && base.report().bytecode.is_empty());
        let a = base
            .derive(&release.change(&json!([{"add":A}])).unwrap())
            .unwrap();
        let b = a
            .derive(&a.release().change(&json!([{"add":B}])).unwrap())
            .unwrap();
        for (exe, expected) in [(&base, 2), (&a, 4), (&b, 7)] {
            faux_vm::count::start();
            assert_eq!(invoke(exe, "counter::step", 1), expected);
            let stats = faux_vm::count::take();
            if profile == Profile::Jit || expected == 2 {
                assert_eq!(stats.ops, 0);
            } else if faux_vm::count::ENABLED {
                assert!(stats.ops > 0);
            }
            if faux_vm::count::ENABLED && profile == Profile::Jit && expected != 2 {
                assert_eq!(stats.jit_regions["counter::step"].calls, 1);
                assert_eq!(stats.jit_regions["growth::scale"].calls, 1);
                for name in stats.jit_regions.keys() {
                    let report = exe.report();
                    assert!(report.compiled.contains(name) || report.reused_jit.contains(name));
                }
            } else {
                assert!(stats.jit_regions.is_empty());
            }
            assert!(exe.report().aot.contains("counter::independent"));
        }
        assert_eq!(invoke(&b, "growth::scale", 2), 4);
        let selected = b.frames("counter::step").unwrap();
        let frames = selected["frames"].as_array().unwrap();
        if profile == Profile::Interpreter {
            let scale = frames.iter().find(|frame| frame["region"] == "growth::scale")
                .unwrap_or_else(|| panic!("{selected}"));
            let source = &scale["caller"]["source"];
            assert_eq!(source["owner"], "growth::wrap");
            assert_eq!(source["layers"][0]["id"], "bonus::tip");
            assert_eq!(source["clause"]["target"]["decl"]["name"], "step");
        } else {
            assert_eq!(frames.len(), 1);
            assert_eq!(b.frames("growth::scale").unwrap()["backend"], "jit");
        }
        if profile == Profile::Jit {
            assert!(!a.report().compiled.is_empty());
            assert!(!b.report().compiled.is_empty());
            assert!(b.report().reused_jit.contains("growth::scale"));
            assert!(b.report().bytecode.is_empty());
        } else {
            assert!(!a.report().bytecode.is_empty());
            assert!(b.report().compiled.is_empty());
        }
        let rollback = b.prepare(release.clone()).unwrap();
        assert!(rollback.report().compiled.is_empty() && rollback.report().bytecode.is_empty());
        assert_eq!(invoke(&rollback, "counter::step", 1), 2);
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn restart_then_edit_a_published_clause_and_make_it_the_new_aot_base() {
    let dir = std::env::temp_dir().join(format!("faux-restart-{}", std::process::id()));
    let cache = dir.join("cache");
    let app = dir.join("app");
    let release = Release::compile(&[SourceFile {
        path: "c.fox".into(),
        text: BASE.into(),
        is_mod: false,
    }])
    .unwrap();
    let base = Executable::build(
        release.clone(),
        serde_json::from_value(json!({"frames":0})).unwrap(),
        &cache,
        Profile::Jit,
    )
    .unwrap();
    base.export(&app).unwrap();
    let original = std::fs::read_dir(&app)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().unwrap() == std::env::consts::DLL_EXTENSION)
        .unwrap();
    let before = std::fs::read(&original).unwrap();
    base.derive(&release.change(&json!([{"add":A}])).unwrap())
        .unwrap()
        .export(&app)
        .unwrap();
    drop(base);
    std::fs::remove_dir_all(&cache).unwrap();
    let a = Executable::load(&app, Profile::Interpreter).unwrap();
    assert_eq!(invoke(&a, "counter::step", 1), 4);
    let b = a
        .derive(&a.release().change(&json!([{"add":B}])).unwrap())
        .unwrap();
    b.export(&app).unwrap();
    assert_eq!(before, std::fs::read(&original).unwrap());
    let b = Executable::load(&app, Profile::Jit).unwrap();
    assert!(!b.report().compiled.is_empty());
    assert_eq!(invoke(&b, "counter::step", 1), 7);
    let reissued = dir.join("new");
    b.republish(&reissued, &cache).unwrap();
    let c = Executable::load(&reissued, Profile::Interpreter).unwrap();
    assert!(c.report().bytecode.is_empty());
    assert_eq!(invoke(&c, "counter::step", 1), 7);
    assert_eq!(
        c.release().inspect("bonus::tip").unwrap()["id"],
        "bonus::tip"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn exact_boundary_counts_exclude_root_and_native_pairs() {
    let dir = std::env::temp_dir().join(format!("faux-cross-{}", std::process::id()));
    let src = "module base : sim
fn target(x:i32)->i32 { x + 1 }
fn other(x:i32)->i32 { x * 3 }
fn outer(x:i32)->i32 { target(x) + 5 }";
    let edit = "module delta : sim
patch call on base.target { around(x) { base.other(x) } }";
    let release = Release::compile(&[SourceFile {
        path: "b.fox".into(),
        text: src.into(),
        is_mod: false,
    }])
    .unwrap();
    for mode in [Profile::Jit, Profile::Interpreter] {
        let base = Executable::build(
            release.clone(),
            serde_json::from_value(json!({"frames":0})).unwrap(),
            &dir,
            mode,
        )
        .unwrap();
        let changed = base
            .derive(&release.change(&json!([{"add":edit}])).unwrap())
            .unwrap();
        assert!(changed.report().aot.contains("base::outer"));
        faux_vm::count::start();
        assert_eq!(invoke(&changed, "base::outer", 3), 14);
        let stats = faux_vm::count::take();
        let n = u64::from(mode == Profile::Interpreter && faux_vm::count::ENABLED);
        let j = u64::from(mode == Profile::Jit && faux_vm::count::ENABLED);
        if j > 0 {
            assert_eq!(stats.jit_regions["base::target"].calls, 1);
        }
        assert_eq!((stats.aot_to_jit, stats.jit_to_aot), (j, j), "{stats:?}");
        assert_eq!(
            (stats.native_to_vm, stats.vm_to_native),
            (n, n),
            "{stats:?}"
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn scalar_jit_rechecks_literals_and_preserves_fault_sites_and_fuel() {
    let dir = std::env::temp_dir().join(format!("faux-jit-words-{}", std::process::id()));
    let source = "module chain : sim
fn step(x:i32)->i32 { x }
fn caller(x:i32)->i32 { step(x) + 1 }";
    let p = Release::compile(&[SourceFile {
        path: "chain.fox".into(),
        text: source.into(),
        is_mod: false,
    }])
    .unwrap();
    let patch = |n| {
        format!(
            "module math : sim
patch adjust on chain.step {{ replace(x) {{
    var value = x
    for i in 0..4 {{ value = value + {n} }}
    480 / value
}} }}"
        )
    };
    let a = p.edit(&json!([{"add":patch(2)}])).unwrap();
    let b = a
        .edit(&json!([{"remove":"math"},{"add":patch(3)}]))
        .unwrap();
    let script = || serde_json::from_value(json!({"frames":0})).unwrap();
    let base = Executable::build(p, script(), &dir, Profile::Jit).unwrap();
    let x = base.prepare(a).unwrap();
    let y = x.prepare(b.clone()).unwrap();
    assert!(y.report().compiled.contains("chain::step"));
    assert!(y.report().aot.contains("chain::caller"));
    assert_eq!(invoke(&x, "chain::caller", 0), 61);
    assert_eq!(invoke(&y, "chain::caller", 0), 41);
    let full = Executable::build(b, script(), &dir, Profile::Interpreter).unwrap();
    for (input, budget, fuel) in [
        (-12, 100, 100),
        (i32::MAX, 100, 100),
        (0, 2, 100),
        (0, 100, 2),
    ] {
        let call = |app: &Executable| {
            app.session(None)
                .unwrap()
                .invoke(
                    "chain::caller",
                    &[json!(input)],
                    FrameMeter { budget, fuel },
                )
                .unwrap()
        };
        let reference = call(&full);
        assert!(reference.is_err(), "{input} {budget} {fuel}");
        assert_eq!(call(&y), reference);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reverse_scalar_call_preserves_nested_faults_and_relinks_reused_callers() {
    let dir = std::env::temp_dir().join(format!("faux-jit-back-{}", std::process::id()));
    let p = Release::compile(&[SourceFile {
        path: "reciprocal.fox".into(),
        text: "module reciprocal : sim
fn divide(x:i32, n:i32)->i32 { n / x }
fn adjust(x:i32)->i32 { x + 1 }
fn outer(x:i32)->i32 { adjust(x) + 3 }"
            .into(),
        is_mod: false,
    }])
    .unwrap();
    let script = || serde_json::from_value(json!({"frames":0})).unwrap();
    let a = p
        .edit(&json!([{"add":"module adjuster : sim
patch through on reciprocal.adjust { replace(x) { reciprocal.divide(x, 42) + 2 } }"}]))
        .unwrap();
    let b = a
        .edit(&json!([{"add":"module divisor : sim
patch offset on reciprocal.divide { replace(x,n) { n / (x + 1) } }"}]))
        .unwrap();
    let base = Executable::build(p, script(), &dir, Profile::Jit).unwrap();
    let first = base.prepare(a.clone()).unwrap();
    let second = first.prepare(b.clone()).unwrap();
    assert!(first.report().aot.contains("reciprocal::divide"));
    assert!(second.report().compiled.contains("reciprocal::divide"));
    assert!(second.report().reused_jit.contains("reciprocal::adjust"));
    for (candidate, release) in [(&first, a), (&second, b)] {
        let full = Executable::build(release, script(), &dir, Profile::Interpreter).unwrap();
        assert!(candidate.report().aot.contains("reciprocal::outer"));
        for input in [-1, 0, 2, i32::MAX] {
            for budget in 0..6 {
                for fuel in 0..6 {
                    let call = |app: &Executable| {
                        app.session(None)
                            .unwrap()
                            .invoke(
                                "reciprocal::outer",
                                &[json!(input)],
                                FrameMeter { budget, fuel },
                            )
                            .unwrap()
                    };
                    assert_eq!(call(candidate), call(&full), "{input}/{budget}/{fuel}");
                }
            }
        }
    }
    assert_eq!(invoke(&first, "reciprocal::outer", 2), 26);
    assert_eq!(invoke(&second, "reciprocal::outer", 2), 19);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn loader_rejects_mixed_catalog_library_and_execution_configuration() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("faux-image-id-{}", std::process::id()));
    let file = dir.join("release.json");
    let build = |delta, budget| {
        let source = BASE.replace("n + 1", if delta == 1 { "n * 3" } else { "n + 2" });
        let p = Release::compile(&[SourceFile {
            path: "same.fox".into(),
            text: source,
            is_mod: false,
        }])
        .unwrap();
        let script = serde_json::from_value(json!({"frames":0,"budget":budget})).unwrap();
        let app = Executable::build(p, script, &dir.join("cache"), Profile::Jit).unwrap();
        app.export(&dir).unwrap();
        let metadata: serde_json::Value =
            serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        (metadata, app.report().execution_id.clone())
    };
    let (a, first) = build(1, 100);
    let (b, second) = build(2, 100);
    let (c, other_limit) = build(2, 101);
    assert_ne!(first, second);
    assert_ne!(second, other_limit);
    assert_eq!(b["current"], c["current"]);
    for field in ["base", "catalog", "library", "budget"] {
        let mut mixed = b.clone();
        mixed[field] = if field == "budget" {
            c[field].clone()
        } else {
            a[field].clone()
        };
        assert_ne!(mixed[field], b[field], "{field}");
        fs::write(&file, serde_json::to_vec(&mixed).unwrap()).unwrap();
        let err = Executable::load(&dir, Profile::Interpreter).err().unwrap();
        assert!(err.contains("不同源"), "{field} {err}");
    }
    fs::write(&file, serde_json::to_vec(&b).unwrap()).unwrap();
    let app = Executable::load(&dir, Profile::Interpreter).unwrap();
    assert_eq!(app.report().execution_id, second);
    assert_eq!(invoke(&app, "counter::step", 3), 5);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn same_shape_different_literal_does_not_keep_a_baked_result() {
    let dir = std::env::temp_dir().join(format!("faux-revise-literal-{}", std::process::id()));
    let build = |value| {
        Release::compile(&[SourceFile {
            path: "original.fox".into(),
            text: format!(
                "module source : sim
fn step(x:i32)->i32 {{ x + {value} }}
fn caller(x:i32)->i32 {{ 2 * step(x) }}"
            ),
            is_mod: false,
        }])
        .unwrap()
    };
    for mode in [Profile::Interpreter, Profile::Jit] {
        let base = Executable::build(
            build(1),
            serde_json::from_value(json!({"frames":0})).unwrap(),
            &dir,
            mode,
        )
        .unwrap();
        let changed = base.prepare(build(2)).unwrap();
        assert_eq!(invoke(&changed, "source::step", 1), 3);
        assert_eq!(invoke(&changed, "source::caller", 1), 6);
        assert_eq!(invoke(&base, "source::caller", 1), 4);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn optimized_leaf_windows_match_rebuilt_and_reference_work_with_both_meters() {
    use faux_exec::reference::Session;
    let cache = std::env::temp_dir().join(format!("faux-leaf-windows-{}", std::process::id()));
    let base = Release::compile(&[SourceFile {
        path: "leaf.fox".into(),
        text: "module arithmetic : sim
var history:i32 = 0
fn term(x:i32, n:i32, divisor:i32)->i32 { x + n + divisor }
fn work(x:i32, n:i32, divisor:i32)->i32 {
    history += 1
    let first = term(x,n,divisor)
    let second = term(first,n,divisor)
    history += second
    second
}"
        .into(),
        is_mod: false,
    }])
    .unwrap();
    let release = base
        .edit(&json!([{"add":"module formula : sim
patch change on arithmetic.term { replace(x,n,divisor) {
    var y = x
    for i in 0..n { y = y * 3 + i }
    y / divisor
} }"}]))
        .unwrap();
    let loaded = release.load_program(Default::default()).unwrap();
    let mut oracle = Session::new(&loaded.program).unwrap();
    let build = |release: &Release, profile| {
        Executable::build_program(release.clone(), Default::default(), &cache, profile).unwrap()
    };
    let full = build(&release, Profile::Interpreter);
    let jit = build(&base, Profile::Jit).prepare(release.clone()).unwrap();
    let vm = build(&base, Profile::Interpreter)
        .prepare(release.clone())
        .unwrap();
    assert!(jit.report().compiled.contains("arithmetic::term"));
    assert!(jit.report().aot.contains("arithmetic::work"));
    let mut sessions = [&full, &vm, &jit].map(|app| app.session(None).unwrap());
    for (x, n, divisor) in [
        (5, 0, 2),
        (2, 3, 2),
        (3, 4, 0),
        (i32::MAX, 1, 1),
        (300_000_000, 1, 1),
        (-9, 3, -2),
    ] {
        for budget in [0, 1, 2, 4, 7, 12, 32, 1000] {
            for fuel in [0, 1, 3, 8, 16, 1000] {
                let meter = || FrameMeter { budget, fuel };
                let args = [json!(x), json!(n), json!(divisor)];
                let id = "arithmetic::work";
                let expected = oracle
                    .root_values(id, &args, 0, false, meter())
                    .unwrap()
                    .map_err(|e| (e.kind, e.site, e.frame, e.segment));
                for (i, session) in sessions.iter_mut().enumerate() {
                    faux_vm::count::start();
                    let actual = session
                        .invoke(id, &args, meter())
                        .unwrap()
                        .map_err(|e| (e.kind, e.site, e.frame, e.segment));
                    let count = faux_vm::count::take();
                    assert_eq!(
                        actual, expected,
                        "mode={i} {args:?} budget={budget} fuel={fuel}"
                    );
                    assert_eq!(
                        session.snapshot().resources,
                        oracle.world.resource_snapshot()
                    );
                    if i != 1 {
                        assert_eq!(count.ops, 0);
                    }
                    if i == 2 && expected.is_ok() && faux_vm::count::ENABLED {
                        assert_eq!((count.aot_to_jit, count.jit_to_aot), (2, 0));
                        assert_eq!(count.jit_regions["arithmetic::term"].calls, 2);
                    }
                }
            }
        }
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn changing_leaves_keeps_intermediate_inlines_until_their_own_premises_change() {
    use faux_exec::reference::Session;
    let cache = std::env::temp_dir().join(format!("faux-partial-{}", std::process::id()));
    let base = Release::compile(&[SourceFile {
        path: "rates.fox".into(),
        text: "module rates : sim
fn unit(x:i32)->i32 { x+1 }
fn price(x:i32)->i32 { unit(x)*3 }
fn left(x:i32)->i32 { price(x)+5 }
fn right(x:i32)->i32 { price(x)-3 }
fn quote(x:i32)->i32 { left(x)+right(x) }"
            .into(),
        is_mod: false,
    }])
    .unwrap();
    let leaf = base
        .edit(&json!([{"add":"module update : sim
patch changed on rates.unit { replace(x) { 600 / x } }"}]))
        .unwrap();
    let constant = leaf
        .edit(&json!([{"revise":"rates::price","body":"{ unit(x)*7 }"}]))
        .unwrap();
    let layer = constant
        .edit(&json!([{"add":"module surcharge : sim
patch extra on rates.price { around(x) { next(x)+9 } }"}]))
        .unwrap();
    let build = |release: &Release, profile| {
        Executable::build_program(release.clone(), Default::default(), &cache, profile).unwrap()
    };
    let name = "rates::quote";
    let originals = [Profile::Interpreter, Profile::Jit].map(|p| build(&base, p));
    assert!(originals[0].report().aot_inlines[name].contains("rates::unit"));
    for (i, release) in [&leaf, &constant, &layer].into_iter().enumerate() {
        let loaded = release.load_program(Default::default()).unwrap();
        let mut oracle = Session::new(&loaded.program).unwrap();
        let full = build(release, Profile::Interpreter);
        let deltas = originals
            .each_ref()
            .map(|p| p.prepare(release.clone()).unwrap());
        for delta in &deltas {
            assert!(delta.report().aot.contains(name));
            let inlines = delta.report().aot_inlines.get(name);
            assert!(!inlines.is_some_and(|set| set.contains("rates::unit")));
            let map = delta.frames(name).unwrap();
            let frames = map["frames"].as_array().unwrap();
            assert_eq!(map["backend"], "aot");
            assert_eq!(map["executionId"], delta.report().execution_id);
            assert_eq!(map["version"], release.version());
            assert_eq!(frames[0]["region"], name);
            assert!(!frames.iter().any(|frame| frame["region"] == "rates::unit"));
            if i == 0 {
                let mut parents = vec![];
                for price in frames
                    .iter()
                    .filter(|frame| frame["region"] == "rates::price")
                {
                    let caller = &price["caller"];
                    let parent = &frames[caller["frame"].as_u64().unwrap() as usize]["region"];
                    assert_eq!(&caller["source"]["owner"], parent);
                    assert!(!caller["source"]["location"].is_null());
                    parents.push(parent.as_str().unwrap());
                }
                parents.sort();
                assert_eq!(parents, ["rates::left", "rates::right"]);
                let unit = delta.frames("rates::unit").unwrap();
                assert_eq!(
                    unit["backend"],
                    if delta.report().profile == Profile::Jit {
                        "jit"
                    } else {
                        "interpreter"
                    }
                );
                assert!(
                    unit["frames"][0]["sites"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|site| site["owner"] == "update::changed"
                            && !site["clause"].is_null()
                            && !site["origin"].is_null()
                            && !site["location"].is_null()),
                    "{unit}"
                );
                let package = cache.join("saved");
                delta.export(&package).unwrap();
                let reopened = Executable::load(&package, delta.report().profile).unwrap();
                assert_eq!(reopened.frames(name).unwrap(), map);
                assert_eq!(reopened.frames("rates::unit").unwrap(), unit);
                for dependency in ["rates::left", "rates::right", "rates::price"] {
                    assert!(inlines.unwrap().contains(dependency), "{inlines:?}");
                }
            } else if i == 2 {
                assert!(!inlines.is_some_and(|set| set.contains("rates::price")));
            }
        }
        let mut sessions = [&full, &deltas[0], &deltas[1]].map(|app| app.session(None).unwrap());
        for x in [0, 1, -7, i32::MAX] {
            for budget in [0, 1, 2, 3, 4, 5, 6, 9, 100] {
                for fuel in [0, 1, 2, 5, 100] {
                    let meter = || FrameMeter { budget, fuel };
                    let args = [json!(x)];
                    let expected = oracle
                        .root_values(name, &args, 0, false, meter())
                        .unwrap()
                        .map_err(|e| (e.kind, e.site, e.frame, e.segment));
                    for (backend, session) in sessions.iter_mut().enumerate() {
                        faux_vm::count::start();
                        let result = session
                            .invoke(name, &args, meter())
                            .unwrap()
                            .map_err(|e| (e.kind, e.site, e.frame, e.segment));
                        let count = faux_vm::count::take();
                        assert_eq!(
                            result, expected,
                            "revision {i}, backend {backend}, x={x}, budget={budget}, fuel={fuel}"
                        );
                        if backend != 1 {
                            assert_eq!(count.ops, 0);
                        }
                        if i == 0 && expected.is_ok() && faux_vm::count::ENABLED {
                            let edges = (count.native_to_vm, count.aot_to_jit);
                            assert_eq!(edges, [(0, 0), (2, 0), (0, 2)][backend]);
                            if backend == 0 {
                                assert!(count.bridges.is_empty());
                            } else {
                                let [a, b] = count.bridges.as_slice() else {
                                    panic!("丢失内联位置 {count:?}");
                                };
                                assert_eq!((a.calls, b.calls), (1, 1));
                                assert_eq!(a.key.site, b.key.site);
                                assert_ne!(a.key.inlined_at, b.key.inlined_at);
                                assert_eq!(a.key.words, Some((1, 1)));
                            }
                        }
                    }
                }
            }
        }
    }
    std::fs::remove_dir_all(cache).unwrap();
}
