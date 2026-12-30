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
            path: format!("{i}.fox"),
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
    let other = replacement.replace("bonus", "another");
    let inputs = sources(&[BASE, A, &replacement, &other]);
    for error in [
        faux::build(&inputs).err().unwrap(),
        faux::emit_artifacts(&inputs).unwrap_err(),
    ] {
        assert!(error.join("").contains("互斥替换"), "{error:?}");
    }
    // 分别合法的制品合并时，装载器也应拒绝冲突。
    let mut graph = compiled(&[BASE, A, &replacement]);
    graph.push(compiled(&[BASE, A, &other]).pop().unwrap());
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

use faux::core::Anchor;
use faux::lineage::{Move, Publication, publish};
use faux_pipeline::compat::{Ledger, report_modules};
use faux_pipeline::link::IdentityLedger;

fn published(
    graph: &[Artifact],
    base: &str,
    old: &[Publication],
    mapping: Vec<Move<Anchor>>,
) -> Vec<Publication> {
    graph[..2]
        .iter()
        .enumerate()
        .map(|(index, artifact)| {
            let edits = if index == 1 { mapping.clone() } else { vec![] };
            publish(
                artifact.clone(),
                base.into(),
                old.get(index).cloned(),
                edits,
            )
            .unwrap()
        })
        .collect()
}

#[test]
fn publication_keeps_clause_sites_and_local_captures_across_new_numbering() {
    let a = A.replace("scale(next(n))", "let z = n + 2\n scale(next(n))");
    let b = B.replace("next(x) + 3", "next(x) + host.z");
    let mut graph = compiled(&[BASE, &a, &b]);
    let module = graph.pop().unwrap();
    let old = published(&graph, "1", &[], vec![]);
    let later = compiled(&[
        BASE,
        &a.replace("fn scale", "fn extra() -> i32 { 100 }\nfn scale"),
    ]);
    let new = published(&later, "2", &old, vec![]);
    let report = report_modules(&old, &new, module.clone());
    assert!(
        report.shape.is_empty(),
        "{}",
        serde_json::to_string(&report).unwrap()
    );
    report.composition.unwrap().unwrap();
    let mapped = Ledger(&new[1]).translate(module, "2").unwrap();
    assert_eq!(mapped.patches[0].target.decl, new[1].artifact.patches[0].id);
    let mut all: Vec<_> = new.into_iter().map(|p| p.artifact).collect();
    all.push(mapped);
    assert_eq!(run(all, "counter::step", 1), 7);
}

#[test]
fn same_named_clause_and_split_require_an_explicit_unique_target() {
    let mut graph = compiled(&[BASE, A, B]);
    let module = graph.pop().unwrap();
    let old = published(&graph, "1", &[], vec![]);
    let later = compiled(&[
        BASE,
        &A.replace("scale(next(n))", "scale(next(n)) + scale(n)"),
    ]);
    let new = published(&later, "2", &old, vec![]);
    assert!(
        Ledger(&new[1])
            .translate(module.clone(), "2")
            .unwrap_err()
            .contains("删除")
    );
    let patch = &later[1].patches[0];
    let from = module.patches[0].target.clone();
    let mut to = patch
        .body
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .filter(|node| matches!(node.op, Op::Apply { .. }))
        .map(|node| Anchor {
            decl: patch.id.clone(),
            key: node.key.clone(),
        })
        .collect::<Vec<_>>();
    assert_eq!(to.len(), 2);
    let ambiguous = published(
        &later,
        "2",
        &old,
        vec![Move {
            from: from.clone(),
            to: to.clone(),
        }],
    );
    let report = report_modules(&old, &ambiguous, module.clone());
    assert!(report.composition.is_none());
    assert!(
        report
            .shape
            .iter()
            .any(|issue| issue.message.contains("分叉")
                && issue.message.matches("growth::wrap @ ").count() == 2)
    );
    assert!(
        Ledger(&ambiguous[1])
            .translate(module.clone(), "2")
            .unwrap_err()
            .contains("分叉")
    );
    to.remove(0);
    let selected = published(&later, "2", &old, vec![Move { from, to }]);
    let mapped = Ledger(&selected[1]).translate(module, "2").unwrap();
    let mut all: Vec<_> = selected.into_iter().map(|p| p.artifact).collect();
    all.push(mapped);
    assert_eq!(run(all, "counter::step", 1), 9);
}

#[test]
fn replacements_respect_evaluation_stage_and_statically_disabled_clauses() {
    let host = "module math : sim
fn apply(n:i32) -> i32 { n+1 }
fn calculate(n:i32) -> i32 { #site apply(n) }";
    let edits = "module adjust : sim
const disabled:bool = false
patch once on math.calculate at #site { replace(n) { n + 10 } }
patch skipped when disabled on math.calculate at #site { replace(n) { n + 20 } }
patch whole on math.calculate at expr #site { replace { 30 } }";
    let graph = compiled(&[host, edits]);
    assert_eq!(run(graph, "math::calculate", 1), 30);
    let mut session =
        faux::run::Session::new(faux::build(&sources(&[host, edits])).unwrap().code, &[]).unwrap();
    assert_eq!(
        session
            .call("math.calculate", vec![Product::Int(1)])
            .unwrap(),
        Product::Int(30)
    );
}

#[test]
fn read_only_results_are_available_to_both_boundary_and_call_site_advice() {
    let host = "module bill : sim
var seen:i32 = 0
fn full(n:i32)->i32 { n+1 }
fn charge(n:i32)->i32 { #sum full(n) }
fn tracked(n:i32)->i32 {
    seen=0
    let total=charge(n)
    100*total+seen
}";
    let notes = "module notes : sim
fn offset(n:i32)->i32 { n*2 }
patch line on bill.charge at #sum { after(value) { bill.seen += #cost offset(value) } }
patch total on bill.charge { after(value) { bill.seen += value } }";
    let adjust = "module extra : sim
patch adjust on notes.line at #cost { around(n) { next(n)+host.value } }";
    for (texts, expected) in [(&[host, notes][..], 412), (&[host, notes, adjust][..], 416)] {
        assert_eq!(run(compiled(texts), "bill::tracked", 3), expected);
        let mut legacy =
            faux::run::Session::new(faux::build(&sources(texts)).unwrap().code, &[]).unwrap();
        assert_eq!(
            legacy.call("bill.tracked", vec![Product::Int(3)]).unwrap(),
            Product::Int(expected.into())
        );
    }
    let nested = compiled(&[host, notes, adjust]);
    let result = &nested[2].patches[0].api.captures[0];
    assert_eq!(result.key, "$result");
    assert_eq!(result.mode, faux::core::Mode::Ref);
    for item in 0..3 {
        let mut invalid = nested.clone();
        let capture = &mut invalid[2].patches[0].api.captures[0];
        match item {
            0 => capture.mode = faux::core::Mode::Inout,
            1 => {
                capture.ty = faux::core::Ty::Prim {
                    name: "bool".into(),
                }
            }
            _ => capture.key = "$reserved".into(),
        }
        let script = serde_json::from_value(json!({"frames":0})).unwrap();
        let diagnostic = load(invalid, &script).err().unwrap();
        assert!(diagnostic.contains("槽身份不合法"), "{diagnostic}");
    }
    for invalid in ["value += 1", "next()", "return value"] {
        let illegal = format!(
            "module wrong : sim\npatch bad on bill.charge {{ after(value) {{ {invalid} }} }}"
        );
        assert!(
            faux::emit_artifacts(&sources(&[host, &illegal])).is_err(),
            "{invalid}"
        );
    }
}

#[test]
fn order_constraints_enclose_all_advice_from_the_preceding_patch() {
    let first = "module tax : sim
patch fee on counter.step { order after tariff.all
map(v) { v+5 } }";
    let last = "module tariff : sim
patch all on counter.step { map(v) { v*2 }, map(v) { v*3 } }";
    let pair = sources(&[BASE, first, last]);
    let mut reference = faux::run::Session::new(faux::build(&pair).unwrap().code, &[]).unwrap();
    assert_eq!(
        reference
            .call("counter.step", vec![Product::Int(1)])
            .unwrap(),
        Product::Int(42)
    );
    let program = faux_pipeline::release::Release::compile(&pair).unwrap();
    let layers = program.inspect("counter::step").unwrap()["layers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|layer| layer["id"].clone())
        .collect::<Vec<_>>();
    assert_eq!(
        json!(layers),
        json!(["tariff::all", "tariff::all@2", "tax::fee"])
    );
    assert_eq!(run(compiled(&[BASE, first, last]), "counter::step", 1), 42);
}

#[test]
fn disabled_ordering_nodes_are_projected_after_the_stable_declaration_sort() {
    let first = "module tax : sim
patch fee on counter.step { order after bridge.rule
map(v) { v+5 } }";
    let middle = "module middle : sim
patch scale on counter.step { map(v) { v*2 } }";
    let last = "module bridge : sim
const active:bool = false
patch rule when active on counter.step { map(v) { v*3 } }";
    let pair = sources(&[BASE, first, middle, last]);
    let mut reference = faux::run::Session::new(faux::build(&pair).unwrap().code, &[]).unwrap();
    assert_eq!(
        reference
            .call("counter.step", vec![Product::Int(1)])
            .unwrap(),
        Product::Int(14)
    );
    let program = faux_pipeline::release::Release::compile(&pair).unwrap();
    let active = program
        .edit(&json!([{"revise":"bridge::active","body":"{ true }"}]))
        .unwrap();
    for (program, result) in [(&program, 14), (&active, 42)] {
        let loaded = faux_pipeline::release::Release::decode(&program.encode().unwrap()).unwrap();
        assert_eq!(
            loaded
                .instantiate()
                .unwrap()
                .invoke("counter::step", &[json!(1)])
                .unwrap(),
            result
        );
    }
    assert_eq!(
        run(compiled(&[BASE, first, middle, last]), "counter::step", 1),
        14
    );
    assert!(program.remove(&["bridge"]).is_err());
}

#[test]
fn order_before_stays_with_its_author_when_installed_on_a_prior_baseline() {
    let fee = "module tax : sim
patch fee on counter.step { map(v) { v+5 } }";
    let tariff = "module tariff : sim
patch all on counter.step { order before tax.fee
map(v) { v*2 }, map(v) { v*3 } }";
    let mut before = compiled(&[BASE, fee]);
    let mut together = compiled(&[BASE, fee, tariff]);
    let more = together.pop().unwrap();
    // 装入先前生成的包，或者从全图取走同一补丁，都无需重写 tax。
    before.push(faux::core::decode(&faux::core::encode(&more).unwrap()).unwrap());
    assert_eq!(run(before, "counter::step", 1), 42);
    assert_eq!(run(together, "counter::step", 1), 7);

    let prior = faux_pipeline::release::Release::compile(&sources(&[BASE, fee])).unwrap();
    let after = prior.append(&sources(&[BASE, fee, tariff])[2..]).unwrap();
    let old = prior.inspect("tax::fee").unwrap();
    let loaded = after.inspect("tax::fee").unwrap();
    assert_eq!(old["origin"], loaded["origin"]);
    assert_eq!(old["revision"], loaded["revision"]);
    assert!(
        loaded["uses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["kind"] == "order" && u["owner"] == "tariff::all" && u["after"] == false)
    );
    assert!(
        !prior
            .revision_diff(&after)
            .unwrap()
            .revisions
            .contains_key("tax::fee")
    );
    assert!(after.inspect("tax::*").unwrap()["bindings"]["tariff"].is_null());
    assert!(after.inspect("tariff::*").unwrap()["bindings"]["tax"].is_string());
    assert!(
        after
            .edit(&json!([{"remove":"tax"},{"add":fee.replace("+5","+9")}]))
            .is_err()
    );
    assert!(
        after
            .edit(&json!([{"remove":"tariff"},{"add":tariff.replace("*3","*5")}]))
            .is_ok()
    );
    assert_eq!(
        prior.version(),
        after.remove(&["tariff"]).unwrap().version()
    );
    let mut archived = serde_json::from_str::<serde_json::Value>(&after.encode().unwrap()).unwrap();
    let mut partial = archived.clone();
    partial["modules"][2]
        .as_object_mut()
        .unwrap()
        .remove("patchGroups");
    assert!(faux_pipeline::release::Release::decode(&partial.to_string()).is_err());
    for module in archived["modules"].as_array_mut().unwrap() {
        module.as_object_mut().unwrap().remove("patchGroups");
    }
    let reopened = faux_pipeline::release::Release::decode(&archived.to_string()).unwrap();
    assert_eq!(reopened.version(), after.version());
    assert_eq!(reopened.encode().unwrap(), after.encode().unwrap());
    assert_eq!(run(reopened.modules().to_vec(), "counter::step", 1), 42);
}

#[test]
fn optional_order_can_activate_in_a_separately_loaded_module_and_detect_a_late_cycle() {
    let fee = "module tax : sim
patch fee on counter.step { order after optional tariff.all
map(v) { v+5 } }";
    let tariff = "module tariff : sim
patch all on counter.step { map(v) { v*2 }, map(v) { v*3 } }";
    let base = faux_pipeline::release::Release::compile(&sources(&[BASE, fee])).unwrap();
    let newly_compiled = |body: &str| compiled(&[BASE, body]).pop().unwrap();
    let alias = fee.replace("patch fee", "use corp.tariff\npatch fee");
    let installed = "module corp.tariff : sim\nfn other() {}";
    assert!(faux::emit_artifacts(&sources(&[BASE, &alias, installed])).is_err());
    let mut graph = base.modules().to_vec();
    graph.push(newly_compiled(tariff));
    assert_eq!(run(graph.clone(), "counter::step", 1), 42);
    let cycle = "module tariff : sim
patch all on counter.step { order after optional tax.fee
map(v) { v*3 } }";
    graph[2] = newly_compiled(cycle);
    assert!(faux_pipeline::link::link(graph.clone(), None).is_err());
    graph[2] = newly_compiled("module tariff : sim\nfn other() {}");
    assert!(faux_pipeline::link::link(graph.clone(), None).is_err());
    graph[2] = newly_compiled(tariff);
    graph[2].patch_groups[0].count = 1;
    assert!(faux_pipeline::link::link(graph, None).is_err());
    let after = base.edit(&json!([{"add":tariff}])).unwrap();
    let without = after.remove(&["tariff"]).unwrap();
    let origin = base.inspect("tax::fee").unwrap();
    for (p, result) in [(&base, 7), (&after, 42), (&without, 7)] {
        let renewed = faux_pipeline::release::Release::decode(&p.encode().unwrap()).unwrap();
        assert_eq!(run(renewed.modules().to_vec(), "counter::step", 1), result);
        let query = renewed.inspect("tax::fee").unwrap();
        assert_eq!(query["origin"], origin["origin"]);
        assert_eq!(query["revision"], origin["revision"]);
        assert_eq!(query["order"][0]["target"], "tariff::all");
        assert_eq!(query["order"][0]["optional"], true);
        assert_eq!(query["order"][0]["bound"], result == 42);
    }
}

#[test]
fn structured_patch_order_resolves_each_owner_even_when_positions_coincide() {
    let edits = "module adjust : sim
patch extra on counter.step { order after twice
map(v) { v+5 } }
patch twice on counter.step { map(v) { v*2 } }";
    let mut syntax = faux::parse_sources(&sources(&[BASE, edits])).unwrap();
    syntax[1].1.decls[1].pos = syntax[1].1.decls[0].pos;
    let program = faux_pipeline::release::Release::from_syntax(syntax, 1).unwrap();
    assert_eq!(run(program.modules().to_vec(), "counter::step", 1), 14);
}

#[test]
fn ordered_advice_captures_its_guard_before_entering_the_downstream() {
    let host = "module queue : sim
var seen:i32=0
var mode:i32=0
fn advance(n:i32)->i32 {mode=n;n+1}
fn request(n:i32)->i32 { #item advance(n) }
fn read(n:i32)->i32 { seen=0; let price=request(n); price*100+seen }";
    let patch = "module extras : sim
use queue.*
fn enabled()->bool { mode>0 }
patch change when enabled() on request { map(v) { v*2 } }
patch tax when enabled() on request at #item { map(x) { return x+3 } }
patch note when enabled() on request at #item { after(y){ seen+=y } }
patch count when enabled() on request { after(y){ seen+=10*y } }";
    let files = sources(&[host, patch]);
    let mut source = faux::run::Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
    let mut reference = faux_pipeline::release::Release::compile(&files)
        .unwrap()
        .instantiate()
        .unwrap();
    for (n, expected) in [(1, 200), (0, 841), (2, 300), (1, 1052), (0, 841)] {
        assert_eq!(
            source.call("queue.read", vec![Product::Int(n)]).unwrap(),
            Product::Int(expected.into())
        );
        assert_eq!(
            reference.invoke("queue::read", &[json!(n)]).unwrap(),
            expected
        );
    }
}

#[test]
fn independently_built_modules_cannot_activate_two_replacements_or_write_from_ordered_guards() {
    let host = "module queue : sim
var mode:i32=0
fn enabled()->bool { mode>0 }
fn step(n:i32)->i32 {n+1}";
    let patch = "module extras : sim
patch change when queue.enabled() on queue.step { replace(n) { n*2 } }";
    let repeated = "module dup : sim
patch other on queue.step { replace(n) { 10 } }";
    let impure = "module late : sim
patch write on queue.enabled { before { queue.mode+=1 } }";
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    for (update, expected) in [(repeated, "互斥替换"), (impure, "when")] {
        let mut graph = compiled(&[host, patch]);
        graph.push(compiled(&[host, update]).pop().unwrap());
        let error = load(graph, &script)
            .err()
            .expect("invalid composition accepted");
        assert!(error.contains(expected), "{error}");
    }
}

fn compare_next(host: &str, patch: &str, expected: i32) {
    let files = sources(&[host, patch]);
    let mut source = faux::run::Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
    assert_eq!(
        source.call("bill.read", vec![Product::Int(1)]).unwrap(),
        Product::Int(expected.into())
    );
    let release = faux_pipeline::release::Release::compile(&files).unwrap();
    let reopened = faux_pipeline::release::Release::decode(&release.encode().unwrap()).unwrap();
    assert_eq!(run(reopened.modules().to_vec(), "bill::read", 1), expected);
}

#[test]
fn named_next_evaluates_in_source_order_and_passes_values_in_declaration_order() {
    let host = "module bill : sim
var seen:i32=0
fn record(x:i32)->i32 { seen=seen*10+x; x }
fn pair(first:i32,second:i32=2)->i32 { first*10+second }
fn read(n:i32)->i32 { let value=#item pair(n); 100*value+seen }";
    for target in ["bill.pair", "bill.read at #item"] {
        let patch = format!(
            "module fee : sim
patch forward on {target} {{ around(x,y) {{
    next(second:bill.record(y),first:bill.record(x))
}} }}"
        );
        compare_next(host, &patch, 1221);
        let graph = compiled(&[host, &patch]);
        let body = graph[1].patches[0].body.as_ref().unwrap();
        assert!(body.nodes.iter().any(
            |n| matches!(&n.op, Op::Next { replace } if replace == &["second", "first"])
        ));
    }
}

#[test]
fn named_next_uses_the_mode_of_the_selected_slot_and_rechecks_its_name() {
    let host = "module bill : sim
fn pair(first:inout i32,second:own i32)->i32 { first+=second; first }
fn read(n:i32)->i32 { var v=n; let k=2; let value=#item pair(&v,move k); 100*value+v }";
    for target in ["bill.pair", "bill.read at #item"] {
        let patch = format!(
            "module fee : sim
patch forward on {target} {{ around(x,y) {{ next(second:move y,first:&x) }} }}"
        );
        compare_next(host, &patch, 303);
    }
}

#[test]
fn named_next_rejects_unknown_or_duplicate_names_and_unnamed_windows() {
    let host = "module bill : sim
fn pair(first:i32,second:i32)->i32 { first*10+second }
fn read(n:i32)->i32 { let f:fn(i32,i32)->i32=pair; #item f(n,2) + #direct pair(n,3) }";
    compare_next(
        host,
        "module fee : sim
patch forward on bill.read at #item { around(x,y) { next(x,y) } }",
        25,
    );
    for (target, args) in [
        ("bill.pair", "second:y,second:x"),
        ("bill.pair", "x,first:y"),
        ("bill.pair", "absent:x,second:y"),
        ("bill.read at #item", "first:x,second:y"),
    ] {
        let patch = format!(
            "module fee : sim
patch forward on {target} {{ around(x,y) {{ next({args}) }} }}"
        );
        let files = sources(&[host, &patch]);
        for error in [
            faux::build(&files).err().unwrap().join(" "),
            faux::emit_artifacts(&files).unwrap_err().join(" "),
        ] {
            assert!(error.contains("next") && error.contains("参数"), "{error}");
        }
    }
    let bad = "module fee : sim
patch forward on bill.read at expr #direct { around { next(first:2) } }";
    assert!(faux::emit_artifacts(&sources(&[host, bad])).is_err());
}
