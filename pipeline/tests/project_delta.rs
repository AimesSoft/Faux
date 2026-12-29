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
            "invoice.fx",
            "module reader : sim\nfn bill()->i32 { 2 }",
            false,
        ),
        source(
            "tax.fx",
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
            "invoice.fx",
            "module reader : sim\nfn bill()->i32 { 2 }",
            false,
        ),
        source(
            "scale.fx",
            "module scale : sim\npatch times on reader.bill { around(){next()*2} }",
            true,
        ),
        source(
            "tax.fx",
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
    files[1].path = "local/extra.fx".into();
    let moved = apply(&reordered, &files);
    assert_eq!(moved.version(), reordered.version());
    assert_ne!(moved.project_revision(), reordered.project_revision());
    assert_eq!(moved.project_files().unwrap(), files);
}

#[test]
fn a_renamed_import_requires_both_file_edits_and_rebuilds_the_new_binding() {
    let mut files = [
        source(
            "table.fx",
            "module rates : sim\nfn amount()->i32 { 3 }",
            false,
        ),
        source(
            "invoice.fx",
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
fn a_new_dependency_is_editable_and_its_contents_survive_later_imports() {
    let files = [
        source(
            "invoice.fx",
            "module reader : sim\nfn bill()->i32 { 2 }",
            false,
        ),
        source(
            "tax.fx",
            "module tax : sim\nuse std.math.*\npatch add_tax on reader.bill { map(v){v+gcd(15,9)} }",
            true,
        ),
    ];
    let original = Release::compile_project(&files[..1]).unwrap();
    let added = apply(&original, &files);
    assert_eq!(bill(&added), 5);
    let mut draft = added.project_files().unwrap();
    for path in ["std/core.fx", "std/math.fx", "std/bits.fx"] {
        assert!(draft.iter().any(|f| f.path == path));
    }
    let math = draft.iter_mut().find(|f| f.path == "std/math.fx").unwrap();
    math.text = math.text.replace("\n    abs(x)\n}", "\n    abs(x)+1\n}");
    let changed = apply(&added, &draft);
    assert_eq!(bill(&changed), 6);
    assert_eq!(
        origin(&changed, "std.math::gcd"),
        origin(&added, "std.math::gcd")
    );
    draft.push(source(
        "other.fx",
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
