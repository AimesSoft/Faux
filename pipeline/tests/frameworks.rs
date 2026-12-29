#[allow(dead_code)]
#[path = "../examples/frameworks.rs"]
mod examples;

#[test]
fn service_preserves_one_connection_across_two_releases() {
    examples::service().unwrap();
}

#[test]
fn ui_rebuilds_explicitly_and_rejects_stale_events() {
    examples::panel().unwrap();
}

#[test]
fn plain_modules_can_be_loaded_called_and_extended_without_a_scheduler() {
    use faux::{SourceFile, build};
    use faux_pipeline::{
        ExecutionLimits,
        evolution::{Error, Hold},
        release::Release,
    };
    use serde_json::json;

    // 这里故意使用几个可选库的名称，均按本地声明求值。
    let source = |name: &str, body: &str| SourceFile {
        path: format!("{name}.fx"),
        text: format!("module {name} : sim\n{body}"),
        is_mod: name != "mail",
    };
    let sources = [source(
        "mail",
        "var count: i32 = 0
         fn events(x: i32) -> i32 { x }
         fn schedule(x: i32) -> i32 { events(x) }
         fn system(phase: i32) -> i32 { count += schedule(phase); count }",
    )];
    let compiled = build(&sources).unwrap();
    assert_eq!(compiled.program.files.len(), 1);
    let encoded = Release::compile(&sources).unwrap().encode().unwrap();
    drop(compiled);
    drop(sources);
    let published = Release::decode(&encoded).unwrap();
    assert_eq!(published.modules().len(), 1);
    assert_eq!(published.modules()[0].pkg, "mail");
    assert_eq!(
        published.inspect("mail::schedule").unwrap()["uses"][0]["owner"],
        "mail::system"
    );
    let limits = ExecutionLimits {
        budget: 987,
        fuel: 654,
    };
    let loaded = published.load_program(limits).unwrap();
    assert_eq!(loaded.program.config.budget, limits.budget);
    assert_eq!(loaded.program.config.fuel, limits.fuel);
    assert!(loaded.systems().is_empty() && loaded.views().is_empty());
    assert!(loaded.program.config.components.is_empty());
    assert!(!loaded.program.config.layouts.contains_key("entity"));

    let mut instance = published.instantiate().unwrap();
    let changed = published
        .append(&[
            source("rate", "fn apply(x: i32) -> i32 { x * 3 }"),
            source(
                "install",
                "patch triple on mail.system at call schedule { around(x) { rate.apply(next(x)) } }",
            ),
        ])
        .unwrap();
    drop(published);
    let next = instance
        .revision()
        .derive_release(&Release::decode(&changed.encode().unwrap()).unwrap())
        .unwrap();
    let old = instance.hold(Hold::Callback, "mail.receive");
    let plan = instance.prepare(&next).unwrap();
    assert!(matches!(instance.adopt(&plan), Err(Error::Blocked(_))));
    assert_eq!(instance.invoke("mail::system", &[json!(2)]).unwrap(), 2);
    drop(old);
    instance.adopt(&plan).unwrap();
    assert_eq!(instance.generation(), 1);
    assert_eq!(instance.invoke("mail::system", &[json!(2)]).unwrap(), 8);
    assert_eq!(instance.invoke("mail::schedule", &[json!(2)]).unwrap(), 2);
    assert!(matches!(
        instance.revision().derive_release(&changed),
        Err(Error::Conflict(_))
    ));
}
