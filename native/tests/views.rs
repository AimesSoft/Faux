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
fn view_failure_after_commit() {
    let program: Program = r#"{"session":"native.view","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"counter":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"place":{"Inout":"i32"},"value":{"Value":"i32"}},"owner":null,"lower":null}
sim:0 - Resource ["place","counter"]
sim:1 - Int ["value",1]
sim:2 ! Write ["place","value"]
sim:3 - Return "value"
region display {"signature":{"params":[],"result":"i32"},"slots":{"maximum":{"Value":"i32"},"one":{"Value":"i32"}},"owner":null,"lower":null}
screen:0 - Int ["maximum",2147483647]
screen:1 - Int ["one",1]
screen:2 ! Add ["one","maximum","one"]
screen:3 - Return "one"
"#
    .parse()
    .unwrap();
    let roots = ["main".into(), "display".into()];
    let image = lower(&program, &roots).unwrap();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("generated/test-views");
    fs::create_dir_all(&path).unwrap();
    let source = path.join("view.ll");
    let library = path.join(format!("view.{}", std::env::consts::DLL_EXTENSION));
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
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    let meter = || FrameMeter { budget: 8, fuel: 4 };
    let segments = oracle.step(&roots[..1], vec![], meter()).unwrap().unwrap();
    native.step(&roots[..1], vec![], 8, 4).unwrap();
    oracle.frame -= 1;
    let failure = oracle
        .root("display", segments, true, meter())
        .unwrap()
        .unwrap_err();
    assert_eq!(native.views(&roots[1..], 8, 4), vec![failure]);
    assert_eq!(native.frame(), 1);
    assert_eq!(native.resource("counter"), serde_json::json!(1));
}
