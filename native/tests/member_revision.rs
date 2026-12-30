//! 丢弃构建目录后，在分发物内把另一字段的默认值迁入扩展字段。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::{Value, json};

const HOST: &str = r#"module inventory : sim
use std.program.*
struct Item { cost:i32 = 2, key:i32 }
var saved:Item=Item{ key:1 }
var ticket:i64=0
fn fresh()->Item { Item{ key:2 } }
fn status()->Text { read_property(adoption_result(ticket),"/status") }
fn transfer(source:Text,target:Text) {
    let body=read_property(inspect_definition(source), "/editableBody")
    ticket=request_adoption(revise_definition(target,body))
}
enum Grade { Base, Plus(i32) }
fn show(g:Grade)->i32 { match g { Grade.Base => 0, Grade.Plus(n) => n } }
fn get(n:i32)->Grade { Grade.Plus(n) }
fn sample(n:i32)->i32 { show(get(n)) }
"#;
const EXT: &str = r#"module extras : sim
use inventory.*
extend Item { margin:i32 = 7 }
extend Grade { Beta(x:i32) else Grade.Plus(x+3) }
patch supply on get { replace(n) { Grade.Beta(n) } }
fn read()->i32 { fresh().margin }
fn saved_margin()->i32 { saved.margin }
"#;
fn call(instance: &mut Instance, name: &str, args: &[Value]) -> Value {
    instance.invoke(name, args).unwrap()
}

#[test]
fn self_revision_changes_construction_and_fallback_without_reinitializing_existing_objects() {
    let files = faux::library::complete(vec![SourceFile {
        path: "absent/inventory.fox".into(),
        text: HOST.into(),
        is_mod: false,
    }]);
    let base = Release::compile(&files)
        .unwrap()
        .edit(&json!([{"add":EXT}]))
        .unwrap();
    let dir = std::env::temp_dir().join(format!("faux-member-{}", std::process::id()));
    let cache = dir.join("code");
    let app = dir.join("app");
    let script = || serde_json::from_value(json!({"frames":0})).unwrap();
    Executable::build(base.clone(), script(), &cache, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    std::fs::remove_dir_all(cache).unwrap();
    let mut fresh = None;
    for profile in [Profile::Jit, Profile::Interpreter] {
        let exe = Executable::load(&app, profile).unwrap();
        assert!(exe.report().bytecode.is_empty() && exe.report().compiled.is_empty());
        let mut instance = Instance::new(exe).unwrap();
        assert_eq!(call(&mut instance, "extras::read", &[]), 7);
        assert_eq!(call(&mut instance, "inventory::sample", &[json!(5)]), 8);
        call(
            &mut instance,
            "inventory::transfer",
            &[
                json!("inventory::Item.cost"),
                json!("inventory::Item.margin"),
            ],
        );
        assert_eq!(call(&mut instance, "inventory::status", &[]), "Adopted");
        assert_eq!(call(&mut instance, "extras::read", &[]), 2);
        assert_eq!(call(&mut instance, "extras::saved_margin", &[]), 7);
        let updated = Release::decode(&instance.current_release().encode().unwrap()).unwrap();
        let next = updated
            .edit(&json!([{"revise":"inventory::Grade.Beta","body":"{ Grade.Plus(x * 2) }"}]))
            .unwrap();
        let plan = instance.prepare(next.clone(), Default::default()).unwrap();
        instance.adopt(plan).unwrap();
        let full = fresh.get_or_insert_with(|| {
            let exe = Executable::build(
                next.clone(),
                script(),
                &dir.join("fresh"),
                Profile::default(),
            )
            .unwrap();
            Instance::new(exe).unwrap()
        });
        for n in [-4, 0, 5, 20] {
            let args = [json!(n)];
            let value = call(&mut instance, "inventory::sample", &args);
            assert_eq!(value, n * 2);
            assert_eq!(value, call(full, "inventory::sample", &args));
        }
        assert_eq!(call(full, "extras::saved_margin", &[]), 2);
        assert_eq!(call(&mut instance, "extras::saved_margin", &[]), 7);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_program_can_patch_one_default_call_before_republishing_and_undoing_its_child() {
    let host = format!(
        r#"{HOST}
fn level(n:i32)->i32 {{n+1}}
fn add_at_use(id:Text,delta:i32) {{
    let site=read_property(inspect_definition(id),"/uses/0")
    ticket=request_adoption(patch_integer("more::tip",read_property(site,"/owner"),read_property(site,"/key"),"add",delta))
}}"#
    );
    let base = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "absent/record.fox".into(),
        text: host,
        is_mod: false,
    }]))
    .unwrap()
    .edit(&json!([{"add":EXT.replace("margin:i32 = 7","margin:i32 = level(6)")}]))
    .unwrap();
    let dir = std::env::temp_dir().join(format!("faux-field-calls-{}", std::process::id()));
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
    for profile in [Profile::Jit, Profile::Interpreter] {
        let mut instance = Instance::new(Executable::load(&app, profile).unwrap()).unwrap();
        assert_eq!(call(&mut instance, "extras::read", &[]), 7);
        call(
            &mut instance,
            "inventory::add_at_use",
            &[json!("inventory::level"), json!(3)],
        );
        assert_eq!(call(&mut instance, "inventory::status", &[]), "Adopted");
        assert_eq!(call(&mut instance, "extras::read", &[]), 10);
        assert_eq!(call(&mut instance, "extras::saved_margin", &[]), 7);
        assert_eq!(call(&mut instance, "inventory::level", &[json!(6)]), 7);
        let destination = dir.join(format!("renew-{profile:?}"));
        instance
            .executable()
            .republish(&destination, &dir.join("republish"))
            .unwrap();
        let mut instance = Instance::new(Executable::load(&destination, profile).unwrap()).unwrap();
        let initial = instance.current_release().clone();
        assert_eq!(call(&mut instance, "extras::saved_margin", &[]), 10);
        let child = initial
            .edit(&json!([{"patch":"later::again","target":"more::tip","op":"scale","value":2}]))
            .unwrap();
        let mut full = Instance::new(
            Executable::build_program(
                child.clone(),
                Default::default(),
                &dir.join("full"),
                Profile::default(),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(call(&mut full, "extras::read", &[]), 20);
        let undo = child.remove(&["later"]).unwrap();
        assert_eq!(undo.version(), initial.version());
        for (release, expected) in [(child, 20), (undo, 10), (base.clone(), 7)] {
            let plan = instance.prepare(release, Default::default()).unwrap();
            instance.adopt(plan).unwrap();
            assert_eq!(call(&mut instance, "extras::read", &[]), expected);
            assert_eq!(call(&mut instance, "extras::saved_margin", &[]), 10);
            assert_eq!(call(&mut instance, "inventory::level", &[json!(6)]), 7);
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_program_can_patch_one_fallback_call_republish_and_revise_the_child() {
    let host = format!(
        r#"{HOST}
fn level(n:i32)->i32 {{n+1}}
const sample_cost:i32=sample(5)
fn result()->i32 {{sample_cost*100+sample(5)}}
fn add_at_fallback()->i32 {{
    let site=read_property(inspect_definition("inventory::level"),"/uses/0")
    ticket=request_adoption(patch_integer("more::tip",read_property(site,"/owner"),read_property(site,"/key"),"add",3))
    result()
}}"#
    );
    let extra = EXT.replace(
        "Grade.Plus(x+3)",
        "{if x==5 {return Grade.Plus(level(x))}; Grade.Base}",
    );
    let base = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "absent/fallback.fox".into(),
        text: host,
        is_mod: false,
    }]))
    .unwrap()
    .edit(&json!([{"add":extra}]))
    .unwrap();
    let dir = std::env::temp_dir().join(format!("faux-fallback-calls-{}", std::process::id()));
    let app = dir.join("app");
    let build = |release: Release, name: &str| {
        Executable::build_program(
            release,
            Default::default(),
            &dir.join(name),
            Profile::default(),
        )
        .unwrap()
    };
    build(base.clone(), "base").export(&app).unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let mut instance = Instance::new(Executable::load(&app, profile).unwrap()).unwrap();
        let report = instance.executable().report();
        assert!(report.bytecode.is_empty() && report.compiled.is_empty());
        assert_eq!(call(&mut instance, "inventory::add_at_fallback", &[]), 606);
        assert_eq!(call(&mut instance, "inventory::status", &[]), "Adopted");
        assert_eq!(call(&mut instance, "inventory::result", &[]), 909);
        assert_eq!(call(&mut instance, "inventory::level", &[json!(5)]), 6);
        let map = instance.executable().frames("inventory::show").unwrap();
        let site = map["frames"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|f| f["sites"].as_array().unwrap())
            .find(|s| s["layers"][0]["id"] == "more::tip")
            .unwrap_or_else(|| panic!("{map}"));
        let release = instance.current_release();
        let target = &release.inspect("more::tip").unwrap()["editableTarget"];
        assert_eq!(site["owner"], "inventory::Grade.Beta");
        assert_eq!(site["owner"], target["owner"]);
        assert_eq!(site["key"], target["key"]);
        assert_eq!(
            site["origin"],
            release.inspect("inventory::Grade.Beta").unwrap()["origin"]
        );
        let dest = dir.join(format!("revised-{profile:?}"));
        instance
            .executable()
            .republish(&dest, &dir.join("republish"))
            .unwrap();
        let mut instance = Instance::new(Executable::load(&dest, profile).unwrap()).unwrap();
        let revised = instance.current_release().clone();
        let next = revised
            .edit(&json!([{"patch":"later::again","target":"more::tip","op":"scale","value":2}]))
            .unwrap();
        for (i, (release, expected)) in [(next, 1818), (revised, 909), (base.clone(), 606)]
            .into_iter()
            .enumerate()
        {
            let mut full = Instance::new(build(release.clone(), &format!("full-{i}"))).unwrap();
            assert_eq!(call(&mut full, "inventory::result", &[]), expected);
            let plan = instance.prepare(release, Default::default()).unwrap();
            instance.adopt(plan).unwrap();
            let report = instance.executable().report();
            assert!(report.aot.contains("inventory::level"));
            if i == 0 {
                match profile {
                    Profile::Interpreter => {
                        assert!(!report.bytecode.is_empty() && report.compiled.is_empty())
                    }
                    Profile::Jit => {
                        assert!(report.bytecode.is_empty() && !report.compiled.is_empty())
                    }
                }
            }
            assert_eq!(call(&mut instance, "inventory::result", &[]), expected);
            assert_eq!(call(&mut instance, "inventory::sample", &[json!(0)]), 0);
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_program_can_weave_a_projected_value_without_wrapping_its_constructor() {
    let host = r#"module stock : sim
use std.program.*
struct Row { qty:i32 = 3 }
var ticket:i64=0
fn total()->i32 {fresh().qty}
fn fresh()->Row {Row{}}
fn other()->i32 {fresh().qty}
const saved:i32=total()
fn sample()->i32 {saved*100+total()}
fn apply()->i32 {
    let site=read_property(inspect_definition("stock::Row.qty"),"/uses/0")
    ticket=request_adoption(patch_integer("more::tip",read_property(site,"/owner"),read_property(site,"/key"),"add",3))
    sample()
}
fn status()->Text {read_property(adoption_result(ticket),"/status")}"#;
    let base = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "absent/projection.fox".into(),
        text: host.into(),
        is_mod: false,
    }]))
    .unwrap();
    let dir = std::env::temp_dir().join(format!("faux-field-use-{}", std::process::id()));
    let app = dir.join("app");
    let build = |release: Release, name: &str| {
        Executable::build_program(
            release,
            Default::default(),
            &dir.join(name),
            Profile::default(),
        )
        .unwrap()
    };
    build(base, "base").export(&app).unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let mut instance = Instance::new(Executable::load(&app, profile).unwrap()).unwrap();
        let report = instance.executable().report();
        assert!(report.bytecode.is_empty() && report.compiled.is_empty());
        assert_eq!(call(&mut instance, "stock::apply", &[]), 303);
        assert_eq!(call(&mut instance, "stock::status", &[]), "Adopted");
        let report = instance.executable().report();
        assert!(report.aot.contains("stock::fresh"));
        match profile {
            Profile::Interpreter => {
                assert!(!report.bytecode.is_empty() && report.compiled.is_empty())
            }
            Profile::Jit => assert!(report.bytecode.is_empty() && !report.compiled.is_empty()),
        }
        let mut full = Instance::new(build(instance.current_release().clone(), "full")).unwrap();
        for (name, expected) in [("stock::sample", 606), ("stock::other", 3)] {
            assert_eq!(call(&mut instance, name, &[]), expected);
            assert_eq!(call(&mut full, name, &[]), expected);
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_program_can_add_a_default_to_a_required_field_and_restore_it_after_republication() {
    let text = format!(
        "{}\n{}",
        HOST.replace("cost:i32 = 2", "cost:i32 = 7"),
        r#"
fn check()->i32 {saved.key*100+fresh().key}
fn omit()->i32 {
    ticket=request_adoption(build_change("[{\"revise\":\"inventory::fresh\",\"body\":\"{ Item{} }\"}]"))
    check()
}
fn undo(id:Text)->i32 {
    let original=read_property(inspect_definition(id),"/introducedBody")
    ticket=request_adoption(revise_definition(id,original))
    check()
}"#
    );
    let base = Release::compile(&[SourceFile {
        path: "absent/inventory.fox".into(),
        text,
        is_mod: false,
    }])
    .unwrap();
    let root = std::env::temp_dir().join(format!("faux-required-{}", std::process::id()));
    let app = root.join("app");
    let cache = root.join("cache");
    Executable::build_program(base.clone(), Default::default(), &cache, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    std::fs::remove_dir_all(&cache).unwrap();
    let key = json!("inventory::Item.key");
    let first = |call: &mut dyn FnMut(&str, &[Value]) -> Value| {
        call(
            "inventory::transfer",
            &[json!("inventory::Item.cost"), key.clone()],
        );
        assert_eq!(call("inventory::status", &[]), "Adopted");
        assert_eq!(call("inventory::omit", &[]), 102);
        assert_eq!(call("inventory::status", &[]), "Adopted");
        assert_eq!(call("inventory::check", &[]), 107);
    };
    let last = |call: &mut dyn FnMut(&str, &[Value]) -> Value| {
        assert_eq!(call("inventory::undo", std::slice::from_ref(&key)), 107);
        assert_eq!(call("inventory::status", &[]), "Conflict");
        assert_eq!(call("inventory::undo", &[json!("inventory::fresh")]), 107);
        assert_eq!(call("inventory::status", &[]), "Adopted");
        assert_eq!(call("inventory::undo", std::slice::from_ref(&key)), 102);
        assert_eq!(call("inventory::status", &[]), "Adopted");
        assert_eq!(call("inventory::check", &[]), 102);
    };
    let mut reference = base.instantiate().unwrap();
    first(&mut |entry, args| reference.invoke(entry, args).unwrap());
    let revised = reference.current_release().unwrap().version().to_owned();
    last(&mut |entry, args| reference.invoke(entry, args).unwrap());
    for profile in [Profile::Interpreter, Profile::Jit] {
        let mut instance = Instance::new(Executable::load(&app, profile).unwrap()).unwrap();
        first(&mut |entry, args| instance.invoke(entry, args).unwrap());
        assert_eq!(instance.generation(), 2);
        assert_eq!(instance.current_release().version(), revised);
        let report = instance.executable().report();
        assert!(report.aot.contains("inventory::sample"));
        match profile {
            Profile::Interpreter => {
                assert!(report.compiled.is_empty() && !report.bytecode.is_empty())
            }
            Profile::Jit => assert!(!report.compiled.is_empty() && report.bytecode.is_empty()),
        }
        let dest = root.join(format!("full-{profile:?}"));
        instance.executable().republish(&dest, &cache).unwrap();
        let mut full = Instance::new(Executable::load(&dest, profile).unwrap()).unwrap();
        assert_eq!(full.current_release().version(), revised);
        let report = full.executable().report();
        assert!(report.compiled.is_empty() && report.bytecode.is_empty());
        assert_eq!(call(&mut full, "inventory::check", &[]), 107);
        last(&mut |entry, args| full.invoke(entry, args).unwrap());
        assert_eq!(full.generation(), 2);
        assert_eq!(
            full.current_release().version(),
            reference.current_release().unwrap().version()
        );
        assert_eq!(
            full.current_release()
                .inspect("inventory::Item.key")
                .unwrap()["editableBody"],
            json!({"required":true})
        );
    }
    std::fs::remove_dir_all(root).unwrap();
}
