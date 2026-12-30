use faux::{SourceFile, build, code::Value as RuntimeValue, run::Session};
use serde_json::{Value, json};
use std::process::Command;

#[path = "../web/src/handler.rs"]
mod web;

fn serve(request: Value) -> Value {
    serde_json::from_str(&web::handle(&request.to_string())).unwrap()
}

const SOURCE: &str = "
module counter : sim
var total: i32 = 1
struct Change { n: i32 }
fn add(item: Change, divisor: i32) -> i32 {
    total += item.n
    total / divisor
}
fn read() -> i32 { total }
fn helper() { yield }
fn update() { total += 1 }
fn take(item: inout i32) { item = 1 }
fn keep<T>(item: T) -> T { item }
task post() { total += 5 }
";

#[test]
fn a_browser_can_call_a_plain_module_without_advancing_a_frame() {
    let state = serve(json!({"op":"load","files":[
        {"path":"counter.fox","text":SOURCE},
        {"path":"rule.fox","text":"module rule : sim\npatch pause on counter.update { before { counter.helper() } }","mod":true}
    ]}));
    assert_eq!(state["resources"]["total"], 1, "{state}");
    let result = serve(json!({"op":"call","entry":"counter::add","args":[{"n":5},2]}));
    assert_eq!(result, json!({"result":3}));
    let current = serve(json!({"op":"snapshot"}));
    assert_eq!(current["resources"]["total"], 6);
    assert_eq!(current["frame"], 0);

    let failed = serve(json!({"op":"call","entry":"counter.add","args":[{"n":4},0]}));
    assert_eq!(failed["fault"]["kind"], "DivideZero");
    assert_eq!(failed["fault"]["file"], "counter.fox");
    assert_eq!(failed["fault"]["semanticSite"]["decl"]["name"], "add");
    assert_eq!(serve(json!({"op":"snapshot"})), current);
    for (entry, args) in [
        ("counter.add", json!([{"n":4}])),
        ("counter.add", json!([{"n":4},1,1])),
        ("counter.add", json!([{"n":4,"extra":2},1])),
        ("counter.add", json!([{"n":"4"},1])),
        ("counter.read", json!({})),
        ("counter.total", json!([])),
        ("counter.update", json!([])),
        ("counter.post", json!([])),
        ("counter.take", json!([3])),
        ("counter.keep", json!([3])),
        ("define", json!([])),
    ] {
        let reply = serve(json!({"op":"call","entry":entry,"args":args}));
        assert!(reply["errors"].is_array(), "{entry} {args} {reply}");
        assert_eq!(serve(json!({"op":"snapshot"})), current);
    }
    for bad_files in [json!([42]), json!([{"text":SOURCE},null])] {
        assert!(serve(json!({"op":"load","files":bad_files}))["errors"].is_array());
        assert_eq!(serve(json!({"op":"snapshot"})), current);
    }
    assert_eq!(
        serve(json!({"op":"call","entry":"counter.read"})),
        json!({"result":6})
    );
}

#[test]
fn host_call_errors_precede_execution_and_preserve_the_previous_session() {
    let mut session = Session::new(
        build(&[SourceFile {
            path: "counter.fox".into(),
            text: SOURCE.into(),
            is_mod: false,
        }])
        .unwrap()
        .code,
        &[],
    )
    .unwrap();
    let n = session.input("counter.Change", r#"{"n":4}"#).unwrap();
    let RuntimeValue::Record(id, _) = n else {
        panic!("需要记录")
    };
    let one = RuntimeValue::Int(1);
    for args in [
        vec![],
        vec![n.clone(), RuntimeValue::Bool(false)],
        vec![RuntimeValue::Record(id, vec![]), one.clone()],
        vec![
            RuntimeValue::Record(id, vec![RuntimeValue::Text("x".into())]),
            one.clone(),
        ],
        vec![n.clone(), RuntimeValue::Int(i32::MAX as i128 + 1)],
    ] {
        assert_eq!(
            session.call("counter.add", args).unwrap_err().kind,
            "InvalidArguments"
        );
    }
    assert_eq!(
        session.call("counter.add", vec![n, one]).unwrap(),
        RuntimeValue::Int(5)
    );
    session.call("counter.post", vec![]).unwrap();
    assert_eq!(
        session.call("counter.read", vec![]).unwrap(),
        RuntimeValue::Int(10)
    );
}

#[test]
fn text_collections_and_nested_values_round_trip_without_numeric_or_escape_loss() {
    let state = serve(json!({"op":"load","files":[{"path":"echo.fox","text":"
        module echo : sim
        struct Batch { table: OrderedMap<Text, u64>, flags: Set<i32>, pair: (i32, bool) }
        fn echo(value: Batch) -> Batch { value }
    "}]}));
    assert_eq!(state["frame"], 0, "{state}");
    let result: Value = serde_json::from_str(&web::handle(
        r#"{"op":"call","entry":"echo.echo","args":[{"table":[["\u6708\t\ud83d\ude80",18446744073709551615]],"flags":[9,2],"pair":[7,true]}]}"#
    )).unwrap();
    assert_eq!(
        result["result"],
        json!({"table":[["月\t🚀",u64::MAX]],"flags":[2,9],"pair":[7,true]})
    );
    for (table, flags) in [
        (json!([["x", 1], ["x", 3]]), json!([])),
        (json!([]), json!([4, 4])),
    ] {
        let reply = serve(
            json!({"op":"call","entry":"echo.echo","args":[{"table":table,"flags":flags,"pair":[7,true]}]}),
        );
        assert!(reply["errors"].is_array(), "{reply}");
    }
}

#[test]
fn cli_validates_all_arguments_before_running() {
    let path = std::env::temp_dir().join(format!("faux-host-call-{}.fox", std::process::id()));
    std::fs::write(&path, SOURCE).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_fauxc"))
            .arg("run")
            .arg(&path)
            .args(["--call", "counter.add"])
            .args(args)
            .output()
            .unwrap()
    };
    let result = run(&["--args", r#"[{"n":17},3]"#]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        String::from_utf8(result.stdout).unwrap().lines().last(),
        Some("6")
    );
    for args in [
        &[][..],
        &["--args", "[]"],
        &["--args", "{}"],
        &["--args", "[1,2]"],
    ] {
        let result = run(args);
        assert_eq!(result.status.code(), Some(1));
        assert!(!String::from_utf8_lossy(&result.stderr).contains("panicked"));
    }
    std::fs::remove_file(path).unwrap();
}
