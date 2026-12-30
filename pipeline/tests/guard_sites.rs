use faux::{SourceFile, code::Value as Product};
use faux_pipeline::release::Release;
use serde_json::json;

fn files(texts: &[&str]) -> Vec<SourceFile> {
    texts
        .iter()
        .enumerate()
        .map(|(i, s)| SourceFile {
            path: format!("absent/{i}.fox"),
            text: s.to_string(),
            is_mod: i > 0,
        })
        .collect()
}

const HOST: &str = "module bill : sim
fn total()->i32 { 3 }
const stored:i32=total()
fn read()->i32 { stored*100+total() }";
const PAIR: &str = "module sale : sim
fn enabled(n:i32)->bool { n>1 }
patch pair when #status enabled(1) on bill.total { map(v){v*2}, map(v){v+5} }";

fn check(texts: &[&str], expected: i32) {
    let program = files(texts);
    let mut source = faux::run::Session::new(faux::build(&program).unwrap().code, &[]).unwrap();
    assert_eq!(
        source.call("bill::read", vec![]).unwrap(),
        Product::Int(expected.into())
    );
    let rebuilt = Release::compile(&program).unwrap();
    let current = Release::decode(&rebuilt.encode().unwrap()).unwrap();
    let mut instance = current.instantiate().unwrap();
    assert_eq!(instance.invoke("bill::read", &[]).unwrap(), expected);
}

#[test]
fn the_shared_guard_is_a_single_lexical_site_for_every_advice_and_frozen_call() {
    check(&[HOST, PAIR], 303);
    for site in ["#status", "call sale.enabled", "when > call sale.enabled"] {
        let child = format!(
            "module more : sim\npatch activate on sale.pair at {site} {{ around(n){{next(n+1)}} }}"
        );
        check(&[HOST, PAIR, &child], 1616);
    }
}

#[test]
fn only_this_guard_can_be_replaced_and_the_derived_clause_is_editable_again() {
    let base = Release::compile(&files(&[HOST, PAIR])).unwrap();
    let doc = base.inspect("sale::pair@2").unwrap();
    assert_eq!(doc["condition"]["owner"], "sale::pair");
    assert!(
        doc["condition"]["sites"]
            .as_array()
            .unwrap()
            .iter()
            .any(|key| key == "status")
    );
    let site = doc["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["key"] == "status")
        .unwrap();
    let edited = base
        .edit(&json!([{
            "patch":"more::enable","target":doc["condition"]["owner"],
            "key":site["key"],"op":"replace","value":true
        }]))
        .unwrap();
    assert_eq!(
        edited
            .instantiate()
            .unwrap()
            .invoke("bill::read", &[])
            .unwrap(),
        1616
    );
    let newer = edited
        .edit(&json!([{"revise":"more::enable","body":"{arg0>2}"}]))
        .unwrap();
    let current = Release::decode(&newer.encode().unwrap()).unwrap();
    assert_eq!(
        current
            .instantiate()
            .unwrap()
            .invoke("bill::read", &[])
            .unwrap(),
        303
    );
    assert!(current.remove(&["sale"]).is_err());
    assert_eq!(current.remove(&["more"]).unwrap().version(), base.version());
}

#[test]
fn nested_layers_cannot_make_a_guard_suspend_or_write() {
    let child =
        "module more : sim\npatch enable on sale.pair at #status { around(n){ next(n+1) } }";
    for invalid in ["count+=1", "yield", "mutate()"] {
        let nested = format!(
            "module third : sim\nvar count:i32=0\nfn mutate(){{count+=1}}\npatch edit on more.enable {{ before {{ {invalid} }} }}"
        );
        let input = files(&[HOST, PAIR, child, &nested]);
        let why = faux::build(&input).err().unwrap().join("\n");
        assert!(why.contains("when"), "{why}");
        assert!(Release::compile(&input).is_err());
    }
}

#[test]
fn conditions_are_reopened_before_constant_folding() {
    let pair = PAIR.replace("#status enabled(1)", "false");
    let child =
        "module more : sim\npatch activate on sale.pair at when > lit false {replace{true}}";
    check(&[HOST, &pair], 303);
    check(&[HOST, &pair, child], 1616);
}

#[test]
fn a_whole_condition_and_the_call_it_wraps_are_distinct_layers() {
    for pair in [PAIR.to_owned(), PAIR.replace("#status ", "")] {
        let child = "module more : sim
patch activate on sale.pair at when > call sale.enabled { around(n){next(n+1)} }
patch invert on sale.pair at when { around { not next() } }";
        check(&[HOST, &pair, child], 303);
        let child = "module more : sim
patch activate on sale.pair at when > call sale.enabled { replace(n){false} }
patch invert on sale.pair at when { replace { true } }";
        check(&[HOST, &pair, child], 1616);
    }
}

#[test]
fn moving_a_guard_site_requires_confirmation_and_candidates_belong_to_the_same_condition() {
    let child = "module more : sim
patch activate on sale.pair at #status { around(n){ next(n+1) } }";
    let base = Release::compile(&files(&[HOST, PAIR, child])).unwrap();
    let mut edits = json!([{"revise":"sale::pair@2", "condition":true, "body":"{#changed enabled(1)}"},
                      {"revise":"sale::pair", "body":"{if #other enabled(1) {v*2} else {v*4}}"}]);
    let report = base.preview_with_conflicts(&edits).err().unwrap();
    assert_eq!(report["selectors"][0]["condition"], true, "{report}");
    let candidates = report["selectors"][0]["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0]["key"], "changed");
    assert_eq!(candidates[0]["valid"], true, "{report}");
    edits[0]["targets"] = candidates[0]["targets"].clone();
    let revised = base.edit(&edits).unwrap();
    assert_eq!(
        revised
            .instantiate()
            .unwrap()
            .invoke("bill::read", &[])
            .unwrap(),
        3232
    );
    edits[0]["targets"]["more::activate"] = json!("other");
    assert!(base.edit(&edits).is_err());
    edits[1]["targets"] = edits[0]["targets"].take();
    edits[0]["targets"] = json!({});
    assert!(base.edit(&edits).is_err());
    let moved = json!([{"revise":"sale::pair","condition":true,"body":"{true}"},
        {"revise":"sale::pair","body":"{if #status enabled(1) {v*2} else {v*4}}"}]);
    assert!(base.edit(&moved).is_err());
}

#[test]
fn a_guard_of_adjustments_has_its_own_runtime_composition() {
    let pair = PAIR.replace("map(v){v*2}, map(v){v+5}", "add 2+1, scale 3-1");
    let child =
        "module more : sim\npatch activate on sale.pair at #status { around(n){next(n+1)} }";
    check(&[HOST, &pair, child], 1212);
}

#[test]
fn selectors_match_the_lexical_condition_and_report_a_body_with_the_same_call() {
    let pair = PAIR.replace("v*2", "if enabled(1){v*2}else{v*4}");
    let child = "module more : sim\npatch activate on sale.pair at when > call sale.enabled { around(n){next(n+1)} }";
    check(&[HOST, &pair, child], 3232);
    let ambiguous = child.replace("when > ", "");
    let input = files(&[HOST, &pair, &ambiguous]);
    assert!(
        faux::build(&input)
            .err()
            .unwrap()
            .join("\n")
            .contains("2 处")
    );
    assert!(Release::compile(&input).is_err());
    let repeated = "module more : sim
patch first on sale.pair at when { replace{true} }
patch second on sale.pair at expr #status { replace{true} }";
    let input = files(&[HOST, PAIR, repeated]);
    assert!(faux::build(&input).is_err());
    assert!(Release::compile(&input).is_err());
}

#[test]
fn a_group_cannot_redirect_its_condition_to_one_private_copy_or_a_different_operation() {
    let child =
        "module more : sim\npatch activate on sale.pair at #status { around(n){next(n+1)} }";
    let modules = faux::emit_artifacts(&files(&[HOST, PAIR, child])).unwrap();
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    faux_pipeline::load(modules.clone(), &script).unwrap();
    let mut bad = modules.clone();
    bad[2].patches[0].target.decl = bad[1].patches[1].id.clone();
    assert!(faux_pipeline::load(bad, &script).is_err());
    let mut bad = modules;
    let sites = &mut bad[1].patches[1].body.as_mut().unwrap().nodes;
    sites
        .iter_mut()
        .find(|node| node.key == "status")
        .unwrap()
        .op = faux::core::Op::Block;
    assert!(faux_pipeline::load(bad, &script).is_err());
}

#[test]
fn a_folded_condition_keeps_a_typed_site_for_an_edit_without_source_text() {
    let named = PAIR
        .replace("fn enabled(n:i32)->bool { n>1 }", "const active:bool=false")
        .replace("#status enabled(1)", "active");
    let input = files(&[HOST, &named]);
    let base = Release::compile(&input).unwrap();
    let original = base.inspect("sale::pair").unwrap();
    assert_eq!(original["active"], false);
    let info = base.inspect("sale::active").unwrap();
    let uses = info["uses"].as_array().unwrap();
    assert_eq!(uses.len(), 1);
    let site = &uses[0];
    assert_eq!(site["owner"], "sale::pair");
    assert_eq!(site["kind"], "condition");
    assert_ne!(site["key"], "$when");
    assert!(
        original["condition"]["sites"]
            .as_array()
            .unwrap()
            .contains(&site["key"])
    );
    assert!(base.modules().iter().all(|m| m.patches.is_empty()));
    let edited=base.edit(&json!([{"patch":"more::start","target":site["owner"],"key":site["key"],"op":"replace","value":true}])).unwrap();
    let edited = Release::decode(&edited.encode().unwrap()).unwrap();
    assert_eq!(
        edited
            .instantiate()
            .unwrap()
            .invoke("bill::read", &[])
            .unwrap(),
        1616
    );
    let peer = edited.inspect("sale::pair@2").unwrap();
    assert_eq!(peer["layers"][0]["id"], "more::start");
    assert_eq!(peer["layers"][0]["owner"], "sale::pair");
    let back = edited.remove(&["more"]).unwrap();
    assert_eq!(back.version(), base.version());
    assert_eq!(back.inspect("sale::pair").unwrap(), original);
    assert_eq!(back.modules(), faux::emit_artifacts(&input).unwrap());
}

#[test]
fn a_nested_closure_of_a_folded_condition_can_be_addressed_and_reactivated() {
    for (head, lhs, expected) in [("true or", true, 404), ("false and", false, 303)] {
        let sale = format!("module sale : sim
fn accepted(f:fn(i32)->bool)->bool {{ f(1) }}
patch test when {head} accepted(fn(n:i32) {{ #inside (n<0) }}) on bill.total {{ map(v) {{ v+1 }} }}");
        check(&[HOST, &sale], expected);
        let input = files(&[HOST, &sale]);
        let base = Release::compile(&input).unwrap();
        let doc = base.inspect("sale::test").unwrap();
        let inner = doc["anonymous"][0].as_str().unwrap();
        assert_eq!(base.inspect(inner).unwrap()["active"], false);
        let child = "module more : sim
patch activate on sale.test at #inside { replace{true} }";
        check(&[HOST, &sale, child], expected);
        let change = format!(
            "module toggle : sim\npatch switch on sale.test at when > .. > lit {lhs} {{ replace{{{}}} }}",
            !lhs
        );
        check(&[HOST, &sale, &change], 303);
        check(&[HOST, &sale, child, &change], 404);
        let dormant = base.edit(&json!([{"patch":"more::activate","target":inner,"key":"inside","op":"replace","value":true}])).unwrap();
        let dormant = Release::decode(&dormant.encode().unwrap()).unwrap();
        assert_eq!(dormant.inspect("more::activate").unwrap()["active"], false);
        assert_eq!(
            dormant.modules(),
            faux::emit_artifacts(&files(&[HOST, &sale, child])).unwrap()
        );
        let deeper = dormant
            .edit(&json!([
                {"patch":"invert::again","target":"more::activate","op":"replace","value":false}
            ]))
            .unwrap();
        let deeper = Release::decode(&deeper.encode().unwrap()).unwrap();
        assert_eq!(deeper.inspect("invert::again").unwrap()["active"], false);
        let left = doc["sites"]
            .as_array()
            .unwrap()
            .iter()
            .find(|site| site["op"]["lit"]["v"] == lhs)
            .unwrap();
        let active = deeper.edit(&json!([
            {"patch":"toggle::switch","target":left["owner"],"key":left["key"],"op":"replace","value":!lhs}
        ])).unwrap();
        let active = Release::decode(&active.encode().unwrap()).unwrap();
        for name in [inner, "more::activate", "invert::again"] {
            assert_eq!(active.inspect(name).unwrap()["active"], true);
        }
        assert_eq!(
            active
                .instantiate()
                .unwrap()
                .invoke("bill::read", &[])
                .unwrap(),
            303
        );
        assert_eq!(
            active.remove(&["toggle"]).unwrap().version(),
            deeper.version()
        );
        let back = active.remove(&["invert"]).unwrap();
        assert_eq!(
            back.instantiate()
                .unwrap()
                .invoke("bill::read", &[])
                .unwrap(),
            404
        );
        assert_eq!(
            back.remove(&["toggle"]).unwrap().version(),
            dormant.version()
        );
        assert_eq!(dormant.remove(&["more"]).unwrap().version(), base.version());
    }
}

#[test]
fn the_guard_editor_lists_source_sites_and_excludes_synthetic_short_circuit_nodes() {
    for expr in ["true or false", "false and true"] {
        let sale = PAIR.replace("#status enabled(1)", expr);
        let base = Release::compile(&files(&[HOST, &sale])).unwrap();
        let doc = base.inspect("sale::pair@2").unwrap();
        let sites = doc["condition"]["sites"].as_array().unwrap();
        for site in sites {
            let edit = json!([{"patch":"more::change","target":doc["condition"]["owner"],"key":site,"op":"replace","value":true}]);
            let edited = base
                .edit(&edit)
                .unwrap_or_else(|why| panic!("{site}: {why}"));
            assert_eq!(
                edited.inspect("sale::pair").unwrap()["layers"][0]["key"],
                *site
            );
        }
        assert_eq!(sites.len(), 3);
    }
}

#[test]
fn revision_paths_name_each_guard_call_once_including_the_shared_advice_copy() {
    let pair = PAIR.replace(
        "#status enabled(1)",
        "#status enabled(1) or #again enabled(0)",
    );
    let base = Release::compile(&files(&[HOST, &pair])).unwrap();
    let before = base.inspect("sale::enabled").unwrap();
    let revised = base
        .edit(&json!([{"revise":"sale::enabled","body":"{n>0}"}]))
        .unwrap();
    let diff = base.revision_locations(&revised).unwrap();
    for id in ["sale::pair", "sale::pair@2"] {
        let traces = diff.traces(id, "sale::enabled");
        assert_eq!(traces.len(), 2);
        for trace in traces {
            let link = &trace["links"][0];
            assert_eq!(link["owner"], id);
            let sites = link["sites"].as_array().unwrap();
            assert_eq!(sites.len(), 2, "{trace}");
            for site in sites {
                assert_eq!(site["kind"], "condition");
                assert_eq!(site["owner"], "sale::pair");
                assert!(
                    before["uses"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|usage| usage["owner"] == site["owner"]
                            && usage["key"] == site["key"]
                            && usage["site"] == site["source"]),
                    "{trace}"
                );
            }
            assert_ne!(sites[0]["key"], sites[1]["key"]);
        }
    }
}
