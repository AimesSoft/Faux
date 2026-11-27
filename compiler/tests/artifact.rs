use faux::core::{decode, encode};
use std::{fs, path::Path};

#[test]
fn declaration_owns_default_forest() {
    let dir = std::env::temp_dir().join(format!("faux-forest-{}", std::process::id()));
    let source = faux::SourceFile { path: "test.fx".into(), is_mod: false, text: "module base : sim\nextern fn host(a:i32, b:i32?=a+1) -> i32\nfn local(a:i32=3)->i32 { a }".into() };
    faux::emit::write(&[source], &dir).unwrap();
    let artifact = decode(&fs::read_to_string(dir.join("base.json")).unwrap()).unwrap();
    for decl in artifact.decls {
        let root = decl.api.params.last().unwrap().default_root.as_ref().unwrap();
        assert_eq!(decl.default_nodes.iter().find(|node| node.key == *root).unwrap().ty, decl.api.params.last().unwrap().ty);
        assert_eq!(decl.body.is_none(), decl.id.name == "host");
        if let Some(body) = decl.body {
            assert!(!body.nodes.iter().any(|node| decl.default_nodes.iter().any(|default| default.key == node.key)));
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn exact_literals_and_explicit_nulls() {
    let text = r#"{"lit":{"v":12345678901234567890123456789012345678901234567890}}"#;
    let literal: faux::core::Op = serde_json::from_str(text).unwrap();
    assert_eq!(serde_json::to_string(&literal).unwrap(), text);
    assert!(serde_json::from_str::<faux::core::Slot>(r#"{"key":"x","ty":{"prim":{"name":"i32"}},"mode":"val"}"#).is_err());
}

#[test]
fn lean_samples_round_trip() {
    let mut count = 0;
    for suite in fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../formal/samples")).unwrap() {
        let path = suite.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        for entry in fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let text = fs::read_to_string(&path).unwrap();
            let json: serde_json::Value = serde_json::from_str(&text).unwrap();
            if json.get("format").is_none() {
                continue;
            }
            let artifact = decode(&text).unwrap_or_else(|message| panic!("{}：{message}", path.display()));
            let encoded = encode(&artifact).unwrap();
            assert_eq!(decode(&encoded).unwrap(), artifact);
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&encoded).unwrap(),
                json,
                "{}",
                path.display()
            );
            count += 1;
        }
    }
    assert!(count > 0);
}
