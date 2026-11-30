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
fn function_values_round_trip_the_core_encoding() {
    use faux::core::{Id, Op, Ty};
    use serde_json::{json, from_value, to_value};
    let owner = json!({"pkg":"t", "name":"outer"});
    let target = json!({"derived":{"owner":owner, "node":"e12"}});
    let identity: Id = from_value(target.clone()).unwrap();
    assert_eq!(identity.pkg, "t");
    assert_eq!(to_value(identity.clone()).unwrap(), target);
    assert_ne!(identity.key_name(), Id::named("t".into(), identity.key_name()).key_name());
    let nested = Id::derived(identity, "e3".into());
    assert_eq!(to_value(nested).unwrap(), json!({"derived":{"owner": target, "node":"e3"}}));
    assert_eq!(to_value(from_value::<Id>(owner.clone()).unwrap()).unwrap(), owner);

    let ty = json!({"fn":{
        "params":[{"ty":{"prim":{"name":"i32"}}, "mode":"inout"}],
        "result":{"prim":{"name":"bool"}},
        "effects":{"read":true,"write":true,"suspend":false},
        "escaping":true
    }});
    assert_eq!(to_value(from_value::<Ty>(ty.clone()).unwrap()).unwrap(), ty);
    for op in [json!({"makeFn":{"target":target}}), json!("callFn")] {
        assert_eq!(to_value(from_value::<Op>(op.clone()).unwrap()).unwrap(), op);
    }
}

#[test]
fn emits_function_types_in_signatures() {
    let dir = std::env::temp_dir().join(format!("faux-function-types-{}", std::process::id()));
    let source = faux::SourceFile {
        path: "test.fx".into(), is_mod: false,
        text: "module t : sim\nextern fn accept(callback: escaping sim fn(inout i32, ref bool) -> i32)".into(),
    };
    faux::emit::write(&[source], &dir).unwrap();
    let artifact = decode(&fs::read_to_string(dir.join("t.json")).unwrap()).unwrap();
    let faux::core::Ty::Fn(callback) = &artifact.decls[0].api.params[0].ty else { panic!("应当发射函数类型") };
    assert_eq!(callback.params.iter().map(|param| param.mode.clone()).collect::<Vec<_>>(), [faux::core::Mode::Inout, faux::core::Mode::Ref]);
    assert!(callback.escaping && callback.effects.read && callback.effects.write && !callback.effects.suspend);
    fs::remove_dir_all(dir).unwrap();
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
            let mut json: serde_json::Value = serde_json::from_str(&text).unwrap();
            if json.get("format").is_none() {
                continue;
            }
            let artifact = decode(&text).unwrap_or_else(|message| panic!("{}：{message}", path.display()));
            for import in json["imports"].as_array_mut().unwrap() {
                for usage in import["uses"].as_array_mut().unwrap() {
                    if let Some(counts) = usage.get_mut("wrap").and_then(|wrap| wrap.get_mut("downstreamCounts"))
                        && counts.is_array() {
                        *counts = serde_json::json!({"min": 0, "max": null});
                    }
                }
            }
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

#[test]
fn emit_artifacts_matches_disk_emission_in_memory() {
    let dir = std::env::temp_dir().join(format!("faux-mem-artifacts-{}", std::process::id()));
    let sources = [
        faux::SourceFile {
            path: "host.fx".into(),
            is_mod: false,
            text: "module host : sim\nphase p\nresource counter { n: i32 }\nfn step_val(a: i32, b: i32 = 2) -> i32 { a + b }\nsystem tick in p { world.counter.n = step_val(world.counter.n) }".into(),
        },
        faux::SourceFile {
            path: "addon.fx".into(),
            is_mod: true,
            text: "module addon : sim\npatch bump on host.step_val { around(a, b) { next(a, b) + 1 } }".into(),
        },
    ];
    let in_memory = faux::emit_artifacts(&sources).unwrap();
    faux::emit::write(&sources, &dir).unwrap();
    let from_disk = [
        decode(&fs::read_to_string(dir.join("host.json")).unwrap()).unwrap(),
        decode(&fs::read_to_string(dir.join("addon.json")).unwrap()).unwrap(),
    ];
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(in_memory, from_disk);
}
