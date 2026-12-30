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
            path: format!("{i}.fox"),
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
    let result =
        Release::compile(&files).and_then(|program| program.load_program(Default::default()));
    let error = result.err().expect("cycle was accepted");
    assert!(
        error.contains("调整量") && error.contains("cycle::"),
        "{error}"
    );
}

#[test]
fn dynamic_adjustments_read_the_post_call_world_and_merge_once() {
    let host = "module batch : sim
var enabled:bool=false
var selector:i32=0
fn select(n:i32){selector=n}
fn invoke()->i8 { enabled=not enabled; 127 }
fn total()->i32 { if invoke()==127 { 1 } else { 0 } }
fn balance(n:i32)->i32 { if n<0 { return 1 }; #sum (n+1) }
fn price()->i32 { balance(selector) }";
    let updates = "module more : sim
use batch.*
const inc:i8=4
patch one when enabled on invoke { add inc+1 }
patch two when enabled on invoke { add -5 }
patch three when selector>0 on balance { scale 3, add 7 }
patch four when selector==2 on balance { at_most 20 }
patch five when selector==2 on balance { at_least 33 }
patch six when selector<0 on balance { add 13 }
patch seven when selector>0 on balance at expr #sum { add 1 }";
    let files = sources(&[host, updates]);
    let release = restored(Release::compile(&files).unwrap());
    let mut service = release.instantiate().unwrap();
    let mut reference = faux::run::Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
    for (n, result) in [(0, 1), (1, 30), (2, 20), (-1, 14), (0, 1)] {
        reference
            .call("batch.select", vec![Product::Int(n)])
            .unwrap();
        service.invoke("batch::select", &[json!(n)]).unwrap();
        for (name, value) in [("price", result), ("total", 1)] {
            let source = reference.call(&format!("batch.{name}"), vec![]).unwrap();
            assert_eq!(source, Product::Int(value.into()));
            assert_eq!(
                service.invoke(&format!("batch::{name}"), &[]).unwrap(),
                value
            );
        }
    }
}

#[test]
fn guard_only_faults_when_selected_and_late_effect_changes_are_rejected() {
    let host = "module batch : sim
var level:i32=0
fn safe()->bool { level>0 }
fn cost(n:i32)->i32 { n+1 }
fn total()->i32 { cost(1) }
fn increase(){ level+=1 }";
    let guards = "module extra : sim
use batch.*
patch test when safe() on total at call cost { add 1, scale 2 }";
    let update = "module bad : sim
patch impure on batch.safe { before { batch.level+=1 } }";
    let program = restored(Release::compile(&sources(&[host, guards])).unwrap());
    let mut service = program.instantiate().unwrap();
    assert_eq!(service.invoke("batch::total", &[]).unwrap(), 2);
    service.invoke("batch::increase", &[]).unwrap();
    assert_eq!(service.invoke("batch::total", &[]).unwrap(), 6);
    let mut modules = program.modules().to_vec();
    modules.push(faux::emit_artifacts(&sources(&[host, update])).unwrap()[1].clone());
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    let error = load(modules, &script).err().expect("late write accepted");
    assert!(
        error.contains("when") && error.contains("extra::test"),
        "{error}"
    );
}

#[test]
fn a_pure_dynamic_condition_on_computed_adjustments_survives_freezing() {
    let host = "module batch : sim
const offset:i32=2
const folded:i32=3
fn total()->i32 { folded }
fn yes()->bool { true }";
    let guards = "module extra : sim
use batch.*
patch test when yes() on folded { add offset+1, scale 2 }";
    let program = restored(Release::compile(&sources(&[host, guards])).unwrap());
    assert_eq!(run(&program), 12);
    let disabled = restored(
        program
            .edit(&json!([{"revise":"batch::yes","body":"{ false }"}]))
            .unwrap(),
    );
    assert_eq!(run(&disabled), 3);
    let staged = restored(
        disabled
            .edit(&json!([{"revise":"extra::test","condition":true,"body":"{ not yes() }"}]))
            .unwrap(),
    );
    assert_eq!(run(&staged), 12);
}

#[test]
fn skipping_every_adjustment_preserves_non_finite_float_values() {
    let host = "module batch : sim
var active:bool=false
fn update(){active=true}
fn raw()->f64 { 1.0/0.0 }
fn total()->i32 { if raw()>2.0 { 1 } else { 0 } }";
    let patch = "module extra : sim
patch check when batch.active on batch.raw { add 0.0 }";
    let files = sources(&[host, patch]);
    let mut reference = faux::run::Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
    let mut service = restored(Release::compile(&files).unwrap())
        .instantiate()
        .unwrap();
    assert_eq!(
        reference.call("batch.total", vec![]).unwrap(),
        Product::Int(1)
    );
    assert_eq!(service.invoke("batch::total", &[]).unwrap(), 1);
    reference.call("batch.update", vec![]).unwrap();
    service.invoke("batch::update", &[]).unwrap();
    assert!(reference.call("batch.total", vec![]).is_err());
    assert!(service.invoke("batch::total", &[]).is_err());
}
