use faux::SourceFile;
use faux_pipeline::release::{Change, Release};
use serde_json::json;

fn source(text: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        path: format!("{}.fox", text.split_whitespace().nth(1).unwrap()),
        text: text.into(),
        is_mod,
    }
}

#[test]
fn data_stage_faults_reject_compilation_reopening_and_derivation() {
    let text = "module bill : sim
const amount:i32=3
var saved:i32=amount
fn price()->i32 { saved }";
    let base = Release::compile(&[source(text, false)]).unwrap();
    for (name, body, cause) in [
        ("amount", "{ amount }", "常量缺初值"),
        ("amount", "{ 1/0 }", "DivideZero"),
        ("saved", "{ 2147483647+1 }", "Overflow"),
    ] {
        let edits = json!([{"revise":format!("bill::{name}"),"body":body}]);
        let received: Change =
            serde_json::from_value(json!({"base":base.version(),"edits":edits})).unwrap();
        for error in [
            base.change(&edits).err(),
            base.derive(&received).err(),
            base.edit(&edits).err(),
        ] {
            let why = error.expect("accepted an invalid initializer");
            assert!(why.contains(cause) && why.contains(name), "{why}");
        }
        assert_eq!(
            base.preview_with_conflicts(&edits).err().unwrap()["version"],
            base.version()
        );
    }
    // 旧工具可能写出语法和类型图相符、却没有通过最终初值检查的发布物。
    let files = [source(&text.replace("=3", "=amount"), false)];
    let syntax = faux::parse_sources(&files).unwrap();
    let (modules, _) = faux::emit_release_bindings(syntax.clone()).unwrap();
    let mut archive: serde_json::Value = serde_json::from_str(&base.encode().unwrap()).unwrap();
    archive["files"] = json!(syntax);
    archive["modules"] = json!(modules);
    for error in [
        Release::decode(&archive.to_string()).err(),
        Release::compile(&files).err(),
    ] {
        assert!(error.unwrap().contains("常量缺初值"));
    }
    assert_eq!(
        base.instantiate()
            .unwrap()
            .invoke("bill::price", &[])
            .unwrap(),
        3
    );
}

#[test]
fn freeze_checks_all_contributions_together_after_composing_the_batch() {
    let stock = "module stock : sim
stage seed
registry Items:i32
generate supply in seed { define Items[\"book\"]=6 }
fn total()->i32 { var n=0; for (_,v) in Items { n+=v }; n }";
    let repeat = "module extra : sim
use stock.*
generate other in seed { define Items[\"book\"]=7 }";
    let base = Release::compile(&[source(stock, false)]).unwrap();
    let error = base.append(&[source(repeat, true)]).err().unwrap();
    assert!(error.contains("stock::Items/book"), "{error}");
    let edit =
        json!([{"add":repeat},{"revise":"stock::supply","body":"{ define Items[\"pen\"]=6 }"}]);
    let change = base.change(&edit).unwrap();
    let next = base.derive(&change).unwrap();
    let mut service = next.instantiate().unwrap();
    assert_eq!(service.invoke("stock::total", &[]).unwrap(), 13);
}

#[test]
fn an_uninstantiated_library_can_still_accept_later_declarations() {
    let initial = "module late : sim
extern struct Handle
extern fn fetch(handle:Handle)->i32
fn get(handle:Handle)->i32 { fetch(handle) }
fn id<T>(x:T)->T { x }
registry Items:i32
fn optional()->i32 { if let key=Items.more? { 9 } else { 4 } }";
    let base = Release::compile(&[source(initial, false)]).unwrap();
    let reopened = Release::decode(&base.encode().unwrap()).unwrap();
    assert_eq!(
        reopened
            .instantiate()
            .unwrap()
            .invoke("late::optional", &[])
            .unwrap(),
        4
    );
    let next = reopened
        .append(&[source(
            "module more : sim
use late.*
define Items.more=2
fn run()->i32 { id(optional()) }",
            true,
        )])
        .unwrap();
    assert_eq!(
        next.instantiate()
            .unwrap()
            .invoke("more::run", &[])
            .unwrap(),
        9
    );
}
