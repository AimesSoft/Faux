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

#[cfg(feature = "portable")]
#[test]
fn whole_query_component_and_event_share_the_simulation_world() {
    use faux_exec::reference::{FrameMeter, Session};
    let source = r#"
{"session":"whole-world","entry":"main","layouts":{"i32":"I32","bool":"Bool","Ping":{"Record":{"n":"i32"}}},"resources":{},"components":{"data":"i32"},"installed":[[BORN,"data",3]],"before_resume":null,"budget":20,"fuel":10}
region main {"signature":{"params":[],"result":"i32"},"slots":{"cursor":{"QueryCursor":[[["data","Read"]],false]},"row":{"ReadOnly":"i32"},"place":{"Inout":"i32"},"ping":{"Value":"Ping"},"value":{"Value":"i32"},"one":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["value",0]
init:1 - Int ["one",1]
init:2 ! Component ["place",BORN,"data"]
init:3 - OpenQuery ["cursor",[["data","Read"]],false]
init:4 - AdvanceQuery ["cursor",[null,"row"],"done:0"]
row:0 ! Read ["value","row"]
row:1 ! Add ["value","value","one"]
row:2 ! Write ["place","value"]
row:3 - PackRecord ["ping",{"n":"value"}]
row:4 - Emit ["Ping","ping"]
done:0 - Return "value"
"#;
    for (born, entries) in [("1", 1), ("7", 0)] {
        let program: Program = source.replace("BORN", born).parse().unwrap();
        let code = faux_vm::compile(&program).unwrap();
        let mut fast = code.simulation();
        let mut reference = Session::new(&program).unwrap();
        let meter = || FrameMeter { budget: 20, fuel: 10 };
        reference.root("main", 0, false, meter()).unwrap().unwrap();
        fast.root::<true>("main", meter()).unwrap().unwrap();
        assert_eq!(fast.events(), reference.events);
        assert_eq!(fast.events().len(), 1);
        assert_eq!(fast.whole_entries(), entries);
        assert_eq!(fast.entities()[&born.parse::<u64>().unwrap()]["data"], serde_json::json!(4));
    }
}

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

#[cfg(feature = "portable")]
#[test]
fn whole_component_probes_preserve_missing_branch_and_value() {
    use faux_exec::reference::{FrameMeter, Session};
    let source = r#"
{"session":"whole-probe","entry":"main","layouts":{"i32":"I32","bool":"Bool","entity":"Entity","unit":{"Record":{}},"optional<entity>":{"Sum":{"some":"entity","none":"unit"}},"optional<i32>":{"Sum":{"some":"i32","none":"unit"}}},"resources":{"result":["i32",0]},"components":{"anchor":"i32","data":"i32"},"installed":[[1,"anchor",1]EXTRA],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"i32"},"slots":{"cursor":{"QueryCursor":[[["anchor","Read"]],false]},"entity":{"Value":"entity"},"probe":{"Value":"optional<i32>"},"found":{"Value":"bool"},"place":{"ReadOnly":"i32"},"out":{"Inout":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
start:0 - Int ["result",10]
start:1 - Resource ["out","result"]
start:2 - OpenQuery ["cursor",[["anchor","Read"]],false]
start:3 - AdvanceQuery ["cursor",["entity",null],"done:0"]
start:4 - ProbeComponent ["probe","entity","data"]
start:5 - IsCase ["found","probe","some"]
start:6 - Branch ["found","probe:0","missing:0"]
missing:0 - Int ["result",20]
probe:0 - ProbeComponentPlace ["place","entity","data",false,"done:0"]
probe:1 ! Read ["result","place"]
done:0 ! Write ["out","result"]
done:1 - Return "result"
"#;
    for (extra, expected) in [("", 20), (",[1,\"data\",37]", 37)] {
        let program: Program = source.replace("EXTRA", extra).parse().unwrap();
        let code = faux_vm::compile(&program).unwrap();
        let mut fast = code.simulation();
        let mut reference = Session::new(&program).unwrap();
        let meter = || FrameMeter { budget: 20, fuel: 20 };
        fast.root::<true>("main", meter()).unwrap().unwrap();
        reference.root("main", 0, false, meter()).unwrap().unwrap();
        let reference_value = reference.world.read(&faux_exec::model::Place {
            root: faux_exec::model::Root::Resource("result".into()), path: vec![],
        }).unwrap();
        assert_eq!(fast.resources()["result"], reference_value);
        assert_eq!(fast.resources()["result"], expected);
        assert_eq!(fast.whole_entries(), 1);
    }
}

#[test]
fn query_field_reinstall_keeps_the_original_fault_site() {
    use faux_exec::{model::Fault, reference::{FrameMeter, Session}};
    let text = r#"
{"session":"query-field","entry":"main","layouts":{"i32":"I32","bool":"Bool","entity":"Entity","Data":{"Record":{"n":"i32"}}},"resources":{},"components":{"data":"Data"},"installed":[[1,"data",{"n":3}]],"before_resume":null,"budget":20,"fuel":10}
region main {"signature":{"params":[],"result":"i32"},"slots":{"cursor":{"QueryCursor":[[["data","Write"]],false]},"row":{"Inout":"Data"},"entity":{"Value":"entity"},"field":{"Inout":"i32"},"record":{"Value":"Data"},"value":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["value",7]
init:1 - PackRecord ["record",{"n":"value"}]
init:2 - OpenQuery ["cursor",[["data","Write"]],false]
row:0 - AdvanceQuery ["cursor",["entity","row"],"done:0"]
REINSTALL_FIRST
field:0 ! Field ["field","row","n"]
REINSTALL_SECOND
write:0 ! Write ["field","value"]
read:0 ! Read ["value","field"]
done:0 - Return "value"
"#;
    let reinstall = r#"reinstall:0 ! Attach ["entity","data","record"]"#;
    for (before, after, read, site) in [
        ("", "", true, None), (reinstall, "", true, Some("field:0")), ("", reinstall, true, Some("write:0")),
        ("", "", false, None), (reinstall, "", false, Some("field:0")),
    ] {
        let text = text.replace("REINSTALL_FIRST", before).replace("REINSTALL_SECOND", after);
        let text = if read { text } else { text.replace("read:0 ! Read [\"value\",\"field\"]\n", "") };
        let program: Program = text.parse().unwrap();
        let code = faux_vm::compile(&program).unwrap();
        #[cfg(feature = "portable")]
        let code = { let mut code = code; code.disable_portable(); code };
        let mut fast = code.simulation();
        let mut reference = Session::new(&program).unwrap();
        let meter = || FrameMeter { budget: 20, fuel: 10 };
        let actual = fast.root::<true>("main", meter()).unwrap();
        let expected = reference.root("main", 0, false, meter()).unwrap();
        if let Some(site) = site {
            let actual = actual.unwrap_err();
            let expected = expected.unwrap_err();
            assert_eq!(actual.kind, Fault::InvalidLocation);
            assert_eq!(actual.site.to_string(), site);
            assert_eq!((actual.kind, actual.frame, actual.segment, actual.site),
                (expected.kind, expected.frame, expected.segment, expected.site));
        } else {
            actual.unwrap();
            expected.unwrap();
        }
        assert_eq!(fast.entities()[&1]["data"]["n"], if site.is_some() { 3 } else { 7 });
    }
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
