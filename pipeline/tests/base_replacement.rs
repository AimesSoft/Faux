use faux::SourceFile;
use faux_pipeline::{
    evolution::{Error, Migration, Revision},
    release::Release,
};
use serde_json::{Value, json};

const LIB: &str = "module price : sim
    var current:i32=0
    fn adjust(n:i32)->i32 { current+=n; current }";
const SERVICE: &str = "module service : sim
    fn call(n:i32)->i32 { price.adjust(n) }";
const UPDATE: &str = "module price : sim
    var current:i64=90
    fn adjusted(v:i32)->i64 { i64(v)*10 }
    fn adjust(n:i32)->i32 { current+=i64(n)*10; i32(current) }";
const PLUGIN: &str = "module audit : sim
    patch more on service.call { map(x) { x+1 } }";

fn base() -> Release {
    Release::compile(
        &[
            LIB,
            "module keep : sim\nfn ok()->bool { true }",
            SERVICE,
            PLUGIN,
        ]
        .into_iter()
        .enumerate()
        .map(|(n, text)| SourceFile {
            path: format!("gone/{n}.fox"),
            text: text.into(),
            is_mod: n == 3,
        })
        .collect::<Vec<_>>(),
    )
    .unwrap()
}

fn reinstall(program: &Release, name: &str) -> Value {
    program.inspect(&format!("{name}::*")).unwrap()["moduleEdits"][0].clone()
}

#[test]
fn replacing_the_base_keeps_package_order_but_requires_explicit_rebinding() {
    let base = base();
    let price = json!({"add":UPDATE});
    let service = reinstall(&base, "service");
    let audit = reinstall(&base, "audit");
    for edits in [
        json!([{"remove":"price"}]),
        json!([{"remove":"keep"},{"patch":"keep::extra","target":"service::call","op":"add","value":1}]),
        json!([{"remove":"price"}, price]),
        json!([{"remove":"service"},service,{"remove":"price"},price]),
        json!([{"remove":"price"}, price, {"remove":"service"}, service, {"remove":"audit"}, audit, {"revise":"price::adjust","body":"{ n }"}]),
    ] {
        assert!(base.edit(&edits).is_err(), "{edits}");
    }
    let edits =
        json!([{"remove":"audit"},audit,service,{"remove":"price"},{"remove":"service"},price]);
    let (change, next) = base.preview(&edits).unwrap();
    assert_eq!(next.hosts(), 3);
    assert_eq!(
        next.modules()
            .iter()
            .map(|m| m.pkg.as_str())
            .collect::<Vec<_>>(),
        ["price", "keep", "service", "audit"]
    );
    assert_eq!(
        next.inspect("keep::ok").unwrap()["origin"],
        base.inspect("keep::ok").unwrap()["origin"]
    );
    for name in [
        "price::adjust",
        "price::current",
        "service::call",
        "audit::more",
    ] {
        assert_ne!(
            next.inspect(name).unwrap()["origin"],
            base.inspect(name).unwrap()["origin"],
            "{name}"
        );
    }
    let restored = Release::decode(&next.encode().unwrap()).unwrap();
    assert_eq!(restored.version(), base.derive(&change).unwrap().version());
    assert!(restored.derive(&change).is_err());
    let mut instance = base.instantiate().unwrap();
    assert_eq!(instance.invoke("service::call", &[json!(4)]).unwrap(), 5);
    let target = Revision::from_release(&restored).unwrap();
    assert!(matches!(
        instance.prepare_change(&base, &change, &target, Migration::default()),
        Err(Error::Blocked(_))
    ));
    assert_eq!(instance.generation(), 0);
    assert_eq!(instance.value("price::current"), Some(json!(4)));
    let migration =
        Migration::default().convert("price::current", "price::current", "price::adjusted");
    let plan = instance
        .prepare_change(&base, &change, &target, migration)
        .unwrap();
    assert_eq!(instance.invoke("service::call", &[json!(3)]).unwrap(), 8);
    instance.adopt(&plan).unwrap();
    assert_eq!(instance.value("price::current"), Some(json!(70)));
    assert_eq!(instance.invoke("service::call", &[json!(2)]).unwrap(), 91);
    assert_eq!(instance.generation(), 1);
}

#[test]
fn a_replaced_base_can_be_revised_again_without_reissuing_the_module() {
    let base = base();
    let edit = json!([{"remove":"keep"},{"add":"module keep : sim\nfn id(n:i32)->i32 { n }"}]);
    let updated = base.edit(&edit).unwrap();
    let again = updated
        .edit(&json!([{"revise":"keep::id","body":"{ n+1 }"}]))
        .unwrap();
    let opened = Release::decode(&again.encode().unwrap()).unwrap();
    assert_eq!(
        updated.inspect("keep::id").unwrap()["origin"],
        opened.inspect("keep::id").unwrap()["origin"]
    );
    assert_eq!(
        opened
            .instantiate()
            .unwrap()
            .invoke("keep::id", &[json!(4)])
            .unwrap(),
        5
    );
}
