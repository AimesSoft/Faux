//! 默认实参在每个省略它的调用点都要更新，包括已经内联的副本。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::json;
use std::fs;

const BASE: &str = r#"module price : sim
use std.program.*
var calls:i32 = 0
fn bump(x:i32)->i32 { calls+=1; x + 1 }
fn bill(a:i32, b:i32 = #extra bump(a), c:i32 = b + 1)->i32 { a + b + c }
fn implicit(n:i32)->i32 { calls=0; let amount=bill(n); amount*10+calls }
fn partial(n:i32)->i32 { calls=0; let amount=bill(n,4); amount*10+calls }
fn explicit(n:i32)->i32 { calls=0; let amount=bill(n,4,5); amount*10+calls }
fn revised(a:i32)->i32 { #extra bump(a+1) }
fn multiplied(b:i32)->i32 { b*2 }
var ticket:i64 = 0
fn update()->i32 {
    let first=read_property(inspect_definition("price::revised"),"/editableBody")
    let second=read_property(inspect_definition("price::multiplied"),"/editableBody")
    let left="{\"revise\":\"price::bill\",\"parameter\":\"b\",\"body\":" + first + "}"
    let right="{\"revise\":\"price::bill\",\"parameter\":\"c\",\"body\":" + second + "}"
    ticket=request_adoption(build_change("[" + left + "," + right + "]"))
    implicit(2)
}
fn status()->Text { read_property(adoption_result(ticket), "/status") }
"#;
const TIP: &str = "module tip : sim
patch raise on price.bill at #extra { around(x) { next(x)+host.a } }";

#[test]
fn revising_two_defaults_updates_the_copies_at_omitting_calls_only() {
    let files = faux::library::complete(vec![SourceFile {
        path: "absent/price.fox".into(),
        text: BASE.into(),
        is_mod: false,
    }]);
    let base = Release::compile(&files)
        .unwrap()
        .edit(&json!([{"add":TIP}]))
        .unwrap();
    let dir = std::env::temp_dir().join(format!("faux-defaults-{}", std::process::id()));
    let code = dir.join("code");
    let app = dir.join("app");
    Executable::build_program(base.clone(), Default::default(), &code, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    fs::remove_dir_all(code).unwrap();
    let mut rebuilt = None;
    for profile in [Profile::Interpreter, Profile::Jit] {
        let mut instance = Instance::new(Executable::load(&app, profile).unwrap()).unwrap();
        assert_eq!(instance.invoke("price::update", &[]).unwrap(), 131);
        assert_eq!(instance.invoke("price::status", &[]).unwrap(), "Adopted");
        let report = instance.executable().report();
        assert!(report.aot.contains("price::explicit"), "{}", json!(report));
        for name in ["price::implicit", "price::partial"] {
            match profile {
                Profile::Jit => assert!(report.compiled.contains(name)),
                Profile::Interpreter => assert!(report.bytecode.contains_key(name)),
            }
        }
        let current = instance.current_release();
        let (reference, full) = rebuilt.get_or_insert_with(|| {
            let release = Release::decode(&current.encode().unwrap()).unwrap();
            let baseline = release.instantiate().unwrap();
            let exe = Executable::build_program(
                release,
                Default::default(),
                &dir.join("fresh"),
                Profile::default(),
            )
            .unwrap();
            (baseline, Instance::new(exe).unwrap())
        });
        assert_eq!(current.version(), full.current_release().version());
        for n in [-3, 0, 2, 12] {
            for (name, expected) in [
                ("price::implicit", (7 * n + 6) * 10 + 1),
                ("price::partial", (n + 12) * 10),
                ("price::explicit", (n + 9) * 10),
            ] {
                let args = [json!(n)];
                assert_eq!(reference.invoke(name, &args).unwrap(), expected);
                assert_eq!(full.invoke(name, &args).unwrap(), expected);
                assert_eq!(instance.invoke(name, &args).unwrap(), expected);
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
