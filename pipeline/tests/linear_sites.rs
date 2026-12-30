//! 线性义务覆盖通知入口与体的最终组合。next 的计数只属于其词法通知。
use faux::{SourceFile, code::Value as Product};
use faux_pipeline::{load, release::Release};
use serde_json::json;

const HOST: &str = "module calc : sim
fn apply(n:i32)->i32 { let value = n+1; value }";
const ONCE: &str = "module math : sim
fn double(n:i32)->i32 { n*2 }
patch once on calc.apply { linear around(n) { #call double(#pass next(n)) } }";

fn files(parts: &[&str]) -> Vec<SourceFile> {
    parts
        .iter()
        .enumerate()
        .map(|(i, s)| SourceFile {
            path: format!("absent/{i}.fox"),
            text: s.to_string(),
            is_mod: i > 0,
        })
        .collect()
}
fn reject(parts: &[&str]) {
    let source = files(parts);
    let why = faux::build(&source).err().unwrap_or_default().join("\n");
    assert!(
        why.contains("linear") || why.contains("恰好执行"),
        "{parts:?} {why}"
    );
    let why = Release::compile(&source).err().unwrap_or_default();
    assert!(
        why.contains("linear") || why.contains("恰好执行"),
        "{parts:?} {why}"
    );
}
fn check(parts: &[&str], expected: i32) {
    let source = files(parts);
    let mut reference = faux::run::Session::new(faux::build(&source).unwrap().code, &[]).unwrap();
    assert_eq!(
        reference
            .call("calc::apply", vec![Product::Int(1)])
            .unwrap(),
        Product::Int(expected.into())
    );
    let base = Release::compile(&source).unwrap();
    let rebuilt = Release::decode(&base.encode().unwrap()).unwrap();
    assert_eq!(
        rebuilt
            .instantiate()
            .unwrap()
            .invoke("calc::apply", &[json!(1)])
            .unwrap(),
        expected
    );
}

#[test]
fn a_layer_can_neither_skip_nor_repeat_the_obligation_even_if_it_never_returns() {
    for layer in [
        "at #pass {replace {42}}",
        "at expr #call {replace {42}}",
        "at body {around {next()+next()}}",
        "{around {next()+next()}}",
        "at #pass {around {loop { next() }}}",
        "at #pass {around {if host.n>0 { return 1 }; next()}}",
    ] {
        let change = format!("module more : sim\npatch child on math.once {layer}");
        reject(&[HOST, ONCE, &change]);
    }
}

#[test]
fn argument_evaluation_precedes_call_advice_and_repeated_non_linear_advice_is_legal() {
    for (layer, value) in [
        ("at #call {replace(n){42}}", 42),
        ("at #call {around(n){next(n)+next(n)}}", 8),
        (
            "at #pass {around {if host.n>0 {return next()+1}; next()}}",
            6,
        ),
        ("at #pass {map(x){x+1}}", 6),
        ("{around {next()+3}}", 7),
    ] {
        let change = format!("module more : sim\npatch child on math.once {layer}");
        check(&[HOST, ONCE, &change], value);
    }
    let change = "module more : sim\npatch child on math.once at #pass {around {next()+next()}}";
    check(&[HOST, &ONCE.replace("linear ", ""), change], 8);
}

#[test]
fn a_second_generation_can_only_change_a_linear_path_if_its_prefix_is_still_safe() {
    let pair = "module more : sim\npatch check on math.once at #pass {around {#nested next()+1}}";
    let later = "module last : sim\npatch skip on more.check at #nested {replace{0}}";
    reject(&[HOST, ONCE, pair, later]);
    let closed = later.replace("skip on", "skip when false on");
    check(&[HOST, ONCE, pair, &closed], 6);
    let base = Release::compile(&files(&[HOST, ONCE, pair, &closed])).unwrap();
    let changed = base.edit(&json!([{"revise":"last::skip","condition":true,"body":"{true}"}]));
    assert!(changed.is_err());
    let edited = base.edit(&json!([{"revise":"more::check","body":"{#nested next()+next()}"}]));
    assert!(edited.is_err());
}

#[test]
fn a_binding_cannot_be_lost_or_rebound_by_changing_the_interposing_clause() {
    let binding =
        "module math : sim\npatch once on calc.apply at let value { around { #pass next() } }";
    for layer in [
        "at #pass {replace{}}",
        "at #pass {around {next(); next()}}",
        "{replace{}}",
        "at body {around {next(); next()}}",
    ] {
        let change = format!("module more : sim\npatch child on math.once {layer}");
        reject(&[HOST, binding, &change]);
    }
    let ok = "module more : sim\npatch child on math.once at #pass {around {next()}}";
    check(&[HOST, binding, ok], 2);
}

#[test]
fn a_constant_branch_is_rechecked_if_its_literal_is_woven() {
    let pair = "module math : sim\npatch once on calc.apply { linear around(n){if true {next(n)}else{0}} }";
    check(&[HOST, pair], 2);
    let change = "module more : sim\npatch child on math.once at body > if > cond > lit true {replace{false}}";
    reject(&[HOST, pair, change]);
}

#[test]
fn the_linker_keeps_the_assertion_when_combining_independent_artifacts() {
    let change = "module more : sim\npatch child on math.once at #pass {replace{42}}";
    let mut paired = faux::emit_artifacts(&files(&[HOST, ONCE])).unwrap();
    let mut other =
        faux::emit_artifacts(&files(&[HOST, &ONCE.replace("linear ", ""), change])).unwrap();
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    load(other.clone(), &script).unwrap();
    paired.push(other.pop().unwrap());
    let why = load(paired, &script).err().unwrap_or_default();
    assert!(why.contains("linear"), "{why}");
}

#[test]
fn returns_belong_to_the_original_body_and_the_entry_can_repeat_its_result() {
    let body = ONCE.replace("#call double(#pass next(n))", "return #pass next(n)");
    let twice = "module more : sim\npatch twice on math.once {around {next()+next()}}";
    reject(&[HOST, &body, twice]);
    let repeated =
        "module more : sim\npatch twice on math.once at #pass {around {next(); loop { next() }}}";
    reject(&[HOST, &body, repeated]);
    let one = "module more : sim\npatch once on math.once {around {next()+3}}";
    check(&[HOST, &body, one], 5);
}

#[test]
fn the_old_encoding_restores_the_obligation_but_partial_or_forged_assertions_fail() {
    let more = "module more : sim\npatch through on math.once at #pass {linear around {next()+1}}";
    let release = Release::compile(&files(&[HOST, ONCE, more])).unwrap();
    let mut archive: serde_json::Value = serde_json::from_str(&release.encode().unwrap()).unwrap();
    assert_eq!(
        release.inspect("math::once").unwrap()["definition"]["linear"],
        true
    );
    archive["modules"][1]["patches"][0]
        .as_object_mut()
        .unwrap()
        .remove("linear")
        .unwrap();
    assert!(Release::decode(&archive.to_string()).is_err());
    archive["modules"][2]["patches"][0]
        .as_object_mut()
        .unwrap()
        .remove("linear")
        .unwrap();
    let restored = Release::decode(&archive.to_string()).unwrap();
    assert_eq!(restored.version(), release.version());
    assert_eq!(
        restored.inspect("more::through").unwrap()["definition"]["linear"],
        true
    );
    assert!(restored.edit(&json!([{"patch":"bad::skip","target":"math::once","key":"pass","op":"replace","value":0}])).is_err());
    let mut forged = faux::emit_artifacts(&files(&[
        HOST,
        &ONCE.replace("linear ", "").replace("#pass next(n)", "42"),
    ]))
    .unwrap();
    forged[1].patches[0].linear = true;
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    assert!(load(forged, &script).is_err());
}
