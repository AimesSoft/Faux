//! 同一个声明的条件在每一层入口执行。只改条件内部的一次调用，核对两种
//! 增量配置与同一版本的全量编译，也核对冻结结果和未修改的直接调用。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::json;
use std::fs;

const HOST: &str = "module bill : sim
fn total()->i32 { 3 }
const stored:i32=total()
fn read()->i32 { stored*100+total() }";
const PAIR: &str = "module sale : sim
fn enabled(n:i32)->bool { n>1 }
patch pair when #status enabled(1) on bill.total { map(v){v*2}, map(v){v+5} }";

#[test]
fn a_guard_call_is_edited_reopened_and_rolled_back_on_both_policies() {
    let base = Release::compile(
        &[HOST, PAIR]
            .into_iter()
            .enumerate()
            .map(|(i, text)| SourceFile {
                path: format!("absent/{i}.fx"),
                text: text.into(),
                is_mod: i > 0,
            })
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let edited = base.edit(&json!([{"add":"module more : sim\npatch activate on sale.pair at when > call sale.enabled { around(n){next(n+1)} }"}])).unwrap();
    let edited = Release::decode(&edited.encode().unwrap()).unwrap();
    let revised = edited
        .edit(&json!([{"revise":"more::activate","body":"{next(n-1)}"}]))
        .unwrap();
    let revised = Release::decode(&revised.encode().unwrap()).unwrap();
    let dir = std::env::temp_dir().join(format!("faux-guard-sites-{}", std::process::id()));
    let app = dir.join("app");
    Executable::build_program(
        base.clone(),
        Default::default(),
        &dir.join("base"),
        Profile::default(),
    )
    .unwrap()
    .export(&app)
    .unwrap();
    let mut mixed = [Profile::Interpreter, Profile::Jit]
        .map(|p| Instance::new(Executable::load(&app, p).unwrap()).unwrap());
    for instance in &mut mixed {
        let initial = instance.executable().report();
        assert!(initial.bytecode.is_empty() && initial.compiled.is_empty());
        assert_eq!(instance.invoke("bill::read", &[]).unwrap(), 303);
    }
    for (index, (release, expected)) in [(edited, 1616), (revised, 303), (base, 303)]
        .into_iter()
        .enumerate()
    {
        let mut full = Instance::new(
            Executable::build_program(
                release.clone(),
                Default::default(),
                &dir.join(format!("full-{index}")),
                Profile::default(),
            )
            .unwrap(),
        )
        .unwrap();
        let report = full.executable().report();
        assert!(report.bytecode.is_empty() && report.compiled.is_empty());
        assert_eq!(full.invoke("bill::read", &[]).unwrap(), expected);
        assert_eq!(
            release
                .instantiate()
                .unwrap()
                .invoke("bill::read", &[])
                .unwrap(),
            expected
        );
        for instance in &mut mixed {
            let plan = instance
                .prepare(release.clone(), Default::default())
                .unwrap();
            instance.adopt(plan).unwrap();
            let report = instance.executable().report();
            assert!(report.aot.contains("sale::enabled"));
            if index == 2 {
                assert!(report.bytecode.is_empty() && report.compiled.is_empty());
            } else {
                match report.profile {
                    Profile::Interpreter => {
                        assert!(!report.bytecode.is_empty() && report.compiled.is_empty())
                    }
                    Profile::Jit => {
                        assert!(!report.compiled.is_empty() && report.bytecode.is_empty())
                    }
                }
            }
            assert_eq!(
                instance.invoke("sale::enabled", &[json!(1)]).unwrap(),
                false
            );
            assert_eq!(instance.invoke("bill::read", &[]).unwrap(), expected);
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
