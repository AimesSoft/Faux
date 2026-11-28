use faux_exec::{
    ir::Program,
    reference::{FrameMeter, Session as Oracle},
};
use faux_native::program::{
    lower,
    run::{Library, Session},
};
use std::{fs, process::Command};

#[test]
fn inherited_fuel_and_fault_order() {
    let source = include_str!("../../exec/samples/default.exec")
        .replace("body:0 - Yield", "body:0 - Mark")
        .replace("body.pause:0 - Yield", "body.pause:0 - Mark");
    let program: Program = source.parse().unwrap();
    let image = lower(&program, &["main".into()]).unwrap();
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("generated/test-layers");
    fs::create_dir_all(&directory).unwrap();
    let source = directory.join("layers.ll");
    let library = directory.join("layers.dylib");
    fs::write(&source, &image.ll).unwrap();
    assert!(
        Command::new("clang")
            .args(["-O3", "-dynamiclib", "-Wno-override-module"])
            .arg(source)
            .arg("-o")
            .arg(&library)
            .status()
            .unwrap()
            .success()
    );
    let library = unsafe { Library::open(&library).unwrap() };
    for (budget, fuel) in [(8, 4), (8, 0), (8, 1), (3, 1), (3, 0)] {
        let mut oracle = Oracle::new(&program).unwrap();
        let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
        let expected = oracle
            .root("main", 0, false, FrameMeter { budget, fuel })
            .unwrap();
        assert_eq!(
            native.root("main", budget, fuel),
            expected,
            "计费与首错应一致"
        );
        assert_eq!(
            native.resource("count"),
            serde_json::json!(u32::from(expected.is_ok()))
        );
    }
}
