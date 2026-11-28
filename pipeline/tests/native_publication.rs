use faux_exec::abi::{
    Binding, Domain, EntryKey, EntryKind, Fact, Meter, Names, SessionPlan, Version,
};
use faux_native::program::{
    lower,
    run::{Library, Session},
};
use std::{fs, process::Command};

#[test]
fn published_direct_edge_runs_in_native_image() {
    let directory =
        std::env::temp_dir().join(format!("faux-native-publication-{}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    faux::emit::write(&[faux::SourceFile { path: "base.fx".into(), is_mod: false,
        text: "module base : sim\nphase p\nresource out { n: i32 }\nfn id(x: i32) -> i32 { x }\nsystem tick in p { world.out.n = id(3) }".into(),
    }], &directory).unwrap();
    let host =
        faux::core::decode(&fs::read_to_string(directory.join("base.json")).unwrap()).unwrap();
    let script = serde_json::from_value(serde_json::json!({"frames":1})).unwrap();
    let mut loaded = faux_pipeline::load(vec![host], &script).unwrap();
    let entry = |name: &str, kind| EntryKey {
        region: name.into(),
        instance: vec![],
        domain: Domain::Sim,
        meter: Meter::Base,
        kind,
    };
    let root = entry("base::tick", EntryKind::Root);
    let callee = entry("base::id", EntryKind::Call);
    let mut image = lower(&loaded.program, std::slice::from_ref(&root.region)).unwrap();
    let symbol = |key: &EntryKey| format!("region{}", image.symbols[&key.region]);
    let edge = symbol(&callee);
    assert!(image.ll.contains(&format!("call i32 @{edge}(")));
    let mut versions = Names::new();
    let mut entries = vec![];
    for key in [&root, &callee] {
        let name = symbol(key);
        versions.insert(
            name.clone(),
            Version {
                symbol: name.clone(),
                entry: key.clone(),
                requires: vec![],
                direct_edges: if key == &root {
                    vec![(callee.clone(), edge.clone())]
                } else {
                    vec![]
                },
            },
        );
        entries.push((key.clone(), Binding::Signed(name)));
    }
    let plan = SessionPlan {
        session: loaded.program.config.session.clone(),
        entries,
    };
    loaded
        .publish_backend(
            plan.clone(),
            &Names::new(),
            &Names::new(),
            &Default::default(),
            &versions,
            "首次装载",
        )
        .unwrap();
    let mut stale = plan;
    stale.entries[1].1 = Binding::CheckedCode(callee.region.clone());
    assert!(
        loaded
            .publish_backend(
                stale,
                &Names::new(),
                &Names::new(),
                &Default::default(),
                &versions,
                "撤销直接目标"
            )
            .is_err()
    );

    let source = directory.join("program.ll");
    let binary = directory.join("program.so");
    fs::write(&source, &image.ll).unwrap();
    assert!(
        Command::new("clang")
            .args(["-shared", "-fPIC", "-Wno-override-module"])
            .arg(source)
            .arg("-o")
            .arg(&binary)
            .status()
            .unwrap()
            .success()
    );
    let library = unsafe { Library::open(&binary).unwrap() };
    let (published, facts) = loaded.published_backend().unwrap();
    let exports: Names<_> = image
        .symbols
        .values()
        .map(|index| (format!("region{index}"), *index))
        .collect();
    image.symbols = published
        .entries
        .iter()
        .map(|(key, _)| {
            let target = &facts.values()[&Fact::Direct(key.clone())];
            (key.region.clone(), exports[target])
        })
        .collect();
    let mut session = unsafe { Session::new(&loaded.program, &image, &library).unwrap() };
    session.root(&root.region, 100, 100).unwrap();
    assert_eq!(session.resource("base::out"), serde_json::json!({"n":3}));
    drop(session);
    drop(library);
    fs::remove_dir_all(directory).unwrap();
}
