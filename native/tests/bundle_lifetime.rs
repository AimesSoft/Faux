//! 宿主已有一份活动库时，在同一目录发布另一版，再导出旧版。
use faux_exec::{ir::Program, reference::FrameMeter};
use faux_native::{aot::AotModule, bundle::BundleMeta};
use std::{fs, path::Path};

fn build(dir: &Path, n: i32) -> AotModule {
    let text = r#"{"session":"publish","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"out":["i32",0]},"components":{},"installed":[],"budget":64,"fuel":64}
region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"},"out":{"Inout":"i32"}},"owner":null,"lower":null}
m:0 - Int ["n",VALUE]
m:1 - Resource ["out","out"]
m:2 ! Write ["out","n"]
m:3 - Return "n"
"#;
    let program: Program = text.replace("VALUE", &n.to_string()).parse().unwrap();
    AotModule::compile_program(&program, &["main".into()], &[], dir).unwrap()
}

fn check(module: &AotModule, expected: i32) {
    assert!(module.bytecode_entries().is_empty());
    let mut session = module.session(None).unwrap();
    let meter = FrameMeter {
        budget: 64,
        fuel: 64,
    };
    session
        .step(&["main".into()], vec![], meter)
        .unwrap()
        .unwrap();
    assert_eq!(session.snapshot().resources["out"], expected);
}

#[test]
fn loaded_bundles_use_and_export_their_own_image() {
    let dir = std::env::temp_dir().join(format!("faux-bundle-rotate-{}", std::process::id()));
    let cache = dir.join("cache");
    let bundle = dir.join("installed");
    let meta = BundleMeta::default();
    build(&cache, 7).export_bundle(&bundle, &meta).unwrap();
    let (old, _) = AotModule::load_bundle(&bundle).unwrap();
    check(&old, 7);
    build(&cache, 42).export_bundle(&bundle, &meta).unwrap();
    let (new, _) = AotModule::load_bundle(&bundle).unwrap();
    check(&new, 42);
    check(&old, 7);
    assert_ne!(old.artifact().path, new.artifact().path);
    #[cfg(unix)]
    fs::remove_dir_all(&bundle).unwrap();
    for (module, expected) in [(&old, 7), (&new, 42), (&old, 7)] {
        let copy = dir.join("copy");
        module.export_bundle(&copy, &meta).unwrap();
        check(&AotModule::load_bundle(&copy).unwrap().0, expected);
    }
    drop((old, new));
    fs::remove_dir_all(dir).unwrap();
}
