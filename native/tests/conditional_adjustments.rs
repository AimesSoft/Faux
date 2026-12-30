//! 对照源码、重新装载的发布物、变更后的两种交付计划和同一程序的全量原生。
use faux::{SourceFile, code::Value as Product};
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::json;
use std::fs;

const HOST: &str = "module batch : sim
var mode:i32=0
fn step(n:i32)->i32 { mode=n; if n<0 { return 1 }; n+1 }
fn sibling()->i32 { mode }
fn write()->bool { mode+=1; true }
enum Plan { Free, Paid(i32) }
fn issue(n:i32)->Plan { Plan.Paid(n) }
fn price(p:Plan)->i32 { match p { Plan.Free=>0, Plan.Paid(n)=>n } }
fn cost()->i32 { price(issue(2)) }
fn zero()->i32 { price(Plan.Free) }";

const MORE: &str = "module more : sim
use batch.*
const inc:i32=3
fn selected()->bool { mode>0 }
patch raise when selected() on step { add inc+1, scale 3 }
patch cap when mode==2 on step { at_most 20 }
patch early when mode<0 on step { add 5 }
patch fail when mode==5 on step { add 2147483647 }
extend Plan { Extra(n:i32) else Plan.Paid(n+1) }
patch use_extra on issue { replace(n) { Plan.Extra(n) } }
patch first when selected() on price at match Plan { case Plan.Extra(x) { x*5 } }
patch second when mode==0 on price at match Plan { case Plan.Extra(x) { return x*3 } }";

fn source(text: &str, name: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        text: text.into(),
        path: format!("absent/{name}.fox"),
        is_mod,
    }
}

#[test]
fn dynamic_adjustments_follow_the_result_and_guarded_cases_follow_the_pattern() {
    let host = source(HOST, "base", false);
    let initial = Release::compile(std::slice::from_ref(&host)).unwrap();
    let next = initial.edit(&json!([{"add":MORE}])).unwrap();
    let next = Release::decode(&next.encode().unwrap()).unwrap();
    let undo = next.remove(&["more"]).unwrap();
    let mut source = faux::run::Session::new(
        faux::build(&[host, source(MORE, "more", true)])
            .unwrap()
            .code,
        &[],
    )
    .unwrap();
    let mut reference = next.instantiate().unwrap();
    let root = std::env::temp_dir().join(format!("faux-guarded-plan-{}", std::process::id()));
    let app = root.join("app");
    let code = root.join("code");
    Executable::build_program(initial, Default::default(), &code, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    fs::remove_dir_all(code).unwrap();
    let mut instances = [Profile::Jit, Profile::Interpreter]
        .map(|profile| Instance::new(Executable::load(&app, profile).unwrap()).unwrap());
    for instance in &mut instances {
        let report = instance.executable().report();
        assert!(
            report.compiled.is_empty()
                && report.bytecode.is_empty()
                && report.aot.contains("batch::step")
        );
        assert_eq!(instance.invoke("batch::step", &[json!(1)]).unwrap(), 2);
        let plan = instance.prepare(next.clone(), Default::default()).unwrap();
        instance.adopt(plan).unwrap();
        let report = instance.executable().report();
        assert!(report.aot.contains("batch::sibling"));
        match report.profile {
            Profile::Jit => {
                assert!(report.compiled.contains("batch::step") && report.bytecode.is_empty())
            }
            Profile::Interpreter => {
                assert!(report.bytecode.contains_key("batch::step") && report.compiled.is_empty())
            }
        }
    }
    let mut full = Instance::new(
        Executable::build_program(
            next.clone(),
            Default::default(),
            &root.join("full"),
            Profile::default(),
        )
        .unwrap(),
    )
    .unwrap();
    let report = full.executable().report();
    assert!(report.compiled.is_empty() && report.bytecode.is_empty());
    for (n, expected, price) in [(0, 1, 6), (2, 20, 10), (0, 1, 6), (-1, 6, 3), (1, 18, 10)] {
        for (name, args, expected) in [
            ("step", vec![json!(n)], expected),
            ("cost", vec![], price),
            ("zero", vec![], 0),
            ("sibling", vec![], n),
        ] {
            let input = args.iter().map(|_| Product::Int(n.into())).collect();
            assert_eq!(
                source.call(&format!("batch.{name}"), input).unwrap(),
                Product::Int(expected.into())
            );
            let name = format!("batch::{name}");
            assert_eq!(reference.invoke(&name, &args).unwrap(), expected);
            for instance in instances.iter_mut().chain([&mut full]) {
                assert_eq!(instance.invoke(&name, &args).unwrap(), expected);
            }
        }
    }
    assert!(
        next.edit(&json!([{"revise":"more::raise","condition":true,"body":"{ write() }"}]))
            .is_err()
    );
    for instance in instances.iter_mut().chain([&mut full]) {
        let before = instance.snapshot().resources;
        assert!(instance.invoke("batch::step", &[json!(5)]).is_err());
        assert_eq!(instance.snapshot().resources, before);
        assert_eq!(instance.invoke("batch::sibling", &[]).unwrap(), 1);
        assert_eq!(instance.current_release().version(), next.version());
    }
    for instance in &mut instances {
        let plan = instance.prepare(undo.clone(), Default::default()).unwrap();
        instance.adopt(plan).unwrap();
        let report = instance.executable().report();
        assert!(
            report.aot.contains("batch::step")
                && report.compiled.is_empty()
                && report.reused_jit.is_empty()
                && report.bytecode.is_empty()
        );
        assert_eq!(instance.invoke("batch::step", &[json!(5)]).unwrap(), 6);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn conditions_have_one_word_per_term_even_across_a_sixty_four_bit_boundary() {
    let host = source(
        "module batch : sim
var mode:i32=0
fn step(n:i32)->i32 { mode=n; 1 }",
        "host",
        false,
    );
    let mut additions = String::from("module large : sim\n");
    for i in 1..=67 {
        additions += &format!("patch term{i} when batch.mode>={i} on batch.step {{ add {i} }}\n");
    }
    let base = Release::compile(&[host]).unwrap();
    let next = base.edit(&json!([{"add":additions}])).unwrap();
    let root = std::env::temp_dir().join(format!("faux-many-conditions-{}", std::process::id()));
    let mut full = Instance::new(
        Executable::build_program(next.clone(), Default::default(), &root, Profile::default())
            .unwrap(),
    )
    .unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let mut app = Instance::new(
            Executable::build_program(base.clone(), Default::default(), &root, profile).unwrap(),
        )
        .unwrap();
        let plan = app.prepare(next.clone(), Default::default()).unwrap();
        app.adopt(plan).unwrap();
        for n in [0, 1, 63, 64, 65, 67] {
            let args = [json!(n)];
            let expected = 1 + n * (n + 1) / 2;
            assert_eq!(app.invoke("batch::step", &args).unwrap(), expected);
            assert_eq!(full.invoke("batch::step", &args).unwrap(), expected);
        }
    }
    fs::remove_dir_all(root).unwrap();
}
