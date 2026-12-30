use faux::{SourceFile, code::Value as Product};
use faux_pipeline::{load, release::Release};
use serde_json::json;

fn files(texts: &[&str]) -> Vec<SourceFile> {
    texts
        .iter()
        .enumerate()
        .map(|(i, text)| SourceFile {
            path: format!("absent/{i}.fox"),
            text: text.to_string(),
            is_mod: i > 0,
        })
        .collect()
}
fn roundtrip(program: Release) -> Release {
    Release::decode(&program.encode().unwrap()).unwrap()
}
fn check(files: &[&str], name: &str, n: i32, expected: i32) {
    let input = crate::files(files);
    let mut source = faux::run::Session::new(faux::build(&input).unwrap().code, &[]).unwrap();
    let actual = source.call(name, vec![Product::Int(n.into())]).unwrap();
    assert_eq!(actual, Product::Int(expected.into()));
    let release = roundtrip(Release::compile(&input).unwrap());
    let mut service = release.instantiate().unwrap();
    assert_eq!(service.invoke(name, &[json!(n)]).unwrap(), expected);
}

const HOST: &str = "module quote : sim
fn adjust(n:i32)->i32 { n+1 }
fn read(n:i32)->i32 { adjust(n) }";
const TAX: &str = "module tax : sim
patch raise on quote.adjust { map(x) { x+1 } }";

#[test]
fn nested_clause_entries_instantiate_captures_and_generic_calls_at_their_host() {
    let at_call = "module tax : sim
patch raise on quote.read at call adjust { map(x) { x+1 } }";
    let second = "module extra : sim
patch add on tax.raise { map(v) { let f=fn(x:i32){ x+v }; f(10) } }";
    let third = "module last : sim
fn remember<T>(v:T)->escaping fn()->T { fn(){v} }
patch twice on extra.add { map(v) { let f=remember(v); f()*2 } }";
    for first in [TAX, at_call] {
        let program = [HOST, first, second, third];
        let artifacts = faux::emit_artifacts(&files(&program)).unwrap();
        let instances = faux::program_instances(&artifacts).unwrap();
        assert_eq!(instances.closures.len(), 2);
        check(&program, "quote::read", 1, 26);
    }
}

#[test]
fn an_edit_can_wrap_a_published_clause_in_its_own_right() {
    let base = roundtrip(Release::compile(&files(&[HOST, TAX])).unwrap());
    let child = roundtrip(
        base.edit(&json!([{"patch":"again::raise","target":"tax::raise","op":"add","value":5}]))
            .unwrap(),
    );
    let grandchild = roundtrip(
        child
            .edit(&json!([{"patch":"third::scale","target":"again::raise","op":"scale","value":2}]))
            .unwrap(),
    );
    for (program, answer) in [(&base, 3), (&child, 8), (&grandchild, 16)] {
        assert_eq!(
            program
                .instantiate()
                .unwrap()
                .invoke("quote::read", &[json!(1)])
                .unwrap(),
            answer
        );
    }
    assert!(grandchild.remove(&["again"]).is_err());
    assert!(grandchild.remove(&["tax"]).is_err());
    let target = &grandchild.inspect("again::raise").unwrap()["definition"]["target"];
    assert_eq!(target["key"], "$entry");
    assert_eq!(target["decl"]["pkg"], "tax");
    let edited = roundtrip(
        grandchild
            .edit(&json!([{"revise":"tax::raise","body":"{ return x+4 }"}]))
            .unwrap(),
    );
    assert_eq!(
        edited
            .instantiate()
            .unwrap()
            .invoke("quote::read", &[json!(1)])
            .unwrap(),
        22
    );
    assert_eq!(
        edited
            .remove(&["third", "again"])
            .unwrap()
            .instantiate()
            .unwrap()
            .invoke("quote::read", &[json!(1)])
            .unwrap(),
        6
    );
}

#[test]
fn outer_next_enters_the_selected_clause_and_cannot_replace_its_hosts_window() {
    let edits = "module tax : sim
patch wrap on quote.adjust { around(x){ if x<0 { return 3 }; next(x+1)*2 } }";
    let child = "module edits : sim
patch first on tax.wrap { around { return next()+host.x } }";
    let third = "module third : sim
patch second on edits.first { map(v){ v*3 } }";
    for (n, expected) in [(1, 21), (-1, 6), (4, 48)] {
        check(&[HOST, edits, child, third], "quote::read", n, expected);
    }
    assert!(Release::compile(&files(&[HOST, edits, &child.replace("next()", "next(1)")])).is_err());
}

#[test]
fn a_guard_can_skip_the_entire_clause_entry_and_the_result_capture_is_local() {
    let host = "module quote : sim
var enabled:bool=false
fn adjust(n:i32)->i32 { n+1 }
fn read(n:i32)->i32 { enabled=n>0; adjust(n) }";
    let tax = "module tax : sim
patch raise when quote.enabled on quote.adjust { map(x) { if x==2 {return 10}; x+1 } }";
    let child = "module child : sim
patch again on tax.raise { around { next()+host.x } }";
    for (n, expected) in [(0, 1), (1, 12), (2, 7)] {
        check(&[host, tax, child], "quote::read", n, expected);
    }
}

#[test]
fn independent_artifacts_recheck_the_clause_entry_signature_and_downstream() {
    let leaf = "module edits : sim
patch again on tax.raise { around { next()+2 } }";
    let graph = faux::emit_artifacts(&files(&[HOST, TAX, leaf])).unwrap();
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    load(graph.clone(), &script).unwrap();
    let mut broken = graph.clone();
    broken[2].patches[0].api.result = faux::core::Ty::Prim {
        name: "bool".into(),
    };
    assert!(load(broken, &script).is_err());
}

#[test]
fn sibling_clause_entries_and_their_guards_are_addressed_separately() {
    let first = "module tax : sim
patch pair on quote.adjust { map(v){ v*3 }, map(v){ v+1 } }";
    let base = roundtrip(Release::compile(&files(&[HOST, first])).unwrap());
    for (target, expected) in [("tax::pair", 14), ("tax::pair@2", 24)] {
        let program = roundtrip(
            base.edit(&json!([{"patch":"again::raise","target":target,"op":"add","value":5}]))
                .unwrap(),
        );
        assert_eq!(
            program
                .instantiate()
                .unwrap()
                .invoke("quote::read", &[json!(1)])
                .unwrap(),
            expected
        );
        assert_eq!(
            program.inspect("again::raise").unwrap()["definition"]["target"]["decl"]["name"],
            target.split_once("::").unwrap().1
        );
    }
    assert!(
        base.edit(&json!([{"patch":"again::raise","target":"tax::pair@3","op":"add","value":5}]))
            .is_err()
    );
}

#[test]
fn a_clause_entry_can_wrap_a_replacement_or_a_match_arm_in_the_data_stage() {
    let host = "module quote : sim
enum Status { Standard(i32) }
fn issue(n:i32)->Status {Status.Standard(n)}
fn evaluate(s:Status)->i32 {match s {Status.Standard(n)=>n}}
fn read(n:i32)->i32 { evaluate(issue(n)) }
const value:i32=read(1)
fn frozen(n:i32)->i32 {value+n}";
    let changes = "module tax : sim
use quote.*
extend Status { Extra(n:i32) else Status.Standard(n) }
patch replace_issue on quote.issue { replace(n) { Status.Extra(n+1) } }
patch arm on quote.evaluate at match Status { case Status.Extra(x) { return x*2 } }";
    let extension = "module scoped : sim
patch alter on tax.replace_issue { around { next() } }
patch arm on tax.arm { around { next()+host.x } }";
    check(&[host, changes, extension], "quote::read", 1, 6);
    check(&[host, changes, extension], "quote::frozen", 0, 6);
}

#[test]
fn wrapping_only_an_after_body_does_not_repeat_the_host_call() {
    let host = "module quote : sim
var seen:i32=0
fn adjust(n:i32)->i32 { seen+=1; n+1 }
fn read(n:i32)->i32 { let v=adjust(n); 100*v+seen }";
    let reports = "module tax : sim
patch note on quote.adjust { after(v) { quote.seen+=v } }";
    let repeat = "module extra : sim
patch note on tax.note { around { next(); next() } }";
    check(&[host, reports, repeat], "quote::read", 2, 307);
}

#[test]
fn a_result_capture_at_a_clause_entry_survives_independent_publication() {
    use faux::lineage::publish;
    use faux_pipeline::compat::{Ledger, report_modules};
    use faux_pipeline::link::IdentityLedger;
    let patch = "module custom : sim
patch wrap on tax.raise { around { next()+host.x } }";
    let mut graph = faux::emit_artifacts(&files(&[HOST, TAX, patch])).unwrap();
    let module = graph.pop().unwrap();
    let old = graph
        .into_iter()
        .map(|a| publish(a, "1".into(), None, vec![]).unwrap())
        .collect::<Vec<_>>();
    let later = TAX.replace("patch raise", "fn extra()->i32 { 41 }\npatch raise");
    let new = faux::emit_artifacts(&files(&[HOST, &later]))
        .unwrap()
        .into_iter()
        .zip(&old)
        .map(|(a, p)| publish(a, "2".into(), Some(p.clone()), vec![]).unwrap())
        .collect::<Vec<_>>();
    let report = report_modules(&old, &new, module.clone());
    assert!(
        report.shape.is_empty(),
        "{}",
        serde_json::to_string(&report).unwrap()
    );
    report.composition.unwrap().unwrap();
    let mapped = Ledger(&new[1]).translate(module, "2").unwrap();
    assert_eq!(mapped.patches[0].target.key, "$entry");
}

#[test]
fn a_clause_entry_surrounds_the_block_and_receives_early_returns() {
    let host = "module quote : sim
fn step(n:i32)->i32 { n+1 }
fn read(n:i32)->i32 { step(n) }
const positive:i32=step(1)
const negative:i32=step(-1)
fn frozen()->i32 { 100*positive+negative }";
    let layer = "module sale : sim
patch change on quote.step { around(n){ if n<0 { return 3 }; next(n)+1 } }";
    let block = "module bodyedit : sim
patch inside on sale.change at body { map(v){v*2} }";
    let entry = "module endpoint : sim
patch outside on sale.change { map(v){v+4} }";
    for (first, second) in [(block, entry), (entry, block)] {
        let input = [host, layer, first, second];
        check(&input, "quote::read", 1, 10);
        check(&input, "quote::read", -1, 7);
        let release = roundtrip(Release::compile(&files(&input)).unwrap());
        assert_eq!(
            release
                .instantiate()
                .unwrap()
                .invoke("quote::frozen", &[])
                .unwrap(),
            1007
        );
        let definition = &release.inspect("bodyedit::inside").unwrap()["definition"];
        assert!(
            definition["target"]["key"]
                .as_str()
                .unwrap()
                .starts_with('b')
        );
        let definition = &release.inspect("endpoint::outside").unwrap()["definition"];
        assert_eq!(definition["target"]["key"], "$entry");
    }
    let block = block.replace("map(v){v*2}", "replace {11}");
    let entry = entry.replace("map(v){v+4}", "replace {17}");
    check(&[host, layer, &block, &entry], "quote::read", 1, 17);
    check(&[host, layer, &block], "quote::read", 1, 11);
    let conflict = entry
        .replace("outside", "another")
        .replace("module endpoint", "module another");
    assert!(
        Release::compile(&files(&[host, layer, &entry, &conflict]))
            .err()
            .unwrap()
            .contains("互斥替换")
    );
}

#[test]
fn wrapping_next_as_an_expression_keeps_its_original_lexical_chain() {
    let original = "module tax : sim
patch wrap on quote.adjust { around(n){ #spot next(n) + 1 } }";
    for (advice, expected) in [
        ("map(x){x*2}", 5),
        ("replace {17}", 18),
        ("around {next()+host.n}", 4),
        ("around {next()+next()}", 5),
    ] {
        let child = format!("module child : sim\npatch edit on tax.wrap at #spot {{ {advice} }}");
        check(&[HOST, original, &child], "quote::read", 1, expected);
    }
    for bad in ["around {next(7)}", "replace {next()}"] {
        let child = format!("module child : sim\npatch edit on tax.wrap at #spot {{ {bad} }}");
        let input = files(&[HOST, original, &child]);
        assert!(faux::build(&input).is_err());
        assert!(Release::compile(&input).is_err());
    }
}

#[test]
fn builtins_and_variant_constructors_have_one_expression_site() {
    let host = "module quote : sim
enum Result { Value(i32) }
fn read(n:i32)->i32 { match #spot Result.Value(n) { Result.Value(v) => #convert i32(v) } }";
    let layer = "module tax : sim
use quote.*
patch adjust on quote.read at #spot { replace { Result.Value(7) } }
patch double on quote.read at #convert { map(x){2*x} }";
    check(&[host, layer], "quote::read", 1, 14);
    let duplicate = "module other : sim
use quote.*
patch duplicate on quote.read at expr #spot { replace { Result.Value(9) } }";
    let input = files(&[host, layer, duplicate]);
    assert!(faux::build(&input).is_err());
    assert!(Release::compile(&input).is_err());
}
