//! 取回被折叠的常量和子句，分别修改条件及数值，再次发布后和全量原生比较。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::{Value, json};
use std::fs;

const BILL: &str = r#"module bill : sim
use std.program.*
const step:i32 = 2
const switch_on:bool = true
fn leaf(n:i32)->i32 { n*step }
fn total(n:i32)->i32 { #sum leaf(n)+1 }
fn sibling()->i32 { 11 }
var ticket:i64 = 0
fn enable()->i32 {
    let body=read_property(inspect_definition("bill::switch_on"),"/editableBody")
    ticket=request_adoption(revise_definition("sale::active", body))
    total(3)
}
fn status()->Text { read_property(adoption_result(ticket),"/status") }
"#;
const SALE: &str = "module sale : sim
const active:bool = false
patch tweak when active on bill.total at #sum { around(n) { next(n)+4 } }
patch raise on bill.step { add 3 }";

fn adopt(instance: &mut Instance, edit: Value) {
    let next = instance.current_release().edit(&edit).unwrap();
    let plan = instance.prepare(next, Default::default()).unwrap();
    instance.adopt(plan).unwrap();
}

#[test]
fn folded_conditions_and_values_are_rechecked_after_a_request_from_the_distributed_program() {
    let files = faux::library::complete(vec![SourceFile {
        path: "absent/bill.fox".into(),
        text: BILL.into(),
        is_mod: false,
    }]);
    let initial = Release::compile(&files)
        .unwrap()
        .edit(&json!([{"add":SALE}]))
        .unwrap();
    let root = std::env::temp_dir().join(format!("faux-constant-revision-{}", std::process::id()));
    let script = || serde_json::from_value(json!({"frames":0})).unwrap();
    let app = root.join("app");
    let code = root.join("code");
    Executable::build(initial.clone(), script(), &code, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    fs::remove_dir_all(code).unwrap();
    let mut fresh = None;
    for profile in [Profile::Jit, Profile::Interpreter] {
        let exe = Executable::load(&app, profile).unwrap();
        assert!(exe.report().compiled.is_empty() && exe.report().bytecode.is_empty());
        let mut instance = Instance::new(exe).unwrap();
        assert_eq!(instance.invoke("bill::enable", &[]).unwrap(), 16);
        assert_eq!(instance.invoke("bill::status", &[]).unwrap(), "Adopted");
        assert_eq!(instance.invoke("bill::total", &[json!(3)]).unwrap(), 20);
        assert!(instance.executable().report().aot.contains("bill::leaf"));
        adopt(
            &mut instance,
            json!([
                {"revise":"bill::step","body":"{ 5 }"},
                {"revise":"sale::raise","body":"{ 7 }"}
            ]),
        );
        let selected = instance.executable().report();
        assert!(selected.aot.contains("bill::sibling"));
        // 内嵌旧值 5 的版本失效，按表读取该常量的预编译入口仍然有效。
        assert!(selected.aot.contains("bill::leaf"));
        assert!(
            selected
                .rejected
                .iter()
                .any(|r| r.entry.region == "bill::leaf"
                    && r.fact == faux_exec::abi::Fact::Constant("bill::step".into())
                    && r.changes.iter().any(|change| change.patch == "sale::raise"))
        );
        match profile {
            Profile::Jit => assert!(selected.reused_jit.contains("bill::total")),
            Profile::Interpreter => assert!(selected.bytecode.contains_key("bill::total")),
        }
        let current = instance.current_release().clone();
        let full = fresh.get_or_insert_with(|| {
            Instance::new(
                Executable::build(
                    Release::decode(&current.encode().unwrap()).unwrap(),
                    script(),
                    &root.join("fresh"),
                    Profile::default(),
                )
                .unwrap(),
            )
            .unwrap()
        });
        for n in [-2, 0, 3, 11] {
            let args = [json!(n)];
            let answer = instance.invoke("bill::total", &args).unwrap();
            assert_eq!(answer, 12 * n + 5);
            assert_eq!(answer, full.invoke("bill::total", &args).unwrap());
        }
        let undo = ["bill::step", "sale::raise", "sale::active"].map(|name| {
            json!({"revise":name,
            "body":current.inspect(name).unwrap()["introducedBody"]})
        });
        adopt(&mut instance, json!(undo));
        assert_eq!(instance.invoke("bill::total", &[json!(3)]).unwrap(), 16);
        let report = instance.executable().report();
        assert!(
            report.bytecode.is_empty()
                && report.compiled.is_empty()
                && report.reused_jit.is_empty()
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn state_initializers_are_editable_objects_and_only_replay_when_explicitly_requested() {
    let files = faux::library::complete(vec![SourceFile {
        path: "absent/preferences.fox".into(),
        is_mod: false,
        text: r#"module preferences : sim
use std.program.*
struct Settings { level:i32 = 5 }
var active:Settings=default
var preset:Settings=Settings { level:12 }
var ticket:i64=0
fn read()->i32 { active.level }
fn status()->Text { read_property(adoption_result(ticket),"/status") }
fn install()->i32 {
    active.level+=2
    let body=read_property(inspect_definition("preferences::preset"),"/editableBody")
    ticket=request_adoption(revise_definition("preferences::active",body))
    read()
}
fn reset()->i32 {
    let body=read_property(inspect_definition("preferences::active"),"/introducedBody")
    let change=revise_definition("preferences::active",body)
    ticket=request_migration(change,"[{\"initialize\":\"preferences::active\"}]")
    read()
}"#
        .into(),
    }]);
    let initial = Release::compile(&files).unwrap();
    let dir = std::env::temp_dir().join(format!("faux-state-revision-{}", std::process::id()));
    let app = dir.join("app");
    let code = dir.join("code");
    Executable::build_program(initial, Default::default(), &code, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    fs::remove_dir_all(code).unwrap();
    let mut fresh = None;
    for profile in [Profile::Jit, Profile::Interpreter] {
        let mut instance = Instance::new(Executable::load(&app, profile).unwrap()).unwrap();
        assert_eq!(instance.invoke("preferences::read", &[]).unwrap(), 5);
        assert_eq!(instance.invoke("preferences::install", &[]).unwrap(), 7);
        assert_eq!(
            instance.invoke("preferences::status", &[]).unwrap(),
            "Adopted"
        );
        assert_eq!(instance.invoke("preferences::read", &[]).unwrap(), 7);
        let report = instance.executable().report();
        assert!(report.aot.contains("preferences::read"));
        assert!(report.compiled.is_empty() && report.bytecode.is_empty());
        let current = Release::decode(&instance.current_release().encode().unwrap()).unwrap();
        let full = fresh.get_or_insert_with(|| {
            let exe = Executable::build_program(
                current.clone(),
                Default::default(),
                &dir.join("fresh"),
                Profile::default(),
            )
            .unwrap();
            Instance::new(exe).unwrap()
        });
        assert_eq!(full.current_release().version(), current.version());
        assert_eq!(full.invoke("preferences::read", &[]).unwrap(), 12);
        assert_eq!(
            current
                .instantiate()
                .unwrap()
                .invoke("preferences::read", &[])
                .unwrap(),
            12
        );
        adopt(
            &mut instance,
            json!([{"revise":"preferences::Settings.level","body":"{ 8 }"}]),
        );
        assert_eq!(instance.invoke("preferences::reset", &[]).unwrap(), 7);
        assert_eq!(
            instance.invoke("preferences::status", &[]).unwrap(),
            "Adopted"
        );
        assert_eq!(instance.invoke("preferences::read", &[]).unwrap(), 8);
        assert_eq!(
            instance
                .current_release()
                .inspect("preferences::active")
                .unwrap()["editableBody"],
            json!({"default":true})
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn faux_can_patch_an_unexecuted_call_and_activate_it_after_republishing() {
    let files = faux::library::complete(vec![SourceFile {
        path: "absent/billing.fox".into(),
        is_mod: false,
        text: r#"module billing : sim
use std.program.*
const yes:bool=true
var ticket:i64=0
fn step(n:i32)->i32 { n+1 }
fn status()->Text { read_property(adoption_result(ticket),"/status") }
fn edit()->i32 {
    let user = read_property(inspect_definition("sale::scale"),"/uses/0")
    let target = read_property(user,"/owner")
    let key = read_property(user,"/key")
    ticket=request_adoption(patch_integer("extra::tip",target,key,"add",3))
    step(1)
}
fn installed()->Text { read_property(inspect_definition("extra::tip"),"/active") }
fn enable()->i32 {
    let body=read_property(inspect_definition("billing::yes"),"/editableBody")
    ticket=request_adoption(build_change("[{\"revise\":\"sale::adjust\",\"condition\":true,\"body\":" + body + "}]"))
    step(1)
}
fn reset()->i32 {
    let body=read_property(inspect_definition("sale::adjust"),"/condition/introducedBody")
    ticket=request_adoption(build_change("[{\"revise\":\"sale::adjust\",\"condition\":true,\"body\":" + body + "}]"))
    step(1)
}"#
        .into(),
    }]);
    let sale = "module sale : sim
const active:bool=false
fn scale(n:i32)->i32 { 2*n }
patch adjust when active on billing.step { around(n) { #price scale(next(n)) } }";
    let base = Release::compile(&files)
        .unwrap()
        .edit(&json!([{"add":sale}]))
        .unwrap();
    let dir = std::env::temp_dir().join(format!("faux-dormant-revision-{}", std::process::id()));
    let app = dir.join("app");
    let code = dir.join("code");
    Executable::build_program(base, Default::default(), &code, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    fs::remove_dir_all(&code).unwrap();
    let mut full = None;
    for profile in [Profile::Interpreter, Profile::Jit] {
        let mut instance = Instance::new(Executable::load(&app, profile).unwrap()).unwrap();
        assert_eq!(instance.invoke("billing::edit", &[]).unwrap(), 2);
        assert_eq!(instance.invoke("billing::status", &[]).unwrap(), "Adopted");
        assert_eq!(instance.invoke("billing::installed", &[]).unwrap(), "false");
        let report = instance.executable().report();
        assert!(report.compiled.is_empty() && report.bytecode.is_empty());
        let next = dir.join(format!("next-{profile:?}"));
        instance.executable().republish(&next, &code).unwrap();
        drop(instance);
        fs::remove_dir_all(&code).unwrap();
        let mut instance = Instance::new(Executable::load(&next, profile).unwrap()).unwrap();
        assert_eq!(instance.invoke("billing::enable", &[]).unwrap(), 2);
        assert_eq!(instance.invoke("billing::status", &[]).unwrap(), "Adopted");
        assert_eq!(instance.invoke("billing::installed", &[]).unwrap(), "true");
        let current = instance.current_release();
        let (reference, fresh) = full.get_or_insert_with(|| {
            let release = Release::decode(&current.encode().unwrap()).unwrap();
            let reference = release.instantiate().unwrap();
            let fresh = Executable::build_program(
                release,
                Default::default(),
                &dir.join("fresh"),
                Profile::default(),
            )
            .unwrap();
            (reference, Instance::new(fresh).unwrap())
        });
        for n in [-2, 0, 1, 13] {
            let args = [json!(n)];
            let result = instance.invoke("billing::step", &args).unwrap();
            assert_eq!(result, 2 * (n + 1) + 3);
            assert_eq!(result, reference.invoke("billing::step", &args).unwrap());
            assert_eq!(result, fresh.invoke("billing::step", &args).unwrap());
            assert_eq!(instance.invoke("sale::scale", &args).unwrap(), 2 * n);
        }
        assert_eq!(instance.invoke("billing::reset", &[]).unwrap(), 7);
        assert_eq!(instance.invoke("billing::status", &[]).unwrap(), "Adopted");
        assert_eq!(instance.invoke("billing::installed", &[]).unwrap(), "false");
        assert_eq!(instance.invoke("billing::step", &[json!(1)]).unwrap(), 2);
        let plan = instance.executable().report();
        assert!(
            plan.aot.contains("billing::step")
                && plan.compiled.is_empty()
                && plan.bytecode.is_empty()
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_running_module_can_revise_a_computed_adjustment_and_reuse_the_original_aot_after_undo() {
    let sources = faux::library::complete(vec![SourceFile {
        path: "absent/batch.fox".into(),
        is_mod: false,
        text: r#"module batch : sim
use std.program.*
const width:i32=2
fn value(n:i32)->i32 { n }
fn other(n:i32)->i32 { n+1 }
fn draft()->i32 { batch.width*3 }
var ticket:i64=0
fn status()->Text { read_property(adoption_result(ticket),"/status") }
fn update(source:Text, pointer:Text)->i32 {
    let body=read_property(inspect_definition(source),pointer)
    ticket=request_adoption(revise_definition("reserve::count",body))
    value(3)
}"#
        .into(),
    }]);
    let reserve = "module reserve : sim
patch count on batch.value { add batch.width+1, scale 2 }";
    let initial = Release::compile(&sources)
        .unwrap()
        .edit(&json!([{"add":reserve}]))
        .unwrap();
    let root =
        std::env::temp_dir().join(format!("faux-computed-adjustment-{}", std::process::id()));
    let app = root.join("app");
    let code = root.join("code");
    Executable::build_program(initial, Default::default(), &code, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    fs::remove_dir_all(code).unwrap();
    let mut fresh = None;
    for profile in [Profile::Jit, Profile::Interpreter] {
        let mut service = Instance::new(Executable::load(&app, profile).unwrap()).unwrap();
        assert_eq!(
            service
                .invoke(
                    "batch::update",
                    &[json!("batch::draft"), json!("/editableBody")]
                )
                .unwrap(),
            12
        );
        assert_eq!(service.invoke("batch::status", &[]).unwrap(), "Adopted");
        let report = service.executable().report();
        assert!(report.aot.contains("batch::other"));
        match profile {
            Profile::Jit => {
                assert!(report.compiled.contains("batch::value") && report.bytecode.is_empty())
            }
            Profile::Interpreter => {
                assert!(report.bytecode.contains_key("batch::value") && report.compiled.is_empty())
            }
        }
        let next = Release::decode(&service.current_release().encode().unwrap()).unwrap();
        let full = fresh.get_or_insert_with(|| {
            Instance::new(
                Executable::build_program(
                    next,
                    Default::default(),
                    &root.join("fresh"),
                    Profile::default(),
                )
                .unwrap(),
            )
            .unwrap()
        });
        for n in [-7, 0, 3, 11] {
            let args = [json!(n)];
            let answer = service.invoke("batch::value", &args).unwrap();
            assert_eq!(answer, (n + 6) * 2);
            assert_eq!(answer, full.invoke("batch::value", &args).unwrap());
        }
        assert_eq!(
            service
                .invoke(
                    "batch::update",
                    &[json!("reserve::count"), json!("/introducedBody")]
                )
                .unwrap(),
            18
        );
        assert_eq!(service.invoke("batch::status", &[]).unwrap(), "Adopted");
        assert_eq!(service.invoke("batch::value", &[json!(3)]).unwrap(), 12);
        let report = service.executable().report();
        assert!(
            report.aot.contains("batch::value")
                && report.compiled.is_empty()
                && report.bytecode.is_empty()
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_program_can_patch_one_state_read_without_adjusting_the_stored_value() {
    let text = r#"module bill : sim
use std.program.*
var ticket:i64=0
var count:i32=2
fn shown()->i32 {count}
fn raw()->i32 {count}
fn put(n:i32){count=n}
fn adjust()->i32 {
    let report=inspect_definition("bill::count")
    var at=0
    loop {
        let use_site=read_property(report,"/uses/"+format(at))
        let owner=read_property(use_site,"/owner")
        if owner=="bill::shown" {
            ticket=request_adoption(patch_integer("more::fee",owner,read_property(use_site,"/key"),"add",3))
            break
        }
        if owner==read_property("{}","/owner") {return 0}
        at+=1
    }
    shown()
}
fn status()->Text {read_property(adoption_result(ticket),"/status")}"#;
    let base = Release::compile(&[SourceFile {
        path: "absent/state.fox".into(),
        text: text.into(),
        is_mod: false,
    }])
    .unwrap();
    let root = std::env::temp_dir().join(format!("faux-state-read-{}", std::process::id()));
    let build = |release, profile| {
        let exe = Executable::build_program(release, Default::default(), &root, profile).unwrap();
        assert!(exe.report().bytecode.is_empty() && exe.report().compiled.is_empty());
        Instance::new(exe).unwrap()
    };
    for profile in [Profile::Jit, Profile::Interpreter] {
        let mut instance = build(base.clone(), profile);
        instance.invoke("bill::put", &[json!(12)]).unwrap();
        assert_eq!(instance.invoke("bill::adjust", &[]).unwrap(), 12);
        assert_eq!(instance.invoke("bill::status", &[]).unwrap(), "Adopted");
        assert!(instance.executable().report().aot.contains("bill::raw"));
        let mut full = build(instance.current_release().clone(), Profile::default());
        full.invoke("bill::put", &[json!(12)]).unwrap();
        for (name, expected) in [("bill::shown", 15), ("bill::raw", 12)] {
            assert_eq!(instance.invoke(name, &[]).unwrap(), expected);
            assert_eq!(full.invoke(name, &[]).unwrap(), expected);
        }
        instance.invoke("bill::put", &[json!(20)]).unwrap();
        assert_eq!(instance.invoke("bill::shown", &[]).unwrap(), 23);
        adopt(&mut instance, json!([{"remove":"more"}]));
        assert_eq!(instance.invoke("bill::shown", &[]).unwrap(), 20);
        assert!(instance.executable().report().aot.contains("bill::shown"));
    }
    fs::remove_dir_all(root).unwrap();
}
