//! 同名追加子句的首次引入可能不同，即便当前源码和原模块都相同。
use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::{Value, json};

fn file(path: &str, text: &str) -> SourceFile {
    SourceFile {
        path: path.into(),
        text: text.into(),
        is_mod: path != "base.fox",
    }
}

fn apply(program: &Release, files: &[SourceFile]) -> Release {
    program
        .with_project_files(files, &Default::default(), &json!([]))
        .unwrap()
}

fn origin(program: &Release, name: &str) -> Value {
    program.inspect(name).unwrap()["origin"].clone()
}

fn amount(program: &Release) -> Value {
    program
        .instantiate()
        .unwrap()
        .invoke("base::amount", &[])
        .unwrap()
}

fn original() -> Release {
    Release::compile_project(&[
        file("base.fox", "module base : sim\nfn amount()->i32 { 2 }\n"),
        file(
            "extras/fee.fox",
            concat!(
                "module fee : sim\r\nfn factor()->i32 { 3 }\r\n",
                "patch existing on base.amount { map(v) { v + factor() } }\r\n"
            ),
        ),
    ])
    .unwrap()
}

fn append_on_two_branches(original: &Release) -> (Release, Release) {
    let append = |value| {
        original
            .edit(&json!([{"patch":"fee::raise","target":"base::amount","op":"add","value":value}]))
            .unwrap()
    };
    let first = append(4);
    let files = first.project_files().unwrap();
    let fork = append(8);
    let current = apply(&fork, &files);
    let revised = fork
        .edit(&json!([{"revise":"fee::raise","body":"{ arg0 + 4 }"}]))
        .unwrap();
    assert_eq!(revised.project_files().unwrap(), files);
    assert_eq!(
        origin(&revised, "fee::raise"),
        origin(&current, "fee::raise")
    );
    let current = Release::decode_project(&current.encode_project().unwrap()).unwrap();
    assert_eq!(current.project_files().unwrap(), files);
    assert_ne!(origin(&first, "fee::raise"), origin(&current, "fee::raise"));
    assert_eq!(
        origin(&first, "fee::factor"),
        origin(&current, "fee::factor")
    );
    (first, current)
}

fn forks() -> (Release, Release) {
    let (first, current) = append_on_two_branches(&original());
    assert_eq!(amount(&first), 9);
    assert_eq!(amount(&current), 9);
    (first, current)
}

#[test]
fn a_body_edit_cannot_move_to_an_identically_named_addition() {
    let (base, current) = forks();
    let mut draft = base.project_files().unwrap();
    assert_eq!(draft[1].text.matches('4').count(), 1);
    draft[1].text = draft[1].text.replace('4', "7");
    for (base, current) in [(&base, &current), (&current, &base)] {
        let intended = apply(base, &draft);
        let other = apply(current, &draft);
        assert_eq!(amount(&intended), 12);
        assert_eq!(amount(&other), 12);
        assert_ne!(
            origin(&intended, "fee::raise"),
            origin(&other, "fee::raise")
        );
        let error = current.merge_project(base, &draft).unwrap_err();
        assert!(
            error.contains("extras/fee.fox")
                && error.contains("fee::raise")
                && error.contains("来源"),
            "{error}"
        );
    }
}

#[test]
fn a_new_patch_must_confirm_which_appended_target_it_uses() {
    let (base, current) = forks();
    let mut draft = base.project_files().unwrap();
    draft.push(file(
        "tax.fox",
        "module tax : sim\npatch outer on fee.raise { map(v) { v*2 } }\n",
    ));
    let intended = apply(&base, &draft);
    let other = apply(&current, &draft);
    assert_ne!(
        origin(&intended, "tax::outer"),
        origin(&other, "tax::outer")
    );
    let error = current.merge_project(&base, &draft).unwrap_err();
    assert!(
        error.contains("tax.fox") && error.contains("fee::raise") && error.contains("绑定"),
        "{error}"
    );
}

#[test]
fn an_ordering_edge_cannot_silently_choose_a_different_addition() {
    let (base, current) = forks();
    let mut draft = base.project_files().unwrap();
    draft.push(file(
        "tax.fox",
        "module tax : sim\npatch outer on base.amount { order after fee.raise\nmap(v){v*2} }\n",
    ));
    apply(&base, &draft);
    apply(&current, &draft);
    let error = current.merge_project(&base, &draft).unwrap_err();
    assert!(
        error.contains("tax.fox") && error.contains("fee::raise"),
        "{error}"
    );
}

#[test]
fn changing_the_original_function_in_the_same_file_is_independent() {
    let (base, current) = forks();
    let mut draft = base.project_files().unwrap();
    draft[1].text = draft[1].text.replace("{ 3 }", "{ 6 }");
    let merged = current.merge_project(&base, &draft).unwrap();
    assert_eq!(merged, draft);
    let next = apply(&current, &merged);
    assert_eq!(amount(&next), 12);
    for name in ["fee::factor", "fee::existing", "fee::raise"] {
        assert_eq!(origin(&current, name), origin(&next, name));
    }
}

#[test]
fn deleting_a_clause_cannot_remove_a_different_addition() {
    let (base, current) = forks();
    let mut draft = base.project_files().unwrap();
    let start = draft[1].text.find("patch raise").unwrap();
    draft[1].text.truncate(start);
    for files in [&draft[..], &draft[..1]] {
        assert!(apply(&base, files).inspect("fee::raise").is_err());
        let error = current.merge_project(&base, files).unwrap_err();
        assert!(
            error.contains("fee::raise") && error.contains("删除"),
            "{error}"
        );
    }
}

#[test]
fn reordering_modules_must_account_for_their_appended_clauses() {
    let root = original();
    let mut files = root.project_files().unwrap();
    files.push(file(
        "tax.fox",
        "module tax : sim\npatch twice on base.amount { map(v){ v*2 } }\n",
    ));
    let (base, current) = append_on_two_branches(&apply(&root, &files));
    assert_eq!(origin(&base, "tax::twice"), origin(&current, "tax::twice"));
    let mut draft = base.project_files().unwrap();
    draft.swap(1, 2);
    assert_ne!(amount(&base), amount(&apply(&base, &draft)));
    let error = current.merge_project(&base, &draft).unwrap_err();
    assert!(error.contains("fee::raise"), "{error}");
}

#[test]
fn an_independent_new_patch_can_still_use_the_original_function() {
    let (base, current) = forks();
    let mut draft = base.project_files().unwrap();
    draft.push(file(
        "tax.fox",
        "module tax : sim\npatch outer on fee.factor { map(v) { v*2 } }\n",
    ));
    let merged = current.merge_project(&base, &draft).unwrap();
    let next = apply(&current, &merged);
    assert_eq!(amount(&next), 12);
    assert_eq!(origin(&current, "fee::raise"), origin(&next, "fee::raise"));
}

#[test]
fn modifying_a_closure_in_an_addition_checks_its_enclosing_clause() {
    let (a, b) = forks();
    let add_closure = |program: &Release| {
        program
            .edit(
                &json!([{"revise":"fee::raise","body":"{ let f = fn(x:i32) { x+10 }; f(arg0) }"}]),
            )
            .unwrap()
    };
    let base = add_closure(&a);
    let current = add_closure(&b);
    let mut draft = base.project_files().unwrap();
    assert_eq!(draft, current.project_files().unwrap());
    assert_eq!(draft[1].text.matches("10").count(), 1);
    draft[1].text = draft[1].text.replace("10", "15");
    assert_eq!(amount(&apply(&base, &draft)), 20);
    let error = current.merge_project(&base, &draft).unwrap_err();
    assert!(error.contains("fee::raise"), "{error}");
}
