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
fn reloaded_calls_reuse_word_and_place_slots() {
    let source = r#"
{"session":"call-slots","entry":"tick","layouts":{"i32":"I32","bool":"Bool"},"resources":{"total":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region add {"signature":{"params":[["place",{"Inout":"i32"}],["step",{"Value":"i32"}]],"result":"i32"},"slots":{"value":{"Value":"i32"}},"owner":null,"lower":null}
add.guard:0 ! GuardInout [["place"],false]
add.read:0 ! Read ["value","place"]
add.sum:0 ! Add ["value","value","step"]
add.write:0 ! Write ["place","value"]
add.out:0 - Return "value"
region tick {"signature":{"params":[],"result":"i32"},"slots":{"place":{"Inout":"i32"},"step":{"Value":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
tick.p:0 - Resource ["place","total"]
tick.a:0 - Int ["step",2]
tick.first:0 ! Call ["out","add",{"place":"place","step":"step"}]
tick.b:0 - Int ["step",3]
tick.second:0 ! Call ["out","add",{"place":"place","step":"step"}]
tick.out:0 - Return "out"
"#;
    let program: Program = source.trim().parse().unwrap();
    let code = compile(&program).unwrap();
    #[allow(unused_mut)]
    let mut reloaded = verify(&program, &code.bytes()).unwrap();
    #[cfg(feature = "portable")]
    reloaded.disable_portable();
    assert_eq!(reloaded.batch::<true>(3).unwrap().1, 15);
    assert_eq!(reloaded.batch::<true>(3).unwrap().1, reloaded.batch::<false>(3).unwrap().1);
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
        (
            text.replace("\"budget\": 100000", "\"budget\": 1"),
            Fault::Abandoned,
            "tick.16",
        ),
        (
            text.replace("\"fuel\": 100000", "\"fuel\": 2")
                .replace("\"owner\": null, \"lower\": null}\ntick.0", "\"owner\": \"mod\", \"lower\": null}\ntick.0"),
            Fault::FuelExhausted,
            "tick.16",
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

#[test]
fn fixed_resource_word_commit_and_rollback() {
    let text = r#"
{"session":"resource-word","entry":"main","layouts":{"i32":"I32","bool":"Bool","array":{"Array":"i32"},"inner":{"Record":{"word":"i32"}},"record":{"Record":{"child":"inner","items":"array"}}},"resources":{"root":["i32",0],"record":["record",{"child":{"word":1},"items":[2,3]}]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"scalar":{"Inout":"i32"},"record":{"Inout":"record"},"child":{"Inout":"inner"},"word":{"Inout":"i32"},"value":{"Value":"i32"}},"owner":null,"lower":null}
test:0 - Resource ["scalar","root"]
test:1 - Resource ["record","record"]
test:2 ! Field ["child","record","child"]
test:3 ! Field ["word","child","word"]
test:4 - Int ["value",77]
test:5 ! Write ["scalar","value"]
test:6 ! Write ["word","value"]
read:0 ! Read ["value","word"]
test:7 - Return "value"
"#;
    for (ending, rollback) in [("- Return \"value\"", false), ("! Todo", true)] {
        let program = text.replace("- Return \"value\"", ending).parse().unwrap();
        let code = compile(&program).unwrap();
        #[cfg(feature = "portable")]
        let code = { let mut code = code; code.disable_portable(); code };
        let meter = || faux_exec::reference::FrameMeter { budget: 8, fuel: 8 };
        let mut fast = code.simulation();
        let mut safe = code.simulation();
        let actual = fast.root::<true>("main", meter()).unwrap();
        assert_eq!(actual, safe.root::<false>("main", meter()).unwrap());
        assert_eq!(actual.is_err(), rollback);
        assert_eq!(fast.resources(), safe.resources());
        assert_eq!(fast.resources()["root"], if rollback { 0 } else { 77 });
        assert_eq!(fast.resources()["record"], json!({"child":{"word":if rollback { 1 } else { 77 }},"items":[2,3]}));
    }
    let rebound = text.replace("\"root\":[\"i32\",0]", "\"root\":[\"i32\",0],\"other\":[\"i32\",0]")
        .replace("test:5 ! Write", "rebind:0 - Resource [\"scalar\",\"other\"]\ntest:5 ! Write");
    let code = compile_text(&rebound).unwrap();
    #[cfg(feature = "portable")]
    let code = { let mut code = code; code.disable_portable(); code };
    let mut fast = code.simulation();
    fast.root::<true>("main", faux_exec::reference::FrameMeter { budget: 8, fuel: 8 }).unwrap().unwrap();
    assert_eq!(fast.resources()["root"], 0);
    assert_eq!(fast.resources()["other"], 77);
}

#[test]
fn fused_resource_add_preserves_live_slots_and_fault_site() {
    let text = r#"
{"session":"resource-add","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"root":["i32",3]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"place":{"Inout":"i32"},"old":{"Value":"i32"},"new":{"Value":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
locate:0 - Resource ["place","root"]
read:0 ! Read ["old","place"]
double:0 ! Add ["new","old","old"]
write:0 ! Write ["place","new"]
sum:0 ! Add ["result","old","new"]
end:0 - Return "result"
"#;
    for (initial, expected) in [(3, Some(6)), (i32::MAX, None)] {
        let source = text.replace("[\"i32\",3]", &format!("[\"i32\",{initial}]"));
        let code = compile_text(&source).unwrap();
        #[cfg(feature = "portable")]
        let code = { let mut code = code; code.disable_portable(); code };
        let meter = || faux_exec::reference::FrameMeter { budget: 8, fuel: 8 };
        let mut fast = code.simulation();
        let mut safe = code.simulation();
        let actual = fast.root::<true>("main", meter()).unwrap();
        assert_eq!(actual, safe.root::<false>("main", meter()).unwrap());
        assert_eq!(fast.resources(), safe.resources());
        assert_eq!(fast.resources()["root"], expected.unwrap_or(initial));
        if expected.is_none() {
            let failure = actual.unwrap_err();
            assert_eq!(failure.kind, Fault::Overflow);
            assert_eq!(failure.site.node, "double");
        } else {
            assert_eq!(code.batch::<true>(1).unwrap().1, 9);
        }
    }
}
