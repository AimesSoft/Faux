use faux::{
    SourceFile,
    core::Artifact,
    lineage::{Publication, publish},
};
use faux_pipeline::{
    compat::{Ledgers, report_modules},
    link::IdentityLedger,
    release::Release,
};
use serde_json::json;

fn files(texts: &[&str]) -> Vec<SourceFile> {
    texts
        .iter()
        .enumerate()
        .map(|(i, s)| SourceFile {
            path: format!("hidden/{i}.fx"),
            is_mod: i > 0,
            text: s.to_string(),
        })
        .collect()
}
const HOST: &str = "module quote : sim
enum Status { Standard(i32) }
fn issue(n:i32)->Status {Status.Standard(n)}
fn evaluate(s:Status)->i32 {match s {Status.Standard(n)=>n}}
fn read(n:i32)->i32 { evaluate(issue(n)) }";
const CHANGE: &str = "module tax : sim
use quote.*
extend Status { Extra(n:i32) else Status.Standard(n) }
patch replace_issue on quote.issue { replace(n) { Status.Extra(n+1) } }
fn twice(n:i32)->i32 { n*2 }
patch arm on quote.evaluate at match Status { case Status.Extra(x) { #cost twice(x) } }";
fn published(modules: Vec<Artifact>, old: &[Publication]) -> Vec<Publication> {
    modules
        .into_iter()
        .enumerate()
        .map(|(i, m)| {
            publish(
                m,
                if old.is_empty() { "1" } else { "2" }.into(),
                old.get(i).cloned(),
                vec![],
            )
            .unwrap()
        })
        .collect()
}
#[test]
fn a_variant_payload_can_be_captured_by_later_edits_of_the_case_entry_and_body() {
    for target in ["", "at #cost"] {
        let advice = if target.is_empty() {
            "around {next()+host.x}"
        } else {
            "around(n){next(n)+host.x}"
        };
        let child =
            format!("module extension : sim\npatch extra on tax.arm {target} {{ {advice} }}");
        let input = files(&[HOST, CHANGE, &child]);
        let release = Release::compile(&input).unwrap();
        assert_eq!(
            release
                .instantiate()
                .unwrap()
                .invoke("quote::read", &[json!(1)])
                .unwrap(),
            6
        );
        let mut graph = faux::emit_artifacts(&input).unwrap();
        let module = graph.pop().unwrap();
        let old = published(graph, &[]);
        for later in [
            CHANGE.to_owned(),
            CHANGE.replace("fn twice", "fn extra()->i32 { 3 }\nfn twice"),
        ] {
            let new = published(faux::emit_artifacts(&files(&[HOST, &later])).unwrap(), &old);
            let report = report_modules(&old, &new, module.clone());
            assert!(
                report.shape.is_empty(),
                "{}",
                serde_json::to_string(&report).unwrap()
            );
            report.composition.unwrap().unwrap();
            let moved = Ledgers(&new).translate(module.clone(), "2").unwrap();
            let actual = faux::emit_artifacts(&files(&[HOST, &later, &child]))
                .unwrap()
                .pop()
                .unwrap();
            assert_eq!(moved.patches, actual.patches);
            assert_eq!(moved.imports, actual.imports);
        }
    }
}

#[test]
fn an_unchanged_call_label_must_not_implicitly_reassign_the_captured_local() {
    let host = "module counter : sim\nfn step(n:i32)->i32 {n+1}";
    let a = "module growth : sim
fn scale(n:i32)->i32 {n*2}
patch wrap on counter.step {around(n){let z=n+2; #spot scale(next(n))}}";
    let b = "module bonus : sim\npatch tip on growth.wrap at #spot {around(x){next(x)+host.z}}";
    let base = Release::compile(&files(&[host, a, b])).unwrap();
    for body in [
        "{let z=n+2; if n>0 {let z=n+52; #spot scale(next(n))}else{0}}",
        "{let z=n+2; if n>0 {let z=n+2; #spot scale(next(n))}else{0}}",
    ] {
        let mut edits = json!([{"revise":"growth::wrap","body":body}]);
        let report = base
            .preview_with_conflicts(&edits)
            .err()
            .expect("a new binding needs explicit confirmation");
        assert_eq!(report["selectors"][0]["clause"], "bonus::tip", "{report}");
        let candidates = report["selectors"][0]["candidates"].as_array().unwrap();
        let selected = candidates.iter().find(|c| c["key"] == "spot").unwrap();
        assert_eq!(selected["valid"], true);
        assert_ne!(
            report["selectors"][0]["captures"][0]["key"],
            selected["captures"][0]["key"]
        );
        edits[0]["targets"] = selected["targets"].clone();
        let rebound = base.edit(&edits).unwrap();
        let value = if body.contains("52") { 57 } else { 7 };
        assert_eq!(
            rebound
                .instantiate()
                .unwrap()
                .invoke("counter::step", &[json!(1)])
                .unwrap(),
            value
        );
    }
}

#[test]
fn fresh_numbering_preserves_a_unique_capture_and_a_child_may_edit_its_own_captures() {
    let host = "module counter : sim\nfn step(n:i32)->i32 {n+1}";
    let a = "module growth : sim
fn scale(n:i32)->i32 {n*2}
patch wrap on counter.step {around(n){let z=n+2; #spot scale(next(n))}}
patch tip on growth.wrap at #spot {around(x){next(x)+host.z}}";
    let base = Release::compile(&files(&[host, a])).unwrap();
    let edited=base.edit(&json!([{"revise":"growth::wrap","body":"{let other=n; let z=n+2; #spot scale(next(n))+1}"}])).unwrap();
    assert_eq!(
        edited
            .instantiate()
            .unwrap()
            .invoke("counter::step", &[json!(1)])
            .unwrap(),
        8
    );
    let child = edited
        .edit(&json!([{"revise":"growth::tip","body":"{next(x)+host.n}"}]))
        .unwrap();
    assert_eq!(
        child
            .instantiate()
            .unwrap()
            .invoke("counter::step", &[json!(1)])
            .unwrap(),
        6
    );
}

#[test]
fn fallback_slots_keep_their_own_lexical_binding_when_the_extension_moves() {
    let extension = "module tax : sim
use quote.*
extend Status { Extra(n:i32) else {let fee=n+1;Status.Standard(#cost twice(fee))} }
patch replace_issue on quote.issue { replace(n) { Status.Extra(n+1) } }
fn twice(n:i32)->i32 { n*2 }";
    let child = "module more : sim
patch tip on quote.Status.Extra at #cost {around(x){next(x)+host.n+host.fee}}";
    let input = files(&[HOST, extension, child]);
    let root = Release::compile(&input).unwrap();
    assert_eq!(
        root.instantiate()
            .unwrap()
            .invoke("quote::read", &[json!(1)])
            .unwrap(),
        11
    );
    let mut graph = faux::emit_artifacts(&input).unwrap();
    let module = graph.pop().unwrap();
    let old = published(graph, &[]);
    let later = extension.replace("extend Status", "fn new_fn()->i32{0}\nextend Status");
    let new = published(faux::emit_artifacts(&files(&[HOST, &later])).unwrap(), &old);
    let report = report_modules(&old, &new, module.clone());
    assert!(
        report.shape.is_empty(),
        "{}",
        serde_json::to_string(&report).unwrap()
    );
    report.composition.unwrap().unwrap();
    let moved = Ledgers(&new).translate(module.clone(), "2").unwrap();
    let actual = faux::emit_artifacts(&files(&[HOST, &later, child]))
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(moved.patches, actual.patches);
    assert_eq!(moved.imports, actual.imports);
    let invalid = extension
        .replace("Extra(n:i32)", "Extra(k:i32)")
        .replace("let fee=n+1", "let fee=k+1");
    let now = published(
        faux::emit_artifacts(&files(&[HOST, &invalid])).unwrap(),
        &old,
    );
    assert!(Ledgers(&now).translate(module, "2").is_err());
}
