use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::{Value, json};

fn source() -> Release {
    let host = "module queue : sim
var active:bool=false
fn step(n:i32)->i32 {active=n>0;n+1}";
    let extra = "module extra : sim
use queue.*
fn enabled()->bool {active}
patch raise when enabled() on step { map(r){r*2} }";
    let files = [host, extra]
        .into_iter()
        .enumerate()
        .map(|(index, text)| SourceFile {
            path: format!("missing/{index}.fox"),
            text: text.to_owned(),
            is_mod: index == 1,
        })
        .collect::<Vec<_>>();
    Release::compile(&files).unwrap()
}

// 旧编码中的 map 用读取 $result 作为未命中时的分支。原始语法和其余类型图保留原样。
fn prior(release: &Release) -> Value {
    let mut record: Value = serde_json::from_str(&release.encode().unwrap()).unwrap();
    let patch = &mut record["modules"][1]["patches"][0];
    let guard = patch.as_object_mut().unwrap().remove("when").unwrap();
    let body = &mut patch["body"];
    let chosen = body["root"].clone();
    let nodes = body["nodes"].as_array_mut().unwrap();
    let skip = (nodes.len() + 1).to_string();
    let root = (nodes.len() + 2).to_string();
    let site = json!({"pkg":"extra","file":"missing/1.fox","line":4,"column":25});
    let ty = json!({"prim":{"name":"i32"}});
    nodes.push(json!({"key":skip,"op":{"local":{"slot":"$result"}},"ty":ty,"access":"value","edges":[],"site":site,"tick":null}));
    nodes.push(
        json!({"key":root,"op":"branch","ty":ty,"access":"value","edges":[
        {"child":guard,"use":"read"},{"child":chosen,"use":"read"},{"child":skip,"use":"read"}
    ],"site":site,"tick":null}),
    );
    body["root"] = json!(root);
    record
}

#[test]
fn a_previous_conditional_release_can_reopen_revise_and_publish_again() {
    let current = source();
    let old = prior(&current);
    let restored = Release::decode(&old.to_string()).unwrap();
    assert_eq!(restored.version(), current.version());
    let changed = restored
        .edit(&json!([{"patch":"later::raise","target":"extra::raise","op":"add","value":4}]))
        .unwrap();
    for (program, second) in [(restored, 2), (changed, 6)] {
        let program = Release::decode(&program.encode().unwrap()).unwrap();
        let mut service = program.instantiate().unwrap();
        assert_eq!(service.invoke("queue::step", &[json!(1)]).unwrap(), 2);
        assert_eq!(service.invoke("queue::step", &[json!(0)]).unwrap(), second);
    }
}

#[test]
fn the_old_branch_its_edges_and_unrelated_declarations_are_checked_in_full() {
    let current = source();
    for variant in 0..5 {
        let mut record = prior(&current);
        let nodes = record["modules"][1]["patches"][0]["body"]["nodes"]
            .as_array_mut()
            .unwrap();
        let root = nodes.len() - 1;
        match variant {
            0 => nodes[root - 1]["op"]["local"]["slot"] = json!("other"),
            1 => nodes[root]["edges"].as_array_mut().unwrap().swap(1, 2),
            2 => nodes[root]["site"]["line"] = json!(9),
            3 => record["modules"][0]["decls"][0]["api"]["result"] = json!({"prim":{"name":"i32"}}),
            _ => record["modules"][1]["patches"][0]["advice"] = json!("around"),
        }
        assert!(Release::decode(&record.to_string()).is_err(), "{variant}");
    }
}
