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
        path: "gone.fox".into(),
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

#[test]
fn folded_literals_are_selectable_from_a_running_program_after_distribution() {
    let source = r#"module book : sim
use std.program.*
struct Entry { amount:i32=2 }
var saved:Entry=Entry{amount:3}
const tax:i32=5
var ticket:i64=0
fn status()->Text { read_property(adoption_result(ticket),"/status") }
fn tune_consumer(member:Text)->Text {
    let usage=read_property(inspect_definition(member),"/defaultUses/0")
    let owner=read_property(usage,"/owner")
    let candidate=patch_integer("policy::bonus",owner,"$entry","add",11)
    ticket=request_adoption(candidate)
    owner
}
fn tune(layer:Text,owner:Text)->Text {
    let site=read_property(inspect_definition(owner),"/sites/0")
    let candidate=patch_integer(layer,owner,read_property(site,"/key"),"add",10)
    ticket=request_adoption(candidate)
    read_property(site,"/op/lit/v")
}"#;
    let base = Release::compile(&[SourceFile {
        path: "missing.fox".into(),
        text: source.into(),
        is_mod: false,
    }])
    .unwrap()
    .edit(&json!([{"add":"module extra : sim
use book.*
extend Entry { fee:i32=7 }
fn fresh()->i32 { let row=Entry{}; row.amount+row.fee+tax }
fn current()->i32 { saved.amount+saved.fee+tax }"}]))
    .unwrap();
    let root = std::env::temp_dir().join(format!("faux-folded-sites-{}", std::process::id()));
    let cache = root.join("cache");
    let package = root.join("program");
    Executable::build_program(base, Default::default(), &cache, Profile::default())
        .unwrap()
        .export(&package)
        .unwrap();
    std::fs::remove_dir_all(&cache).unwrap();
    for profile in [Profile::Jit, Profile::Interpreter] {
        let mut live = Instance::new(Executable::load(&package, profile).unwrap()).unwrap();
        assert_eq!(live.invoke("extra::fresh", &[]).unwrap(), 14);
        assert_eq!(live.invoke("extra::current", &[]).unwrap(), 15);
        for (layer, owner, old, fresh, current) in [
            ("prices::base", "book::Entry.amount", "2", 24, 15),
            ("prices2::fee", "book::Entry.fee", "7", 34, 15),
            ("prices3::fixed", "book::tax", "5", 44, 25),
            ("prices4::initial", "book::saved", "3", 44, 25),
        ] {
            let value = live
                .invoke("book::tune", &[json!(layer), json!(owner)])
                .unwrap();
            assert_eq!(value, old);
            assert_eq!(live.invoke("book::status", &[]).unwrap(), "Adopted");
            assert_eq!(live.invoke("extra::fresh", &[]).unwrap(), fresh);
            assert_eq!(live.invoke("extra::current", &[]).unwrap(), current);
        }
        assert_eq!(live.generation(), 4);
        let republished = root.join(format!("{profile:?}"));
        live.executable().republish(&republished, &cache).unwrap();
        let full = Executable::load(&republished, profile).unwrap();
        assert_eq!(full.release().version(), live.current_release().version());
        assert!(full.report().compiled.is_empty() && full.report().bytecode.is_empty());
        let mut full = Instance::new(full).unwrap();
        assert_eq!(full.invoke("extra::fresh", &[]).unwrap(), 44);
        assert_eq!(full.invoke("extra::current", &[]).unwrap(), 45);

        // 重发后由字段反查省略实参的构造者。显式提供 amount 的状态根不在其中。
        assert_eq!(
            full.invoke("book::tune_consumer", &[json!("book::Entry.amount")])
                .unwrap(),
            "extra::fresh"
        );
        assert_eq!(full.invoke("book::status", &[]).unwrap(), "Adopted");
        assert_eq!(full.invoke("extra::fresh", &[]).unwrap(), 55);
        assert_eq!(full.invoke("extra::current", &[]).unwrap(), 45);
        let report = full.executable().report();
        assert!(report.aot.contains("extra::current"));
        match profile {
            Profile::Jit => {
                assert!(report.compiled.contains("extra::fresh") && report.bytecode.is_empty())
            }
            Profile::Interpreter => {
                assert!(report.bytecode.contains_key("extra::fresh") && report.compiled.is_empty())
            }
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}
