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
    let library = directory.join(format!("layers.{}", std::env::consts::DLL_EXTENSION));
    fs::write(&source, &image.ll).unwrap();
    let mut clang = Command::new(faux_native::aot::find_clang().unwrap());
    clang.args([
        "-O3",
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
    } else {
        clang.arg("-fPIC");
    }
    assert!(
        clang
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
