//! 只保存重建所需的源码、身份和对应记录。每次派生均从这样的独立工程开始。
use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::{Value, json};

fn source(path: &str, text: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        path: path.into(),
        text: text.into(),
        is_mod,
    }
}

fn reopened(release: Release) -> Release {
    let text = release.encode_project().unwrap();
    let fresh = Release::decode_project(&text).unwrap();
    assert_eq!(release.version(), fresh.version());
    assert_eq!(release.project_revision(), fresh.project_revision());
    assert_eq!(
        release.project_files().unwrap(),
        fresh.project_files().unwrap()
    );
    assert_eq!(release.encode().unwrap(), fresh.encode().unwrap());
    fresh
}

fn apply(base: &Release, files: &[SourceFile]) -> Release {
    let candidate = base
        .with_project_files(files, &Default::default(), &json!([]))
        .unwrap();
    candidate.check_project_base(base).unwrap();
    reopened(candidate)
}

fn origin(base: &Release, name: &str) -> Value {
    let query = base.inspect(name).unwrap();
    assert!(!query["origin"].is_null());
    query["origin"].clone()
}

fn bill(base: &Release) -> Value {
    base.instantiate()
        .unwrap()
        .invoke("reader::bill", &[])
        .unwrap()
}

#[test]
fn same_files_after_each_withdrawal_still_produce_distinct_introductions() {
    let files = [
        source(
            "invoice.fox",
            "module reader : sim\nfn bill()->i32 { 2 }",
            false,
        ),
        source(
            "tax.fox",
            "module tax : sim\npatch add_tax on reader.bill { map(v){v+3} }",
            true,
        ),
    ];
    let original = reopened(Release::compile_project(&files[..1]).unwrap());
    let first = apply(&original, &files);
    let removed = apply(&first, &files[..1]);
    assert_eq!(removed.version(), original.version());
    assert_ne!(removed.project_revision(), original.project_revision());
    let second = apply(&removed, &files);
    assert_eq!(bill(&first), 5);
    assert_eq!(bill(&removed), 2);
    assert_eq!(bill(&second), 5);
    assert_eq!(
        origin(&first, "reader::bill"),
        origin(&second, "reader::bill")
    );
    assert_ne!(
        origin(&first, "tax::add_tax"),
        origin(&second, "tax::add_tax")
    );
    let stale = first
        .change(&json!([{"revise":"tax::add_tax","body":"{v+8}"}]))
        .unwrap();
    assert!(second.derive(&stale).is_err());
    let mut latest = second.project_files().unwrap();
    latest[1].text = latest[1].text.replace("v+3", "v+7");
    let edited = apply(&second, &latest);
    assert_eq!(
        origin(&second, "tax::add_tax"),
        origin(&edited, "tax::add_tax")
    );
    assert_eq!(bill(&edited), 9);
}

#[test]
fn the_manifest_orders_reused_extensions_and_moves_with_their_comments() {
    let mut files = [
        source(
            "invoice.fox",
            "module reader : sim\nfn bill()->i32 { 2 }",
            false,
        ),
        source(
            "scale.fox",
            "module scale : sim\npatch times on reader.bill { around(){next()*2} }",
            true,
        ),
        source(
            "tax.fox",
            "// 价外税\r\nmodule tax : sim\r\npatch add_tax on reader.bill { around(){next()+3} }\r\n",
            true,
        ),
    ];
    let original = reopened(Release::compile_project(&files).unwrap());
    files.swap(1, 2);
    let reordered = apply(&original, &files);
    assert_eq!(bill(&original), 10);
    assert_eq!(bill(&reordered), 7);
    assert_eq!(reordered.project_files().unwrap(), files);
    assert_eq!(
        origin(&reordered, "scale::times"),
        origin(&original, "scale::times")
    );
    assert_eq!(
        origin(&reordered, "tax::add_tax"),
        origin(&original, "tax::add_tax")
    );
    files[1].path = "local/extra.fox".into();
    let moved = apply(&reordered, &files);
    assert_eq!(moved.version(), reordered.version());
    assert_ne!(moved.project_revision(), reordered.project_revision());
    assert_eq!(moved.project_files().unwrap(), files);
}

#[test]
fn a_renamed_import_requires_both_file_edits_and_rebuilds_the_new_binding() {
    let mut files = [
        source(
            "table.fox",
            "module rates : sim\nfn amount()->i32 { 3 }",
            false,
        ),
        source(
            "invoice.fox",
            "module reader : sim\nuse rates.*\nfn bill()->i32 { amount() }",
            false,
        ),
    ];
    let original = reopened(Release::compile_project(&files).unwrap());
    files[0].text = files[0].text.replace("amount", "monthly");
    assert!(
        original
            .with_project_files(&files, &Default::default(), &json!([]))
            .is_err()
    );
    files[1].text = files[1].text.replace("amount", "monthly");
    let revised = apply(&original, &files);
    assert_eq!(
        origin(&original, "reader::bill"),
        origin(&revised, "reader::bill")
    );
    assert_eq!(bill(&revised), 3);
    assert_eq!(
        revised.inspect("rates::monthly").unwrap()["uses"][0]["owner"],
        "reader::bill"
    );
    files[0].text = files[0].text.replace("{ 3 }", "{ 8 }");
    assert_eq!(bill(&apply(&revised, &files)), 8);
}

#[test]
fn rearranging_mutually_recursive_files_preserves_all_initial_local_bindings() {
    let mut files = [
        source(
            "meter.fox",
            "module meter : sim\nfn value(n:i32)->i32 { if n==0 { 1 } else { scale.total(n-1) } }",
            false,
        ),
        source(
            "scale.fox",
            "module scale : sim\nfn total(n:i32)->i32 { if n==0 { 2 } else { meter.value(n-1) } }",
            false,
        ),
        source(
            "reader.fox",
            "module reader : sim\nfn bill()->i32 { meter.value(1) }",
            false,
        ),
    ];
    let old = Release::compile_project(&files).unwrap();
    files.swap(0, 1);
    let next = apply(&old, &files);
    files[0].text = files[0].text.replace("{ 2 }", "{ 8 }");
    let revised = apply(&next, &files);
    assert_eq!(bill(&old), 2);
    assert_eq!(bill(&next), 2);
    assert_eq!(bill(&revised), 8);
    for name in ["meter::value", "scale::total", "reader::bill"] {
        assert_eq!(origin(&old, name), origin(&next, name));
        assert_eq!(origin(&old, name), origin(&revised, name));
    }
}

#[test]
fn a_new_dependency_is_editable_and_its_contents_survive_later_imports() {
    let files = [
        source(
            "invoice.fox",
            "module reader : sim\nfn bill()->i32 { 2 }",
            false,
        ),
        source(
            "tax.fox",
            "module tax : sim\nuse std.math.*\npatch add_tax on reader.bill { map(v){v+gcd(15,9)} }",
            true,
        ),
    ];
    let original = Release::compile_project(&files[..1]).unwrap();
    let added = apply(&original, &files);
    assert_eq!(bill(&added), 5);
    let mut draft = added.project_files().unwrap();
    for path in ["std/core.fox", "std/math.fox", "std/bits.fox"] {
        assert!(draft.iter().any(|f| f.path == path));
    }
    let math = draft.iter_mut().find(|f| f.path == "std/math.fox").unwrap();
    math.text = math.text.replace("\n    abs(x)\n}", "\n    abs(x)+1\n}");
    let changed = apply(&added, &draft);
    assert_eq!(bill(&changed), 6);
    assert_eq!(
        origin(&changed, "std.math::gcd"),
        origin(&added, "std.math::gcd")
    );
    draft.push(source(
        "other.fox",
        "module other : sim\nuse std.math.*\nfn amount()->i32 { gcd(12,8) }",
        true,
    ));
    let next = apply(&changed, &draft);
    assert_eq!(next.project_files().unwrap(), draft);
    assert_eq!(
        next.instantiate()
            .unwrap()
            .invoke("other::amount", &[])
            .unwrap(),
        5
    );
}

#[test]
fn split_choices_are_checked_at_the_path_and_offsets_in_the_draft() {
    let mut files = vec![
        source(
            "invoice.fox",
            "module reader : sim\nfn scale(n:i32)->i32 { n*2 }\nfn bill()->i32 { scale(1) }",
            false,
        ),
        source(
            "tax.fox",
            "module tax : sim\nuse reader.*\npatch add_tax on bill at call scale { around(x){next(x)+3} }",
            true,
        ),
    ];
    let old = Release::compile_project(&files).unwrap();
    files[0].path = "local/账目.fox".into();
    files[0].text = format!(
        "// 新费率\r\n{}",
        files[0]
            .text
            .replace("scale(1)", "10 * (#first scale(1)) + (#second scale(2))")
            .replace('\n', "\r\n")
    );
    for additional in [false, true] {
        if additional {
            files.push(source(
                "audit.fox",
                "module audit : sim\nfn active()->bool { true }",
                true,
            ));
        }
        let propose = |extra: Value| old.with_project_files(&files, &Default::default(), &extra);
        let conflict: Value = serde_json::from_str(&propose(json!([])).err().unwrap()).unwrap();
        assert_eq!(conflict["projectRevision"], old.project_revision().unwrap());
        let options = conflict["selectors"][0]["candidates"].as_array().unwrap();
        assert_eq!(options.len(), 2);
        for option in options {
            assert_eq!(option["valid"], true, "{option}");
            let key = &option["key"];
            let next = reopened(
                propose(json!([{"retarget":"tax::add_tax","target":"reader::bill","key":key}]))
                    .unwrap(),
            );
            assert_eq!(option["version"], next.version());
            assert_eq!(option["projectRevision"], next.project_revision().unwrap());
            let location = &option["projectSource"];
            assert_eq!(location["path"], files[0].path);
            assert_eq!(
                *location,
                next.inspect("tax::add_tax").unwrap()["targetSource"]
            );
            let range: std::ops::Range<usize> =
                serde_json::from_value(location["range"].clone()).unwrap();
            if key == "first" {
                assert!(files[0].text[range].contains("scale(1)"));
                assert_eq!(bill(&next), 54);
            } else {
                assert_eq!(key, "second");
                assert!(files[0].text[range].contains("scale(2)"));
                assert_eq!(bill(&next), 27);
            }
        }
    }
}

#[test]
fn an_unedited_call_cannot_follow_a_different_wildcard_provider() {
    let files = [
        source("a.fox", "module a : sim\nfn rate()->i32 { 1 }", false),
        source("b.fox", "module b : sim\nfn fee()->i32 { 2 }", false),
        source(
            "reader.fox",
            "module reader : sim\nuse a.*\nuse b.*\nfn bill()->i32 { rate() }\nfn other()->i32 { 0 }",
            false,
        ),
    ];
    let base = reopened(Release::compile_project(&files).unwrap());
    let mut draft = files.clone();
    draft[0].text = files[0].text.replace("rate", "original");
    draft[1].text = files[1].text.replace("fee", "rate");
    let check = |message: String| {
        for value in ["reader", "a::rate", "b::rate"] {
            assert!(message.contains(value), "{message}");
        }
    };
    assert_eq!(bill(&base), 1);
    let deliver = |draft: &[SourceFile], extra: Value| {
        base.with_project_files(draft, &Default::default(), &extra)
    };
    check(deliver(&draft, json!([])).err().unwrap());
    let rebound = reopened(deliver(&draft, json!([{"remove":"reader"}])).unwrap());
    assert_eq!(bill(&rebound), 2);
    assert_ne!(
        origin(&rebound, "reader::bill"),
        origin(&base, "reader::bill")
    );
    draft[2].text = files[2].text.replace("{ 0 }", "{ 9 }");
    draft.swap(0, 1);
    check(deliver(&draft, json!([])).err().unwrap());
    draft[2].text = draft[2].text.replace("rate()", "b.rate()");
    let explicit = apply(&base, &draft);
    assert_eq!(bill(&explicit), 2);
    assert_eq!(
        origin(&explicit, "reader::bill"),
        origin(&base, "reader::bill")
    );

    let detached = Release::decode(&base.without_project().encode().unwrap()).unwrap();
    let mut change = json!([
        {"remove":"a"},{"add":draft[1].text},
        {"remove":"b"},{"add":draft[0].text}
    ]);
    check(detached.edit(&change).err().unwrap());
    change
        .as_array_mut()
        .unwrap()
        .push(json!({"revise":"reader::bill","body":"{ b.rate() }"}));
    let next = detached.edit(&change).unwrap();
    assert_eq!(next.project_revision(), None);
    assert_eq!(bill(&Release::decode(&next.encode().unwrap()).unwrap()), 2);
    assert_eq!(bill(&base), 1);
}

#[test]
fn an_earlier_wildcard_cannot_capture_an_initializer_type_or_declaration() {
    for (name, declaration, read) in [
        ("fee", "const fee:i32=3", "var cost:i32=fee"),
        ("Tag", "struct Tag {n:i32}", "var saved:Tag=Tag{n:1}"),
        (
            "Tag",
            "struct Tag {n:i32}",
            "var tally<T>:i32=0\nfn bill()->i32 { tally<Tag> }",
        ),
        ("Tag", "struct Tag {n:i32}", "extend Tag { margin:i32=0 }"),
        (
            "Scores",
            "interface Scores { fn points(self)->i32 }",
            "impl Scores for i32 as Data { fn points(self)->i32 { self } }",
        ),
        (
            "Scores",
            "interface Scores { fn points(self)->i32 }",
            "fn get<T: Scores>(n:T)->i32 { n.points() }",
        ),
        ("front", "stage front", "stage back after front"),
        (
            "hint",
            "var hint:i32=2",
            "fn quiet()->i32 touches hint { 0 }",
        ),
        (
            "seed",
            "stage seed",
            "registry Items:i32\ngenerate fill in seed { define Items[\"first\"] = 2 }",
        ),
    ] {
        let mut files = [
            source("a.fox", "module a : sim\nfn unrelated()->i32 { 1 }", false),
            source("b.fox", &format!("module b : sim\n{declaration}"), false),
            source(
                "reader.fox",
                &format!("module reader : sim\nuse a.*\nuse b.*\n{read}"),
                true,
            ),
        ];
        let base = reopened(Release::compile_project(&files).unwrap());
        files[0].text.push_str(&format!("\n{declaration}"));
        Release::compile_project(&files).unwrap();
        let message = base
            .with_project_files(&files, &Default::default(), &json!([]))
            .err()
            .unwrap();
        for pkg in ["a", "b"] {
            assert!(message.contains(&format!("{pkg}::{name}")), "{message}");
        }
        let explicit = base
            .with_project_files(&files, &Default::default(), &json!([{"remove":"reader"}]))
            .unwrap();
        reopened(explicit);
    }
}

#[test]
fn separate_valid_dependencies_must_not_collide() {
    let files = [
        source("a.fox", "module a : sim\nfn rate()->i32 { 1 }", false),
        source("b.fox", "module b : sim\nfn fee()->i32 { 2 }", false),
        source(
            "reader.fox",
            "module reader : sim\nuse a.*\nuse b.*\nfn bill()->i32 { 9 }\nfn other()->i32 { 0 }",
            false,
        ),
    ];
    let base = reopened(Release::compile_project(&files).unwrap());
    let change_a = base
        .change(&json!([
            {"revise":"reader::bill","body":"{rate()}"},
            {"add":"module more : sim\nfn constant()->i32 { 7 }"}
        ]))
        .unwrap();
    let change_b = base
        .change(&json!([{"revise":"reader::other","body":"{fee()}"}]))
        .unwrap();
    let next = base.derive_batch(&[change_a, change_b]).unwrap();
    assert_eq!(bill(&next), 1);
}

#[test]
fn a_sibling_change_cannot_redirect_a_fresh_reference_even_if_its_number_shifted() {
    let files = [
        source("a.fox", "module a : sim\nfn other()->i32 { 1 }", false),
        source("b.fox", "module b : sim\nfn rate()->i32 { 2 }", false),
        source(
            "reader.fox",
            "module reader : sim\nuse a.*\nuse b.*\nfn bill()->i32 { 9 }\nfn helper()->i32 { 0 }",
            false,
        ),
    ];
    let base = reopened(Release::compile_project(&files).unwrap());
    let change_a = base
        .change(&json!([
            {"revise":"reader::helper","body":"{3+1}"}, {"remove":"a"},
            {"add":"module a : sim\nfn rate()->i32 { 1 }"}
        ]))
        .unwrap();
    let change_b = base
        .change(&json!([{"revise":"reader::bill","body":"{rate()}"}]))
        .unwrap();
    assert_eq!(bill(&base.derive(&change_b).unwrap()), 2);
    for pair in [[change_a.clone(), change_b.clone()], [change_b, change_a]] {
        let message = base.derive_batch(&pair).err().unwrap();
        assert!(
            message.contains("a::rate") && message.contains("b::rate"),
            "{message}"
        );
    }
}

#[test]
fn declared_access_requires_confirmation_even_if_the_body_does_not_write() {
    let files = [
        source("b.fox", "module b : sim\nvar hint:i32=2", false),
        source(
            "reader.fox",
            "module reader : sim\nfn quiet()->i32 touches b.hint { 0 }",
            true,
        ),
    ];
    let base = reopened(Release::compile_project(&files).unwrap());
    let mut change = json!([{"remove":"b"}, {"add": "module b : sim\nvar hint:i32=4"}]);
    let msg = base.edit(&change).err().unwrap();
    assert!(
        msg.contains("reader") && msg.contains("已撤销的 b"),
        "{msg}"
    );
    change
        .as_array_mut()
        .unwrap()
        .extend([json!({"remove": "reader"}), json!({"add": files[1].text})]);
    reopened(base.edit(&change).unwrap());
}

#[test]
fn a_new_patch_cannot_capture_an_existing_order_edge() {
    let host = source(
        "base.fox",
        "module base : sim\nfn amount()->i32 { 3 }",
        false,
    );
    let a = source("a.fox", "module a : sim\nfn unrelated()->i32 { 1 }", true);
    let b = source(
        "b.fox",
        "module b : sim\npatch tip on base.amount { map(v){ v+9 } }",
        true,
    );
    let reader = source(
        "reader.fox",
        "module reader : sim\nuse a.*\nuse b.*
patch cost on base.amount { order after optional extra.outer after tip
    map(v){ v*2 }
}",
        true,
    );
    let amount = |p: &Release| {
        p.instantiate()
            .unwrap()
            .invoke("base::amount", &[])
            .unwrap()
    };
    let mut files = [host, a, b, reader];
    let base = reopened(Release::compile_project(&files).unwrap());
    assert_eq!(amount(&base), 15);
    let conflict = |result: Result<Release, String>| {
        let msg = result.err().expect("保留的排序边被静默改绑");
        for text in ["reader", "cost", "b::tip", "a::tip"] {
            assert!(msg.contains(text), "{msg}");
        }
    };
    files[1].text = "module a : sim\npatch tip on base.amount { map(v){ v+4 } }".into();
    conflict(base.with_project_files(&files, &Default::default(), &json!([])));
    let replace = json!([{"remove":"a"}, {"add":files[1].text, "path":"a.fox"}]);
    conflict(base.without_project().edit(&replace));
    let append = json!([{"patch":"a::tip","target":"base::amount","op":"add","value":4}]);
    conflict(base.edit(&append));
    // 可选约束激活/撤回时，后面的必需约束仍是同一条。
    let optional =
        json!([{"add":"module extra : sim\npatch outer on base.amount { map(v){ v+1 } }"}]);
    let installed = reopened(base.edit(&optional).unwrap());
    assert_eq!(amount(&installed), 16);
    assert_eq!(amount(&reopened(installed.remove(&["extra"]).unwrap())), 15);
    // 显式指定原提供者后，同名定义可以并存。
    let mut explicit = base.project_files().unwrap();
    let reader = explicit.iter_mut().find(|f| f.path == "reader.fox").unwrap();
    reader.text = reader.text.replace("after tip", "after b.tip");
    let pinned = apply(&base, &explicit);
    assert_eq!(amount(&reopened(pinned.edit(&replace).unwrap())), 23);
    assert_eq!(amount(&base), 15);
}
