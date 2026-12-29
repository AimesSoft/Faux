use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::{Value, json};

const STORE: &str = "module store : sim
struct Row { count:i32 }
enum Kind { Base, Value(i32) }
enum Wrapper { Empty, Some(Kind) }
fn fresh()->Row { Row { count:2 } }";
const FEATURE: &str = "module feature : sim
use store.*
extend Row { fee:i32=9 }
extend Kind { Extra(n:i32) else Kind.Value(n+2) }";
const READER: &str = "module reader : sim
use store.*
fn sample()->i32 { #spot fresh().fee }";
fn compile() -> Release {
    let store = SourceFile {
        path: "gone.fx".into(),
        text: STORE.into(),
        is_mod: false,
    };
    let initial = Release::compile(&[store]).unwrap();
    restore(initial.edit(&json!([{"add":FEATURE}])).unwrap())
}
fn restore(r: Release) -> Release {
    let archive = r.encode().unwrap();
    Release::decode(&archive).unwrap()
}
fn read(r: &Release) -> Value {
    r.instantiate()
        .unwrap()
        .invoke("reader::sample", &[])
        .unwrap()
}
fn replacement(provider: &str) -> Value {
    json!([{"remove":"feature"},{"add":FEATURE.replace("feature",provider).replace("=9","=99").replace("n+2","n+3")}])
}

#[test]
fn replacing_an_extension_needs_the_reader_to_drop_or_rebind_its_use() {
    let base = compile();
    let reader = base.change(&json!([{"add":READER}])).unwrap();
    let active = restore(base.derive(&reader).unwrap());
    let original = active.inspect("reader::*").unwrap();
    assert_eq!(read(&active), 9);
    for name in ["feature", "alternate"] {
        let mut edit = replacement(name);
        let why = active
            .edit(&edit)
            .err()
            .expect("rebound a surviving reader");
        assert!(why.contains("reader") && why.contains("feature"), "{why}");
        let replace = base.change(&edit).unwrap();
        for changes in [[replace.clone(), reader.clone()], [reader.clone(), replace]] {
            assert!(base.derive_batch(&changes).is_err());
        }
        let mut detached = edit.clone();
        detached
            .as_array_mut()
            .unwrap()
            .push(json!({"revise":"reader::sample","body":"{ fresh().count }"}));
        let retired = restore(active.edit(&detached).unwrap());
        assert_eq!(read(&retired), 2);
        assert_eq!(
            retired.inspect("reader::*").unwrap()["origin"],
            original["origin"]
        );
        edit.as_array_mut().unwrap().extend([
            json!({"remove":"reader"}),
            original["moduleEdits"][0].clone(),
        ]);
        let next = restore(active.edit(&edit).unwrap());
        assert_eq!(read(&next), 99);
        let bound = next.inspect("reader::*").unwrap();
        assert_ne!(original["origin"], bound["origin"]);
        assert_eq!(
            bound["bindings"][name],
            next.inspect(&format!("{name}::*")).unwrap()["origin"]
        );
        let revised = restore(
            next.edit(&json!([{"revise":"store::Row.fee","body":"{ 20 }"}]))
                .unwrap(),
        );
        assert_eq!(read(&revised), 20);
        assert_eq!(
            bound["origin"],
            revised.inspect("reader::*").unwrap()["origin"]
        );
    }
    assert_eq!(read(&active), 9);
}

#[test]
fn explicit_extension_uses_are_bound_before_folding_and_wildcards_stay_open() {
    let base = compile();
    for body in [
        "var item:Row=Row{count:0,fee:1}",
        "fn change(x:inout Row){ x.fee=12 }",
        "fn copy(n:i32)->Row { Row{count:n,fee:1} }",
        "fn price(n:i32=fresh().fee)->i32 { n }",
        "fn value(n:i32)->Kind { Kind.Extra(n) }",
        "var item:Kind=Kind.Extra(1)",
        "fn cost(k:Kind)->i32 { if let Kind.Extra(n) = k { n } else { 0 } }",
        "fn cost(k:Kind)->i32 { match k { Kind.Extra(n)=>n, _=>0 } }",
        "fn cost(w:Wrapper)->i32 { match w { Wrapper.Some(Kind.Extra(n))=>n, _=>0 } }",
        "patch fee on store.fresh { map(row){ Row{count:row.fee} } }",
    ] {
        let reader = format!("module user : sim\nuse store.*\n{body}");
        let active = restore(
            base.edit(&json!([{"add":reader}]))
                .unwrap_or_else(|e| panic!("{body}: {e}")),
        );
        assert_eq!(
            active.inspect("user::*").unwrap()["bindings"]["feature"],
            active.inspect("feature::*").unwrap()["origin"],
            "{body}"
        );
        for name in ["feature", "alternate"] {
            assert!(active.edit(&replacement(name)).is_err(), "{body}");
        }
    }
    let unbound=restore(base.edit(&json!([{"add":"module user : sim\nuse store.*\nvar item:Row=Row{count:0}\nfn cost(k:Kind)->i32 { match k { Kind.Base=>1, _=>0 } }"}])).unwrap());
    assert!(unbound.inspect("user::*").unwrap()["bindings"]["feature"].is_null());
    let moved = restore(unbound.edit(&replacement("alternate")).unwrap());
    assert_eq!(
        unbound.inspect("user::*").unwrap()["origin"],
        moved.inspect("user::*").unwrap()["origin"]
    );
}
