use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::json;

#[test]
fn program_rechecks_readers_of_reissued_members_before_requesting_adoption() {
    let source = r#"module store : sim
use std.program.*
struct Row { count:i32 }
fn fresh()->Row { Row{count:2} }
var ticket:i64=0
fn status()->Text { read_property(adoption_result(ticket),"/status") }
fn change(again:bool)->Text {
    let fee=inspect_definition("store::Row.fee")
    let provider=read_property(fee,"/origin/module")
    let user=read_property(fee,"/uses/0/site/pkg")
    let old=read_property(inspect_definition(provider+"::*"),"/moduleEdits/0")
    let next=replace_property(old,"/module/decls/0/kind/Extend/fields/0/default/kind/Int",quote_text("99"))
    var edits="[{\"remove\":"+quote_text(provider)+"},"+next
    let reader=inspect_definition(user+"::*")
    if again {
        edits=edits+",{\"remove\":"+quote_text(user)+"},"+read_property(reader,"/moduleEdits/0")
    }
    let candidate=build_change(edits+"]")
    if not again { return read_property(candidate,"/error") }
    ticket=request_adoption(candidate)
    read_property(reader,"/bindings/"+provider)
}"#;
    let base = Release::compile(&[SourceFile {
        path: "gone.fx".into(),
        text: source.into(),
        is_mod: false,
    }])
    .unwrap()
    .edit(&json!([
        {"add":"module feature : sim\nuse store.*\nextend Row { fee:i32=9 }"},
        {"add":"module reader : sim\nuse store.*\nfn sample()->i32 { fresh().fee }"}
    ]))
    .unwrap();
    let root = std::env::temp_dir().join(format!("faux-extension-imports-{}", std::process::id()));
    let cache = root.join("cache");
    let package = root.join("program");
    let old = base.inspect("feature::*").unwrap()["origin"].clone();
    let reader = base.inspect("reader::*").unwrap()["origin"].clone();
    Executable::build_program(base.clone(), Default::default(), &cache, Profile::default())
        .unwrap()
        .export(&package)
        .unwrap();
    std::fs::remove_dir_all(&cache).unwrap();
    for profile in [Profile::Jit, Profile::Interpreter] {
        let mut live = Instance::new(Executable::load(&package, profile).unwrap()).unwrap();
        assert!(
            live.executable().report().compiled.is_empty()
                && live.executable().report().bytecode.is_empty()
        );
        assert_eq!(live.invoke("reader::sample", &[]).unwrap(), 9);
        let why = live.invoke("store::change", &[json!(false)]).unwrap();
        assert!(
            why.as_str().is_some_and(|s| s.contains("reader")
                && s.contains("feature")
                && s.contains("store::Row.fee")),
            "{why}"
        );
        assert_eq!(live.generation(), 0);
        assert_eq!(live.current_release().version(), base.version());
        assert_eq!(live.invoke("reader::sample", &[]).unwrap(), 9);
        assert_eq!(live.invoke("store::change", &[json!(true)]).unwrap(), old);
        assert_eq!(live.invoke("store::status", &[]).unwrap(), "Adopted");
        assert_eq!(live.generation(), 1);
        assert_eq!(live.invoke("reader::sample", &[]).unwrap(), 99);
        assert_ne!(
            live.current_release().inspect("reader::*").unwrap()["origin"],
            reader
        );
        let republished = root.join(format!("{profile:?}"));
        live.executable().republish(&republished, &cache).unwrap();
        let mut reopened = Instance::new(Executable::load(&republished, profile).unwrap()).unwrap();
        assert_eq!(
            reopened.current_release().version(),
            live.current_release().version()
        );
        assert!(
            reopened.executable().report().compiled.is_empty()
                && reopened.executable().report().bytecode.is_empty()
        );
        assert_eq!(reopened.invoke("reader::sample", &[]).unwrap(), 99);
    }
    std::fs::remove_dir_all(root).unwrap();
}
