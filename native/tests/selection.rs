use faux::core::{Artifact, Domain as ArtifactDomain};
use faux_exec::abi::{
    Binding, Change, Domain, EntryKey, EntryKind, Fact, Meter, Names, Premise, Version,
};
use faux_native::selection::{publish, summarize};
use faux_pipeline::load;
use serde_json::json;
use std::collections::BTreeMap;

#[test]
fn rejection_collects_changes_from_companion_facts() {
    let artifact = Artifact {
        format: 1,
        base: "1".into(),
        pkg: "host".into(),
        domain: ArtifactDomain::Sim,
        imports: vec![],
        decls: vec![],
        extensions: vec![],
        patches: vec![],
        patch_groups: vec![],
    };
    let mut loaded = load(
        vec![artifact],
        &serde_json::from_value(json!({"frames":0})).unwrap(),
    )
    .unwrap();
    let entry = EntryKey {
        region: "$idle".into(),
        instance: vec![],
        domain: Domain::Sim,
        meter: Meter::Base,
        kind: EntryKind::Root,
    };
    let version = Version {
        symbol: "candidate".into(),
        entry: entry.clone(),
        requires: vec![Premise::with_causes(
            Fact::Whole("Outer".into()),
            "old".into(),
            vec![Fact::Layout("Inner".into())],
        )],
        direct_edges: vec![],
    };
    let versions = Names::from([("candidate".into(), version)]);
    let candidates = BTreeMap::from([(entry.clone(), vec!["candidate".to_owned()])]);
    loaded.changes.push(Change {
        key: Fact::Layout("Inner".into()),
        before: "{}".into(),
        after: "{\"extra\":\"i64\"}".into(),
        patch: "addon::extend".into(),
    });
    let rejected = publish(
        &mut loaded,
        &candidates,
        &versions,
        &Names::new(),
        &Names::new(),
        &BTreeMap::new(),
    )
    .unwrap();
    assert!(rejected.iter().any(|item| {
        item.fact == Fact::Whole("Outer".into())
            && item
                .changes
                .iter()
                .any(|change| change.key == Fact::Layout("Inner".into())
                    && change.patch == "addon::extend")
    }));
}

#[test]
fn rejection_does_not_repeat_the_primary_fact_history() {
    let artifact = Artifact {
        format: 1,
        base: "1".into(),
        pkg: "host".into(),
        domain: ArtifactDomain::Sim,
        imports: vec![],
        decls: vec![],
        extensions: vec![],
        patches: vec![],
        patch_groups: vec![],
    };
    let mut loaded = load(
        vec![artifact],
        &serde_json::from_value(json!({"frames":0})).unwrap(),
    )
    .unwrap();
    let entry = EntryKey {
        region: "$idle".into(),
        instance: vec![],
        domain: Domain::Sim,
        meter: Meter::Base,
        kind: EntryKind::Root,
    };
    let field = Fact::Field("Outer".into(), "x".into());
    let version = Version {
        symbol: "candidate".into(),
        entry: entry.clone(),
        requires: vec![Premise::with_causes(
            field.clone(),
            "i32".into(),
            vec![field.clone(), Fact::Layout("Outer".into())],
        )],
        direct_edges: vec![],
    };
    let versions = Names::from([("candidate".into(), version)]);
    let candidates = BTreeMap::from([(entry.clone(), vec!["candidate".to_owned()])]);
    loaded.changes.push(Change {
        key: field.clone(),
        before: "i64".into(),
        after: "i32".into(),
        patch: "old::adjust".into(),
    });
    loaded.changes.push(Change {
        key: field,
        before: "i32".into(),
        after: "text".into(),
        patch: "new::adjust".into(),
    });
    let rejected = publish(
        &mut loaded,
        &candidates,
        &versions,
        &Names::new(),
        &Names::new(),
        &BTreeMap::new(),
    )
    .unwrap();
    let changes = &rejected[0].changes;
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0].patch, "new::adjust");
}

#[test]
fn selection_observes_derived_backend_facts() {
    let artifact = Artifact {
        format: 1,
        base: "1".into(),
        pkg: "host".into(),
        domain: ArtifactDomain::Sim,
        imports: vec![],
        decls: vec![],
        extensions: vec![],
        patches: vec![],
        patch_groups: vec![],
    };
    let mut loaded = load(
        vec![artifact],
        &serde_json::from_value(json!({"frames":0})).unwrap(),
    )
    .unwrap();
    let entry = EntryKey {
        region: "$idle".into(),
        instance: vec![],
        domain: Domain::Sim,
        meter: Meter::Base,
        kind: EntryKind::Root,
    };
    let region = Fact::Region("$idle".into());
    let version = Version {
        symbol: "candidate".into(),
        entry: entry.clone(),
        requires: vec![Premise::new(
            region,
            loaded.schemas()["$idle"].clone(),
        )],
        direct_edges: vec![],
    };
    let versions = Names::from([("candidate".into(), version)]);
    let candidates = BTreeMap::from([(entry.clone(), vec!["candidate".to_owned()])]);
    let rejected = publish(
        &mut loaded,
        &candidates,
        &versions,
        &Names::new(),
        &Names::new(),
        &BTreeMap::new(),
    )
    .unwrap();
    assert!(rejected.is_empty(), "{rejected:?}");
    assert!(matches!(
        loaded.backend_plan().unwrap().entries[0].1,
        Binding::Signed(_)
    ));
    let baseline = loaded.published_backend().unwrap().1.values().clone();
    let rejected = publish(
        &mut loaded,
        &candidates,
        &versions,
        &Names::new(),
        &Names::new(),
        &baseline,
    )
    .unwrap();
    assert!(rejected.is_empty(), "{rejected:?}");
}

#[test]
fn patched_callee_rejects_direct_caller_and_preserves_independent_entry() {
    let artifact = Artifact {
        format: 1,
        base: "1".into(),
        pkg: "host".into(),
        domain: ArtifactDomain::Sim,
        imports: vec![],
        decls: vec![],
        extensions: vec![],
        patches: vec![],
        patch_groups: vec![],
    };
    let mut loaded = load(
        vec![artifact],
        &serde_json::from_value(json!({"frames":0})).unwrap(),
    )
    .unwrap();
    let entry = |kind| EntryKey {
        region: "$idle".into(),
        instance: vec![],
        domain: Domain::Sim,
        meter: Meter::Base,
        kind,
    };
    let caller = entry(EntryKind::Root);
    let callee = entry(EntryKind::Call);
    let independent = entry(EntryKind::QueuedAction);
    let versions = Names::from([
        (
            "caller".into(),
            Version {
                symbol: "caller".into(),
                entry: caller.clone(),
                requires: vec![],
                direct_edges: vec![(callee.clone(), "callee".into())],
            },
        ),
        (
            "callee".into(),
            Version {
                symbol: "callee".into(),
                entry: callee.clone(),
                requires: vec![Premise::new(
                    Fact::Constant("host::speed".into()),
                    "1".into(),
                )],
                direct_edges: vec![],
            },
        ),
        (
            "independent".into(),
            Version {
                symbol: "independent".into(),
                entry: independent.clone(),
                requires: vec![],
                direct_edges: vec![],
            },
        ),
    ]);
    let candidates = versions
        .values()
        .map(|version| (version.entry.clone(), vec![version.symbol.clone()]))
        .collect();
    let fact = Fact::Constant("host::speed".into());
    let baseline = BTreeMap::from([(fact.clone(), "1".into())]);
    // 基础镜像的声明已移除时，不能从历史事实里把它复活。
    let missing = publish(&mut loaded, &candidates, &versions,
        &Names::new(), &Names::new(), &baseline).unwrap();
    assert!(missing.iter().any(|r| r.fact == fact && r.observed.is_none()));
    loaded.changes.push(Change {
        key: fact.clone(),
        before: "0".into(),
        after: "1".into(),
        patch: "host::$initial".into(),
    });
    assert!(
        publish(
            &mut loaded,
            &candidates,
            &versions,
            &Names::new(),
            &Names::new(),
            &baseline
        )
        .unwrap()
        .is_empty()
    );
    loaded.changes.push(Change {
        key: fact.clone(),
        before: "1".into(),
        after: "2".into(),
        patch: "mod::faster".into(),
    });
    let rejected = publish(
        &mut loaded,
        &candidates,
        &versions,
        &Names::new(),
        &Names::new(),
        &baseline,
    )
    .unwrap();
    let entries: BTreeMap<_, _> = loaded
        .backend_plan()
        .unwrap()
        .entries
        .iter()
        .cloned()
        .collect();
    assert!(matches!(entries[&caller], Binding::CheckedCode(_)));
    assert!(matches!(entries[&callee], Binding::CheckedCode(_)));
    assert!(matches!(entries[&independent], Binding::Signed(_)));
    assert!(
        rejected
            .iter()
            .any(|item| item.fact == fact && item.changes[0].patch == "mod::faster")
    );
    assert!(rejected.iter().any(|item| {
        item.fact == Fact::Direct(callee.clone())
            && item
                .changes
                .iter()
                .any(|change| change.patch == "mod::faster")
    }));
    assert!(summarize(&rejected).contains("mod::faster"));
    assert!(rejected.iter().all(|item| {
        item.changes.iter().all(|change| change.patch != "host::$initial")
    }));
}

#[test]
fn real_image_rejects_replaced_function_and_keeps_independent_native_entry() {
    use faux_native::program::{
        lower_patchable,
        publication::audit,
        run::{Library, Session, ValueVmCode},
    };
    use std::{fs, process::Command};

    let dir = std::env::temp_dir().join(format!("N6-c31-selection-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let host = faux::SourceFile {
        path: "base.fox".into(), is_mod: false,
        text: "module base : sim\nstruct OutState { n: i32 }; var out: OutState = default\nfn changed() -> i32 { 1 }\nfn leaf() -> i32 { 2 }\nfn left() { out.n = changed() }\nfn right() { out.n = 3 }\nfn work(x: inout i32) { x = leaf() + 5 }\ntask worker() { work(&out.n); out.n += 1 }\nfn begin() { start worker() }".into(),
    };
    let addon = faux::SourceFile {
        path: "addon.fox".into(), is_mod: true,
        text: "module addon : sim\nuse base.{changed, leaf, work}\npatch replace_value on changed { around() { leaf() } }\npatch pause on work { before { yield } }".into(),
    };
    faux::emit::write(&[host, addon], &dir).unwrap();
    let artifact = |name| faux::core::decode(&fs::read_to_string(dir.join(name)).unwrap()).unwrap();
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    let baseline = load(vec![artifact("base.json")], &script).unwrap();
    let mut current = load(vec![artifact("base.json"), artifact("addon.json")], &script).unwrap();
    let roots = [
        "base::left".to_owned(),
        "base::right".to_owned(),
        "base::leaf".to_owned(),
        "base::begin".to_owned(),
        "base::worker".to_owned(),
    ];
    let image = lower_patchable(&baseline.program, &roots).unwrap();
    let report = audit(
        &baseline,
        &mut current,
        &image,
        &Names::new(),
    )
    .unwrap();
    assert!(report.rejections.iter().any(|item| {
        item.entry.region == "base::left"
            && item
                .changes
                .iter()
                .any(|change| change.patch == "addon::replace_value")
    }));
    assert!(
        report
            .plan
            .entries
            .iter()
            .any(|(entry, binding)| entry.region == "base::right"
                && matches!(binding, Binding::Signed(_)))
    );
    let source = dir.join("program.ll");
    let library = dir.join(format!("program.{}", std::env::consts::DLL_EXTENSION));
    fs::write(&source, &image.ll).unwrap();
    let mut clang = Command::new(faux_native::aot::find_clang().unwrap());
    clang.args([
        if cfg!(target_vendor = "apple") { "-dynamiclib" } else { "-shared" },
        "-Wno-override-module",
    ]);
    if cfg!(windows) {
        if cfg!(target_env = "msvc") {
            clang.arg("-rtlib=compiler-rt");
        }
        for index in image.symbols.values() {
            clang.arg("-Xlinker").arg(format!("/EXPORT:region{index}"));
        }
        for shared in [
            "n6_region_load",
            "n6_region_store",
            "n6_region_read4",
            "n6_region_distance",
        ] {
            if image.ll.contains(&format!("@{shared}(")) {
                clang.arg("-Xlinker").arg(format!("/EXPORT:{shared}"));
            }
        }
    } else {
        clang.arg("-fPIC");
    }
    assert!(
        clang
            .arg(&source)
            .arg("-o")
            .arg(&library)
            .status()
            .unwrap()
            .success()
    );
    let mut image = image;
    image.symbols.retain(|name, _| {
        report
            .plan
            .entries
            .iter()
            .any(|(entry, binding)| entry.region == *name && matches!(binding, Binding::Signed(_)))
    });
    let dylib = unsafe { Library::open(&library).unwrap() };
    assert_ne!(
        image.symbols["base::right"],
        current
            .program
            .regions
            .keys()
            .position(|name| name == "base::right")
            .unwrap()
    );
    let vm = ValueVmCode::prepare(&current).unwrap();
    let mut session = unsafe { Session::new_mixed(&current, &image, &dylib, &vm).unwrap() };
    session.root("base::right", 100, 100).unwrap();
    assert_eq!(session.resource("base::out"), json!({"n":3}));
    session.root("base::left", 100, 100).unwrap();
    assert_eq!(session.resource("base::out"), json!({"n":2}));
    let mut oracle = faux_exec::reference::Session::new(&current.program).unwrap();
    let meter = |fuel| faux_exec::reference::FrameMeter { budget: 100, fuel };
    let systems = ["base::right".to_owned(), "base::left".to_owned()];
    assert_eq!(
        session.step(&systems, vec![], 100, 0).unwrap_err(),
        oracle
            .step(&systems, vec![], meter(0))
            .unwrap()
            .unwrap_err()
    );
    assert_eq!(session.resource("base::out"), json!({"n":2}));
    oracle
        .root("base::left", 0, false, meter(100))
        .unwrap()
        .unwrap();
    let begin = ["base::begin".to_owned()];
    assert_eq!(
        session.step(&begin, vec![], 100, 100),
        oracle.step(&begin, vec![], meter(100)).unwrap().map(|_| ())
    );
    assert_eq!(session.resource("base::out"), json!({"n":2}));
    let faults = ["base::right".to_owned()];
    assert_eq!(
        session.step(&faults, vec![], 100, 0).unwrap_err(),
        oracle.step(&faults, vec![], meter(0)).unwrap().unwrap_err()
    );
    assert_eq!(session.resource("base::out"), json!({"n":2}));
    assert_eq!(
        session.step(&[], vec![], 100, 100),
        oracle.step(&[], vec![], meter(100)).unwrap().map(|_| ())
    );
    assert_eq!(session.resource("base::out"), json!({"n":8}));
    drop(session);
    drop(dylib);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn table_image_reads_session_constants_and_calls_patched_code() {
    use faux_native::program::{
        lower_patchable,
        publication::{audit_session_tables, lower_session_tables},
        run::{Library, Session, ValueVmCode},
    };
    use std::{fs, process::Command};

    let dir = std::env::temp_dir().join(format!("N6-c31-table-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let host = faux::SourceFile {
        path: "base.fox".into(), is_mod: false,
        text: "module base : sim\nconst interval: i32 = 4\nstruct Item { n: i32 }\nstruct OutState { item: Item }; var out: OutState = default\nfn leaf() -> i32 { #value (1) }\nfn run() { out.item.n = interval + leaf() }\nfn construct() { out.item = Item { n: 3 } }".into(),
    };
    let addon = faux::SourceFile {
        path: "addon.fox".into(), is_mod: true,
        text: "module addon : sim\nuse base.*\nextend Item { bonus: i64 = 5 }\npatch cap on interval { at_most 2 }\npatch change_leaf on leaf at expr #value { add 9 }".into(),
    };
    faux::emit::write(&[host, addon], &dir).unwrap();
    let artifact = |name| faux::core::decode(&fs::read_to_string(dir.join(name)).unwrap()).unwrap();
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    let baseline = load(vec![artifact("base.json")], &script).unwrap();
    let mut current = load(vec![artifact("base.json"), artifact("addon.json")], &script).unwrap();
    let roots = ["base::run".to_owned(), "base::construct".to_owned()];
    let mut image = lower_patchable(&baseline.program, &roots).unwrap();
    let table = lower_session_tables(&baseline, &roots, &image).unwrap();
    let report = audit_session_tables(
        &baseline,
        &mut current,
        &image,
        &table,
        &Names::new(),
    )
    .unwrap();
    assert!(report.table.iter().any(|entry| entry.region == "base::run"));
    assert!(
        !report
            .interpreted_due_to_code
            .iter()
            .any(|entry| entry.region == "base::construct")
    );
    // 构造被 extend 加宽的记录，读表形状变了；读表版只从本体 AOT 编出，装载时不重编，交给快速 VM。
    assert!(
        report
            .interpreted_due_to_data
            .iter()
            .any(|entry| entry.region == "base::construct")
    );
    assert!(
        report
            .plan
            .entries
            .iter()
            .any(|(entry, binding)| entry.region == "base::leaf"
                && matches!(binding, Binding::CheckedCode(_)))
    );
    image.symbols.clear();
    for entry in &report.table {
        image
            .symbols
            .insert(entry.region.clone(), table.image.symbols[&entry.region]);
    }
    image.append_table(table.image);
    let source = dir.join("program.ll");
    let library = dir.join(format!("program.{}", std::env::consts::DLL_EXTENSION));
    fs::write(&source, &image.ll).unwrap();
    let mut clang = Command::new(faux_native::aot::find_clang().unwrap());
    clang.args([
        if cfg!(target_vendor = "apple") { "-dynamiclib" } else { "-shared" },
        "-Wno-override-module",
    ]);
    if cfg!(windows) {
        if cfg!(target_env = "msvc") {
            clang.arg("-rtlib=compiler-rt");
        }
        for index in image.symbols.values() {
            clang.arg("-Xlinker").arg(format!("/EXPORT:region{index}"));
        }
        for shared in [
            "n6_region_load",
            "n6_region_store",
            "n6_region_read4",
            "n6_region_distance",
        ] {
            if image.ll.contains(&format!("@{shared}(")) {
                clang.arg("-Xlinker").arg(format!("/EXPORT:{shared}"));
            }
        }
    } else {
        clang.arg("-fPIC");
    }
    assert!(
        clang
            .arg(&source)
            .arg("-o")
            .arg(&library)
            .status()
            .unwrap()
            .success()
    );
    let dylib = unsafe { Library::open(&library).unwrap() };
    let vm = ValueVmCode::prepare(&current).unwrap();
    assert!(vm.contains("base::leaf"));
    let mut session = unsafe { Session::new_mixed(&current, &image, &dylib, &vm).unwrap() };
    session.root(&roots[0], 100, 100).unwrap();
    assert_eq!(session.interpreter_calls().unwrap().0["base::leaf"], 1);
    assert_eq!(
        session.resource("base::out"),
        json!({"item":{"n":12,"bonus":5}})
    );
    session.root(&roots[1], 100, 100).unwrap();
    assert_eq!(
        session.resource("base::out"),
        json!({"item":{"n":3,"bonus":5}})
    );
    drop(session);
    drop(dylib);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn shared_regions_are_built_from_the_base_and_only_selected_per_session() {
    use faux_native::program::{
        lower_shared_hosted,
        publication::{audit_session_tables_with_regions, lower_session_tables},
    };
    use std::fs;

    let dir = std::env::temp_dir().join(format!("N6-shared-regions-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let host = faux::SourceFile {
        path: "base.fox".into(), is_mod: false,
        text: "module base : sim\nstruct Pair { a: i32, b: i32 }\nstruct OutState { pair: Pair, n: i32 }; var out: OutState = default\nfn bump() { out.n = out.n + 1 }\nfn keep() {\n    let p = out.pair\n    out.pair = p\n}\nfn pick() -> i32 {\n    let items = [1, 2]\n    return items[out.n % 2]\n}".into(),
    };
    let addon = faux::SourceFile {
        path: "addon.fox".into(), is_mod: true,
        text: "module addon : sim\nuse base.*\nextend Pair { c: i64 = 5 }".into(),
    };
    faux::emit::write(&[host, addon], &dir).unwrap();
    let artifact = |name| faux::core::decode(&fs::read_to_string(dir.join(name)).unwrap()).unwrap();
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    let baseline = load(vec![artifact("base.json")], &script).unwrap();
    let roots = ["base::bump".to_owned(), "base::keep".to_owned()];
    // 区域代码只依赖本体程序：同一本体构建两次，C 源码逐字相同。
    let image = lower_shared_hosted(&baseline.program, &roots, true).unwrap();
    let source = image.hosted_source().unwrap().1;
    assert_eq!(lower_shared_hosted(&baseline.program, &roots, true).unwrap().hosted_source().unwrap().1, source);
    for (modules, keep) in [(vec!["base.json"], true), (vec!["base.json", "addon.json"], false)] {
        let mut image = lower_shared_hosted(&baseline.program, &roots, true).unwrap();
        let mut current = load(modules.into_iter().map(artifact).collect(), &script).unwrap();
        let table = lower_session_tables(&baseline, &roots, &image).unwrap();
        let audit = audit_session_tables_with_regions(
            &baseline, &mut current, &image, &table, &Names::new(), true,
        ).unwrap();
        // 帧内数组还不能从优化形发射：退回的版本连同原因出现在审计里，用上优化形的不在其中。
        assert_eq!(audit.report.fallbacks, image.fallbacks);
        assert!(audit.report.fallbacks.iter().any(|item| item.function == "base::pick" && item.version == "table" && !item.reason.is_empty()));
        assert!(!audit.report.fallbacks.iter().any(|item| item.function == "base::bump"));
        assert!(audit.summary().contains("base::pick：读表版没有用上优化形"));
        let sealed = image.symbols.clone();
        let rejected = image.select_shared_hosted(&current.program, &audit.plan, &sealed, &table.image.symbols);
        // 会话只挑入口，不改代码。
        assert_eq!(image.hosted_source().unwrap().1, source);
        let hosted = image.hosted_entries();
        assert!(hosted.contains(&"base::bump"));
        assert_eq!(hosted.contains(&"base::keep"), keep);
        if !keep {
            // 整值读写 Pair 的代码按本体字宽编成；模组加宽 Pair 后全速版与读表版的 `Whole`
            // 前提都不成立，选版时就退到解释器，并归因到加宽它的模组。
            assert!(rejected.iter().any(|(name, _)| name == "base::keep"));
            let keep_rejections = audit.rejections.iter()
                .filter(|item| item.entry.region == "base::keep").collect::<Vec<_>>();
            assert!(!keep_rejections.is_empty());
            assert!(keep_rejections.iter().all(|item| item.fact == Fact::Whole("base::Pair".into())
                && item.changes.iter().any(|change| change.patch == "addon::$extend(base::Pair)")), "{keep_rejections:?}");
            assert!(audit.plan.entries.iter().any(|(entry, binding)|
                entry.region == "base::keep" && matches!(binding, Binding::CheckedCode(_))));
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

/// 被调者没有绑定原生版：展开了它的全速版不能用，调用者换读表版留在原生，被调者经入口槽由解释器执行。
#[test]
fn shared_hosted_caller_stays_native_when_its_callee_is_interpreted() {
    use faux_exec::abi::SessionPlan;
    use faux_native::program::lower_shared_hosted;

    let program: faux_exec::ir::Program = r#"{"session":"native.shared_call","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region helper {"signature":{"params":[],"result":"unit"},"slots":{"u":{"Value":"unit"}},"owner":null,"lower":null}
h:0 - Const ["u",{}]
h:1 - Return "u"
region main {"signature":{"params":[],"result":"unit"},"slots":{"u":{"Value":"unit"}},"owner":null,"lower":null}
m:0 ! Call ["u","helper",{}]
m:3 - Return "u"
"#.parse().unwrap();
    let roots = ["main".to_owned()];
    let mut image = lower_shared_hosted(&program, &roots, true).unwrap();
    let sealed = image.symbols.clone();
    let plan = SessionPlan {
        session: program.config.session.clone(),
        entries: vec![(
            EntryKey {
                region: "main".into(), instance: vec![], domain: Domain::Sim,
                meter: Meter::Base, kind: EntryKind::Root,
            },
            Binding::Signed(format!("region{}", sealed["main"])),
        )],
    };
    let rejected = image.select_shared_hosted(&program, &plan, &sealed, &BTreeMap::new());
    assert!(rejected.is_empty(), "{rejected:?}");
    assert_eq!(image.hosted_entries(), ["main"]);
    assert_eq!(image.hosted_tabled("main"), Some(true));
}

/// 区域内调用经入口槽：被调者用读表版时调用者仍用全速版；被调者的签名变了，调用者因 `Callee`
/// 前提不成立落选。
#[test]
fn shared_hosted_callers_do_not_follow_their_callee_version() {
    use faux_exec::abi::SessionPlan;
    use faux_native::program::lower_shared_hosted;

    let source = |result: &str| format!(r#"{{"session":"native.shared_slot","entry":"main","layouts":{{"bool":"Bool","i32":"I32","i64":"I64","unit":{{"Record":{{}}}}}},"resources":{{"out":["i32",0]}},"components":{{}},"installed":[],"before_resume":null,"budget":16,"fuel":16}}
region helper {{"signature":{{"params":[["x",{{"Value":"i32"}}]],"result":"{result}"}},"slots":{{"y":{{"Value":"{result}"}}}},"owner":null,"lower":null}}
h:0 - Int ["y",7]
h:1 - Return "y"
region main {{"signature":{{"params":[],"result":"unit"}},"slots":{{"x":{{"Value":"i32"}},"r":{{"Value":"i32"}},"op":{{"Inout":"i32"}},"u":{{"Value":"unit"}}}},"owner":null,"lower":null}}
m:0 - Int ["x",1]
m:1 ! Call ["r","helper",{{"x":"x"}}]
m:4 - Resource ["op","out"]
m:5 ! Write ["op","r"]
m:6 - Const ["u",{{}}]
m:7 - Return "u"
"#);
    let program: faux_exec::ir::Program = source("i32").parse().unwrap();
    let roots = ["main".to_owned()];
    // 全速版会展开这个小被调者；不内联时调用才经入口槽。
    let mut image = faux_native::program::without_inlining(|| lower_shared_hosted(&program, &roots, true)).unwrap();
    let sealed = image.symbols.clone();
    // 读表版的符号在共享镜像里另有编号；这里借用一个不与全速版相同的编号代表它。
    let table = BTreeMap::from([("helper".to_owned(), sealed.values().max().unwrap() + 1)]);
    let key = |region: &str, kind| EntryKey { region: region.into(), instance: vec![], domain: Domain::Sim, meter: Meter::Base, kind };
    let plan = SessionPlan {
        session: program.config.session.clone(),
        entries: vec![
            (key("main", EntryKind::Root), Binding::Signed(format!("region{}", sealed["main"]))),
            (key("helper", EntryKind::Call), Binding::Signed(format!("region{}", table["helper"]))),
        ],
    };
    let rejected = image.select_shared_hosted(&program, &plan, &sealed, &table);
    assert!(rejected.is_empty(), "{rejected:?}");
    assert_eq!((image.hosted_tabled("main"), image.hosted_tabled("helper")), (Some(false), Some(true)));

    let changed: faux_exec::ir::Program = source("i64").parse().unwrap();
    let rejected = image.select_shared_hosted(&changed, &plan, &sealed, &table);
    let reason = &rejected.iter().find(|(name, _)| name == "main").unwrap().1;
    assert!(reason.contains("helper") && reason.contains("被调者前提"), "{reason}");
    assert_eq!(image.hosted_tabled("main"), None);
}
