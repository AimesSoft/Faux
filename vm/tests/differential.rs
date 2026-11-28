use faux_exec::{ir::Program, model::Fault};
use faux_vm::{compile, compile_text, verify};
use serde_json::{Value, json};

#[test]
fn sample_budgets() {
    for text in [
        include_str!("../../exec/samples/default.exec"),
        include_str!("../../exec/samples/add.exec"),
        include_str!("../../exec/samples/array.exec"),
        include_str!("../../exec/samples/query.exec"),
        include_str!("../../exec/samples/fields.exec"),
        include_str!("../../exec/samples/reinsert.exec"),
        include_str!("../../exec/samples/whole.exec"),
    ] {
        let mut source: Program = text.parse().unwrap();
        for budget in 0..=8 {
            for fuel in 0..=2 {
                source.config.budget = budget;
                source.config.fuel = fuel;
                let code = compile(&source).unwrap();
                let slow = code.run_safe();
                let fast = code.run_fast();
                assert_eq!(
                    (&fast.trace, &fast.status, &fast.failure),
                    (&slow.trace, &slow.status, &slow.failure)
                );
                assert_eq!((slow.trace, slow.status), source.run().unwrap());
            }
        }
    }
}

#[test]
fn damaged_image() {
    let src: Program = include_str!("../../exec/samples/default.exec")
        .parse()
        .unwrap();
    let code = compile(&src).unwrap();
    let bytes = code.bytes();
    let mut seed = 1234567u32;
    for _ in 0..64 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let bogus = json!(seed);
        for kind in 0..5 {
            let mut image: Value = serde_json::from_slice(&bytes).unwrap();
            let func = image["funcs"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|f| f["name"] == "body")
                .unwrap();
            match kind {
                0 => func["ops"][1] = json!({"Jump":bogus}),
                1 => func["types"][0] = json!({"Value":format!("坏布局{seed}")}),
                2 => func["ops"][1] = json!({"Move":[0,bogus]}),
                3 => func["ops"][0] = json!({"Yield":bogus}),
                _ => func["ops"][4] = json!({"Return":bogus}),
            }
            assert!(verify(&src, &serde_json::to_vec(&image).unwrap()).is_err());
        }
    }
}

#[test]
fn workloads() {
    let results: Value = serde_json::from_str(include_str!("../../bench/results.json")).unwrap();
    for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/loads")).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        let code = compile_text(&text).unwrap();
        let safe = code.run_safe();
        let fast = code.run_fast();
        assert_eq!(
            (&safe.status, &safe.failure, &safe.trace),
            (&fast.status, &fast.failure, &fast.trace)
        );
        let name = path.file_stem().unwrap().to_str().unwrap();
        for count in 1..=17 {
            assert_eq!(
                code.batch::<true>(count).unwrap().1 as i64,
                results["checks"][name][count - 1].as_i64().unwrap(),
                "{name} 前缀 {count}"
            );
        }
    }
}

#[test]
fn first_failure() {
    let mut src: Program = include_str!("../../exec/samples/default.exec")
        .parse()
        .unwrap();
    src.config.budget = 0;
    src.config.fuel = 0;
    let failure = compile(&src).unwrap().run_fast().failure.unwrap();
    assert_eq!(
        (
            failure.kind,
            failure.frame,
            failure.segment,
            failure.site.to_string()
        ),
        (Fault::Abandoned, 0, 0, "args.default:1".into())
    );
}

#[test]
fn retry_suspended_layer() {
    let source: Program = include_str!("../../exec/samples/add.exec").parse().unwrap();
    let code = compile(&source).unwrap();
    let mut session = code.session();
    assert_eq!(
        session.advance().unwrap(),
        faux_exec::reference::Status::Suspended
    );
    let start = session.trace().len();
    let first = session.advance().unwrap_err();
    let expected = session.trace()[start..].to_vec();
    let stop = session.trace().len();
    assert_eq!(session.advance().unwrap_err(), first);
    assert_eq!(session.trace().len(), stop);
    assert_eq!(session.retry().unwrap_err(), first);
    assert_eq!(&session.trace()[stop..], expected);
}

#[test]
fn changed_move() {
    let text = include_str!("../../exec/samples/default.exec").replace(
        "effect:5 - Return \"v\"",
        "effect:5 - Copy [\"one\",\"v\"]\neffect:6 - Return \"one\"",
    );
    let source: Program = text.parse().unwrap();
    let code = compile(&source).unwrap();
    let bytes = code.bytes();
    let image = String::from_utf8(bytes).unwrap();
    assert!(image.contains("\"Move\":["));
    assert!(
        verify(
            &source,
            image.replace("\"Move\":[", "\"Copy\":[").as_bytes()
        )
        .is_err()
    );
    assert_eq!(code.run_fast().trace, source.run().unwrap().0);
}

#[test]
fn fused_map_fault_order() {
    let text = include_str!("../loads/map.exec");
    for (source, kind, node) in [
        (
            text.replace("[\"a\", \"i\", 13]", "[\"a\", \"i\", 2147483647]"),
            Fault::Overflow,
            "tick.21",
        ),
        (
            text.replace("\"budget\": 100000", "\"budget\": 140"),
            Fault::Abandoned,
            "tick.29",
        ),
    ] {
        let code = compile_text(&source).unwrap();
        let fast = code.batch::<true>(1).unwrap_err();
        let safe = code.batch::<false>(1).unwrap_err();
        assert_eq!(fast, safe);
        assert_eq!(fast.kind, kind);
        assert_eq!(fast.site.node, node);
    }
}
