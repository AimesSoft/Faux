use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::{Value, json};
fn files(text: &str) -> Vec<SourceFile> {
    vec![SourceFile {
        path: "absent/base.fox".into(),
        text: text.into(),
        is_mod: false,
    }]
}
fn opened(release: Release) -> Release {
    Release::decode(&release.encode().unwrap()).unwrap()
}
fn value(release: &Release, input: i32) -> i32 {
    release
        .instantiate()
        .unwrap()
        .invoke("quote::read", &[json!(input)])
        .unwrap()
        .as_i64()
        .unwrap()
        .try_into()
        .unwrap()
}
fn root(release: &Release, owner: &str) -> String {
    release.inspect(owner).unwrap()["definition"]["body"]["root"]
        .as_str()
        .unwrap()
        .into()
}
fn statement(release: &Release, line: u64) -> String {
    let doc = release.inspect("quote::read").unwrap();
    doc["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|site| !site["op"]["mark"].is_null() && site["site"]["line"] == line)
        .unwrap()["key"]
        .as_str()
        .unwrap()
        .into()
}
fn patch(target: &str, key: &str, op: &str, value: i32) -> Value {
    json!({"patch":"sale::adjust","target":target,"key":key,"op":op,"value":value})
}
#[test]
fn the_body_key_can_be_edited_and_explicitly_rebound_in_the_new_definition() {
    let host = Release::compile(&files(
        "module quote : sim
fn read(n:i32)->i32 { if n<0 { return 7 }; n+1 }",
    ))
    .unwrap();
    let key = root(&host, "quote::read");
    let edited = opened(
        host.edit(&json!([patch("quote::read", &key, "scale", 3)]))
            .unwrap(),
    );
    assert_eq!(value(&edited, 1), 6);
    assert_eq!(value(&edited, -1), 7);
    let mut revise = json!([{"revise":"quote::read","body":"{ n+3 }"}]);
    let conflict = edited.preview_with_conflicts(&revise).err().unwrap();
    let candidates = conflict["selectors"][0]["candidates"].as_array().unwrap();
    let selected = candidates
        .iter()
        .find(|item| item["valid"] == true && item["node"]["op"] == "block")
        .unwrap();
    revise[0]["targets"] = selected["targets"].clone();
    let current = opened(edited.edit(&revise).unwrap());
    assert_ne!(root(&current, "quote::read"), key);
    assert_eq!(value(&current, 1), 12);
    assert_eq!(value(&opened(current.remove(&["sale"]).unwrap()), 1), 4);
}

#[test]
fn a_nested_clause_block_is_separate_from_the_entry_in_a_republished_program() {
    let file = files(
        "module quote : sim
fn read(n:i32)->i32 { n+1 }",
    );
    let base = Release::compile(&file).unwrap();
    let first=opened(base.edit(&json!([{"add":"module tax : sim\npatch charge on quote.read { around(n){ if n<0 { return 7 }; next(n)+1 } }"}])).unwrap());
    let key = root(&first, "tax::charge");
    let child=opened(first.edit(&json!([patch("tax::charge",&key,"scale",2),{"patch":"total::add","target":"tax::charge","op":"add","value":3}])).unwrap());
    assert_eq!(value(&child, 1), 9);
    assert_eq!(value(&child, -1), 10);
}

#[test]
fn a_statement_key_can_skip_an_assignment_but_cannot_change_a_binding_or_an_internal_operator() {
    let base = Release::compile(&files(
        "module quote : sim
fn read(n:i32)->i32 {
    var x=n
    x+=3
    x
}",
    ))
    .unwrap();
    let key = statement(&base, 4);
    let edited = opened(
        base.edit(&json!([patch("quote::read", &key, "replace", 0)]))
            .unwrap(),
    );
    assert_eq!(value(&edited, 1), 1);
    let internal = key.strip_suffix("$stmt").unwrap();
    assert!(
        base.edit(&json!([patch("quote::read", internal, "replace", 0)]))
            .is_err()
    );
    let doc = base.inspect("quote::read").unwrap();
    let binding = doc["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| !s["op"]["bind"].is_null())
        .unwrap()["key"]
        .as_str()
        .unwrap();
    assert!(
        base.edit(&json!([patch("quote::read", binding, "replace", 0)]))
            .is_err()
    );
    let mut revise = json!([{"revise":"quote::read","body":"{ var x=n; x+=5; 2*x }"}]);
    let conflict = edited.preview_with_conflicts(&revise).err().unwrap();
    let candidates = conflict["selectors"][0]["candidates"].as_array().unwrap();
    let selected = candidates
        .iter()
        .find(|item| item["valid"] == true && !item["node"]["op"]["mark"].is_null())
        .unwrap();
    revise[0]["targets"] = selected["targets"].clone();
    let current = opened(edited.edit(&revise).unwrap());
    assert_eq!(value(&current, 3), 6);
}

#[test]
fn a_return_can_be_skipped_only_if_normal_flow_still_has_a_valid_result() {
    for (tail, valid) in [("; n+2", true), ("", false)] {
        let input = files(&format!(
            "module quote : sim\nfn read(n:i32)->i32 {{\n    return 7{tail}\n}}"
        ));
        let base = Release::compile(&input).unwrap();
        let key = statement(&base, 3);
        let edit = base.edit(&json!([patch("quote::read", &key, "replace", 0)]));
        if valid {
            assert_eq!(value(&opened(edit.unwrap()), 3), 5);
        } else {
            assert!(edit.is_err());
        }
    }
}

#[test]
fn author_labels_take_priority_over_generated_keys() {
    let host = Release::compile(&files(
        "module quote : sim
fn read(n:i32)->i32 {
    var x=n
    #b77: x+=3
    #e78: x+=4
    #b79 x
}",
    ))
    .unwrap();
    for (key, expected) in [("b77", 5), ("e78", 4), ("b79", 0)] {
        let edited = opened(
            host.edit(&json!([patch("quote::read", key, "replace", 0)]))
                .unwrap(),
        );
        assert_eq!(value(&edited, 1), expected);
    }
}

fn layered(texts: &[&str]) -> Vec<SourceFile> {
    texts
        .iter()
        .enumerate()
        .map(|(i, text)| SourceFile {
            path: format!("absent/{i}.fox"),
            text: text.to_string(),
            is_mod: i > 0,
        })
        .collect()
}

#[test]
fn replacing_a_return_rechecks_the_enclosing_clause_after_weaving() {
    let host = "module quote : sim\nfn read(n:i32)->i32{n+1}";
    let child = "module sale : sim\npatch omit on tax.adjust at #exit { replace {} }";
    for (tail, valid) in [("", false), ("; next(n+1)", true)] {
        let layer = format!(
            "module tax : sim\npatch adjust on quote.read {{ around(n){{ #exit: return 7{tail} }} }}"
        );
        let input = layered(&[host, &layer, child]);
        let source = faux::build(&input);
        let image = Release::compile(&input);
        if valid {
            let mut original = faux::run::Session::new(source.unwrap().code, &[]).unwrap();
            assert_eq!(
                original
                    .call("quote::read", vec![faux::code::Value::Int(1)])
                    .unwrap(),
                faux::code::Value::Int(3)
            );
            assert_eq!(value(&opened(image.unwrap()), 1), 3);
        } else {
            assert!(source.is_err());
            assert!(image.is_err());
        }
    }
}

#[test]
fn a_replacement_cannot_enter_the_downstream_statement() {
    let input = layered(&[
        "module quote : sim\nfn read(n:i32)->i32 { var x=n; #update: x+=1; x }",
        "module sale : sim\npatch edit on quote.read at #update { replace { next() } }",
    ]);
    assert!(faux::build(&input).is_err());
    assert!(Release::compile(&input).is_err());
}
