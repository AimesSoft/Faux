use faux::{SourceFile, build, emit, run::Session};
use faux_pipeline::{Script, load_modules};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn source(path: &Path, is_mod: bool) -> SourceFile {
    SourceFile {
        path: path.to_str().unwrap().into(),
        text: fs::read_to_string(path).unwrap(),
        is_mod,
    }
}

fn directory(path: &Path, is_mod: bool) -> Vec<SourceFile> {
    let mut files = fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "fx"))
        .collect::<Vec<_>>();
    files.sort();
    files.iter().map(|path| source(path, is_mod)).collect()
}

fn same_value(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(left), Value::Number(right)) if left.is_f64() || right.is_f64() => {
            let exact_float = |value: &serde_json::Number| {
                if value.is_f64() {
                    value.as_f64()
                } else {
                    value
                        .as_i64()
                        .filter(|integer| integer.unsigned_abs() <= (1 << 53))
                        .map(|integer| integer as f64)
                }
            };
            exact_float(left)
                .zip(exact_float(right))
                .is_some_and(|(left, right)| left == right)
        }
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| same_value(left, right))
        }
        (Value::Object(left), Value::Object(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .all(|(key, value)| right.get(key).is_some_and(|item| same_value(value, item)))
        }
        _ => left == right,
    }
}

#[test]
#[ignore = "完整运行六百帧"]
fn demo_600_frames() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut sources = ["std/core.fx", "std/shell.fx", "std/tide.fx"]
        .into_iter()
        .map(|path| source(&root.join(path), false))
        .collect::<Vec<_>>();
    sources.extend(directory(&root.join("demo/src/game"), false));
    let hosts = sources.len();
    sources.extend(directory(&root.join("demo/src/mods"), true));

    let frames = 600;
    let setup = "tidegarden.setup.new_game";
    let mut reference = Session::new(build(&sources).unwrap().code).unwrap();
    reference.call(setup, vec![]).unwrap();

    let dir = std::env::temp_dir().join(format!("N10-demo-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let artifacts = emit::write(&sources, &dir).map(|()| {
        sources
            .iter()
            .map(|source| {
                let declaration = source
                    .text
                    .lines()
                    .find(|line| line.starts_with("module "))
                    .unwrap();
                let module = declaration.split_whitespace().nth(1).unwrap();
                let text = fs::read_to_string(dir.join(format!("{module}.json"))).unwrap();
                faux::core::decode(&text).unwrap()
            })
            .collect()
    });
    fs::remove_dir_all(&dir).unwrap();

    let script: Script = serde_json::from_value(json!({"frames":frames,"call":setup})).unwrap();
    let mut loaded = load_modules(artifacts.unwrap(), hosts, &script).unwrap();
    let mut observed = 0;
    loaded
        .run(&script, |actual| {
            observed += 1;
            assert!(reference.step(vec![]), "参考端第 {observed} 帧出错");
            let expected: Value = serde_json::from_str(&reference.snapshot()).unwrap();
            assert_eq!(actual["frame"], json!(observed));
            assert_eq!(actual["fault"], Value::Null);
            let keys = expected.as_object().unwrap().keys();
            let changed = keys
                .filter(|key| !same_value(&actual[*key], &expected[*key]))
                .collect::<Vec<_>>();
            assert!(changed.is_empty(), "第 {observed} 帧差异字段：{changed:?}");
            assert_eq!(
                actual.as_object().unwrap().len(),
                expected.as_object().unwrap().len()
            );
        })
        .unwrap();
    assert_eq!(observed, frames);
}
