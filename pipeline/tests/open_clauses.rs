use faux::{
    SourceFile,
    code::Value as Product,
    core::{Artifact, Op},
};
use faux_exec::reference::{FrameMeter, Session};
use faux_pipeline::load;
use serde_json::json;

const BASE: &str = "module counter : sim\nfn step(n: i32) -> i32 { n + 1 }";
const A: &str = "module growth : sim
fn scale(x: i32) -> i32 { x * 2 }
patch wrap on counter.step { around(n) { scale(next(n)) } }";
const B: &str = "module bonus : sim
patch tip on growth.wrap at call scale { around(x) { next(x) + 3 } }";

fn sources(texts: &[&str]) -> Vec<SourceFile> {
    texts
        .iter()
        .enumerate()
        .map(|(i, text)| SourceFile {
            path: format!("{i}.fx"),
            is_mod: i > 0,
            text: (*text).into(),
        })
        .collect()
}

fn compiled(texts: &[&str]) -> Vec<Artifact> {
    faux::emit_artifacts(&sources(texts)).unwrap()
}

fn run(graph: Vec<Artifact>, name: &str, n: i32) -> i32 {
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    let loaded = load(graph, &script).unwrap();
    let mut session = Session::new(&loaded.program).unwrap();
    let value = session
        .root_values(
            name,
            &[json!(n)],
            0,
            false,
            FrameMeter {
                budget: 100000,
                fuel: 100000,
            },
        )
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_value(value).unwrap()
}

#[test]
fn clause_has_its_own_identity_window_and_downstream() {
    for (texts, expected) in [
        (&[BASE][..], 2),
        (&[BASE, A], 4),
        (&[BASE, A, B], 7),
        (&[BASE, B, A], 7),
    ] {
        let graph = compiled(texts);
        assert_eq!(run(graph.clone(), "counter::step", 1), expected);
        let mut legacy =
            faux::run::Session::new(faux::build(&sources(texts)).unwrap().code, &[]).unwrap();
        assert_eq!(
            legacy.call("counter.step", vec![Product::Int(1)]).unwrap(),
            Product::Int(expected.into())
        );
        if texts.len() == 3 {
            let a = &graph.iter().find(|m| m.pkg == "growth").unwrap().patches[0];
            let b = &graph.iter().find(|m| m.pkg == "bonus").unwrap().patches[0];
            assert_eq!(b.target.decl, a.id);
            let site = a
                .body
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|node| node.key == b.target.key)
                .unwrap();
            assert!(matches!(site.op, Op::Apply { .. }));
            assert_eq!(run(graph, "growth::scale", 2), 4);
        }
    }
}

#[test]
fn nested_capture_and_ordinal_resolve_in_selected_clause() {
    let a = A.replace(
        "around(n) { scale(next(n)) }",
        "before { let ignored = 0 }\n around(value) { let z = value + 2\n scale(next(value)) }",
    );
    let b = B.replace("next(x) + 3", "next(x) + host.z");
    let graph = compiled(&[BASE, &a, &b]);
    assert_eq!(graph[2].patches[0].target.decl.name, "wrap@2");
    assert_eq!(run(graph, "counter::step", 1), 7);
    let bad = b.replace("host.z", "host.n");
    assert!(faux::emit_artifacts(&sources(&[BASE, &a, &bad])).is_err());
}

#[test]
fn ambiguous_nodes_cycles_and_duplicate_replacements_are_conflicts() {
    let ambiguous = A.replace("scale(next(n))", "scale(next(n)) + scale(n)");
    let errors = faux::emit_artifacts(&sources(&[BASE, &ambiguous, B])).unwrap_err();
    assert!(errors.join("").contains("2 处"), "{errors:?}");
    let cycle = A.replace("counter.step", "bonus.tip at call f");
    let cycle = cycle.replace("call f", "call growth.scale");
    assert!(
        faux::emit_artifacts(&sources(&[BASE, &cycle, B]))
            .unwrap_err()
            .join("")
            .contains("成环")
    );
    let replacement = B.replace("around(x) { next(x) + 3 }", "replace(x) { x }");
    let graph = compiled(&[
        BASE,
        A,
        &replacement,
        &replacement.replace("bonus", "another"),
    ]);
    assert!(
        faux_pipeline::link::link(graph, None)
            .err()
            .unwrap()
            .contains("互斥替换")
    );
}

#[test]
fn nested_patch_changes_host_premise_and_cannot_outlive_target() {
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    let mut graph = compiled(&[BASE, A, B]);
    let loaded = load(graph.clone(), &script).unwrap();
    assert!(loaded.changes.iter().any(
        |c| matches!(&c.key,faux_exec::abi::Fact::Body(id) if id=="counter::step")
            && c.patch.contains("bonus::tip")
    ));
    graph.remove(1);
    assert!(load(graph, &script).is_err());
}
