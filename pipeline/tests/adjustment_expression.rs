use faux::{
    SourceFile,
    code::Value as Product,
    core::{Advice, Op},
};
use faux_pipeline::{load, release::Release};
use serde_json::{Value, json};

const HOST: &str = "module batch : sim
const base:i32=2
const width:i32=3
fn size()->i32 { base }
fn total()->i32 { #value (size()+1) }";
const EXPAND: &str = "module expand : sim
const inc:i32=batch.width+1
patch amount on batch.base { add inc-1 }
patch change on batch.total at expr #value { add inc+1, scale batch.width-1 }
patch bounded on batch.total { at_least batch.base-2, at_most 3*batch.width+15 }";
const WIDTH: &str = "module policy : sim
patch raise on batch.width { add 1 }";

fn sources(texts: &[&str]) -> Vec<SourceFile> {
    texts
        .iter()
        .enumerate()
        .map(|(i, text)| SourceFile {
            path: format!("{i}.fx"),
            text: (*text).into(),
            is_mod: i > 0,
        })
        .collect()
}
fn restored(program: Release) -> Release {
    Release::decode(&program.encode().unwrap()).unwrap()
}
fn run(program: &Release) -> Value {
    program
        .instantiate()
        .unwrap()
        .invoke("batch::total", &[])
        .unwrap()
}

#[test]
fn adjustment_expressions_are_evaluated_after_the_constants_they_use_have_been_woven() {
    for (input, expected) in [
        (vec![HOST, EXPAND], 22),
        (vec![HOST, EXPAND, WIDTH], 27),
        (vec![HOST, WIDTH, EXPAND], 27),
    ] {
        let files = sources(&input);
        let mut reference =
            faux::run::Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
        assert_eq!(
            reference.call("batch.total", vec![]).unwrap(),
            Product::Int(expected.into())
        );
        let program = restored(Release::compile(&files).unwrap());
        assert_eq!(run(&program), expected);
        let inspect = program.inspect("batch::width").unwrap();
        assert!(
            inspect["uses"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["owner"] == "expand::change@2")
        );
    }
}

#[test]
fn quantity_revisions_keep_bindings_and_restore_the_original_expression() {
    let base = restored(Release::compile(&sources(&[HOST, EXPAND])).unwrap());
    let patch = base.inspect("expand::change").unwrap();
    let next = restored(
        base.edit(&json!([{"revise":"expand::change","body":"{ -inc/2 }"}]))
            .unwrap(),
    );
    assert_eq!(run(&next), 8);
    assert_eq!(
        next.inspect("expand::change").unwrap()["origin"],
        patch["origin"]
    );
    let restored = restored(
        next.edit(&json!([{"revise":"expand::change","body":patch["editableBody"]}]))
            .unwrap(),
    );
    assert_eq!(run(&restored), 22);
    for edit in [
        json!({"revise":"expand::change","body":"{ batch.size() }"}),
        json!({"revise":"expand::change","body":"{ inc/(4-inc) }"}),
        json!({"revise":"expand::amount","body":"{ batch.base+1 }"}),
    ] {
        assert!(base.edit(&json!([edit])).is_err(), "{edit}");
    }
}

#[test]
fn an_independent_module_must_supply_the_typed_amount_tree() {
    let modules = faux::emit_artifacts(&sources(&[HOST, EXPAND])).unwrap();
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    load(modules.clone(), &script).unwrap();
    for invalid in 0..4 {
        let mut bad = modules.clone();
        let patch = &mut bad[1].patches[0];
        match invalid {
            0 => patch.body = None,
            1 => patch.advice = Advice::Add { n: json!(2) },
            2 => {
                patch.body.as_mut().unwrap().nodes[0].op = Op::Local {
                    slot: "host.n".into(),
                }
            }
            _ => {
                patch.body.as_mut().unwrap().nodes[0].ty =
                    faux::core::Ty::Prim { name: "i64".into() }
            }
        }
        assert!(load(bad, &script).is_err(), "{invalid}");
    }
}

#[test]
fn literal_and_computed_terms_clamp_together_before_range_checking() {
    let host = "module batch : sim
const offset:i8=4
fn limit()->i8 { 127 }
fn total()->i32 { if limit()==127 { 1 } else { 0 } }";
    let plus = "module more : sim
patch raise on batch.limit { add batch.offset, scale batch.offset }";
    let less = "module less : sim
patch cap on batch.limit { add -4, at_most 127 }";
    for input in [[host, plus, less], [host, less, plus]] {
        let files = sources(&input);
        let mut reference =
            faux::run::Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
        assert_eq!(
            reference.call("batch.total", vec![]).unwrap(),
            Product::Int(1)
        );
        assert_eq!(run(&restored(Release::compile(&files).unwrap())), 1);
    }
}

#[test]
fn cycles_involving_multiple_combined_initializers_are_load_errors() {
    let files = sources(&[
        HOST,
        "module cycle : sim
patch one on batch.base { add batch.width }
patch two on batch.width { add batch.base }",
    ]);
    let result = Release::compile(&files).and_then(|program| program.load_program(Default::default()));
    let error = result.err().expect("cycle was accepted");
    assert!(
        error.contains("调整量") && error.contains("cycle::"),
        "{error}"
    );
}
