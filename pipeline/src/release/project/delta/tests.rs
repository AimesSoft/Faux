use super::*;

fn source(path: &str, text: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        path: path.into(),
        text: text.into(),
        is_mod,
    }
}

fn service() -> Vec<SourceFile> {
    vec![
        source(
            "service.fox",
            include_str!("../../../../../examples/evolving/service.fox"),
            false,
        ),
        source(
            "rule.fox",
            include_str!("../../../../../examples/evolving/rule.fox"),
            true,
        ),
        source(
            "correction.fox",
            include_str!("../../../../../examples/evolving/correction.fox"),
            true,
        ),
    ]
}

fn submit(
    base: &Release,
    before: &[SourceFile],
    after: &[SourceFile],
    extra: Value,
) -> Result<Release, String> {
    derive(base, before, after, &Default::default(), &extra, "initial")
}

fn invoke(release: &Release, message: &str) -> Value {
    release
        .instantiate()
        .unwrap()
        .invoke("service::receive", &[json!(message)])
        .unwrap()
}

#[test]
fn moves_and_comments_keep_bindings_and_a_body_edit_keeps_the_declaration() {
    let files = service();
    let initial = Release::compile(&files).unwrap();
    let mut moved = files.clone();
    moved[1].path = "extensions/cost.fox".into();
    moved[1].text = format!("// 计费\r\n{}", files[1].text.replace('\n', "\r\n"));
    let same = submit(&initial, &files, &moved, json!([])).unwrap();
    assert_eq!(same.version(), initial.version());
    let moves = BTreeMap::from([(files[1].path.clone(), moved[1].path.clone())]);
    moved[1].text = moved[1].text.replace("* 2", "* 4");
    let revised = derive(&initial, &files, &moved, &moves, &json!([]), "initial").unwrap();
    assert_ne!(revised.version(), initial.version());
    assert_eq!(invoke(&initial, "two"), 5);
    assert_eq!(invoke(&revised, "two"), 7);
    for name in ["rule::weight", "rule::double", "correction::premium"] {
        assert_eq!(
            initial.definition_origin(name),
            revised.definition_origin(name)
        );
    }
    let wrong = BTreeMap::from([(files[0].path.clone(), moved[1].path.clone())]);
    assert!(derive(&initial, &files, &moved, &wrong, &json!([]), "initial").is_err());
    moved.push(source("third.fox", &files[1].text, true));
    assert!(submit(&initial, &files, &moved, json!([])).is_err());
}

#[test]
fn split_reports_both_checked_choices_and_persists_an_explicit_choice() {
    let files = service();
    let initial = Release::compile(&files).unwrap();
    let mut split = files.clone();
    split[1].text = files[1].text.replace(
        "{ weight(1) } else",
        r#"{ #two weight(1) } else if message == "four" { #four weight(2) } else"#,
    );
    let error = submit(&initial, &files, &split, json!([])).err().unwrap();
    let report: Value = serde_json::from_str(&error).unwrap();
    let choices = report["selectors"][0]["candidates"].as_array().unwrap();
    let keys = choices
        .iter()
        .filter(|op| op["valid"] == true)
        .map(|op| op["key"].as_str().unwrap())
        .collect::<BTreeSet<_>>();
    assert_eq!(keys, BTreeSet::from(["two", "four"]));
    for (key, two, four) in [("two", 5, 4), ("four", 2, 7)] {
        let chosen = submit(
            &initial,
            &files,
            &split,
            json!([
                {"retarget":"correction::premium","target":"rule::double","key":key}
            ]),
        )
        .unwrap();
        let next = Release::decode(&chosen.encode().unwrap()).unwrap();
        assert_eq!(invoke(&next, "two"), two);
        assert_eq!(invoke(&next, "four"), four);
        assert_eq!(
            next.inspect("correction::premium").unwrap()["editableTarget"]["key"],
            key
        );
    }
}

#[test]
fn explicitly_deleting_and_reintroducing_an_identical_module_requires_rebinding() {
    let files = service();
    let initial = Release::compile(&files).unwrap();
    let conflict = submit(&initial, &files, &files, json!([{"remove":"rule"}]))
        .err()
        .unwrap();
    let report: Value = serde_json::from_str(&conflict).unwrap();
    let key = initial.inspect("correction::premium").unwrap()["editableTarget"]["key"].clone();
    let next = submit(
        &initial,
        &files,
        &files,
        json!([
            {"remove":"rule"},{"retarget":"correction::premium","target":"rule::double","key":key}
        ]),
    )
    .unwrap();
    let checked = &report["selectors"][0]["candidates"][0];
    assert_eq!(checked["valid"], true);
    assert_eq!(checked["version"], next.version());
    assert!(checked.get("change").is_none());
    assert_eq!(next.modules()[1].pkg, "rule");
    assert_eq!(invoke(&next, "two"), 5);
    assert_ne!(
        next.definition_origin("rule::weight"),
        initial.definition_origin("rule::weight")
    );
    assert_eq!(
        next.definition_origin("correction::premium"),
        initial.definition_origin("correction::premium")
    );
    let deleted = submit(&initial, &files, &files[..1], json!([])).unwrap();
    let fresh = submit(&deleted, &files[..1], &files, json!([])).unwrap();
    assert_ne!(
        fresh.definition_origin("rule::weight"),
        initial.definition_origin("rule::weight")
    );
}

#[test]
fn batch_rename_and_reordering_use_the_full_manifest() {
    let files = [
        source(
            "meters.fox",
            "module meters : sim\nfn rate()->i32 { 3 }",
            false,
        ),
        source(
            "reader.fox",
            "module reader : sim\nuse meters.*\nfn bill()->i32 { rate() }",
            false,
        ),
    ];
    let initial = Release::compile(&files).unwrap();
    let mut renamed = files.clone();
    renamed[0].text = files[0].text.replace("rate", "amount");
    assert!(submit(&initial, &files, &renamed, json!([])).is_err());
    renamed[1].text = files[1].text.replace("rate", "amount");
    let next = submit(&initial, &files, &renamed, json!([])).unwrap();
    assert_eq!(
        next.definition_origin("reader::bill"),
        initial.definition_origin("reader::bill")
    );
    // 仅在两个版本的真实文件均证明被引名称已改变时才能得到此结果。
    // 通用结构化编辑的撤回规则不因此放宽。
    assert!(
        initial
            .edit(&json!([
                {"remove":"meters"},{"add":renamed[0].text},
                {"revise":"reader::bill","body":"{ amount() }"}
            ]))
            .is_err()
    );
    assert_eq!(
        next.instantiate()
            .unwrap()
            .invoke("reader::bill", &[])
            .unwrap(),
        3
    );
    let mut swapped = renamed.clone();
    swapped.swap(0, 1);
    let reordered = submit(&next, &renamed, &swapped, json!([])).unwrap();
    assert_eq!(reordered.hosts(), 2);
    assert_eq!(reordered.modules()[0].pkg, "reader");
    let smaller = submit(&reordered, &swapped, &swapped[1..], json!([])).unwrap();
    assert_eq!(smaller.hosts(), 1);
    assert_eq!(smaller.modules()[0].pkg, "meters");
    let restored = submit(&smaller, &swapped[1..], &swapped, json!([])).unwrap();
    assert_eq!(restored.hosts(), 2);
    assert_ne!(
        restored.definition_origin("reader::bill"),
        reordered.definition_origin("reader::bill")
    );
}

#[test]
fn a_new_name_cannot_carry_other_uses_of_a_reintroduced_module() {
    let files = [
        source(
            "meters.fox",
            "module meters : sim\nfn rate()->i32 { 3 }\nfn due()->i32 { 4 }",
            false,
        ),
        source(
            "reader.fox",
            "module reader : sim\nuse meters.*\nfn bill()->i32 { rate() + due() }",
            false,
        ),
    ];
    let initial = Release::compile(&files).unwrap();
    let mut renamed = files.clone();
    for file in &mut renamed {
        file.text = file.text.replace("rate", "amount");
    }
    let reissue = json!([{"remove":"meters"}]);
    assert!(submit(&initial, &files, &renamed, reissue.clone()).is_err());
    // 没有重新引入整个模块时，只有 rate 被换成了另一个声明，due 仍是原来那个。
    let next = submit(&initial, &files, &renamed, json!([])).unwrap();
    for name in ["meters::due", "reader::bill"] {
        assert_eq!(next.definition_origin(name), initial.definition_origin(name));
    }
    assert!(next.definition_origin("meters::rate").is_none());
    assert_ne!(
        next.definition_origin("meters::amount"),
        initial.definition_origin("meters::rate")
    );
    let mut live = next.instantiate().unwrap();
    assert_eq!(live.invoke("reader::bill", &[]).unwrap(), 7);
    // 源文件未删除同名目标，只是修改读者函数体时，仍需明确重交引用方。
    renamed[0].text = files[0].text.replace("{ 4 }", "{ 6 }");
    renamed[1].text = files[1].text.replace(" + due()", " + 1");
    assert!(submit(&initial, &files, &renamed, reissue).is_err());
}
