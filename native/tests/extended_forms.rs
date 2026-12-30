use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::json;
use std::fs;

#[test]
fn a_distributed_program_edits_a_form_argument_bound_to_an_extension_field() {
    let source = r#"module catalog : sim
use std.program.*
struct Item { seed:i32=1 }
registry Items:Item
const higher:i32=12
var ticket:i64=0
fn status()->Text { read_property(adoption_result(ticket),"/status") }
fn change(form:Text,donor:Text)->Text {
    let syntax=inspect_definition(form)
    let owner=read_property(syntax,"/forms/0/uses/0/valueOwner")
    let provider=read_property(syntax,"/forms/0/fields/0/provider")
    let body=read_property(inspect_definition(donor),"/editableBody")
    let edit="{\"revise\":"+quote_text(owner)+",\"formArgument\":0,\"body\":"+body+"}"
    ticket=request_adoption(build_change("["+edit+"]"))
    provider
}"#;
    let base = Release::compile(&[SourceFile {
        path: "gone.fox".into(),
        is_mod: false,
        text: source.into(),
    }])
    .unwrap();
    let program = base
        .edit(&json!([
            {"add":"module extras : sim\nuse catalog.Item\nextend Item { stock:i32=3 }"},
            {"add":"module syntax : sim\nuse catalog.Items\nform item for Items { count:stock }"},
            {"add":"module client : sim
use catalog.Items
use syntax.item
item regular count 7
fn read()->i32 { let row=Items[Items.regular]; row.seed+row.stock }"}
        ]))
        .unwrap();
    let root = std::env::temp_dir().join(format!("faux-extended-form-{}", std::process::id()));
    let cache = root.join("cache");
    let app = root.join("app");
    Executable::build_program(program, Default::default(), &cache, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    fs::remove_dir_all(&cache).unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let mut live = Instance::new(Executable::load(&app, profile).unwrap()).unwrap();
        assert_eq!(live.invoke("client::read", &[]).unwrap(), 8);
        let change = |live: &mut Instance, donor: &str| {
            assert_eq!(
                live.invoke("catalog::change", &[json!("syntax::*"), json!(donor)])
                    .unwrap(),
                "extras"
            );
            assert_eq!(live.invoke("catalog::status", &[]).unwrap(), "Adopted");
            live.invoke("client::read", &[]).unwrap()
        };
        assert_eq!(change(&mut live, "catalog::higher"), 13);
        let republished = root.join(format!("{profile:?}"));
        live.executable().republish(&republished, &cache).unwrap();
        let full = Executable::load(&republished, profile).unwrap();
        assert!(full.report().compiled.is_empty() && full.report().bytecode.is_empty());
        let mut full = Instance::new(full).unwrap();
        assert_eq!(full.invoke("client::read", &[]).unwrap(), 13);
        assert_eq!(change(&mut full, "catalog::Item.stock"), 4);
        assert_eq!(live.invoke("client::read", &[]).unwrap(), 13);
    }
    fs::remove_dir_all(&root).unwrap();
}
