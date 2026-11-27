use faux::core::{decode, encode};
use std::{fs, path::Path};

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
