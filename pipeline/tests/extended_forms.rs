use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::json;

const HOST: &str = "module catalog : sim
struct Item { base:i32=0 }
registry Items:Item
struct Local {}
registry Routes:Local
define Routes.south=Local{}";

const EXT: &str = "module extras : sim
use catalog.Item
struct Route {}
registry Routes:Route
extend Item { stock:i32=1, routes:[Id<Routes>]=[] }
define Routes.north=Route{}";

const FORM: &str = "module syntax : sim
use catalog.Items
form item for Items { count:stock, via:routes }";

const USE: &str = "module client : sim
use syntax.item
use catalog.Items
item regular count 7 via optional north, optional south
fn read()->i32 {
    var n=0
    for (_,row) in Items {
        n+=10*row.stock
        for _ in row.routes { n+=1 }
    }
    n
}";
fn base() -> Release {
    Release::compile(&[SourceFile {
        path: "gone.fox".into(),
        is_mod: false,
        text: HOST.into(),
    }])
    .unwrap()
    .edit(&json!([{"add":EXT}]))
    .unwrap()
}
fn restore(r: Release) -> Release {
    Release::decode(&r.encode().unwrap()).unwrap()
}
#[test]
fn a_form_can_use_an_extension_field_and_its_declaring_scope() {
    let definitions = restore(base().edit(&json!([{"add":FORM}])).unwrap());
    let program = restore(definitions.edit(&json!([{"add":USE}])).unwrap());
    let mut live = program.instantiate().unwrap();
    assert_eq!(live.invoke("client::read", &[]).unwrap(), 71);
    let qualified = restore(
        program
            .edit(&json!([{"add":"module late : sim
use extras.*
define Routes.south=Route{}"}]))
            .unwrap(),
    );
    assert_eq!(
        qualified
            .instantiate()
            .unwrap()
            .invoke("client::read", &[])
            .unwrap(),
        72
    );
    assert_eq!(
        qualified.remove(&["late"]).unwrap().version(),
        program.version()
    );
    let info = program.inspect("syntax::*").unwrap();
    let fields = &info["forms"][0]["fields"];
    assert_eq!(fields[0]["field"], "stock");
    assert_eq!(fields[1]["registry"], "extras::Routes");
    assert_eq!(
        info["bindings"]["extras"],
        program.inspect("extras::*").unwrap()["origin"]
    );
}

#[test]
fn a_form_without_applications_still_binds_its_field_provider() {
    let bare = base();
    let syntax = FORM.replace(", via:routes", "");
    let old = restore(bare.edit(&json!([{"add":syntax}])).unwrap());
    let original = old.inspect("syntax::*").unwrap();
    assert_eq!(original["forms"][0]["fields"][0]["provider"], "extras");
    assert_eq!(
        original["bindings"]["extras"],
        old.inspect("extras::*").unwrap()["origin"]
    );
    for name in ["replacement", "extras"] {
        let mut change = json!([{"remove":"extras"},{"add":EXT.replace("extras",name).replace("stock:i32=1","stock:i32=3")}]);
        assert!(old.edit(&change).is_err());
        let a = bare.change(&change).unwrap();
        let b = bare.change(&json!([{"add":syntax}])).unwrap();
        for batch in [[a.clone(), b.clone()], [b, a]] {
            assert!(bare.derive_batch(&batch).is_err());
        }
        change.as_array_mut().unwrap().extend([
            json!({"remove":"syntax"}),
            original["moduleEdits"][0].clone(),
        ]);
        let renewed = restore(old.edit(&change).unwrap());
        let current = renewed.inspect("syntax::*").unwrap();
        assert_ne!(current["origin"], original["origin"]);
        assert_eq!(current["forms"][0]["fields"][0]["provider"], name);
        assert_eq!(
            current["bindings"][name],
            renewed.inspect(&format!("{name}::*")).unwrap()["origin"]
        );
    }
}

#[test]
fn an_extended_callback_field_can_back_a_form_in_source_and_editable_programs() {
    let modules = [
        "module api : sim
         struct Command { cost:i32=2 }
         registry Commands:Command",
        "module protocol : sim
         use api.Command
         fn unchanged(n:i32)->i32 {n}
         extend Command { run:escaping sim fn(i32)->i32=unchanged }",
        "module syntax : sim
         use api.Commands
         form command for Commands {body:run}",
        "module app : sim
         use api.Commands
         use syntax.command
         command triple(n:i32)->i32 {n*3}
         fn value()->i32 { let row=Commands[Commands.triple]; row.run(5)+row.cost }",
    ];
    let files = modules
        .iter()
        .enumerate()
        .map(|(i, source)| SourceFile {
            path: format!("{i}.fox"),
            text: (*source).into(),
            is_mod: i > 0,
        })
        .collect::<Vec<_>>();
    let mut source = faux::run::Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
    assert_eq!(
        source.call("app.value", vec![]).unwrap(),
        faux::code::Value::Int(17)
    );
    let original = restore(Release::compile(&files).unwrap());
    assert_eq!(
        original
            .instantiate()
            .unwrap()
            .invoke("app::value", &[])
            .unwrap(),
        17
    );
    let changed = restore(
        original
            .edit(&json!([{"revise":"app::triple","body":"{n*4}"}]))
            .unwrap(),
    );
    assert_eq!(
        changed
            .instantiate()
            .unwrap()
            .invoke("app::value", &[])
            .unwrap(),
        22
    );
}
