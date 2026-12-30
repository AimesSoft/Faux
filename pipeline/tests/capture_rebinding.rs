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
            path: format!("hidden/{i}.fox"),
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

#[test]
fn the_creation_site_supplies_the_function_called_in_a_nested_closure() {
    let source = "module calls : sim
fn run(f:escaping fn(i32)->i32,g:escaping fn(i32)->i32,n:i32)->i32 {
    let cb=f
    let fun = fn(x:i32) { BODY }
    fun(n)
}
fn value(n:i32)->i32 {run(fn(x:i32){x*2},fn(x:i32){x+10},n)}";
    for outer in ["let y=x; INNER", "let nested=fn(y:i32){ INNER }; nested(x)"] {
        let host = source
            .replace("BODY", outer)
            .replace("INNER", "#spot cb(y)");
        for at in ["#spot", "expr #spot"] {
            let patch =
                format!("module sale : sim\npatch apply on calls.run at {at} {{ map(x){{x+1}} }}");
            let inputs = files(&[&host, &patch]);
            let release = Release::compile(&inputs).unwrap();
            let mut graph = faux::emit_artifacts(&inputs).unwrap();
            let layer = graph.pop().unwrap();
            let old = published(graph, &[]);
            for (new, same) in [
                (host.replace("#spot cb(y)", "#spot cb(y+1)"), true),
                (
                    host.replace("#spot cb(y)", "let offset=n; #spot cb(y+offset)"),
                    true,
                ),
                (host.replace("let cb=f", "let cb=g"), false),
                (host.replace("#spot cb(y)", "#spot g(y)"), false),
            ] {
                let next = published(faux::emit_artifacts(&files(&[&new])).unwrap(), &old);
                assert_eq!(
                    Ledgers(&next).translate(layer.clone(), "2").is_ok(),
                    same,
                    "{at} {new}"
                );
            }
            // 直接修订最内层的闭包，保留其自身身份。
            let owner = release.inspect("sale::apply").unwrap()["editableTarget"]["owner"].clone();
            let info = release.inspect(owner.as_str().unwrap()).unwrap();
            let site = info["sites"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n["key"] == "spot")
                .unwrap();
            let captures = site["callee"]["captures"].as_array().unwrap();
            assert_eq!(
                captures.len(),
                if outer.starts_with("let y=") { 1 } else { 2 }
            );
            let origin = captures.last().unwrap();
            assert_eq!(origin["owner"], "calls::run");
            assert_eq!(origin["source"]["op"]["local"]["slot"], "f");
            for (edit, same, result) in [
                ("#spot cb(y+1)", true, 9),
                ("let offset=n; #spot cb(y+offset)", true, 13),
                ("#spot g(y)", false, 14),
            ] {
                let body = if outer.starts_with("let y=") {
                    format!("{{let y=x; {edit}}}")
                } else {
                    format!("{{{edit}}}")
                };
                let mut edits = json!([{"revise":owner,"body":body}]);
                assert_eq!(release.edit(&edits).is_ok(), same, "{at} {body}");
                if !same {
                    let report = release.preview_report(&edits, "").unwrap_err();
                    let candidate = report["selectors"][0]["candidates"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|c| c["valid"] == true)
                        .unwrap_or_else(|| panic!("{report}"));
                    let before = &report["selectors"][0]["callee"];
                    assert_eq!(&before["captures"], &site["callee"]["captures"]);
                    let after = &candidate["callee"]["captures"];
                    let changed = after.as_array().unwrap().last().unwrap();
                    assert_eq!(changed["owner"], "calls::run");
                    assert_eq!(changed["source"]["op"]["local"]["slot"], "g");
                    edits[0]["targets"] = candidate["targets"].clone();
                }
                let next = release.edit(&edits).unwrap();
                let restored = Release::decode(&next.encode().unwrap()).unwrap();
                assert_eq!(
                    restored
                        .instantiate()
                        .unwrap()
                        .invoke("calls::value", &[json!(3)])
                        .unwrap(),
                    result
                );
            }
        }
    }
}

#[test]
fn pattern_bound_callbacks_keep_their_input_and_payload_position() {
    let source = "module calls : sim
fn run(f:escaping fn(i32)->i32,g:escaping fn(i32)->i32,n:i32)->i32 BODY
fn value(n:i32)->i32 {run(fn(x:i32){x*2},fn(x:i32){x+10},n)}";
    for (current, kind) in [
        ("{ match (f,g) { (cb,_) => #spot cb(n) } }", "match"),
        (
            "{ let pair:(escaping fn(i32)->i32,escaping fn(i32)->i32)?=(f,g); if let (cb,_)=pair {#spot cb(n)} else {0} }",
            "present",
        ),
        ("{ for (cb,_) in [(f,g)] {return #spot cb(n)}; 0 }", "row"),
    ] {
        for (at, key) in [("#spot", "spot"), ("expr #spot", "spot$expr")] {
            let patch =
                format!("module sale : sim\npatch apply on calls.run at {at} {{ map(x){{x+1}} }}");
            let inputs = files(&[&source.replace("BODY", current), &patch]);
            let release = Release::compile(&inputs).unwrap();
            let mut graph = faux::emit_artifacts(&inputs).unwrap();
            let layer = graph.pop().unwrap();
            let prev = published(graph, &[]);
            let info = release.inspect("calls::run").unwrap();
            let site = info["sites"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n["key"] == key)
                .unwrap();
            let binding = &site["callee"]["pattern"];
            assert_eq!(binding["kind"], kind, "{site}");
            assert_eq!(binding["path"], json!([[0, null]]));
            assert_eq!(binding["input"]["child"], site["callee"]["subject"]["key"]);
            if kind == "row" {
                assert!(site["callee"].get("selected").is_none());
            } else {
                assert_eq!(
                    site["callee"]["selected"]["op"]["local"]["slot"], "f",
                    "{site}"
                );
            }
            for (body, same, expected) in [
                (current.replace("cb(n)", "cb(n+1)"), true, 9),
                (current.replace("(f,g)", "(g,f)"), false, 14),
                (current.replace("(cb,_)", "(_,cb)"), false, 14),
            ] {
                let next = published(
                    faux::emit_artifacts(&files(&[&source.replace("BODY", &body)])).unwrap(),
                    &prev,
                );
                assert_eq!(
                    Ledgers(&next).translate(layer.clone(), "2").is_ok(),
                    same,
                    "{body} {at}"
                );
                let mut edits = json!([{"revise":"calls::run","body":body}]);
                assert_eq!(release.edit(&edits).is_ok(), same, "{body} {at}");
                if !same {
                    let report = release.preview_report(&edits, "").unwrap_err();
                    let lost = &report["selectors"][0];
                    assert_eq!(&lost["callee"]["pattern"], binding);
                    let candidate = lost["candidates"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|c| c["key"] == key && c["valid"] == true)
                        .unwrap();
                    let index = usize::from(body.contains("(_,cb)"));
                    if kind != "row" {
                        assert_eq!(
                            candidate["callee"]["selected"]["op"]["local"]["slot"], "g",
                            "{candidate}"
                        );
                    }
                    assert_eq!(
                        candidate["callee"]["pattern"]["path"],
                        json!([[index, null]])
                    );
                    edits[0]["targets"] = candidate["targets"].clone();
                }
                let revised = release.edit(&edits).unwrap();
                let opened = Release::decode(&revised.encode().unwrap()).unwrap();
                assert_eq!(
                    opened
                        .instantiate()
                        .unwrap()
                        .invoke("calls::value", &[json!(3)])
                        .unwrap(),
                    expected
                );
            }
        }
    }
}

#[test]
fn indirect_calls_compare_the_bound_function_through_local_forwarding() {
    let base = "module calls : sim
fn run(f:escaping fn(i32)->i32,g:escaping fn(i32)->i32,n:i32)->i32 BODY
fn value(n:i32)->i32 {run(fn(x:i32){x*2},fn(x:i32){x+10},n)}";
    let current = "{ let source=f; let cb=source; #spot cb(n) }";
    for (at, key) in [("#spot", "spot"), ("expr #spot", "spot$expr")] {
        let host = base.replace("BODY", current);
        let patch =
            format!("module fee : sim\npatch adjust on calls.run at {at} {{ map(v) {{ v+1 }} }}");
        let sources = files(&[&host, &patch]);
        let release = Release::compile(&sources).unwrap();
        let info = release.inspect("calls::run").unwrap();
        let site = info["sites"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["key"] == key)
            .unwrap();
        assert_eq!(site["callee"]["kind"], "indirect");
        assert_eq!(site["callee"]["source"]["op"]["local"]["slot"], "f");
        assert_eq!(site["callee"]["bindings"].as_array().unwrap().len(), 2);
        assert!(
            info["unknown"]
                .as_array()
                .unwrap()
                .iter()
                .any(|u| u["kind"] == "indirect")
        );
        let mut modules = faux::emit_artifacts(&sources).unwrap();
        let layer = modules.pop().unwrap();
        let previous = published(modules, &[]);
        for (body, unchanged, expected) in [
            ("{ let source=f; let cb=source; #spot cb(n+1) }", true, 9),
            ("{ let source=g; let cb=source; #spot cb(n+1) }", false, 15),
            (
                "{ let source=f; let cb=source; let cb=g; #spot cb(n) }",
                false,
                14,
            ),
        ] {
            let changed = base
                .replace("BODY", body)
                .replace("fn run", "fn offset()->i32{0}\nfn run");
            let next = published(
                faux::emit_artifacts(&files(&[&changed])).unwrap(),
                &previous,
            );
            assert_eq!(
                Ledgers(&next).translate(layer.clone(), "2").is_ok(),
                unchanged,
                "{body} {at}"
            );
            let mut change = json!([{"revise":"calls::run","body":body}]);
            assert_eq!(release.edit(&change).is_ok(), unchanged, "{body} {at}");
            if !unchanged {
                let report = release.preview_with_conflicts(&change).err().unwrap();
                let selector = &report["selectors"][0];
                assert_eq!(selector["callee"], site["callee"]);
                let candidate = selector["candidates"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|c| c["key"] == key)
                    .unwrap();
                assert_eq!(candidate["callee"]["source"]["op"]["local"]["slot"], "g");
                change[0]["targets"] = candidate["targets"].clone();
            }
            let program = release.edit(&change).unwrap();
            assert_eq!(
                program
                    .instantiate()
                    .unwrap()
                    .invoke("calls::value", &[json!(3)])
                    .unwrap(),
                expected
            );
        }
    }
}

#[test]
fn reassigning_a_local_callback_does_not_preserve_its_old_target() {
    let base = "module calls : sim
fn run(f:escaping fn(i32)->i32,g:escaping fn(i32)->i32,n:i32)->i32 { var cb=f; #spot cb(n) }";
    let patch = "module fee : sim\npatch adjust on calls.run at #spot { map(v) { v+1 } }";
    let source = files(&[base, patch]);
    let release = Release::compile(&source).unwrap();
    let mut graph = faux::emit_artifacts(&source).unwrap();
    let layer = graph.pop().unwrap();
    let previous = published(graph, &[]);
    let arguments = base.replace("#spot cb(n)", "#spot cb(n+1)");
    let next = published(
        faux::emit_artifacts(&files(&[&arguments])).unwrap(),
        &previous,
    );
    Ledgers(&next).translate(layer.clone(), "2").unwrap();
    release
        .edit(&json!([{"revise":"calls::run","body":"{ var cb=f; #spot cb(n+1) }"}]))
        .unwrap();
    let revised = base.replace("#spot", "cb=g; #spot");
    let next = published(
        faux::emit_artifacts(&files(&[&revised])).unwrap(),
        &previous,
    );
    assert!(Ledgers(&next).translate(layer, "2").is_err());
    let mut change = json!([{"revise":"calls::run","body":"{ var cb=f; cb=g; #spot cb(n) }"}]);
    assert!(release.edit(&change).is_err());
    change[0]["targets"] = json!({"fee::adjust":"spot"});
    let info = release
        .edit(&change)
        .unwrap()
        .inspect("calls::run")
        .unwrap();
    let call = info["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["key"] == "spot")
        .unwrap();
    let callee = &call["callee"];
    assert_eq!(callee["bindings"][0]["mode"], "inout");
    assert_ne!(callee["source"]["op"]["local"]["slot"], "f");
    assert_eq!(
        callee["source"]["op"]["local"]["slot"],
        callee["bindings"][0]["slot"]
    );
}

#[test]
fn publication_requires_a_mapping_when_a_named_read_or_call_changes_target() {
    let base = "module counters : sim
var left:i32=2
var right:i32=8
var count<T>:i32=3
struct Row { n:i32, m:i32 }
struct Another { n:i32 }
var row:Row=Row{n:5,m:9}
var other:Another=Another{n:1}
fn get()->Row {row}
fn one(n:i32)->i32 {n+1}
fn two(n:i32)->i32 {n+2}
fn read(f:fn(i32)->i32,g:fn(i32)->i32)->i32 {#amount HERE}";
    let mut accepted = vec![];
    for (expression, changed, same) in [
        ("left", "right", "left"),
        ("count<i32>", "count<bool>", "count<i32>"),
        ("row.n", "row.m", "row.n"),
        ("row.n", "other.n", "row.n"),
        ("get().n", "get().m", "get().n"),
        ("one(1)", "two(1)", "one(2)"),
        ("f(1)", "g(1)", "f(2)"),
    ] {
        let host = base.replace("HERE", expression);
        let patch = "module bonus : sim\npatch fee on counters.read at #amount {map(v){v+3}}";
        let mut modules = faux::emit_artifacts(&files(&[&host, patch])).unwrap();
        let layer = modules.pop().unwrap();
        let old = published(modules, &[]);
        let later = |code: &str| {
            let input = base
                .replace("HERE", code)
                .replace("fn read", "fn offset()->i32{0}\nfn read");
            let graph = faux::emit_artifacts(&files(&[&input])).unwrap();
            published(graph, &old)
        };
        let same = later(same);
        let report = report_modules(&old, &same, layer.clone());
        assert!(
            report.shape.is_empty(),
            "{expression} {}",
            serde_json::to_string(&report).unwrap()
        );
        report
            .composition
            .unwrap()
            .unwrap_or_else(|e| panic!("{expression} {e}"));
        let new = later(changed);
        if Ledgers(&new).translate(layer.clone(), "2").is_ok() {
            accepted.push(expression);
        }
        let target = &layer.patches[0].target;
        let named = faux::lineage::Move {
            from: target.clone(),
            to: vec![target.clone()],
        };
        let mut graph = faux::emit_artifacts(&files(&[&base.replace("HERE", changed)])).unwrap();
        let selected = vec![
            publish(
                graph.remove(0),
                "2".into(),
                Some(old[0].clone()),
                vec![named],
            )
            .unwrap(),
        ];
        let mapped = Ledgers(&selected).translate(layer.clone(), "2").unwrap();
        assert_eq!(mapped.patches[0].target, *target);
        report_modules(&old, &selected, layer)
            .composition
            .unwrap()
            .unwrap();
    }
    assert!(accepted.is_empty(), "{accepted:?}");
}

#[test]
fn a_whole_call_and_its_application_follow_declaration_renames_but_not_changed_targets() {
    let source = "module counters : sim
struct Row { n:i32 }
fn get()->Row{Row{n:4}}
fn one(n:i32)->i32 {n+1}
fn two(n:i32)->i32 {n+2}
fn read()->i32 {#amount one(1)+#price get().n}";
    let patch = "module bonus : sim
patch fee on counters.read at #amount {map(v){v+3}}
patch all on counters.read at expr #amount {map(v){v*2}}
patch cost on counters.read at #price {map(v){v*10}}";
    let mut graph = faux::emit_artifacts(&files(&[source, patch])).unwrap();
    let layer = graph.pop().unwrap();
    let old = published(graph, &[]);
    let renamed = source
        .replace("fn one(", "was one fn renamed(")
        .replace("#amount one(1)", "#amount renamed(2)")
        .replace("{ n:i32 }", "{ new_price was n:i32 }")
        .replace("Row{n:4}", "Row{new_price:4}")
        .replace("get().n", "get().new_price");
    let new = published(faux::emit_artifacts(&files(&[&renamed])).unwrap(), &old);
    let report = report_modules(&old, &new, layer.clone());
    assert!(
        report.shape.is_empty(),
        "{}",
        serde_json::to_string(&report).unwrap()
    );
    report.composition.unwrap().unwrap();
    let moved = source.replace("#amount one(1)", "#amount two(2)");
    let new = published(faux::emit_artifacts(&files(&[&moved])).unwrap(), &old);
    let report = report_modules(&old, &new, layer.clone());
    assert!(report.composition.is_none());
    for site in ["amount", "amount$expr"] {
        assert!(
            report
                .shape
                .iter()
                .any(|s| s.target == format!("counters::read @ {site}")),
            "{}",
            serde_json::to_string(&report).unwrap()
        );
    }
}

#[test]
fn a_host_built_separately_treats_a_temporary_field_read_as_a_value_in_both_stages() {
    use faux_exec::reference::{FrameMeter, Session};
    let source = "module price : sim
struct Row { cost:i32 }
fn new_row()->Row {Row{cost:5}}
fn get()->i32 {#amount new_row().cost}
const frozen:i32=get()
fn total()->i32 {frozen*100+get()}";
    for (advice, expected) in [
        ("map(v){v+3}", 808),
        ("around{next()*2}", 1010),
        ("replace{7}", 707),
    ] {
        let hook = format!("module rule : sim\npatch tip on price.get at #amount {{{advice}}}");
        let mut initial = faux::emit_artifacts(&files(&[source, &hook])).unwrap();
        let layer = initial.pop().unwrap();
        let old = published(initial, &[]);
        let moved = source.replace("fn get", "fn dummy()->i32{1}\nfn get");
        let new = published(faux::emit_artifacts(&files(&[&moved])).unwrap(), &old);
        let report = report_modules(&old, &new, layer.clone());
        assert!(
            report.shape.is_empty(),
            "{}",
            serde_json::to_string(&report).unwrap()
        );
        report.composition.unwrap().unwrap();
        let graph = vec![
            new[0].artifact.clone(),
            Ledgers(&new).translate(layer, "2").unwrap(),
        ];
        let script = serde_json::from_value(json!({"frames":0})).unwrap();
        let loaded = faux_pipeline::load(graph, &script).unwrap();
        let mut session = Session::new(&loaded.program).unwrap();
        let actual = session
            .root_values(
                "price::total",
                &[],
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
        assert_eq!(actual, expected);
    }
}
