//! 实例化后仍可转交声明过的借用回调，next 只能调换已检查的普通值。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::json;
use std::fs;

const SOURCE: &str = r#"
module callbacks : sim
fn choose<T>(g:fn()->i32,context:[T],x:T,y:T)->[T] { [x] }
fn seven()->i32 { 7 }
fn nine()->i32 { 9 }
fn receive(f:fn()->i32)->i32 {
    let empty:[fn()->i32]=[]
    let selected=#here choose(f,empty,seven,nine)
    selected[0]()
}
fn entry()->i32 { let x=27; receive(fn(){x}) }
fn maker<T>(value:T)->escaping fn(fn(T)->T)->T { fn(cb:fn(T)->T){ cb(value) } }
fn forward(f:fn(i32)->i32)->i32 { let apply=maker(15); apply(f) }
fn higher()->i32 { let x=12; forward(fn(n:i32){ x+n }) }
"#;

const SWAP: &str = r#"
module observer : sim
patch log on callbacks.receive at #here {
    around(g,empty,left,right) { next(g,empty,right,left) }
}
"#;

#[test]
fn checked_inputs_and_higher_order_calls_remain_valid_after_an_edit() {
    let release = Release::compile(&[SourceFile {
        path: "callbacks.fox".into(),
        text: SOURCE.into(),
        is_mod: false,
    }])
    .unwrap();
    for input in ["g", "host.f"] {
        let rule = SWAP.replace("right,left", &format!("{input},left"));
        let message = release.edit(&json!([{"add":rule}])).err().unwrap();
        assert!(
            message.contains("不逃逸") && message.contains("next"),
            "{message}"
        );
    }
    let edited = release.edit(&json!([{"add":SWAP}])).unwrap();
    let edited = Release::decode(&edited.encode().unwrap()).unwrap();
    let root = std::env::temp_dir().join(format!("faux-generic-callbacks-{}", std::process::id()));
    let bundle = root.join("app");
    let cache = root.join("cache");
    let build = |release| {
        Executable::build_program(release, Default::default(), &cache, Profile::default()).unwrap()
    };
    build(release).export(&bundle).unwrap();
    let mut full = Instance::new(build(edited.clone())).unwrap();
    let mut reference = edited.instantiate().unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe = Executable::load(&bundle, profile).unwrap();
        assert!(exe.report().compiled.is_empty() && exe.report().bytecode.is_empty());
        let mut live = Instance::new(exe).unwrap();
        assert_eq!(live.invoke("callbacks::entry", &[]).unwrap(), 7);
        assert_eq!(live.invoke("callbacks::higher", &[]).unwrap(), 27);
        let plan = live.prepare(edited.clone(), Default::default()).unwrap();
        live.adopt(plan).unwrap();
        let report = live.executable().report();
        assert!(report.aot.contains("callbacks::higher"));
        match profile {
            Profile::Interpreter => assert!(
                report.bytecode.contains_key("callbacks::receive") && report.compiled.is_empty()
            ),
            Profile::Jit => assert!(
                report.compiled.contains("callbacks::receive") && report.bytecode.is_empty()
            ),
        }
        for (entry, expected) in [("callbacks::entry", 9), ("callbacks::higher", 27)] {
            assert_eq!(reference.invoke(entry, &[]).unwrap(), expected);
            assert_eq!(full.invoke(entry, &[]).unwrap(), expected);
            assert_eq!(live.invoke(entry, &[]).unwrap(), expected);
        }
    }
    fs::remove_dir_all(root).unwrap();
}
