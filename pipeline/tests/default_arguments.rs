//! 省略实参在声明环境中计算，语义位置仍属于声明，已给实参的调用不重复计算。
use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::{Value, json};

const BASE: &str = "module price : sim
var calls:i32 = 0
fn bump(x:i32)->i32 { calls+=1; x + 1 }
fn bill(a:i32, b:i32 = #extra bump(a), c:i32 = b + 1)->i32 { a + b + c }
fn implicit(n:i32)->i32 { calls=0; let amount=bill(n); amount*10+calls }
fn explicit(n:i32)->i32 { calls=0; let amount=bill(n,4,5); amount*10+calls }";
fn base() -> Release {
    Release::compile(&[SourceFile {
        path: "absent.fox".into(),
        text: BASE.into(),
        is_mod: false,
    }])
    .unwrap()
}
fn call(program: &Release, name: &str) -> Value {
    program
        .instantiate()
        .unwrap()
        .invoke(&format!("price::{name}"), &[json!(2)])
        .unwrap()
}
fn restored(program: Release) -> Release {
    Release::decode(&program.encode().unwrap()).unwrap()
}
#[test]
fn both_a_clause_and_a_structured_patch_can_select_a_parameter_default() {
    let base = base();
    assert_eq!(call(&base, "implicit"), 91);
    assert_eq!(call(&base, "explicit"), 110);
    let info = base.inspect("price::bill").unwrap();
    let callsite = info["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|site| site["key"] == "extra")
        .unwrap();
    assert_eq!(callsite["references"], json!(["price::bump"]));
    assert_eq!(callsite["defaultParameter"], "b");
    for parameter in ["b", "c"] {
        let uses = info["defaultArguments"][parameter]["uses"]
            .as_array()
            .unwrap();
        assert_eq!(uses.len(), 1);
        assert_eq!(uses[0]["owner"], "price::implicit");
    }
    for edit in [
        json!({"add":"module tip : sim\npatch raise on price.bill at #extra { around(x) { next(x)+host.a } }"}),
        json!({"add":"module tip : sim\npatch raise on price.bill at call bump { around(x) { next(x)+host.a } }"}),
        json!({"patch":"tip::raise","target":"price::bill","key":callsite["key"],"op":"add","value":2}),
    ] {
        let tip = restored(base.edit(&json!([edit])).unwrap());
        assert_eq!(call(&tip, "implicit"), 131);
        assert_eq!(call(&tip, "explicit"), 110);
        let no_tip = restored(tip.remove(&["tip"]).unwrap());
        assert_eq!(call(&no_tip, "implicit"), 91);
    }
    for bad in ["b", "c"] {
        let patch = format!(
            "module bad : sim\npatch raise on price.bill at #extra {{ around(x) {{ next(x)+host.{bad} }} }}"
        );
        assert!(base.edit(&json!([{"add":patch}])).is_err());
    }
}

#[test]
fn editing_defaults_rechecks_preceding_arguments_and_existing_selectors() {
    let base=base().edit(&json!([{"add":"module tip : sim\npatch raise on price.bill at #extra { around(x) { next(x)+host.a } }"}])).unwrap();
    let initial = base.inspect("price::bill").unwrap();
    let defaults = &initial["defaultArguments"];
    assert_eq!(
        defaults["b"]["root"],
        initial["definition"]["api"]["params"][1]["defaultRoot"]
    );
    assert!(defaults["c"]["editableBody"].is_object());
    assert!(defaults.get("a").is_none());
    assert_eq!(call(&base, "implicit"), 131);
    for invalid in [
        json!({"revise":"price::bill","parameter":"a","body":"{ 1 }"}),
        json!({"revise":"price::bill","parameter":"b","body":"{ #extra bump(c) }"}),
        json!({"revise":"price::bill","parameter":"b","body":"{ #extra bump(b) }"}),
        json!({"revise":"price::bill","parameter":"c","body":"{ true }"}),
        json!({"revise":"price::bill","parameter":"c","body":"{ b*2 }","targets":{"tip::raise":"extra"}}),
    ] {
        assert!(base.edit(&json!([invalid])).is_err(), "{invalid}");
    }
    let mut update = json!([
        {"revise":"price::bill","parameter":"b","body":"{ #adjusted bump(a+1) }"},
        {"revise":"price::bill","parameter":"c","body":"{ b*2 }"}
    ]);
    let report = base.preview_with_conflicts(&update).err().unwrap();
    let suggestion = &report["selectors"][0];
    assert_eq!(suggestion["parameter"], "b", "{report}");
    assert_eq!(suggestion["edit"], 0);
    assert_eq!(suggestion["candidates"][0]["key"], "adjusted");
    assert_eq!(suggestion["candidates"][0]["valid"], true);
    update[0]["targets"] = suggestion["candidates"][0]["targets"].clone();
    let revised = restored(base.edit(&update).unwrap());
    assert_eq!(call(&revised, "implicit"), 201);
    assert_eq!(call(&revised, "explicit"), 110);
    let info = revised.inspect("price::bill").unwrap();
    assert_eq!(info["origin"], initial["origin"]);
    assert_eq!(info["editableBody"], initial["editableBody"]);
    assert_ne!(info["revision"], initial["revision"]);
    let args = &info["defaultArguments"];
    assert_eq!(args["b"]["introducedBody"], defaults["b"]["editableBody"]);
    assert_eq!(args["c"]["introducedBody"], defaults["c"]["editableBody"]);
    let undo = json!([
        {"revise":"price::bill","parameter":"b","body":args["b"]["introducedBody"],"targets":{"tip::raise":"extra"}},
        {"revise":"price::bill","parameter":"c","body":args["c"]["introducedBody"]}
    ]);
    assert_eq!(
        call(&restored(revised.edit(&undo).unwrap()), "implicit"),
        131
    );
}

#[test]
fn same_label_moved_to_a_different_default_needs_explicit_confirmation() {
    let base=base().edit(&json!([{"patch":"tip::raise","target":"price::bill","key":"extra","op":"add","value":2}])).unwrap();
    let mut edits = json!([
        {"revise":"price::bill","parameter":"b","body":"{ a }"},
        {"revise":"price::bill","parameter":"c","body":"{ #extra bump(a) }"}
    ]);
    let error = base.edit(&edits).err().unwrap();
    assert!(error.contains("对应未确认"), "{error}");
    let report = base.preview_with_conflicts(&edits).err().unwrap();
    let other = &report["selectors"][0]["candidates"][0];
    assert_eq!(other["parameter"], "c");
    assert_eq!(other["valid"], true);
    edits[0]["targets"] = other["targets"].clone();
    let moved = restored(base.edit(&edits).unwrap());
    assert_eq!(call(&moved, "implicit"), 91);
}

#[test]
fn a_lambda_in_a_default_argument_remains_editable_across_body_revisions() {
    let base = Release::compile(&[SourceFile {
        path: "closures.fox".into(),
        text: "module price : sim
fn bill(n:i32, f:fn(i32)->i32 = fn(x:i32) { x+n })->i32 { f(4) }
fn implicit(n:i32)->i32 { bill(n) }"
            .into(),
        is_mod: false,
    }])
    .unwrap();
    assert_eq!(call(&base, "implicit"), 6);
    let owner = base.inspect("price::bill").unwrap();
    let id = owner["anonymous"][0].as_str().unwrap();
    let initial = base.inspect(id).unwrap();
    assert!(initial["editableBody"].is_object());
    let replacement = json!({"revise":id,"body":"{ x*n }"});
    let outer = json!({"revise":"price::bill","body":"{ f(5) }"});
    let previous = restored(base.edit(&json!([outer])).unwrap());
    assert_eq!(previous.inspect(id).unwrap()["origin"], initial["origin"]);
    let next = restored(base.edit(&json!([outer, replacement])).unwrap());
    assert_eq!(call(&next, "implicit"), 10);
    assert_eq!(
        next.inspect(id).unwrap()["introducedBody"],
        initial["editableBody"]
    );
    assert_eq!(next.inspect(id).unwrap()["origin"], initial["origin"]);
    let overwrite = json!({"revise":"price::bill","parameter":"f","body":"{ fn(x:i32) { x-n } }"});
    for invalid in [
        json!([overwrite, replacement]),
        json!([replacement, overwrite]),
    ] {
        assert!(base.edit(&invalid).is_err(), "{invalid}");
    }
}
