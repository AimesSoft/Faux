use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::json;

fn source(text: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        path: format!("{}.fox", text.split_whitespace().nth(1).unwrap()),
        text: text.into(),
        is_mod,
    }
}

const CORE: &str = "module service : sim
fn step(n:i32) -> i32 { n+1 }
fn callback(n:i32) -> i32 { step(n) }";
const ROUTE: &str = "module rule : sim
fn scale(n:i32) -> i32 { n*2 }
patch wrap on service.step { around(n) { scale(next(n)) } }";
const DELAY: &str = "module latency : sim
fn pause() { yield }
patch inject on rule.wrap at call scale { before { pause() } }";

fn check_path(error: &str, separator: &str) {
    let mut path = error;
    for step in [
        "service.callback",
        "service.step",
        "rule.wrap",
        "latency.inject",
        "latency.pause",
        "yield",
    ] {
        let next = step.replace('.', separator);
        path = path
            .split_once(&next)
            .unwrap_or_else(|| panic!("missing {next}: {error}"))
            .1;
    }
}

#[test]
fn synchronous_and_function_value_callbacks_reject_nested_suspension_with_a_path() {
    let explicit = CORE.replace("i32 { step", "i32 nosuspend { step");
    let external = format!(
        "{CORE}
extern fn register(cb: escaping sim fn(i32) -> i32)
fn setup() {{ register(callback) }}"
    );
    for host in [explicit, external] {
        let release = Release::compile(&[source(&host, false), source(ROUTE, true)]).unwrap();
        let error = release.edit(&json!([{"add":DELAY,"path":"latency.fox"}])).err().unwrap();
        check_path(&error, ".");
        assert!(error.contains("latency.fox:2:"), "{error}");
        let expected = release.observe("service::callback", &[json!(1)]).unwrap();
        assert_eq!(serde_json::to_value(expected).unwrap()["result"], 4);
        // 交付物可由不同作者分别编译。装载时用真实基础模块再次计算效果。
        let mut graph = faux::emit_artifacts(&[
            source(CORE, false),
            source(ROUTE, true),
            source(DELAY, true),
        ])
        .unwrap();
        graph[0] = release.modules()[0].clone();
        let diagnostic = faux_pipeline::link::link(graph, None).err().unwrap();
        check_path(&diagnostic, "::");
    }
}

#[test]
fn queuing_a_suspending_task_is_synchronous_but_its_arguments_are_not_deferred() {
    let code = "module events : sim
task later(n:i32) { yield }
fn callback(n:i32) -> i32 nosuspend { start later(n); n+1 }";
    let release = Release::compile(&[source(code, false)]).unwrap();
    let observed =
        serde_json::to_value(release.observe("events::callback", &[json!(8)]).unwrap()).unwrap();
    assert_eq!(observed["result"], 9);
    assert_eq!(observed["suspended"], false);
    let bad = code.replace("start later(n)", "start later(load(n))")
        + "\nfn load(n:i32) -> i32 { yield; n }";
    let why = Release::compile(&[source(&bad, false)]).err().unwrap();
    assert!(
        why.contains("events.callback → events.load → yield"),
        "{why}"
    );
}
