//! A project can move between text and structural editing without choosing a source by P alone.
use faux::SourceFile;
use faux_pipeline::release::{Change, Release, validate_path};
use serde_json::{Value, json};

fn base() -> Release {
    Release::compile_project(&[SourceFile {
        path: "源/base.fox".into(),
        text: "// 价格\r\nmodule base : sim\r\nfn amount()->i32 {\r\n\t2 // 元\r\n}\r\n".into(),
        is_mod: false,
    }])
    .unwrap()
}

fn reopen(release: &Release) -> Release {
    let plain = release.without_project();
    assert_eq!(release.version(), plain.version());
    assert!(plain.project_files().is_err());
    let text = release.encode_project().unwrap();
    let rebuilt = Release::decode_project(&text).unwrap();
    assert_eq!(rebuilt.encode().unwrap(), release.encode().unwrap());
    assert_eq!(
        rebuilt.without_project().encode().unwrap(),
        plain.encode().unwrap()
    );
    rebuilt
}

#[test]
fn changes_and_batches_are_bound_to_source_revision_and_preserve_original_bytes() {
    let base = base();
    let (change, next) = base
        .preview(&json!([{"revise":"base::amount","body":"{4}"}]))
        .unwrap();
    let saved: Change = serde_json::from_str(&serde_json::to_string(&change).unwrap()).unwrap();
    let original = base.project_files().unwrap()[0].text.clone();
    assert_eq!(
        reopen(&next).project_files().unwrap()[0].text,
        original.replace("\t2", "\t4")
    );
    assert_eq!(
        base.derive(&saved).unwrap().project_revision(),
        next.project_revision()
    );
    let mut files = base.project_files().unwrap();
    files[0].text.insert_str(0, "// 待复核\r\n");
    let comments = base
        .with_project_files(&files, &Default::default(), &json!([]))
        .unwrap();
    assert_eq!(comments.version(), base.version());
    assert_ne!(comments.project_revision(), base.project_revision());
    let later = comments.change(saved.edits()).unwrap();
    assert!(comments.derive(&saved).is_err());
    assert!(comments.preview_batch(&[saved, later]).is_err());
    assert!(next.check_project_base(&comments).is_err());
    let mut wrong: Value = serde_json::from_str(&next.encode().unwrap()).unwrap();
    wrong["project"]["files"][0]["text"] = json!(original);
    assert!(Release::decode(&wrong.to_string()).is_err());
    let mut wrong: Value = serde_json::from_str(&comments.encode_project().unwrap()).unwrap();
    wrong["project"]["files"][0]["index"]["origin"] = Value::Null;
    assert!(Release::decode_project(&wrong.to_string()).is_err());
    assert_eq!(reopen(&comments).project_files().unwrap(), files);
}

#[test]
fn explicit_syntax_and_added_source_keep_separate_physical_and_introduction_paths() {
    let module = SourceFile {
        path: "mods/tax.fox".into(),
        text: "// 服务费\r\nmodule tax : sim\r\npatch plus on base.amount { map(v){ v+3 } }\r\n"
            .into(),
        is_mod: true,
    };
    let base = base();
    let origin = |r: &Release| r.inspect("tax::plus").unwrap()["origin"].clone();
    let first = reopen(&base.append(std::slice::from_ref(&module)).unwrap());
    assert_eq!(first.project_files().unwrap()[1], module);
    let removed = first.remove(&["tax"]).unwrap();
    let second = reopen(&removed.append(std::slice::from_ref(&module)).unwrap());
    assert_ne!(origin(&first), origin(&second));
    let third = reopen(
        &second
            .edit(&json!([{"remove":"tax"},{"add":module.text,"path":module.path}]))
            .unwrap(),
    );
    assert_ne!(origin(&second), origin(&third));
    assert_eq!(
        third.project_files().unwrap(),
        first.project_files().unwrap()
    );
    let file = faux::parse_sources(std::slice::from_ref(&module))
        .unwrap()
        .pop()
        .unwrap()
        .1;
    let syntax = reopen(
        &base
            .edit(&json!([{"module":file,"path":module.path}]))
            .unwrap(),
    );
    assert_eq!(syntax.project_files().unwrap()[1].path, module.path);
    assert_eq!(
        syntax.project_info().unwrap()["files"][1]["reconstructed"],
        true
    );
    assert_eq!(
        first.project_info().unwrap()["files"][1]["reconstructed"],
        false
    );
    let authored = reopen(
        &syntax
            .with_project_files(
                &first.project_files().unwrap(),
                &Default::default(),
                &json!([{"remove":"tax"}]),
            )
            .unwrap(),
    );
    assert_ne!(origin(&syntax), origin(&authored));
    assert_eq!(authored.project_files().unwrap()[1], module);
    assert_eq!(
        authored.project_info().unwrap()["files"][1]["reconstructed"],
        false
    );
    for release in [first, second, third, syntax, authored] {
        assert_eq!(
            release
                .instantiate()
                .unwrap()
                .invoke("base::amount", &[])
                .unwrap(),
            5
        );
    }
}

#[test]
fn structured_batch_writes_the_original_extension_and_the_new_clause() {
    let base = base();
    let add = "// 售价\r\nmodule fee : sim\r\nfn factor()->i32 { 3 }\r\n";
    let a = base.change(&json!([{"add":add,"path":"fee.fox"}])).unwrap();
    let b = base
        .change(&json!([{"patch":"fee::raise","target":"base::amount","op":"add","value":4}]))
        .unwrap();
    let (batch, next) = base.preview_batch(&[a, b]).unwrap();
    let after = reopen(&base.derive(&batch).unwrap());
    assert_eq!(after.project_revision(), next.project_revision());
    let files = after.project_files().unwrap();
    assert!(files[1].text.starts_with(add));
    assert!(files[1].text.contains("patch raise"));
    assert_eq!(
        after
            .instantiate()
            .unwrap()
            .invoke("base::amount", &[])
            .unwrap(),
        6
    );
}

#[test]
fn project_paths_are_relative_and_checkout_can_represent_them() {
    for path in [
        "",
        "/foo.fox",
        "../foo.fox",
        "a/./foo.fox",
        "a//foo.fox",
        "C:/foo.fox",
        "a\\foo.fox",
        "a/.fox",
        "a.fox/",
        "a.fox\0.fox",
        ".faux-project.json/b.fox",
        ".faux-base.json/b.fox",
    ] {
        assert!(validate_path(path).is_err(), "{path}");
    }
    let base = base();
    assert!(
        base.edit(&json!([{"add":"module extra : sim","path":"源/base.fox/other.fox"}]))
            .is_err()
    );
    assert!(
        base.edit(&json!([{"add":"module extra : sim","path":"源/base.fox"}]))
            .is_err()
    );
    assert!(
        base.edit(&json!([{"add":"module extra : sim","path":"../x.fox"}]))
            .is_err()
    );
}

#[test]
fn a_valid_definition_with_no_writable_location_keeps_its_detached_candidate() {
    let base = base();
    let saved = base.encode().unwrap();
    let extra = SourceFile {
        path: "extras.fox".into(),
        text: "module fee : sim\nfn vat()->i32 { 19 }".into(),
        is_mod: true,
    };
    let mut syntax = faux::parse_sources(&[extra]).unwrap().pop().unwrap().1;
    let faux::ast::DeclKind::Routine(r) = &mut syntax.decls[0].kind else {
        panic!()
    };
    r.name[0] = "sales vat".into();
    for edit in [
        json!([{"add":"module fee : sim\nfn vat()->i32 { 19 }","path":"源/base.fox"}]),
        json!([{"module":syntax,"path":"extras.fox"}]),
    ] {
        assert!(base.edit(&edit).is_err());
        let conflict = base.preview_report(&edit, "").unwrap_err();
        assert!(
            conflict["error"].as_str().unwrap().contains(".fox"),
            "{conflict}"
        );
        assert_eq!(
            conflict["projectRevision"],
            base.project_revision().unwrap()
        );
        let pending = &conflict["writeback"];
        let archive = pending["structuredCandidate"]
            .as_str()
            .unwrap_or_else(|| panic!("{conflict}"));
        let candidate = Release::decode(archive).unwrap();
        assert_eq!(candidate.version(), pending["version"]);
        assert!(candidate.project_revision().is_none());
        assert!(candidate.check_project_base(&base).is_err());
        assert_eq!(candidate.modules().len(), 2);
        assert_eq!(base.encode().unwrap(), saved);
    }
}
