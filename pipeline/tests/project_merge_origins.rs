//! A draft belongs to its checkout revision. A successful merge must retain the
//! meaning of new references as well as the edits in both descendants.
use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::json;

fn source(name: &str, text: &str) -> SourceFile {
    SourceFile {
        path: format!("{name}.fox"),
        text: format!("module {name} : sim\n{text}\n"),
        is_mod: false,
    }
}

fn edit(base: &Release, files: &[SourceFile]) -> Release {
    base.with_project_files(files, &Default::default(), &json!([]))
        .unwrap()
}

fn fork_files(factor: i32, extra: i32) -> Vec<SourceFile> {
    vec![
        source("rule", &format!("fn weight(x:i32)->i32 {{ x * {factor} }}")),
        source(
            "bill",
            &format!("fn total()->i32 {{ rule.weight(1) + {extra} }}"),
        ),
    ]
}

fn total(version: &Release) -> serde_json::Value {
    version
        .instantiate()
        .unwrap()
        .invoke("bill::total", &[])
        .unwrap()
}

#[test]
fn a_sibling_checkout_is_not_a_common_base() {
    let base = Release::compile_project(&fork_files(2, 3)).unwrap();
    let mine = edit(&base, &fork_files(6, 3));
    let latest = edit(&base, &fork_files(2, 5));
    let draft = mine.project_files().unwrap();
    assert_eq!(total(&mine), 9);
    assert_eq!(total(&latest), 7);
    let merged = latest.merge_project(&base, &draft).unwrap();
    assert_eq!(total(&edit(&latest, &merged)), 11);
    for (left, right) in [(&mine, &latest), (&latest, &mine)] {
        let files = left.project_files().unwrap();
        if let Ok(wrong) = right.merge_project(left, &files) {
            panic!(
                "accepted sibling as base, got {} instead of 11",
                total(&edit(right, &wrong))
            );
        }
        let mut with_new_file = files;
        with_new_file.push(source("other", "fn answer()->i32 { 42 }"));
        assert!(right.merge_project(left, &with_new_file).is_err());
    }
}

#[test]
fn multiple_successors_can_still_merge_from_the_checkout_after_export() {
    let base = Release::compile_project(&fork_files(2, 3)).unwrap();
    let step = edit(&base, &fork_files(2, 4));
    let after = edit(&step, &fork_files(2, 5));
    for current in [
        Release::decode(&after.encode().unwrap()).unwrap(),
        Release::decode_project(&after.encode_project().unwrap()).unwrap(),
    ] {
        let merged = current.merge_project(&base, &fork_files(6, 3)).unwrap();
        assert_eq!(total(&edit(&current, &merged)), 11);
    }
}

#[test]
fn comment_only_siblings_are_not_ancestors_and_history_is_bounded() {
    let root = Release::compile_project(&fork_files(2, 3)).unwrap();
    let mut other = root.project_files().unwrap();
    other[1].text.push_str("// user note\n");
    let mine = edit(&root, &other);
    assert_eq!(mine.version(), root.version());
    let mut tip = root.clone();
    for step in 1..=65 {
        let mut files = root.project_files().unwrap();
        files[0].text.push_str(&format!("// upstream {step}\n"));
        tip = edit(&tip, &files);
        if step == 1 {
            assert!(tip.merge_project(&mine, &other).is_err());
        }
        if step == 64 {
            assert!(tip.merge_project(&root, &other).is_ok());
        }
    }
    assert!(tip.merge_project(&root, &other).is_err());
    let mut value: serde_json::Value =
        serde_json::from_str(&tip.encode_project().unwrap()).unwrap();
    let history = value["project"]["ancestors"].as_array_mut().unwrap();
    assert_eq!(history.len(), 63);
    history.swap(0, 1);
    assert!(Release::decode_project(&value.to_string()).is_err());
}

#[test]
fn adding_an_earlier_wildcard_provider_cannot_steal_a_new_call() {
    let files = vec![
        source("a", "fn other()->i32 { 1 }"),
        source("b", "fn rate()->i32 { 2 }"),
        source("bill", "use a.*\nuse b.*\nfn total()->i32 { 9 }"),
    ];
    let base = Release::compile_project(&files).unwrap();
    let mut upstream = files.clone();
    upstream[0].text.push_str("fn rate()->i32 { 1 }\n");
    let mut draft = files;
    draft[2].text = draft[2].text.replace("{ 9 }", "{ rate() }");
    assert_eq!(total(&edit(&base, &draft)), 2);
    let current = edit(&base, &upstream);
    let error = match current.merge_project(&base, &draft) {
        Ok(merged) => panic!("rebound b::rate, got {}", total(&edit(&current, &merged))),
        Err(error) => error,
    };
    assert!(
        error.contains("a::rate") && error.contains("b::rate"),
        "{error}"
    );
    draft[2].text = draft[2].text.replace("rate()", "b.rate()");
    let merged = current.merge_project(&base, &draft).unwrap();
    assert_eq!(total(&edit(&current, &merged)), 2);
}

#[test]
fn same_size_replacement_cannot_capture_a_call_when_node_numbers_shift() {
    let mut files = vec![
        source("a", "fn other()->i32 { 1 }"),
        source("b", "fn rate()->i32 { 2 }"),
        source(
            "bill",
            "use a.*\nuse b.*\nfn helper()->i32 { 1 }\nfn total()->i32 { 0 }",
        ),
    ];
    let base = Release::compile_project(&files).unwrap();
    let mut draft = files.clone();
    draft[2].text = draft[2].text.replace("{ 0 }", "{ rate() }");
    files[0].text = files[0].text.replace("other()", "rate()");
    files[2].text = files[2].text.replace("{ 1 }", "{ 3 + 4 }");
    for (left, right) in [(&files, &draft), (&draft, &files)] {
        let current = edit(&base, left);
        let err = current
            .merge_project(&base, right)
            .expect_err(&format!("published {}", left[0].text));
        assert!(err.contains("b::rate") && err.contains("a::rate"), "{err}");
    }
    files[0].text = files[0].text.replace("rate()", "different()");
    let current = edit(&base, &files);
    let merged = current.merge_project(&base, &draft).unwrap();
    assert_eq!(total(&edit(&current, &merged)), 2);
}
