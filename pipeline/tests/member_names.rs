use faux::SourceFile;
use faux_pipeline::{evolution::Migration, release::Release};
use serde_json::{Value, json};

const START: &str = "module cart : sim
struct Row { n:i32=1 }
fn Row.n(self:Row)->i32 { self.n+10 }
fn sample()->i32 { let row=Row{}; 100*row.n+row.n() }";
const METHOD: &str = "cart::Row.n";
const FIELD: &str = "cart::Row.#member.n";

fn module(text: &str) -> SourceFile {
    SourceFile {
        path: "gone.fox".into(),
        text: text.into(),
        is_mod: false,
    }
}

fn reopen(next: Release) -> Release {
    let encoded = next.encode().unwrap();
    drop(next);
    let restored = Release::decode(&encoded).unwrap();
    assert_eq!(restored.encode().unwrap(), encoded);
    restored
}

fn sample(r: &Release) -> Value {
    r.instantiate()
        .unwrap()
        .invoke("cart::sample", &[])
        .unwrap()
}

#[test]
fn methods_and_fields_have_different_editable_keys() {
    let source = module(START);
    let mut runner = faux::run::Session::new(
        faux::build(std::slice::from_ref(&source)).unwrap().code,
        &[],
    )
    .unwrap();
    assert_eq!(
        runner.call("cart.sample", vec![]).unwrap(),
        faux::code::Value::Int(111)
    );
    let release = reopen(Release::compile(&[source]).unwrap());
    assert_eq!(sample(&release), 111);
    assert_eq!(
        release.inspect("cart::Row").unwrap()["members"],
        json!([FIELD])
    );
    let method = release.inspect(METHOD).unwrap();
    let field = release.inspect(FIELD).unwrap();
    assert_eq!(method["uses"].as_array().unwrap().len(), 1);
    assert_eq!(method["uses"][0]["owner"], "cart::sample");
    assert_eq!(field["uses"].as_array().unwrap().len(), 2);
    assert_eq!(field["defaultUses"][0]["owner"], "cart::sample");
    assert_eq!(field["sites"][0]["op"]["lit"]["v"], 1);
    assert!(
        method["sites"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["op"]["lit"]["v"] != 1)
    );
    assert!(
        method["sites"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["references"] == json!([FIELD]))
    );
    assert_ne!(method["origin"], field["origin"]);
    let revised = reopen(
        release
            .edit(&json!([{"revise":METHOD,"body":"{ 20 }"}]))
            .unwrap(),
    );
    assert_eq!(sample(&revised), 120);
    let changed = release.changed_revisions(&revised).unwrap();
    assert_eq!(changed[METHOD]["before"]["revision"], method["revision"]);
    assert!(!changed.contains_key(FIELD));
    let both = reopen(
        revised
            .edit(&json!([
                {"revise":FIELD,"body":"{ 4 }"},{"revise":METHOD,"body":"{ self.n+1 }"}
            ]))
            .unwrap(),
    );
    assert_eq!(sample(&both), 405);
    let changed = revised.changed_revisions(&both).unwrap();
    for key in [FIELD, METHOD] {
        let info = both.inspect(key).unwrap();
        assert_eq!(changed[key]["after"]["revision"], info["revision"]);
        assert_eq!(info["origin"], release.inspect(key).unwrap()["origin"]);
        assert_eq!(
            info["introducedBody"],
            release.inspect(key).unwrap()["editableBody"]
        );
    }
}

#[test]
fn folded_default_method_and_live_state_keep_separate_sites() {
    for spelling in ["fn Row.n", "private fn Row.n"] {
        let host = format!(
            "{}\nvar saved:Row=Row{{}}\nfn write(){{ saved.n+=5 }}",
            START.replace("fn Row.n", spelling)
        );
        let base = Release::compile(&[module(&host)]).unwrap();
        let observed = base.observe("cart::write", &[]).unwrap();
        let info = base.inspect_observed(FIELD, &observed).unwrap();
        assert_eq!(info["writers"]["possible"][0]["owner"], "cart::write");
        assert_eq!(
            info["writers"]["observed"]["writes"][0]["fields"],
            json!([FIELD])
        );
        assert!(base.inspect_observed(METHOD, &observed).is_err());
        let mut legacy = json!(observed);
        legacy["writes"][0]["fields"] = json!([METHOD]);
        let earlier = base
            .inspect_observed(FIELD, &serde_json::from_value(legacy).unwrap())
            .unwrap();
        assert_eq!(
            earlier["writers"]["observed"]["writes"][0]["owner"],
            "cart::write"
        );
        let edited=reopen(base.edit(&json!([
            {"patch":"growth::field","target":FIELD,"key":info["sites"][0]["key"],"op":"add","value":2},
            {"patch":"bump::method","target":METHOD,"op":"add","value":3}
        ])).unwrap());
        assert_eq!(sample(&edited), 316);
        for (patch, target) in [("growth::field", FIELD), ("bump::method", METHOD)] {
            assert_eq!(
                edited.inspect(patch).unwrap()["editableTarget"]["owner"],
                target
            );
        }
        let moved = reopen(
            edited
                .edit(&json!([
                    {"retarget":"bump::method","target":FIELD,"key":"$entry"}
                ]))
                .unwrap(),
        );
        assert_eq!(sample(&moved), 616);
        let unpatched = reopen(edited.remove(&["growth", "bump"]).unwrap());
        assert_eq!(base.encode().unwrap(), unpatched.encode().unwrap());
    }
}

#[test]
fn extension_origins_are_distinct_from_the_host_methods() {
    let host = "module cart : sim
struct Row { other:i32=0 }
fn Row.n(self:Row)->i32 { self.other+1 }
var saved:Row=Row{}
enum Kind { Base, Value(i32) }
fn Kind.Extra(self:Kind)->i32 { 3 }
fn view(k:Kind)->i32 { match k { Kind.Base=>0, Kind.Value(n)=>n } }";
    let feature = "module feature : sim
use cart.*
extend Row { n:i32=4 }
extend Kind { Extra(n:i32) else Kind.Value(n) }";
    let usage = "module usage : sim
use cart.*
fn sample()->i32 { let k=Kind.Extra(5); 1000*saved.n+100*saved.n()+10*view(k)+k.Extra() }
fn test(k:Kind)->i32 {match k {Kind.Extra(n)=>n, _=>0}}";
    let host = Release::compile(&[module(host)]).unwrap();
    let base = reopen(host.edit(&json!([{"add":feature},{"add":usage}])).unwrap());
    let run = |r: &Release| {
        r.instantiate()
            .unwrap()
            .invoke("usage::sample", &[])
            .unwrap()
    };
    assert_eq!(run(&base), 4153);
    let variant = "cart::Kind.#member.Extra";
    let method = "cart::Kind.Extra";
    for (field, routine) in [(FIELD, METHOD), (variant, method)] {
        assert_eq!(base.inspect(field).unwrap()["origin"]["module"], "feature");
        assert_eq!(base.inspect(routine).unwrap()["origin"]["module"], "cart");
        assert_eq!(
            host.inspect(routine).unwrap()["origin"],
            base.inspect(routine).unwrap()["origin"]
        );
    }
    assert!(
        base.inspect(variant).unwrap()["uses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["owner"] == "usage::test")
    );
    let revised = reopen(
        base.edit(&json!([
            {"revise":variant,"body":"{ Kind.Value(n+2) }"},
            {"revise":FIELD,"body":"{ 7 }"},
            {"patch":"change::record","target":METHOD,"op":"add","value":1},
            {"patch":"change::enum","target":method,"op":"add","value":2}
        ]))
        .unwrap(),
    );
    assert_eq!(run(&revised), 7275);
    let fallback = revised.inspect(variant).unwrap();
    let literal = fallback["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|site| site["op"]["lit"]["v"] == 2)
        .unwrap();
    let selected = reopen(
        revised
            .edit(&json!([{
                "patch":"tip::increase","target":variant,"key":literal["key"],"op":"add","value":6
            }]))
            .unwrap(),
    );
    assert_eq!(run(&selected), 7335);
    assert_eq!(
        selected.inspect("tip::increase").unwrap()["editableTarget"]["owner"],
        variant
    );
    assert_eq!(
        selected.remove(&["tip"]).unwrap().encode().unwrap(),
        revised.encode().unwrap()
    );
    Migration::default()
        .validate_origins(&base, &revised)
        .unwrap();
    let replaced=reopen(base.edit(&json!([
        {"remove":"usage"},{"remove":"feature"},{"add":feature.replace("n:i32=4","n:i32=7")},{"add":usage}
    ])).unwrap());
    assert!(
        Migration::default()
            .validate_origins(&base, &replaced)
            .is_err()
    );
}

#[test]
fn method_selection_supports_additions_and_later_extension_members() {
    let empty = Release::compile(&[module("module base : sim\nfn read()->i32 { 1 }")]).unwrap();
    let host = "module cart : sim
enum Kind { One, Two }
fn Kind.One(self:Kind)->i32 { 2 }
fn sample()->i32 { let k=Kind.One; k.One() }";
    let patched = reopen(
        empty
            .edit(&json!([
                {"patch":"first::add","target":"cart::Kind.One","op":"add","value":4},
                {"add":host}
            ]))
            .unwrap(),
    );
    assert_eq!(sample(&patched), 6);

    let host=Release::compile(&[module("module cart : sim\nenum Kind { Base }\nfn Kind.Extra(self:Kind)->i32 { 4 }\nfn sample()->i32 { let k=Kind.Base; k.Extra() }")]).unwrap();
    let patched = reopen(
        host.edit(&json!([
            {"patch":"improve::extra","target":"cart::Kind.Extra","op":"add","value":1}
        ]))
        .unwrap(),
    );
    assert_eq!(sample(&patched), 5);
    let extended = reopen(
        patched
            .edit(&json!([
                {"add":"module feature : sim\nuse cart.*\nextend Kind { Extra else Kind.Base }"}
            ]))
            .unwrap(),
    );
    assert_eq!(sample(&extended), 5);
    assert_eq!(
        extended.inspect("improve::extra").unwrap()["editableTarget"]["owner"],
        "cart::Kind.Extra"
    );
    assert_eq!(
        extended.remove(&["feature"]).unwrap().encode().unwrap(),
        patched.encode().unwrap()
    );
}

#[test]
fn externally_defined_methods_and_field_defaults_keep_their_declaring_packages() {
    let host = Release::compile(&[module("module cart : sim\nstruct Row { n:i32=2 }")]).unwrap();
    let user = "module user : sim\nuse cart.*\nfn Row.n(self:Row)->i32 { self.n * 2 }\nfn sample()->i32 { let row=Row{}; 100*row.n+row.n() }";
    let active = reopen(host.edit(&json!([{"add":user}])).unwrap());
    let run = |r: &Release| {
        r.instantiate()
            .unwrap()
            .invoke("user::sample", &[])
            .unwrap()
    };
    assert_eq!(run(&active), 204);
    let patched = reopen(
        active
            .edit(&json!([
                {"patch":"grow::first","target":"cart::Row.n","op":"add","value":1},
                {"patch":"grow::second","target":"user::Row.n","op":"add","value":2}
            ]))
            .unwrap(),
    );
    assert_eq!(run(&patched), 308);
}

#[test]
fn prior_field_closure_origins_can_be_reopened_and_revised() {
    let text = format!(
        "{}\nfn apply(f:fn(i32)->i32)->i32 {{ f(1) }}",
        START.replace("i32=1", "i32=apply(fn(x:i32){ x+1 })")
    );
    let host = Release::compile(&[module(&text)]).unwrap();
    let id = host.inspect(FIELD).unwrap()["anonymous"][0].clone();
    let next = host.edit(&json!([{"revise":id,"body":"{ x+2 }"}])).unwrap();
    let mut legacy: Value = serde_json::from_str(&next.encode().unwrap()).unwrap();
    let owner = &mut legacy["introductions"]["cart"]["closures"][0]["owner"]["name"];
    assert_eq!(*owner, "Row.#member.n");
    *owner = json!("Row.n");
    let old = reopen(Release::decode(&legacy.to_string()).unwrap());
    assert_eq!(sample(&old), 313);
    assert_eq!(
        old.inspect(id.as_str().unwrap()).unwrap()["origin"]["owner"],
        FIELD
    );
    let changed = reopen(old.edit(&json!([{"revise":id,"body":"{ x+4 }"}])).unwrap());
    assert_eq!(sample(&changed), 515);
    legacy["introductions"]["cart"]["closures"][0]["owner"]["name"] = json!("Row.other");
    assert!(Release::decode(&legacy.to_string()).is_err());
}

#[test]
fn text_and_structural_patches_bind_the_same_two_addresses() {
    let host = Release::compile(&[module(START)]).unwrap();
    let answer = host
        .edit(&json!([{"add":"module delta : sim
patch field on cart.Row.#member.n { map(n) { n + 2 } }
patch method on cart.#method.Row.n { map(n) { n + 3 } }"}]))
        .unwrap();
    let answer = reopen(answer);
    assert_eq!(sample(&answer), 316);
    let swapped = reopen(
        answer
            .edit(&json!([
                {"retarget":"delta::field","target":METHOD,"key":"$entry"},
                {"retarget":"delta::method","target":FIELD,"key":"$entry"}
            ]))
            .unwrap(),
    );
    assert_eq!(sample(&swapped), 416);
    for (patch, before, after) in [
        ("delta::field", FIELD, METHOD),
        ("delta::method", METHOD, FIELD),
    ] {
        let info = swapped.inspect(patch).unwrap();
        assert_eq!(info["introducedTarget"]["owner"], before);
        assert_eq!(info["editableTarget"]["owner"], after);
    }
}
