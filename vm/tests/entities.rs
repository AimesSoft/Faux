use faux_exec::ir::Program;
use faux_vm::{compile_text, verify};

const SOURCE: &str = r#"
{"session":"entities","entry":"main","layouts":{"i32":"I32","bool":"Bool","entity":"Entity","unit":{"Record":{}},"optional<entity>":{"Sum":{"some":"entity","none":"unit"}},"optional<i32>":{"Sum":{"some":"i32","none":"unit"}}},"resources":{},"components":{"count":"i32"},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region main {"signature":{"params":[],"result":"i32"},"slots":{"count":{"Value":"i32"},"entity":{"Value":"entity"},"cursor":{"EntityCursor":["count"]},"item":{"Value":"optional<entity>"},"probe":{"Value":"optional<i32>"},"query":{"QueryCursor":[[["count","Read"]],false]},"row":{"ReadOnly":"i32"}},"owner":null,"lower":null}
start:0 - Int ["count",13]
start:1 ! Spawn "entity"
start:3 ! Attach ["entity","count","count"]
start:4 - OpenEntities ["cursor",["count"]]
start:5 - OpenQuery ["query",[["count","Read"]],false]
start:6 - AdvanceQuery ["query",[null,"row"],"end:0"]
start:7 ! Read ["count","row"]
start:8 ! Attach ["entity","count","count"]
start:9 - AdvanceEntity ["item","cursor"]
start:10 - ProbeComponent ["probe","entity","count"]
start:11 - Destroy "entity"
start:12 - ProbeComponent ["probe","entity","count"]
end:0 - Return "count"
"#;

#[test]
fn frozen_installations_and_query_rows() {
    let source: Program = SOURCE.parse().unwrap();
    let code = compile_text(SOURCE).unwrap();
    verify(&source, &code.bytes()).unwrap();
    let expected = source.run().unwrap();
    let fast = code.run_fast();
    let safe = code.run_safe();
    assert_eq!((fast.trace, fast.status), expected);
    assert_eq!((safe.trace, safe.status), expected);
    assert!(
        expected
            .0
            .iter()
            .any(|line| line.contains("AdvanceEntity {\"none\":{}}"))
    );
    let mut damaged: serde_json::Value = serde_json::from_slice(&code.bytes()).unwrap();
    damaged["funcs"][0]["ops"][4]["OpenQuery"][1][0][0] = "missing".into();
    assert!(
        code.check_cache(&serde_json::to_vec(&damaged).unwrap())
            .is_err()
    );
}

#[test]
fn detach_invalidates_cached_candidates() {
    let text = SOURCE.replace(
        "start:8 ! Attach [\"entity\",\"count\",\"count\"]",
        "start:8 ! DetachEntity [\"entity\",\"count\"]",
    );
    let source: Program = text.parse().unwrap();
    let code = compile_text(&text).unwrap();
    let expected = source.run().unwrap();
    let fast = code.run_fast();
    let safe = code.run_safe();
    assert_eq!((fast.trace, fast.status), expected);
    assert_eq!((safe.trace, safe.status), expected);
}

#[test]
fn reopened_query_sees_new_installation() {
    let text = SOURCE
        .replace("\"row\":{\"ReadOnly\":\"i32\"}", "\"row\":{\"ReadOnly\":\"i32\"},\"fresh\":{\"EntityCursor\":[\"count\"]}")
        .replace("start:10 - ProbeComponent", "start:10 - OpenEntities [\"fresh\",[\"count\"]]\nstart:13 - AdvanceEntity [\"item\",\"fresh\"]\nstart:14 - ProbeComponent");
    let expected = text.parse::<Program>().unwrap().run().unwrap();
    let code = compile_text(&text).unwrap();
    for result in [code.run_fast(), code.run_safe()] {
        assert_eq!((result.trace, result.status), expected);
    }
    assert!(expected.0.iter().any(|line| line.contains("AdvanceEntity {\"some\":")));
}

#[test]
fn paired_query_preserves_omitted_and_optional_bindings() {
    let text = r#"
{"session":"pairs","entry":"main","layouts":{"i32":"I32","bool":"Bool","entity":"Entity","unit":{"Record":{}},"optional<i32>":{"Sum":{"some":"i32","none":"unit"}}},"resources":{},"components":{"a":"i32","b":"i32","extra":"i32","skip":"i32"},"installed":[],"before_resume":null,"budget":32,"fuel":32}
region main {"signature":{"params":[],"result":"i32"},"slots":{"value":{"Value":"i32"},"left":{"Value":"entity"},"right":{"Value":"entity"},"query":{"QueryCursor":[[["a","Read"],["skip","Without"],["extra","Optional"],["b","Read"]],true]},"present":{"Value":"optional<i32>"},"absent":{"Value":"optional<i32>"},"row":{"ReadOnly":"i32"}},"owner":null,"lower":null}
start:0 - Int ["value",17]
start:1 ! Spawn "left"
start:3 ! Spawn "right"
start:5 ! Attach ["left","a","value"]
start:6 ! Attach ["left","b","value"]
start:7 ! Attach ["left","extra","value"]
start:8 ! Attach ["right","a","value"]
start:9 - Int ["value",23]
start:10 ! Attach ["right","b","value"]
start:11 - OpenQuery ["query",[["a","Read"],["skip","Without"],["extra","Optional"],["b","Read"]],true]
start:12 - AdvanceQuery ["query",[null,null,"present",null,"right",null,"absent","row"],"end:0"]
start:13 - Int ["value",0]
start:14 ! Read ["value","row"]
end:0 - Return "value"
"#;
    let expected = text.parse::<Program>().unwrap().run().unwrap();
    let code = compile_text(text).unwrap();
    for result in [code.run_fast(), code.run_safe()] {
        assert_eq!((result.trace, result.status), expected);
    }
    assert!(expected.0.iter().any(|line| line.contains("Read 23")));
}
