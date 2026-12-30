use faux::{SourceFile, code::Value as Product};
use faux_pipeline::release::Release;
use serde_json::json;

fn source(text: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        path: format!("absent/{is_mod}.fox"),
        text: text.to_owned(),
        is_mod,
    }
}

fn host(scheduled: bool, named: bool) -> SourceFile {
    let kw = if scheduled { "action" } else { "task" };
    let label = if named { "#spot " } else { "" };
    let call = if scheduled {
        format!("schedule({label}later(mark(1)), frames: mark(2))")
    } else {
        format!("start {label}later(mark(1))")
    };
    source(
        &format!(
            "module quote : sim
var trace:i32=0
fn mark(n:i32)->i32 {{ trace=10*trace+n; 1 }}
{kw} later(n:i32,m:i32=mark(3)) {{ mark(n+m) }}
fn enqueue() nosuspend {{ {call} }}
fn read()->i32 {{ trace }}"
        ),
        false,
    )
}

fn check(host: SourceFile, advice: &str, expected: &[i32]) {
    let layer = source(
        &format!(
            "module sale : sim
use quote.*
patch adjust on quote.enqueue at {advice}"
        ),
        true,
    );
    let files = [host, layer];
    let mut original = faux::run::Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
    let release = Release::compile(&files).unwrap();
    let release = Release::decode(&release.encode().unwrap()).unwrap();
    let mut opened = release.instantiate().unwrap();
    original.call("quote::enqueue", vec![]).unwrap();
    opened.call("quote::enqueue").unwrap();
    for (i, &value) in expected.iter().enumerate() {
        if i > 0 {
            assert!(original.step(vec![]), "{:?}", original.fault());
            opened.drain_once().unwrap();
        }
        assert_eq!(
            original.call("quote::read", vec![]).unwrap(),
            Product::Int(value.into()),
            "{advice}, source {i}"
        );
        assert_eq!(
            opened.invoke("quote::read", &[]).unwrap(),
            value,
            "{advice}, reopened {i}"
        );
    }
}

#[test]
fn a_queued_call_can_be_replaced_after_defaults_and_delay() {
    for scheduled in [false, true] {
        let expected = if scheduled { 1324 } else { 134 };
        check(
            host(scheduled, false),
            "call quote.later { replace(n,m) { mark(4) } }",
            &[expected, expected, expected],
        );
    }
}

#[test]
fn repeated_next_reuses_the_delay_and_queues_new_arguments() {
    let advice = "call quote.later { around(n,m){ mark(4); next(n+3,m); next(n,m+4) } }";
    check(host(false, false), advice, &[134, 13456, 13456]);
    check(host(true, false), advice, &[1324, 1324, 132456]);
}

#[test]
fn labelled_queue_distinguishes_the_whole_expression_from_the_call() {
    for scheduled in [false, true] {
        let expected = if scheduled { 1324 } else { 134 };
        check(
            host(scheduled, true),
            "#spot { replace(n,m) { mark(4) } }",
            &[expected, expected, expected],
        );
        check(
            host(scheduled, true),
            "expr #spot { replace { mark(4) } }",
            &[4, 4, 4],
        );
    }
}

#[test]
fn inspected_queue_nodes_accept_structured_edits_at_either_stage() {
    for scheduled in [false, true] {
        let release = Release::compile(&[host(scheduled, false)]).unwrap();
        let doc = release.inspect("quote::enqueue").unwrap();
        let op = if scheduled { "schedule" } else { "start" };
        let key = doc["sites"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| !s["op"][op].is_null())
            .unwrap()["key"]
            .as_str()
            .unwrap();
        for (anchor, expected) in [
            (format!("{key}$expr"), 0),
            (key.to_owned(), if scheduled { 132 } else { 13 }),
        ] {
            let patch = json!({"patch":"sale::skip","target":"quote::enqueue","key":anchor,"op":"replace","value":7});
            let edited = release.edit(&json!([patch])).unwrap();
            let reopened = Release::decode(&edited.encode().unwrap()).unwrap();
            let mut instance = reopened.instantiate().unwrap();
            instance.call("quote::enqueue").unwrap();
            assert_eq!(instance.invoke("quote::read", &[]).unwrap(), expected);
            instance.drain_once().unwrap();
            instance.drain_once().unwrap();
            assert_eq!(instance.invoke("quote::read", &[]).unwrap(), expected);
            assert_eq!(
                reopened.remove(&["sale"]).unwrap().version(),
                release.version()
            );
        }
    }
}

#[test]
fn changing_the_enclosing_schedule_keeps_the_inner_call_addressable() {
    let mut file = host(true, true);
    file.text = file.text.replace("schedule(", "#outer schedule(");
    check(
        file,
        "#outer { around { mark(6); next() } }
patch inner on quote.enqueue at #spot { around(n,m){ mark(4); next(n+3,m) } }",
        &[61324, 61324, 613245],
    );
}

#[test]
fn queued_work_cannot_supply_a_value_to_the_current_call() {
    for scheduled in [false, true] {
        let mut file = host(scheduled, true);
        file.text = file
            .text
            .replace(") { mark(n+m) }", ")->i32 { mark(n+m); 77 }");
        let bad = source(
            "module sale : sim\npatch edit on quote.enqueue at #spot { map(v){v+1} }",
            true,
        );
        assert!(faux::build(&[file.clone(), bad.clone()]).is_err());
        assert!(Release::compile(&[file.clone(), bad]).is_err());
        let expected = if scheduled {
            [132, 132, 1322]
        } else {
            [13, 132, 132]
        };
        check(file, "#spot { around(n,m){ next(n,m) } }", &expected);
    }
}

#[test]
fn old_queued_results_are_converted_only_after_verifying_the_complete_graph() {
    for scheduled in [false, true] {
        let mut file = host(scheduled, false);
        file.text = file
            .text
            .replace(") { mark(n+m) }", ")->i32 { mark(n+m); 77 }");
        let current = Release::compile(&[file]).unwrap();
        let mut old: serde_json::Value = serde_json::from_str(&current.encode().unwrap()).unwrap();
        let nodes = old["modules"][0]["decls"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|d| d["id"]["name"] == "enqueue")
            .unwrap()["body"]["nodes"]
            .as_array_mut()
            .unwrap();
        let mut block = nodes.pop().unwrap();
        let mut empty = block.clone();
        let tail = nodes.last().unwrap();
        empty["key"] = json!((nodes.len() + 1).to_string());
        empty["edges"] = json!([]);
        assert_eq!(tail["ty"]["prim"]["name"], "unit");
        let start = nodes.len() - if scheduled { 1 } else { 2 };
        for node in &mut nodes[start..] {
            node["ty"] = json!({"prim":{"name":"i32"}});
        }
        block["edges"]
            .as_array_mut()
            .unwrap()
            .push(json!({"child":empty["key"],"use":"read"}));
        nodes.extend([empty, block]);
        let opened = Release::decode(&old.to_string()).unwrap();
        assert_eq!(opened.version(), current.version());
        old["modules"][0]["decls"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|d| d["id"]["name"] == "enqueue")
            .unwrap()["body"]["nodes"][0]["edges"] = json!([{"child":"e0","use":"read"}]);
        assert!(Release::decode(&old.to_string()).is_err());
    }
}

#[test]
fn independently_published_queued_sites_retain_the_evaluated_parameters() {
    use faux::lineage::publish;
    use faux_pipeline::compat::report_modules;
    for scheduled in [false, true] {
        let mut file = host(scheduled, true);
        let layer = source(
            "module sale : sim\npatch edit on quote.enqueue at #spot { around(n,m){ next(n+1,m) } }",
            true,
        );
        let mut modules = faux::emit_artifacts(&[file.clone(), layer]).unwrap();
        let layer = modules.pop().unwrap();
        let old = publish(modules.remove(0), "1".into(), None, vec![]).unwrap();
        file.text = file
            .text
            .replace("fn enqueue", "fn earlier()->i32 {9}\nfn enqueue");
        let current = faux::emit_artifacts(&[file]).unwrap().remove(0);
        let new = publish(current, "2".into(), Some(old.clone()), vec![]).unwrap();
        let report = report_modules(&[old], &[new], layer);
        assert!(
            report.shape.is_empty(),
            "{}",
            serde_json::to_string(&report).unwrap()
        );
        report.composition.unwrap().unwrap();
    }
}
