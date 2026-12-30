use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::{Value, json};

const APP: &str = r#"module cart : sim
use std.program.*
struct Row { n:i32=1 }
fn Row.n(self:Row)->i32 { self.n+10 }
var saved:Row=Row{}
var ticket:i64=0
fn sample()->i32 { let row=Row{}; 100*row.n+row.n() }
fn adjust() { saved.n+=6 }
fn old()->i32 { saved.n }
fn field()->Text { read_property(inspect_definition("cart::Row"),"/members/0") }
fn watch()->Text { observe_field(field(),1) }
fn report()->Text { inspect_definition(field()) }
fn twenty()->i32 { 20 }
fn four()->i32 { 4 }
fn revise_method() {
    let body=read_property(inspect_definition("cart::twenty"),"/editableBody")
    ticket=request_adoption(revise_definition("cart::Row.n",body))
}
fn revise_field() {
    let body=read_property(inspect_definition("cart::four"),"/editableBody")
    ticket=request_adoption(revise_definition(field(),body))
}
fn select() {
    ticket=request_adoption(patch_integer("tip::more",field(),"$entry","add",3))
}
fn status()->Text { read_property(adoption_result(ticket),"/status") }
"#;

fn call(app: &mut Instance, name: &str) -> Value {
    app.invoke(&format!("cart::{name}"), &[]).unwrap()
}

#[test]
fn the_running_program_can_distinguish_a_field_from_its_method_after_republication() {
    let base = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "absent/cart.fox".into(),
        text: APP.into(),
        is_mod: false,
    }]))
    .unwrap();
    let dir = std::env::temp_dir().join(format!("member-names-{}", std::process::id()));
    let code = dir.join("code");
    let app = dir.join("app");
    let build = |release, cache: &std::path::Path| {
        Executable::build_program(release, Default::default(), cache, Profile::default()).unwrap()
    };
    build(base, &code).export(&app).unwrap();
    std::fs::remove_dir_all(&code).unwrap();
    let field = "cart::Row.#member.n";
    let method = "cart::Row.n";
    for profile in [Profile::Jit, Profile::Interpreter] {
        let exe = Executable::load(&app, profile).unwrap();
        assert!(exe.report().compiled.is_empty() && exe.report().bytecode.is_empty());
        let mut instance = Instance::new(exe).unwrap();
        assert_eq!(call(&mut instance, "sample"), 111);
        assert_eq!(call(&mut instance, "field"), field);
        call(&mut instance, "watch");
        call(&mut instance, "adjust");
        let report: Value =
            serde_json::from_str(call(&mut instance, "report").as_str().unwrap()).unwrap();
        assert_eq!(
            report["writers"]["observed"]["segments"][0]["writes"],
            json!([{"path":["resources","cart::saved","n"],"before":1,"after":7}])
        );
        call(&mut instance, "revise_method");
        assert_eq!(call(&mut instance, "status"), "Adopted");
        assert_eq!(call(&mut instance, "sample"), 120);
        let changes = &instance.executable().report().revisions;
        assert!(changes.contains_key(method) && !changes.contains_key(field));
        call(&mut instance, "revise_field");
        assert_eq!(call(&mut instance, "status"), "Adopted");
        assert_eq!(call(&mut instance, "sample"), 420);
        assert_eq!(call(&mut instance, "old"), 7);
        let changes = &instance.executable().report().revisions;
        assert!(changes.contains_key(method) && changes.contains_key(field));
        let updated = dir.join(format!("new-{profile:?}"));
        instance.executable().republish(&updated, &code).unwrap();
        drop(instance);
        std::fs::remove_dir_all(&code).unwrap();
        let exe = Executable::load(&updated, profile).unwrap();
        assert!(exe.report().compiled.is_empty() && exe.report().bytecode.is_empty());
        let mut instance = Instance::new(exe).unwrap();
        assert_eq!(call(&mut instance, "old"), 4);
        call(&mut instance, "select");
        assert_eq!(call(&mut instance, "status"), "Adopted");
        assert_eq!(call(&mut instance, "sample"), 720);
        assert_eq!(call(&mut instance, "old"), 4);
        let release = instance.current_release();
        assert_eq!(
            release.inspect("tip::more").unwrap()["editableTarget"]["owner"],
            field
        );
        let mut full = Instance::new(build(release.clone(), &code)).unwrap();
        assert_eq!(call(&mut instance, "sample"), call(&mut full, "sample"));
    }
    std::fs::remove_dir_all(dir).unwrap();
}
