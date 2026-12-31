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
        path: "gone.fox".into(),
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

#[test]
fn closures_introduced_by_revision_include_the_explicit_member_provider() {
    let base = compile()
        .edit(&json!([{"add":"module client : sim\nuse store.*\nfn cost(n:i32)->i32 {n}"}]))
        .unwrap();
    let alt = base
        .edit(&json!([{"remove":"feature"},{"add":FEATURE.replace("=9","=99")}]))
        .unwrap();
    let revise = |program: &Release| {
        program.edit(&json!([{"revise":"client::cost","body":"{ let f=fn(x:i32) { fresh().fee+x }; f(n) }"}])).unwrap()
    };
    let a = revise(&base);
    let b = revise(&alt);
    let body = a.inspect("client::cost").unwrap();
    let id = body["anonymous"][0].as_str().unwrap();
    assert_eq!(
        a.instantiate()
            .unwrap()
            .invoke("client::cost", &[json!(1)])
            .unwrap(),
        10
    );
    assert_eq!(
        b.instantiate()
            .unwrap()
            .invoke("client::cost", &[json!(1)])
            .unwrap(),
        100
    );
    assert_eq!(
        a.inspect("client::cost").unwrap()["origin"],
        b.inspect("client::cost").unwrap()["origin"]
    );
    let revised = restore(
        a.edit(&json!([{"revise":id,"body":"{ x+20 }"},{"remove":"feature"}]))
            .unwrap(),
    );
    assert_eq!(
        a.inspect(id).unwrap()["origin"],
        revised.inspect(id).unwrap()["origin"]
    );
    assert_eq!(
        revised
            .instantiate()
            .unwrap()
            .invoke("client::cost", &[json!(1)])
            .unwrap(),
        21
    );
    assert_ne!(
        a.inspect(id).unwrap()["origin"],
        b.inspect(id).unwrap()["origin"]
    );
}

#[test]
fn a_closure_records_the_provider_of_a_field_that_shares_its_name_with_a_method() {
    let store = |text: &str| SourceFile {
        path: "store.fox".into(),
        text: text.into(),
        is_mod: false,
    };
    let derive = |base: &Release, files: &[SourceFile]| {
        let next = base
            .with_project_files(files, &Default::default(), &json!([]))
            .unwrap();
        restore(next)
    };
    let feature = |fee: &str| SourceFile {
        path: "feature.fox".into(),
        text: FEATURE.replace("=9", fee),
        is_mod: false,
    };
    let client = SourceFile {
        path: "client.fox".into(),
        text: "module client : sim\nuse store.*\nfn cost(n:i32)->i32 { n }\n".into(),
        is_mod: false,
    };
    let body = "{ let f=fn(r:Row) { r.fee+r.fee() }; f(fresh())+n }";
    let versions = ["=9", "=99"].map(|fee| {
        let files = [store(STORE), feature(fee), client.clone()];
        let first = Release::compile_project(&files).unwrap();
        let added = [
            store(&format!("{STORE}\nfn Row.fee(self:Row)->i32 {{ 0 }}\n")),
            files[1].clone(),
            files[2].clone(),
        ];
        let second = derive(&first, &added);
        restore(
            second
                .edit(&json!([{"revise":"client::cost","body":body}]))
                .unwrap(),
        )
    });
    let origin = |release: &Release| {
        let detail = release.inspect("client::cost").unwrap();
        let id = detail["anonymous"][0].as_str().unwrap();
        release.inspect(id).unwrap()["origin"].clone()
    };
    for (version, expected) in versions.iter().zip([10, 100]) {
        let mut live = version.instantiate().unwrap();
        assert_eq!(live.invoke("client::cost", &[json!(1)]).unwrap(), expected);
    }
    // 方法来源相同，字段由不同的模块内容提供，匿名函数不能当成同一份。
    assert_ne!(origin(&versions[0]), origin(&versions[1]));
}

#[test]
fn nested_pattern_uses_are_bidirectional() {
    let source = "module client : sim
use store.*
fn simple(k:Kind)->i32 { if let Kind.Extra(n)=k {n} else {0} }
fn nested(w:Wrapper)->i32 { match w { Wrapper.Some(Kind.Extra(n))=>n, _=>0 } }
fn grouped(w:Wrapper)->i32 { if let Wrapper.Some(Kind.Extra(n))=w {n} else {0} }";
    let base = restore(compile().edit(&json!([{"add":source}])).unwrap());
    let member = "store::Kind.Extra";
    let refs = base.inspect(member).unwrap()["uses"].clone();
    let next = restore(
        base.edit(&json!([{"revise":member,"body":"{ Kind.Value(n) }"}]))
            .unwrap(),
    );
    let diff = base.revision_locations(&next).unwrap();
    for owner in ["client::simple", "client::nested", "client::grouped"] {
        let detail = base.inspect(owner).unwrap();
        assert!(
            diff.paths(owner)
                .contains(&vec![owner.to_string(), member.to_string()])
        );
        let traces = diff.traces(owner, member);
        assert_eq!(traces.len(), 2);
        for trace in traces {
            assert_eq!(trace["links"][0]["sites"][0]["source"]["pkg"], "client");
        }
        assert!(
            refs.as_array().unwrap().iter().any(|r| r["owner"] == owner),
            "{owner} {detail}"
        );
        assert!(detail["sites"].as_array().unwrap().iter().any(|site| {
            site["references"]
                .as_array()
                .unwrap()
                .contains(&json!(member))
        }));
    }
}

#[test]
fn row_and_advice_patterns_reference_their_own_members() {
    let mut store = STORE.to_owned();
    store.push_str("\nfn evaluate(k:Kind)->i32 { match k { Kind.Base=>0, Kind.Value(n)=>n } }\nregistry Items:Kind\ndefine Items.basic=Kind.Base");
    let apply = "module user : sim
use store.*
patch evaluate_fee on store.evaluate at match Kind {case Kind.Extra(n) { n*2 }}
fn total(all:[Kind])->i32 {
    var sum=0
    for Kind.Extra(n) in all { sum+=n }
    for (_,Kind.Extra(n)) in Items { sum+=n }
    sum
}";
    let base = Release::compile(&[SourceFile {
        path: "store.fox".into(),
        text: store,
        is_mod: false,
    }])
    .unwrap()
    .edit(&json!([{"add":FEATURE},{"add":apply}]))
    .unwrap();
    let base = restore(base);
    let member = "store::Kind.Extra";
    let refs = base.inspect(member).unwrap()["uses"].clone();
    assert_eq!(
        refs.as_array()
            .unwrap()
            .iter()
            .filter(|s| s["owner"] == "user::total")
            .count(),
        2
    );
    assert!(
        refs.as_array()
            .unwrap()
            .iter()
            .any(|s| s["owner"] == "user::evaluate_fee")
    );
    assert_eq!(
        base.inspect("user::total").unwrap()["sites"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["references"].as_array().unwrap().contains(&json!(member)))
            .count(),
        2
    );
    assert_eq!(
        base.inspect("user::evaluate_fee").unwrap()["patternReferences"],
        json!([member])
    );
}
