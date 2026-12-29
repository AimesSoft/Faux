//! 工程里的编号取自重新解析的宿主文件。已发布定义的执行键可能使用另一套编号。
use faux::{SourceFile, code::Value as RuntimeValue, run::Session};
use faux_pipeline::release::Release;
use serde_json::{Value, json};

fn project(texts: &[(&str, &str)]) -> Release {
    let files = texts
        .iter()
        .enumerate()
        .map(|(i, &(path, text))| SourceFile {
            path: path.into(),
            text: text.into(),
            is_mod: i > 0,
        })
        .collect::<Vec<_>>();
    Release::compile_project(&files).unwrap()
}

fn reopen(program: Release, expected: i32) -> Release {
    let reopened = Release::decode_project(&program.encode_project().unwrap()).unwrap();
    assert_eq!(reopened.encode().unwrap(), program.encode().unwrap());
    assert_eq!(reopened.version(), program.version());
    assert_eq!(reopened.project_revision(), program.project_revision());
    let files = reopened.project_files().unwrap();
    assert_eq!(files, program.project_files().unwrap());
    let mut from_source = Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
    assert_eq!(
        from_source.call("quote::read", vec![]).unwrap(),
        RuntimeValue::Int(expected.into())
    );
    assert_eq!(
        reopened
            .instantiate()
            .unwrap()
            .invoke("quote::read", &[])
            .unwrap(),
        expected
    );
    reopened
}

fn text(files: &[SourceFile], name: &str) -> String {
    files
        .iter()
        .find(|file| file.path == name)
        .unwrap()
        .text
        .clone()
}

fn patch(base: &Release, key: &str) -> Release {
    base.edit(
        &json!([{"patch":"fee::change","target":"quote::read","key":key,"op":"replace","value":9}]),
    )
    .unwrap()
}

const HOST: &str = "module quote : sim
var seen:i32=0
fn tick()->i32 { seen+=1; 4 }
fn inc(n:i32)->i32 { n+1 }
fn read()->i32 { let v=inc(tick()); 100*seen+v }";

fn call_key(base: &Release) -> String {
    let uses = base.inspect("quote::inc").unwrap();
    let [site] = uses["uses"].as_array().unwrap().as_slice() else {
        panic!("{uses}")
    };
    assert_eq!(site["owner"], "quote::read");
    site["key"].as_str().unwrap().to_owned()
}

#[test]
fn structured_selector_uses_the_number_in_the_current_host_text() {
    let base = project(&[("quote.fx", HOST)]);
    let revised = base
        .edit(&json!([{"revise":"quote::tick","body":"{ seen+=1; 2+2 }"}]))
        .unwrap();
    let key = call_key(&base);
    assert_eq!(call_key(&revised), key);
    let parsed = Release::compile(&revised.project_files().unwrap()).unwrap();
    let renumbered = call_key(&parsed);
    assert_ne!(key, renumbered);
    let number = renumbered.strip_prefix('e').unwrap();
    for (suffix, prefix, expected) in [("", "", 109), ("$expr", "expr ", 9)] {
        let target = format!("{key}{suffix}");
        let next = reopen(patch(&revised, &target), expected);
        let files = next.project_files().unwrap();
        assert!(text(&files, "fee.fx").contains(&format!("at {prefix}node {number}")));
        assert_eq!(
            next.inspect("fee::change").unwrap()["editableTarget"]["key"],
            target
        );
    }
}

#[test]
fn changing_an_earlier_function_updates_the_number_and_keeps_a_patch_comment() {
    let base = project(&[("quote.fx", HOST)]);
    let key = call_key(&base);
    let edited = reopen(patch(&base, &key), 109);
    let old = text(&edited.project_files().unwrap(), "fee.fx");
    for comment in ["", "// 客户草稿\r\n"] {
        let mut draft = edited.project_files().unwrap();
        for file in &mut draft {
            match file.path.as_str() {
                "quote.fx" => file.text = HOST.replace("seen+=1; 4", "seen+=2; 3+1"),
                "fee.fx" => file.text = format!("{comment}{old}"),
                _ => {}
            }
        }
        let next = reopen(
            edited
                .with_project_files(&draft, &Default::default(), &json!([]))
                .unwrap(),
            209,
        );
        let files = next.project_files().unwrap();
        let renumbered = call_key(&Release::compile(&files).unwrap());
        assert_ne!(key, renumbered);
        let expected = old.replace(
            &format!("node {}", &key[1..]),
            &format!("node {}", &renumbered[1..]),
        );
        assert_eq!(text(&files, "fee.fx"), format!("{comment}{expected}"));
        assert_eq!(
            next.inspect("fee::change").unwrap()["editableTarget"],
            edited.inspect("fee::change").unwrap()["editableTarget"]
        );
        assert_eq!(
            next.inspect("fee::change").unwrap()["origin"],
            edited.inspect("fee::change").unwrap()["origin"]
        );

        // 草稿把编号改回归档内部的旧号。当前源码里它并非该调用，不能悄悄改回。
        let mut stale = files.clone();
        let fee = stale.iter_mut().find(|file| file.path == "fee.fx").unwrap();
        fee.text = format!("{comment}{old}");
        assert!(faux::build(&stale).is_err());
        assert!(
            next.with_project_files(&stale, &Default::default(), &json!([]))
                .is_err()
        );

        // 现在工程的选择器已经是新编号。只改该补丁的体时，仍然沿用同一引入。
        let mut more = files;
        let fee = more.iter_mut().find(|file| file.path == "fee.fx").unwrap();
        let amount = fee.text.rfind('9').unwrap();
        fee.text.replace_range(amount..amount + 1, "8");
        let changed = reopen(
            next.with_project_files(&more, &Default::default(), &json!([]))
                .unwrap(),
            208,
        );
        assert_eq!(changed.project_files().unwrap(), more);
        for field in ["origin", "editableTarget"] {
            assert_eq!(
                changed.inspect("fee::change").unwrap()[field],
                edited.inspect("fee::change").unwrap()[field],
            );
        }
    }
}

#[test]
fn split_calls_require_a_choice_and_reopen_with_the_selected_unnamed_call() {
    let base = project(&[
        ("quote.fx", HOST),
        (
            "fee.fx",
            "module fee : sim\npatch change on quote.read at call inc { replace(n){9} } // 原补丁\n",
        ),
    ]);
    let mut draft = base.project_files().unwrap();
    let source = draft
        .iter_mut()
        .find(|file| file.path == "quote.fx")
        .unwrap();
    source.text = source
        .text
        .replace("let v=inc(tick()); 100*seen+v", "10*inc(1)+inc(2)");
    let apply = |extra: &Value| base.with_project_files(&draft, &Default::default(), extra);
    let error = apply(&json!([])).err().unwrap();
    let report: Value = serde_json::from_str(&error).unwrap();
    let choices = report["selectors"][0]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|candidate| candidate["valid"] == true)
        .collect::<Vec<_>>();
    assert_eq!(choices.len(), 2, "{report}");
    let mut answers = vec![];
    for option in choices {
        let key = &option["key"];
        let next =
            apply(&json!([{"retarget":"fee::change","target":"quote::read","key":key}])).unwrap();
        let answer = next
            .instantiate()
            .unwrap()
            .invoke("quote::read", &[])
            .unwrap()
            .as_i64()
            .unwrap() as i32;
        let next = reopen(next, answer);
        answers.push(answer);
        let patch = text(&next.project_files().unwrap(), "fee.fx");
        assert!(
            patch.contains("at node ") && patch.ends_with("// 原补丁\n"),
            "{patch}"
        );
        assert_eq!(
            &next.inspect("fee::change").unwrap()["editableTarget"]["key"],
            key
        );
    }
    answers.sort();
    assert_eq!(answers, [29, 93]);
}

#[test]
fn generated_registrations_and_later_clause_entries_are_editable() {
    let base = project(&[
        (
            "quote.fx",
            "module quote : sim
registry Stock:i32
define Stock.item=2
fn read()->i32 { var n=0; for (_,item) in Stock { n+=item }; n }",
        ),
        (
            "tax.fx",
            "module tax : sim\npatch pair on quote.read { map(x){x*3}, map(x){x+1} }",
        ),
    ]);
    let value = &base.inspect("quote::Stock").unwrap()["registrations"][0]["valueOwner"];
    let next = base
        .edit(&json!([
            {"patch":"fee::raise","target":value,"op":"add","value":2},
            {"patch":"fee::scale","target":"tax::pair@2","op":"add","value":5}
        ]))
        .unwrap();
    let next = reopen(next, 30);
    let module = text(&next.project_files().unwrap(), "fee.fx");
    assert!(
        module.contains(r#"quote.#generated."$Stock.item""#),
        "{module}"
    );
    assert!(module.contains("at clause 2"), "{module}");
    assert_eq!(
        &next.inspect("fee::raise").unwrap()["editableTarget"]["owner"],
        value
    );
    assert_eq!(
        next.inspect("fee::scale").unwrap()["editableTarget"]["owner"],
        "tax::pair@2"
    );
}

#[test]
fn position_selectors_follow_the_bound_call_when_only_comments_move_it() {
    let host = "module quote : sim
fn inc(n:i32)->i32 { n+1 }
fn read()->i32 {
    let a=inc(1)
    let b=inc(2)
    10*a+b
}";
    let fee =
        "module fee : sim\npatch change on quote.read at @5:11 { replace(n){9} } // 仅第二处\n";
    let base = reopen(project(&[("quote.fx", host), ("fee.fx", fee)]), 29);
    let mut draft = base.project_files().unwrap();
    let file = draft
        .iter_mut()
        .find(|file| file.path == "quote.fx")
        .unwrap();
    file.text = host.replace("    let a", "    // 插入注释\n    let a");
    // 不看旧工程的绑定，直接重编这份草稿会让坐标碰巧选中另一处同名调用。
    let mut wrong = Session::new(faux::build(&draft).unwrap().code, &[]).unwrap();
    assert_eq!(
        wrong.call("quote::read", vec![]).unwrap(),
        RuntimeValue::Int(93)
    );
    let next = base
        .with_project_files(&draft, &Default::default(), &json!([]))
        .unwrap();
    assert_eq!(next.version(), base.version());
    assert_eq!(
        next.inspect("fee::change").unwrap()["editableTarget"],
        base.inspect("fee::change").unwrap()["editableTarget"]
    );
    let next = reopen(next, 29);
    assert_eq!(
        text(&next.project_files().unwrap(), "fee.fx"),
        fee.replace("@5:11", "@6:11")
    );
}
