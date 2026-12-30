mod support;

use faux::core::{decode, encode};
use std::{fs, path::Path};

#[test]
fn declaration_owns_default_forest() {
    let dir = std::env::temp_dir().join(format!("faux-forest-{}", std::process::id()));
    let source = faux::SourceFile { path: "test.fox".into(), is_mod: false, text: "module base : sim\nextern fn host(a:i32, b:i32?=a+1) -> i32\nfn local(a:i32=3)->i32 { a }".into() };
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
        path: "test.fox".into(), is_mod: false,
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
        support::runner(),
        faux::SourceFile {
            path: "host.fox".into(),
            is_mod: false,
            text: "module host : sim; use std.game.*\nphase p\nstruct CounterState { n: i32 }; var counter: CounterState = default\nfn step_val(a: i32, b: i32 = 2) -> i32 { a + b }\nsystem tick in p { counter.n = step_val(counter.n) }".into(),
        },
        faux::SourceFile {
            path: "addon.fox".into(),
            is_mod: true,
            text: "module addon : sim\npatch bump on host.step_val { around(a, b) { next(a, b) + 1 } }".into(),
        },
    ];
    let in_memory = faux::emit_artifacts(&sources).unwrap();
    faux::emit::write(&sources, &dir).unwrap();
    let from_disk = [
        decode(&fs::read_to_string(dir.join("std.game.json")).unwrap()).unwrap(),
        decode(&fs::read_to_string(dir.join("host.json")).unwrap()).unwrap(),
        decode(&fs::read_to_string(dir.join("addon.json")).unwrap()).unwrap(),
    ];
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(in_memory, from_disk);
}

#[test]
fn emits_while_and_while_let_loops() {
    let sources = [
        faux::SourceFile {
            path: "core.fox".into(),
            is_mod: false,
            text: include_str!("../../std/core.fox").into(),
        },
        faux::SourceFile {
            path: "while_test.fox".into(),
            is_mod: false,
            text: r#"
module t : sim
fn count(n: inout i32) -> i32 {
    var sum = 0
    while n > 0 {
        sum += n
        n -= 1
    }
    sum
}
fn drain(items: inout Array<i32>) -> i32 {
    var total = 0
    while let x = items.pop() {
        total += x
    }
    total
}
fn bounded(items: inout Array<i32>, limit: inout i32) -> i32 {
    var total = 0
    while limit > 0, let x = items.pop() {
        total += x
        limit -= 1
    }
    total
}
"#
            .into(),
        },
    ];
    let artifacts = faux::emit_artifacts(&sources).unwrap();
    let artifact = artifacts.iter().find(|a| a.pkg == "t").unwrap();
    let find_body = |name: &str| {
        artifact
            .decls
            .iter()
            .find(|decl| decl.id.name == name)
            .and_then(|decl| decl.body.as_ref())
            .unwrap()
    };

    let count_body = find_body("count");
    let loop_node = count_body
        .nodes
        .iter()
        .find(|n| matches!(n.op, faux::core::Op::Loop))
        .expect("while 应当发射 Op::Loop");
    assert!(loop_node.key.starts_with('s') && loop_node.key[1..].bytes().all(|b| b.is_ascii_digit()));
    assert!(count_body.nodes.iter().any(|n| matches!(n.op, faux::core::Op::Branch)));
    assert!(count_body.nodes.iter().any(|n| matches!(n.op, faux::core::Op::Brk { depth: 0 })));

    let drain_body = find_body("drain");
    let drain_loop = drain_body
        .nodes
        .iter()
        .find(|n| matches!(n.op, faux::core::Op::Loop))
        .expect("while let 应当发射 Op::Loop");
    assert!(drain_loop.key.starts_with('s'));
    assert!(drain_body
        .nodes
        .iter()
        .any(|n| matches!(n.op, faux::core::Op::Conditions { ref checks } if checks.len() == 1)));

    let bounded_body = find_body("bounded");
    assert!(bounded_body
        .nodes
        .iter()
        .any(|n| matches!(n.op, faux::core::Op::Conditions { ref checks } if checks.len() == 2)));
}

#[test]
fn emits_record_update_expression() {
    let source = faux::SourceFile {
        path: "update_test.fox".into(),
        is_mod: false,
        text: r#"
module t : sim
struct Point {
    x: i32 = 0
    y: i32 = 0
    tag: i32? = none
}
fn move_point(p: Point) -> Point {
    p with { x: 10, tag: 7 }
}
fn identity_point(p: Point) -> Point {
    p with {}
}
"#
        .into(),
    };
    let artifacts = faux::emit_artifacts(&[source]).unwrap();
    let artifact = &artifacts[0];
    let find_body = |name: &str| {
        artifact
            .decls
            .iter()
            .find(|decl| decl.id.name == name)
            .and_then(|decl| decl.body.as_ref())
            .unwrap()
    };

    let move_body = find_body("move_point");
    assert!(move_body.nodes.iter().any(|n| matches!(
        &n.op,
        faux::core::Op::Bind { slot } if slot.key.starts_with("update$") && slot.mode == faux::core::Mode::Inout
    )));
    assert!(move_body.nodes.iter().any(|n| matches!(&n.op, faux::core::Op::Field { name } if name == "x")));
    assert!(move_body.nodes.iter().any(|n| matches!(&n.op, faux::core::Op::Field { name } if name == "tag")));
    assert!(move_body.nodes.iter().any(|n| matches!(&n.op, faux::core::Op::Lift)));
    assert_eq!(
        move_body.nodes.iter().filter(|n| matches!(&n.op, faux::core::Op::Store)).count(),
        2
    );

    let id_body = find_body("identity_point");
    assert!(!id_body.nodes.iter().any(|n| matches!(&n.op, faux::core::Op::Store)));
}

#[test]
fn cyclic_patch_guards_report_a_conflict_and_shared_constants_are_not_cycles() {
    let source = |value: &str| faux::SourceFile {
        path: "conditional.fox".into(),
        is_mod: false,
        text: format!("module changes : sim
const flag:bool = {value}
const other:bool = flag
fn total()->i32 {{ 1 }}
patch maybe when flag and other on total {{ add 1 }}"),
    };
    for value in ["flag", "other"] {
        let file = source(value);
        let err = faux::emit_artifacts(&[file]).err().unwrap().join("\n");
        assert!(err.contains("循环依赖的常量 `flag`"), "{err}");
    }
    for (value, count) in [("false", 0), ("true", 1)] {
        let items = faux::emit_artifacts(&[source(value)]).unwrap();
        assert_eq!(items[0].patches.len(), count);
    }
}

#[test]
fn folded_away_clauses_still_have_targets_and_condition_dependencies() {
    let file = faux::SourceFile { path: "fee.fox".into(), is_mod: false, text:
        "module fees : sim
const active:bool = false
fn price(n:i32)->i32 { #amount (n+1) }
patch adjust when active on price at #amount { before {}, after {} }".into() };
    let files = faux::parse_sources(&[file]).unwrap();
    let (artifacts, conditions) = faux::emit_release(files.clone()).unwrap();
    assert_eq!(artifacts, faux::emit_syntax(files).unwrap());
    assert!(artifacts[0].patches.is_empty());
    let id = |name:&str| faux::core::Id::named("fees".into(),name.into());
    for name in ["adjust", "adjust@2"] {
        let condition = &conditions[&id(name)];
        assert_eq!(condition.enabled, Some(false));
        assert_eq!(condition.target.decl, id("price"));
        assert_eq!(condition.target.key, "amount");
        assert_eq!(condition.references, [id("active")]);
    }
}

#[test]
fn long_binary_chains_preserve_order_and_expression_anchors() {
    let mut text = String::from("module t : sim\nfn total(x:i32)->i32 { 1000");
    for _ in 0..250 {
        text.push_str(" - x");
    }
    text.push_str(" }");
    let files = [faux::SourceFile { path: "wide.fox".into(), text, is_mod: false }];
    let mut session = faux::run::Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
    let result = session.call("t.total", vec![faux::code::Value::Int(3)]).unwrap();
    assert_eq!(session.value_json(&result), "250");
    let modules = faux::emit_artifacts(&files).unwrap();
    let nodes = &modules[0].decls[0].body.as_ref().unwrap().nodes;
    let anchors: std::collections::BTreeSet<_> = nodes.iter().filter_map(|node| {
        matches!(&node.op, faux::core::Op::Binary { name } if name == "sub").then_some(&node.key)
    }).collect();
    assert_eq!(anchors.len(), 250);
}

#[test]
fn nested_calls_unary_operators_and_fields_use_the_same_expression_depth() {
    let n = 33;
    let text = format!("module t : sim
        struct Row {{ next:Row? }}
        fn step(x:i32)->i32 {{ x + 1 }}
        fn calls(x:i32)->i32 {{ {}x{} }}
        fn negations(x:bool)->bool {{ {}x }}
        fn fields(x:Row)->Row {{ x{} }}",
        "step(".repeat(n), ")".repeat(n), "not ".repeat(n), ".next!".repeat(n));
    let files = [faux::SourceFile { path: "nested.fox".into(), text, is_mod: false }];
    let modules = faux::emit_artifacts(&files).unwrap();
    assert_eq!(modules[0].decls.len(), 5);
}
