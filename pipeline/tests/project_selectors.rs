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
    let base = project(&[("quote.fox", HOST)]);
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
        assert!(text(&files, "fee.fox").contains(&format!("at {prefix}node {number}")));
        assert_eq!(
            next.inspect("fee::change").unwrap()["editableTarget"]["key"],
            target
        );
    }
}

#[test]
fn changing_an_earlier_function_updates_the_number_and_keeps_a_patch_comment() {
    let base = project(&[("quote.fox", HOST)]);
    let key = call_key(&base);
    let edited = reopen(patch(&base, &key), 109);
    let old = text(&edited.project_files().unwrap(), "fee.fox");
    for comment in ["", "// 客户草稿\r\n"] {
        let mut draft = edited.project_files().unwrap();
        for file in &mut draft {
            match file.path.as_str() {
                "quote.fox" => file.text = HOST.replace("seen+=1; 4", "seen+=2; 3+1"),
                "fee.fox" => file.text = format!("{comment}{old}"),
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
        assert_eq!(text(&files, "fee.fox"), format!("{comment}{expected}"));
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
        let fee = stale.iter_mut().find(|file| file.path == "fee.fox").unwrap();
        fee.text = format!("{comment}{old}");
        assert!(faux::build(&stale).is_err());
        assert!(
            next.with_project_files(&stale, &Default::default(), &json!([]))
                .is_err()
        );

        // 现在工程的选择器已经是新编号。只改该补丁的体时，仍然沿用同一引入。
        let mut more = files;
        let fee = more.iter_mut().find(|file| file.path == "fee.fox").unwrap();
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
        ("quote.fox", HOST),
        (
            "fee.fox",
            "module fee : sim\npatch change on quote.read at call inc { replace(n){9} } // 原补丁\n",
        ),
    ]);
    let mut draft = base.project_files().unwrap();
    let source = draft
        .iter_mut()
        .find(|file| file.path == "quote.fox")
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
        let patch = text(&next.project_files().unwrap(), "fee.fox");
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
            "quote.fox",
            "module quote : sim
registry Stock:i32
define Stock.item=2
fn read()->i32 { var n=0; for (_,item) in Stock { n+=item }; n }",
        ),
        (
            "tax.fox",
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
    let module = text(&next.project_files().unwrap(), "fee.fox");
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

const TWO_CALLS: &str = "module quote : sim
fn inc(n:i32)->i32 { n+1 }
fn read()->i32 {
    let a=inc(1)
    let b=inc(2)
    10*a+b
}";

#[test]
fn position_selectors_follow_the_bound_call_when_only_comments_move_it() {
    let host = TWO_CALLS;
    let fee =
        "module fee : sim\npatch change on quote.read at @5:11 { replace(n){9} } // 仅第二处\n";
    let base = reopen(project(&[("quote.fox", host), ("fee.fox", fee)]), 29);
    let mut draft = base.project_files().unwrap();
    let file = draft
        .iter_mut()
        .find(|file| file.path == "quote.fox")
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
        text(&next.project_files().unwrap(), "fee.fox"),
        fee.replace("@5:11", "@6:11")
    );
}

fn move_call(base: &Release, host: &str, expected: i32) -> Release {
    let mut draft = base.project_files().unwrap();
    draft
        .iter_mut()
        .find(|f| f.path == "quote.fox")
        .unwrap()
        .text = host.into();
    let next = base
        .with_project_files(&draft, &Default::default(), &json!([]))
        .unwrap();
    assert_eq!(next.version(), base.version());
    assert_ne!(next.project_revision(), base.project_revision());
    reopen(next, expected)
}

#[test]
fn a_wider_position_moves_the_literal_selected_by_another_patch() {
    let fee =
        "module fee : sim\npatch change on quote.read at @5:11 { replace(n){9} } // 仅第二处\n";
    let plus = "module plus : sim\npatch more on fee.change at @2:50 { map(n){n+1} }\n";
    let base = reopen(
        project(&[("quote.fox", TWO_CALLS), ("fee.fox", fee), ("plus.fox", plus)]),
        30,
    );
    // 只移动宿主中的调用。补丁坐标多一位会把同一行的 9 推到下一列。
    let host = format!("{}{TWO_CALLS}", "// 说明\n".repeat(5));
    let moved = move_call(&base, &host, 30);
    let files = moved.project_files().unwrap();
    assert_eq!(text(&files, "quote.fox"), host);
    assert_eq!(text(&files, "fee.fox"), fee.replace("@5:11", "@10:11"));
    assert_eq!(text(&files, "plus.fox"), plus.replace("@2:50", "@2:51"));
    for patch in ["fee::change", "plus::more"] {
        assert_eq!(
            moved.inspect(patch).unwrap()["editableTarget"],
            base.inspect(patch).unwrap()["editableTarget"]
        );
    }
    let restored = move_call(&moved, TWO_CALLS, 30);
    assert_eq!(
        restored.project_files().unwrap(),
        base.project_files().unwrap()
    );
}

#[test]
fn relocating_one_coordinate_keeps_the_other_spelling_and_trivia() {
    for (old, new, host) in [
        ("5\t : 0011", "6\t : 0011", format!("// 一行\n{TWO_CALLS}")),
        (
            "0005  :\t11",
            "0005  :\t12",
            TWO_CALLS.replace("let b=", "let b= "),
        ),
    ] {
        let fee = format!(
            "module fee : sim\r\npatch change on quote.read at\t @ {old} {{ replace(n){{9}} }} // 保留 @ {old}\r\n"
        );
        let base = reopen(project(&[("quote.fox", TWO_CALLS), ("fee.fox", &fee)]), 29);
        let moved = move_call(&base, &host, 29);
        let files = moved.project_files().unwrap();
        assert_eq!(text(&files, "quote.fox"), host);
        assert_eq!(text(&files, "fee.fox"), fee.replacen(old, new, 1));
    }
}

#[test]
fn a_generated_entry_block_follows_its_registration_across_source_edits() {
    let host = "module quote : sim
fn cost()->i32 { 2 }
registry Stock:i32
define Stock.item=cost()
fn read()->i32 { var n=0; for (_,item) in Stock { n+=item }; n }";
    let base = project(&[("quote.fox", host)]);
    let value = &base.inspect("quote::Stock").unwrap()["registrations"][0]["valueOwner"];
    let key = base.inspect(value.as_str().unwrap()).unwrap()["definition"]["body"]["root"].clone();
    let numbered = base
        .edit(&json!([{"patch":"fee::raise","target":value,"key":key,"op":"add","value":3}]))
        .unwrap();
    // 编辑生成输入本身时，不能沿用按未变输入确认的对应。作者可明确重绑。
    let replace_value = json!({"revise":value,"body":"{5}"});
    assert!(numbered.edit(&json!([replace_value])).is_err());
    let changed = base.edit(&json!([replace_value])).unwrap();
    let current = changed.inspect(value.as_str().unwrap()).unwrap();
    let next = numbered
        .edit(&json!([
            replace_value,
            {"retarget":"fee::raise","target":value,"key":current["definition"]["body"]["root"]}
        ]))
        .unwrap();
    reopen(next, 8);

    let positioned = project(&[
        ("quote.fox", host),
        (
            "fee.fox",
            r#"module fee : sim
patch raise on quote.#generated."$Stock.item" at @4:1 { map(n){ n+3 } }"#,
        ),
    ]);
    let structural = project(&[
        ("quote.fox", host),
        (
            "fee.fox",
            r#"module fee : sim
patch raise on quote.#generated."$Stock.item" at body { map(n){ n+3 } }"#,
        ),
    ]);
    for (base, selector) in [
        (numbered, "at expr node "),
        (positioned, "at @5:1"),
        (structural, "at body"),
    ] {
        let base = reopen(base, 5);
        let mut files = base.project_files().unwrap();
        let file = files.iter_mut().find(|f| f.path == "quote.fox").unwrap();
        file.text = host.replace("{ 2 }", "{ 1+3 }\n// 新原文");
        let next = reopen(
            base.with_project_files(&files, &Default::default(), &json!([]))
                .unwrap(),
            7,
        );
        let patch = text(&next.project_files().unwrap(), "fee.fox");
        assert!(patch.contains(selector), "{patch}");
    }
}

#[test]
fn generated_form_values_remain_bound_to_their_own_declaration() {
    let source = "module quote : sim
struct Rule { value:i32 }
registry Rules:Rule
form rule for Rules { weight:value }
fn cost()->i32 { 3 }
rule first weight 2
rule second weight cost()
fn read()->i32 { var n=0; for (_,item) in Rules { n+=item.value }; n }";
    let base = project(&[("quote.fox", source)]);
    let owner = "quote::$Rules.second";
    let root = base.inspect(owner).unwrap()["definition"]["body"]["root"].clone();
    let patch = format!(
        r#"module fee : sim
patch raise on quote.#generated."$Rules.second" at expr node {} {{ map(v){{ quote.Rule{{ value:v.value+5 }} }} }}"#,
        root.as_str().unwrap().strip_prefix('b').unwrap(),
    );
    let base = base.edit(&json!([{"add": patch}])).unwrap();
    let before = reopen(base, 10);
    let next = before
        .edit(&json!([{"revise":"quote::cost","body":"{6+1}"}]))
        .unwrap();
    let after = reopen(next, 14);
    assert_eq!(
        after.inspect("fee::raise").unwrap()["editableTarget"]["owner"],
        owner
    );
    assert_eq!(
        before.inspect("fee::raise").unwrap()["origin"],
        after.inspect("fee::raise").unwrap()["origin"]
    );
}

#[test]
fn a_new_position_uses_the_current_text_even_if_the_old_line_is_another_call() {
    let old = project(&[("quote.fox", TWO_CALLS)]);
    let host = format!("// 增加一行\n{TWO_CALLS}");
    let moved = move_call(&old, &host, 23);
    let mut draft = moved.project_files().unwrap();
    draft.push(SourceFile {
        path: "fee.fox".into(),
        text: "module fee : sim\npatch change on quote.read at @5:11 { replace(n){9} }".into(),
        is_mod: true,
    });
    let first = reopen(
        moved
            .with_project_files(&draft, &Default::default(), &json!([]))
            .unwrap(),
        93,
    );
    assert_eq!(first.project_files().unwrap(), draft);
    draft[1].text = draft[1].text.replace("@5:11", "@6:11");
    let second = reopen(
        first
            .with_project_files(&draft, &Default::default(), &json!([]))
            .unwrap(),
        29,
    );
    assert_eq!(second.project_files().unwrap(), draft);
    // 新输入 @5:11 与归档的逻辑行号一致，仍然是一次实际的改绑。
    draft[1].text = draft[1].text.replace("@6:11", "@5:11");
    let again = reopen(
        second
            .with_project_files(&draft, &Default::default(), &json!([]))
            .unwrap(),
        93,
    );
    assert_eq!(again.project_files().unwrap(), draft);
    // 旧归档的逻辑行号不能用作新工程中的物理位置。
    draft[1].text = draft[1].text.replace("@5:11", "@4:11");
    assert!(
        again
            .with_project_files(&draft, &Default::default(), &json!([]))
            .is_err()
    );
}

#[test]
fn a_new_number_uses_the_reparsed_host_with_or_without_a_prior_publication() {
    let base = project(&[("quote.fox", HOST)]);
    let revised = base
        .edit(&json!([{"revise":"quote::tick","body":"{ seen+=1; 2+2 }"}]))
        .unwrap();
    let mut draft = revised.project_files().unwrap();
    let key = call_key(&Release::compile(&draft).unwrap());
    assert_ne!(key, call_key(&base));
    draft.push(SourceFile {
        path: "fee.fox".into(),
        text: format!(
            "module fee : sim\npatch change on quote.read at node {} {{ replace(n){{9}} }}",
            &key[1..]
        ),
        is_mod: true,
    });
    for old in [&base, &revised] {
        let next = reopen(
            old.with_project_files(&draft, &Default::default(), &json!([]))
                .unwrap(),
            109,
        );
        assert_eq!(next.project_files().unwrap(), draft);
        assert_eq!(
            next.inspect("fee::change").unwrap()["editableTarget"]["key"],
            call_key(&base)
        );
    }
}

#[test]
fn a_new_site_and_an_unchanged_site_in_the_same_batch_use_their_own_coordinates() {
    let fee = "module fee : sim\npatch change on quote.read at @5:11 { replace(n){9} }";
    let old = project(&[("quote.fox", TWO_CALLS), ("fee.fox", fee)]);
    let mut draft = old.project_files().unwrap();
    draft[0].text = format!("// 两行\n// 增补\n{TWO_CALLS}");
    draft.push(SourceFile {
        path: "tax.fox".into(),
        text: "module tax : sim\npatch change on quote.read at @6:11 { replace(n){7} }".into(),
        is_mod: true,
    });
    let next = reopen(
        old.with_project_files(&draft, &Default::default(), &json!([]))
            .unwrap(),
        79,
    );
    draft[1].text = fee.replace("@5:11", "@7:11");
    assert_eq!(next.project_files().unwrap(), draft);
    assert_eq!(
        old.inspect("fee::change").unwrap()["origin"],
        next.inspect("fee::change").unwrap()["origin"]
    );
    // 明确撤销后重交，仍按当前原文定位，且不能沿用刚撤回的来源。
    let reintroduced = reopen(
        next.with_project_files(&draft, &Default::default(), &json!([{"remove":"fee"}]))
            .unwrap(),
        79,
    );
    assert_eq!(reintroduced.project_files().unwrap(), draft);
    assert_ne!(
        next.inspect("fee::change").unwrap()["origin"],
        reintroduced.inspect("fee::change").unwrap()["origin"]
    );
}

#[test]
fn a_new_site_can_share_a_batch_with_another_body_in_the_same_file() {
    let base = project(&[("quote.fox", HOST)]);
    let mut draft = base.project_files().unwrap();
    let key = call_key(&base);
    draft.push(SourceFile {
        path: "fee.fox".into(),
        text: format!(
            "module fee : sim\npatch change on quote.read at node {} {{ replace(n){{9}} }}",
            &key[1..]
        ),
        is_mod: true,
    });
    let apply = |edits: &Value| base.with_project_files(&draft, &Default::default(), edits);
    let next = reopen(
        apply(&json!([{"revise":"quote::tick","body":"{ seen+=1; 6 }"}])).unwrap(),
        109,
    );
    assert_eq!(
        next.inspect("fee::change").unwrap()["editableTarget"]["key"],
        key
    );
    assert_eq!(
        text(&next.project_files().unwrap(), "quote.fox"),
        HOST.replace("1; 4", "1; 6")
    );
    for body in ["{ 8 }", "{ inc(1)+inc(2) }", "{ inc(2) }"] {
        assert!(
            apply(&json!([{"revise":"quote::read", "body":body}])).is_err(),
            "{body}"
        );
    }
}

#[test]
fn a_new_site_is_relocated_if_a_structured_edit_shifts_the_host() {
    let base = project(&[("quote.fox", HOST)]);
    let key = call_key(&base);
    let replacement = "{ seen+=2; 3+4 }";
    for selector in [format!("node {}", &key[1..]), "@5:24".to_owned()] {
        let mut draft = base.project_files().unwrap();
        draft.push(SourceFile {
            path: "fee.fox".into(),
            text: format!(
                "module fee : sim\npatch change on quote.read at {selector} {{ replace(n){{9}} }}"
            ),
            is_mod: true,
        });
        let edits = json!([{"revise":"quote::tick","body":replacement}]);
        let next = reopen(
            base.with_project_files(&draft, &Default::default(), &edits)
                .unwrap(),
            209,
        );
        assert_eq!(
            next.inspect("fee::change").unwrap()["editableTarget"]["key"],
            key
        );
        let revised = next.project_files().unwrap();
        if selector.starts_with("node") {
            let parsed = call_key(&Release::compile(&revised[..1]).unwrap());
            assert_ne!(key, parsed);
            assert!(revised[1].text.contains(&format!("node {}", &parsed[1..])));
        }
    }
}

#[test]
fn a_new_site_can_target_a_file_receiving_an_unrelated_appended_clause() {
    let base = project(&[
        ("table.fox", "module table : sim\nfn value()->i32 { 7 }"),
        ("quote.fox", HOST),
    ]);
    let mut draft = base.project_files().unwrap();
    draft.push(SourceFile {
        path: "fee.fox".into(),
        text: "module fee : sim\npatch change on quote.read at @5:24 { replace(n){9} }".into(),
        is_mod: true,
    });
    let next = reopen(
        base.with_project_files(
            &draft,
            &Default::default(),
            &json!([{"patch":"quote::extra","target":"table::value","op":"add","value":3}]),
        )
        .unwrap(),
        109,
    );
    assert_eq!(
        next.instantiate()
            .unwrap()
            .invoke("table::value", &[])
            .unwrap(),
        10
    );
    assert_eq!(next.project_files().unwrap()[2], draft[2]);
}

#[test]
fn a_target_declaration_keeps_its_state_arguments_when_other_arguments_change() {
    let host = "module quote : sim
var seen<T>:i32=1
fn tick()->i32 { seen<i32> }
fn inc(n:i32)->i32 { n+1 }
fn read()->i32 { inc(seen<i32>) }";
    let base = project(&[("quote.fox", host)]);
    let mut draft = base.project_files().unwrap();
    draft.push(SourceFile {
        path: "fee.fox".into(),
        text: format!(
            "module fee : sim\npatch change on quote.read at node {} {{ replace(n){{9}} }}",
            &call_key(&base)[1..]
        ),
        is_mod: true,
    });
    let apply = |name, body| {
        base.with_project_files(
            &draft,
            &Default::default(),
            &json!([{"revise":name, "body":body}]),
        )
    };
    reopen(apply("quote::tick", "{ seen<bool> }").unwrap(), 9);
    reopen(apply("quote::tick", "{ 3 }").unwrap(), 9);
    // 目标声明里的调用形状和参数类型看似未变，引用的持久根已经不同。
    let error = apply("quote::read", "{ inc(seen<bool>) }").err().unwrap();
    assert!(error.contains("草稿位置与候选语法不对应"), "{error}");
}

#[test]
fn a_new_site_is_checked_with_the_whole_batch_not_the_intermediate_draft() {
    let host = "module quote : sim
fn inc(n:i32)->i32 {n+1}
fn step(n:i32)->i32 { inc(n) }
fn other()->i32 { 1 }
fn read()->i32 { 10*step(1)+other() }";
    let base = project(&[("quote.fox", host)]);
    let used = base.inspect("quote::inc").unwrap()["uses"][0]["key"].clone();
    let number = used.as_str().unwrap().strip_prefix('e').unwrap();
    for selector in ["call inc", "@3:23", &format!("node {number}")] {
        let mut draft = base.project_files().unwrap();
        draft.push(SourceFile {
            path: "growth.fox".into(),
            text: format!("module growth : sim\nfn scale(n:i32)->i32{{2*n}}\npatch wrap on quote.step at {selector} {{ around(n){{ scale(next(n)) }} }}"),
            is_mod: true,
        });
        draft.push(SourceFile {
            path: "bonus.fox".into(),
            text: "module bonus : sim\npatch tip on quote.other at call inc { map(x){x+3} }".into(),
            is_mod: true,
        });
        assert!(
            base.with_project_files(&draft, &Default::default(), &json!([]))
                .is_err()
        );
        let edits = json!([{"revise":"quote::other","body":"{ inc(1) }"}]);
        let next = reopen(
            base.with_project_files(&draft, &Default::default(), &edits)
                .unwrap(),
            45,
        );
        let mut source = draft.clone();
        source[0].text = host.replace("{ 1 }", "{ inc(1) }");
        let written = reopen(
            base.with_project_files(&source, &Default::default(), &json!([]))
                .unwrap(),
            45,
        );
        assert_eq!(next.project_files().unwrap(), source);
        for patch in ["growth::wrap", "bonus::tip"] {
            // 两种输入形式的修订自行分配节点号，比较已绑定的宿主和原文区间。
            let current = next.inspect(patch).unwrap();
            let source = written.inspect(patch).unwrap();
            assert_eq!(
                current["editableTarget"]["owner"],
                source["editableTarget"]["owner"]
            );
            assert!(current["targetSource"]["range"].is_object());
            assert_eq!(
                current["targetSource"]["range"],
                source["targetSource"]["range"]
            );
        }
    }
}

#[test]
fn a_new_position_cannot_acquire_a_call_created_later_at_the_same_coordinate() {
    let host = "module quote : sim
fn inc(n:i32)->i32 {n+1}
fn read()->i32 { 1 }";
    let base = project(&[("quote.fox", host)]);
    let mut draft = base.project_files().unwrap();
    draft.push(SourceFile {
        path: "fee.fox".into(),
        text: "module fee : sim\npatch change on quote.read at @3:18 { replace(n){9} }".into(),
        is_mod: true,
    });
    let edits = json!([{"revise":"quote::read","body":"{ inc(1) }"}]);
    let error = base
        .with_project_files(&draft, &Default::default(), &edits)
        .err()
        .unwrap();
    assert!(error.contains("草稿位置与候选语法不对应"), "{error}");
    // 在原文本身写明调用，则新坐标明确指向它。
    draft[0].text = host.replace("{ 1 }", "{ inc(1) }");
    reopen(
        base.with_project_files(&draft, &Default::default(), &json!([]))
            .unwrap(),
        9,
    );
}

#[test]
fn a_new_site_does_not_require_a_renamed_dependency_to_keep_its_old_name() {
    let host = "module quote : sim
fn inc(n:i32)->i32 {n+1}
fn step(n:i32)->i32 { inc(n) }
fn other()->i32 { rate.old() }
fn read()->i32 { 10*step(1)+other() }";
    let base = project(&[
        ("quote.fox", host),
        ("rate.fox", "module rate : sim\nfn old()->i32 { 3 }"),
    ]);
    let mut draft = base.project_files().unwrap();
    draft[1].text = draft[1].text.replace("old", "latest");
    draft.push(SourceFile {
        path: "fee.fox".into(),
        text: "module fee : sim\npatch change on quote.step at @3:23 { replace(n){9} }".into(),
        is_mod: true,
    });
    let edits = json!([{"revise":"quote::other","body":"{ rate.latest() }"}]);
    assert!(
        base.with_project_files(&draft, &Default::default(), &json!([]))
            .is_err()
    );
    reopen(
        base.with_project_files(&draft, &Default::default(), &edits)
            .unwrap(),
        93,
    );
}
