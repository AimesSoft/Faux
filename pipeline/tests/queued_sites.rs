use faux::{SourceFile, code::Value as Product};
use faux_pipeline::release::Release;
use serde_json::json;

fn source(text: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        path: format!("absent/{is_mod}.fx"),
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
