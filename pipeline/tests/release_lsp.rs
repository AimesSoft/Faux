//! 在没有原始项目的目录里通过真实 stdio 请求、预检，再把同一份变更交给装载器。
use faux::SourceFile;
use faux_pipeline::release::{Change, Release};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Child, ChildStdout, Command, Stdio},
};

struct Client {
    child: Child,
    output: BufReader<ChildStdout>,
    path: PathBuf,
}

impl Client {
    fn connect(release: &Release, name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("faux-lsp-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("当前.release");
        fs::write(&path, release.encode().unwrap()).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_faux-pipeline"))
            .current_dir(&dir)
            .args(["release", "lsp", "当前.release"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut client = Self {
            child,
            output,
            path,
        };
        let init = client.request("initialize", json!({"capabilities":{}}));
        let commands = init["result"]["capabilities"]["executeCommandProvider"]["commands"]
            .as_array()
            .unwrap();
        for cmd in [
            "faux.program",
            "faux.project",
            "faux.inspect",
            "faux.frames",
            "faux.preview",
        ] {
            assert!(commands.contains(&json!(cmd)));
        }
        client.notify("initialized");
        client
    }

    fn send(&mut self, body: &str) {
        let input = self.child.stdin.as_mut().unwrap();
        write!(input, "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        input.flush().unwrap();
    }

    fn notify(&mut self, method: &str) {
        self.send(&json!({"jsonrpc":"2.0","method":method,"params":{}}).to_string());
    }

    fn receive(&mut self) -> Value {
        let mut header = String::new();
        self.output.read_line(&mut header).unwrap();
        let len = header
            .strip_prefix("Content-Length: ")
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        header.clear();
        self.output.read_line(&mut header).unwrap();
        assert_eq!(header, "\r\n");
        let mut bytes = vec![0; len];
        self.output.read_exact(&mut bytes).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.send(
            &json!({"jsonrpc":"2.0","id":"请求","method":method,"params":params}).to_string(),
        );
        let answer = self.receive();
        assert_eq!(answer["jsonrpc"], "2.0");
        assert_eq!(answer["id"], "请求");
        answer
    }

    fn command(&mut self, command: &str, args: Value) -> Value {
        self.request(
            "workspace/executeCommand",
            json!({"command":command,"arguments":args}),
        )
    }

    fn finish(mut self) {
        let shutdown = self.request("shutdown", Value::Null);
        assert_eq!(shutdown.get("result"), Some(&Value::Null));
        self.notify("exit");
        assert!(self.child.wait().unwrap().success());
        fs::remove_dir_all(self.path.parent().unwrap()).unwrap();
    }
}

fn release(text: &str) -> Release {
    Release::compile(&[SourceFile {
        path: "不存在/例子.fox".into(),
        text: text.into(),
        is_mod: false,
    }])
    .unwrap()
}

fn step(base: &Release) -> Value {
    base.instantiate()
        .unwrap()
        .invoke("counter::step", &[json!(1)])
        .unwrap()
}

#[test]
fn source_queries_require_the_same_text_revision_and_preview_the_complete_writeback() {
    let mut file = SourceFile {
        path: "src/计数器.fox".into(),
        text: "module counter : sim\r\nfn step(n:i32) -> i32 { n + 1 }\r\n".into(),
        is_mod: false,
    };
    let first = Release::compile_project(std::slice::from_ref(&file)).unwrap();
    let mut client = Client::connect(&first, "project");
    let catalog = client.command("faux.program", json!([]));
    let version = &catalog["result"]["version"];
    let old = &catalog["result"]["projectRevision"];
    assert_eq!(old, first.project_revision().unwrap());
    file.text.insert_str(0, "// 移动后续字节位置\r\n");
    let current = first
        .with_project_files(std::slice::from_ref(&file), &Default::default(), &json!([]))
        .unwrap();
    assert_eq!(version, current.version());
    fs::write(&client.path, current.encode().unwrap()).unwrap();

    let source = current.project_revision().unwrap();
    let edits = json!([{"revise":"counter::step","body":"{ n + 5 }"}]);
    for query in [
        json!({"version":version,"edits":edits}),
        json!({"version":version,"projectRevision":old,"edits":edits}),
    ] {
        let stale = client.command("faux.preview", json!([query]));
        assert_eq!(stale["error"]["code"], -32801);
        assert_eq!(stale["error"]["data"]["projectRevision"], source);
    }
    let project = client.command(
        "faux.project",
        json!([{"version":version,"projectRevision":source}]),
    );
    assert_eq!(project["result"], current.project_info().unwrap());
    let preview = client.command(
        "faux.preview",
        json!([{
            "version":version, "projectRevision":source, "edits":edits
        }]),
    );
    let report = &preview["result"];
    let change: Change = serde_json::from_value(report["change"].clone()).unwrap();
    let next = current.derive(&change).unwrap();
    assert_eq!(step(&next), 6);
    assert_eq!(report["projectRevision"], source);
    assert_eq!(
        report["targetProjectRevision"],
        next.project_revision().unwrap()
    );
    let changed = &report["projectDiff"][0];
    assert_eq!(changed["path"], file.path);
    assert_eq!(changed["before"], file.text);
    assert_eq!(changed["after"], file.text.replace("n + 1", "n + 5"));
    assert_eq!(
        fs::read_to_string(&client.path).unwrap(),
        current.encode().unwrap()
    );
    client.finish();
}

#[test]
fn inspect_and_preview_against_the_version_in_the_editor() {
    let base = release("module counter : sim\nfn step(n:i32) -> i32 { n + 1 }");
    assert_eq!(step(&base), 2);
    let mut client = Client::connect(&base, "preview");
    let catalog = client.command("faux.program", json!([]));
    assert_eq!(catalog["result"], base.inspect("").unwrap());
    let edits = json!([{"add":"module growth : sim
fn scale(x:i32) -> i32 { x * 2 }
patch wrap on counter.step { around(n) { scale(next(n)) } }"}]);
    let a = client.command(
        "faux.preview",
        json!([{"version":base.version(),"edits":edits}]),
    );
    let change: Change = serde_json::from_value(a["result"]["change"].clone()).unwrap();
    let first = base.derive(&change).unwrap();
    assert_eq!(step(&first), 4);
    assert_eq!(a["result"]["candidate"], first.inspect("").unwrap());
    assert_eq!(a["result"]["impact"], base.impact(&first));
    assert_eq!(
        fs::read_to_string(&client.path).unwrap(),
        base.encode().unwrap()
    );

    fs::write(&client.path, first.encode().unwrap()).unwrap();
    let stale = client.command(
        "faux.preview",
        json!([{"version":base.version(),"edits":edits}]),
    );
    assert_eq!(stale["error"]["code"], -32801);
    assert_eq!(stale["error"]["data"]["version"], first.version());
    let version = first.version();
    let uses = client.command(
        "faux.inspect",
        json!([{"version":version,"name":"growth::scale"}]),
    );
    assert_eq!(uses["result"], first.inspect("growth::scale").unwrap());
    let key = &uses["result"]["uses"][0]["key"];
    let edits =
        json!([{"patch":"bonus::tip","target":"growth::wrap","key":key,"op":"add","value":3}]);
    let b = client.command(
        "faux.preview",
        json!([{"version":version,"edits":edits,"name":"bonus::tip"}]),
    );
    let change: Change = serde_json::from_value(b["result"]["change"].clone()).unwrap();
    let second = first.derive(&change).unwrap();
    assert_eq!(step(&second), 7);
    assert_eq!(
        b["result"]["candidate"],
        second.inspect("bonus::tip").unwrap()
    );
    let bad = json!([{"patch":"wrong::tip","target":"growth::scale","op":"replace","value":false}]);
    let answer = client.command("faux.preview", json!([{"version":version,"edits":bad}]));
    assert_eq!(answer["error"]["code"], -32803);
    assert_eq!(answer["error"]["data"]["version"], version);
    assert_eq!(
        fs::read_to_string(&client.path).unwrap(),
        first.encode().unwrap()
    );
    fs::write(&client.path, second.encode().unwrap()).unwrap();
    let frames = client.command(
        "faux.frames",
        json!([{"version":second.version(),"region":"counter::step"}]),
    );
    assert_eq!(
        frames["result"],
        second.inline_map("counter::step").unwrap()
    );
    assert_eq!(
        fs::read_dir(client.path.parent().unwrap()).unwrap().count(),
        1
    );
    client.finish();
}

#[test]
fn observed_writers_and_errors_keep_the_same_protocol_session() {
    let base = release(
        "module tally : sim
struct Row { n:i32 }
var row:Row = default
fn tick() { row.n += 1 }",
    );
    let mut client = Client::connect(&base, "observed");
    client.send("invalid");
    assert_eq!(client.receive()["error"]["code"], -32700);
    let bad = client.request("faux/unknown", Value::Null);
    assert_eq!(bad["error"]["code"], -32601);
    let name = "tally::Row.n";
    let missing = client.command("faux.inspect", json!([{"name":name}]));
    assert_eq!(missing["error"]["code"], -32602);
    let observation = base.observe("tally::tick", &[]).unwrap();
    let actual = client.command(
        "faux.inspect",
        json!([{"version":base.version(),"name":name,"observation":observation}]),
    );
    assert_eq!(
        actual["result"],
        base.inspect_observed(name, &observation).unwrap()
    );
    client.finish();
}

#[test]
fn ambiguous_revision_returns_checked_rebindings_for_the_exact_base_without_choosing() {
    let files = faux::library::complete(vec![SourceFile {
        path: "absent/counter.fox".into(),
        text: r#"module counter : sim
use std.program.*
fn step(n:i32)->i32 { n+1 }
fn preview(edits:Text)->Text { build_change(edits) }
fn review(edits:Text)->Text { preview_edits(edits,"") }"#
            .into(),
        is_mod: false,
    }]);
    let base=Release::compile(&files).unwrap().edit(&json!([
        {"add":"module growth : sim\nfn scale(n:i32)->i32 { n*2 }\npatch wrap on counter.step { around(n) { scale(next(n)) } }"},
        {"add":"module bonus : sim\npatch tip on growth.wrap at call scale { around(x) { next(x) * 3 } }"}
    ])).unwrap();
    let mut client = Client::connect(&base, "rebind");
    let version = base.version();
    for marked in [true, false] {
        let body = if marked {
            "{ let first = #left scale(next(n)); first + #right scale(n) }"
        } else {
            "{ let first = scale(next(n)); first + scale(n) }"
        };
        let mut edits = json!([{"revise":"growth::wrap","body":body}]);
        let response = client.command("faux.preview", json!([{"version":version,"edits":edits}]));
        assert_eq!(response["error"]["code"], -32803);
        let data = &response["error"]["data"];
        assert_eq!(data["version"], version);
        assert!(data["error"].as_str().unwrap().contains("2 处"));
        assert!(data.get("change").is_none());
        let from_program = base
            .instantiate()
            .unwrap()
            .invoke("counter::preview", &[json!(edits.to_string())])
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(from_program.as_str().unwrap()).unwrap(),
            *data
        );
        let root = client.path.parent().unwrap();
        fs::write(root.join("edits"), edits.to_string()).unwrap();
        let tool = Command::new(env!("CARGO_BIN_EXE_faux-pipeline"))
            .current_dir(root)
            .args(["release", "preview", "当前.release", "edits"])
            .output()
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&tool.stdout).unwrap(),
            *data
        );
        let report = &data["selectors"][0];
        assert_eq!(report["target"], "growth::wrap");
        assert_eq!(report["clause"], "bonus::tip");
        assert_eq!(
            report["origin"],
            base.inspect("bonus::tip").unwrap()["origin"]
        );
        let candidates = report["candidates"].as_array().unwrap();
        assert_eq!(candidates.len(), 2, "{report}");
        for (i, expected) in [14, 10].into_iter().enumerate() {
            let choice = &candidates[i];
            assert_eq!(choice["valid"], true, "{choice}");
            assert_eq!(choice["references"], json!(["growth::scale"]));
            if marked {
                assert_eq!(choice["key"], ["left", "right"][i]);
            } else {
                assert!(choice["key"].as_str().unwrap().starts_with('e'));
            }
            edits[0]["targets"] = choice["targets"].clone();
            let ready = client.command("faux.preview", json!([{"version":version,"edits":edits}]));
            let review = base
                .instantiate()
                .unwrap()
                .invoke("counter::review", &[json!(edits.to_string())])
                .unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(review.as_str().unwrap()).unwrap(),
                ready["result"]
            );
            let change: Change = serde_json::from_value(ready["result"]["change"].clone()).unwrap();
            let next = base.derive(&change).unwrap();
            assert_eq!(step(&next), expected);
        }
        assert_eq!(step(&base), 12);
        assert_eq!(
            fs::read_to_string(&client.path).unwrap(),
            base.encode().unwrap()
        );
    }
    client.finish();
}

#[test]
fn the_first_guard_use_selected_by_the_program_is_the_editable_lexical_site_in_the_editor() {
    let files = faux::library::complete(vec![SourceFile {
        path: "missing/quote.fox".into(),
        is_mod: false,
        text: r#"module counter : sim
use std.program.*
fn step(n:i32)->i32 { n+1 }
fn inspect(id:Text)->Text { inspect_definition(id) }
fn build(edits:Text)->Text { build_change(edits) }
fn impact(change:Text)->Text { analyze_change(change) }
fn propose(id:Text,amount:i32)->Text {
    let info=inspect_definition(id)
    let site=read_property(info,"/uses/0")
    patch_integer("more::add",read_property(site,"/owner"),read_property(site,"/key"),"add",amount)
}
fn adopt(change:Text)->i32 { request_adoption(change); step(1) }"#
            .into(),
    }]);
    let release = Release::compile(&files).unwrap();
    let a = release
        .edit(&json!([{"add":"module sale : sim
fn rate(n:i32)->i32 {n}
patch pair when #spot rate(1)==2 on counter.step {map(v){v*2},map(v){v+3}}"}]))
        .unwrap();
    let mut client = Client::connect(&a, "lexical-use");
    let mut instance = Release::decode(&a.encode().unwrap())
        .unwrap()
        .instantiate()
        .unwrap();
    let inspect = |text: Value| serde_json::from_str::<Value>(text.as_str().unwrap()).unwrap();
    let id = "sale::rate";
    let node = inspect(instance.invoke("counter::inspect", &[json!(id)]).unwrap());
    let editor = client.command("faux.inspect", json!([{"version":a.version(),"name":id}]));
    assert_eq!(editor["result"], node);
    let uses = node["uses"].as_array().unwrap();
    assert_eq!(uses.len(), 1, "{uses:?}");
    assert_eq!(uses[0]["owner"], "sale::pair");
    assert_eq!(uses[0]["key"], "spot");
    assert_eq!(uses[0]["kind"], "condition");
    let proposed = inspect(
        instance
            .invoke("counter::propose", &[json!(id), json!(1)])
            .unwrap(),
    );
    let steps = [
        (
            json!([{"patch":"more::add","target":"sale::pair","key":"spot","op":"add","value":1}]),
            2,
            10,
        ),
        (
            json!([{"patch":"later::again","target":"more::add","key":"$entry","op":"add","value":1}]),
            10,
            2,
        ),
        (json!([{"remove":"later"}]), 2, 10),
        (json!([{"remove":"more"}]), 10, 2),
    ];
    for (index, (edits, before, after)) in steps.into_iter().enumerate() {
        let current = instance.current_release().unwrap().clone();
        fs::write(&client.path, current.encode().unwrap()).unwrap();
        if index == 2 {
            let bad = json!([{"remove":"more"}]);
            let why = inspect(
                instance
                    .invoke("counter::build", &[json!(bad.to_string())])
                    .unwrap(),
            );
            let rejected = client.command(
                "faux.preview",
                json!([{"version":current.version(),"edits":bad}]),
            );
            assert_eq!(rejected["error"]["data"], why);
            assert!(why.get("error").is_some());
        }
        let from_code = inspect(
            instance
                .invoke("counter::build", &[json!(edits.to_string())])
                .unwrap(),
        );
        if index == 0 {
            assert_eq!(from_code, proposed);
        }
        let response = client.command(
            "faux.preview",
            json!([{"version":current.version(),"edits":edits}]),
        );
        assert_eq!(response["result"]["change"], from_code, "{response}");
        let changed = json!(from_code.to_string());
        let impact = inspect(
            instance
                .invoke("counter::impact", std::slice::from_ref(&changed))
                .unwrap(),
        );
        assert_eq!(response["result"]["impact"], impact);
        for affected in ["sale::pair", "sale::pair@2", "counter::step"] {
            assert!(
                impact["affected"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(affected)),
                "{impact}"
            );
        }
        assert_eq!(
            instance.invoke("counter::adopt", &[changed]).unwrap(),
            before
        );
        let next = instance.current_release().unwrap();
        assert_eq!(response["result"]["candidate"]["version"], next.version());
        assert_eq!(
            instance.invoke("counter::step", &[json!(1)]).unwrap(),
            after
        );
        assert_eq!(instance.invoke("sale::rate", &[json!(1)]).unwrap(), 1);
    }
    assert_eq!(instance.current_release().unwrap().version(), a.version());
    client.finish();
}

#[test]
fn previewing_a_withdrawal_gives_the_same_checked_moves_to_the_program_cli_and_editor() {
    let base=release("module counter : sim
use std.program.*
fn cost(n:i32)->i32{n+1}
fn step(n:i32)->i32{#price cost(n)*10}
fn preview(edits:Text)->Text{build_change(edits)}")
        .edit(&json!([
            {"add":"module growth : sim\nfn scale(n:i32)->i32{n*2}\npatch wrap on counter.step {around(n){#paid scale(next(n))}}"},
            {"add":"module bonus : sim\npatch tip on growth.wrap at #paid {around(n){next(n)+3}}"}
        ])).unwrap();
    let edits = json!([{"remove":"growth"}]);
    let mut client = Client::connect(&base, "withdraw");
    let reply = client.command(
        "faux.preview",
        json!([{"version":base.version(),"edits":edits}]),
    );
    let data = &reply["error"]["data"];
    let value = base
        .instantiate()
        .unwrap()
        .invoke("counter::preview", &[json!(edits.to_string())])
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(value.as_str().unwrap()).unwrap(),
        *data
    );
    let root = client.path.parent().unwrap();
    fs::write(root.join("edits"), edits.to_string()).unwrap();
    let tool = Command::new(env!("CARGO_BIN_EXE_faux-pipeline"))
        .current_dir(root)
        .args(["release", "preview", "当前.release", "edits"])
        .output()
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&tool.stdout).unwrap(),
        *data
    );
    let mut values = vec![];
    for candidate in data["selectors"][0]["candidates"].as_array().unwrap() {
        let change: Change = serde_json::from_value(candidate["change"].clone()).unwrap();
        values.push(step(&base.derive(&change).unwrap()));
    }
    assert_eq!(values, [json!(23), json!(50)]);
    assert_eq!(step(&base), 43);
    client.finish();
}

#[test]
fn simultaneous_conflicts_surface_the_same_reviewable_choices_in_each_tool() {
    let base = release("module counter : sim
use std.program.*
fn step(n:i32)->i32{#low cost(n)*10+#high cost(1)}
fn cost(n:i32)->i32{n+1}
fn preview(edits:Text)->Text{build_change(edits)}")
        .edit(&json!([{"add":"module rules : sim\npatch large on counter.step at #low {replace(x){7}}\npatch small on counter.step at #high {replace(x){4}}"}])).unwrap();
    let edits = json!([{"revise":"counter::step","body":"{#first cost(n)*100+#last cost(n+1)}"}]);
    let mut client = Client::connect(&base, "joint");
    let response = client.command(
        "faux.preview",
        json!([{"version":base.version(),"edits":edits}]),
    );
    let data = &response["error"]["data"];
    let from_program = base
        .instantiate()
        .unwrap()
        .invoke("counter::preview", &[json!(edits.to_string())])
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(from_program.as_str().unwrap()).unwrap(),
        *data
    );
    let root = client.path.parent().unwrap();
    fs::write(root.join("edits"), edits.to_string()).unwrap();
    let tool = Command::new(env!("CARGO_BIN_EXE_faux-pipeline"))
        .current_dir(root)
        .args(["release", "preview", "当前.release", "edits"])
        .output()
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&tool.stdout).unwrap(),
        *data
    );
    let mut results = vec![];
    for case in data["combinations"].as_array().unwrap() {
        let revised = &case["change"]["edits"];
        let ready = client.command(
            "faux.preview",
            json!([{"version":base.version(),"edits":revised}]),
        );
        assert_eq!(ready["result"]["change"], case["change"]);
        let change: Change = serde_json::from_value(case["change"].clone()).unwrap();
        results.push(step(&base.derive(&change).unwrap()).as_i64().unwrap());
    }
    results.sort();
    assert_eq!(results, [407, 704]);
    assert_eq!(step(&base), 74);
    client.finish();
}
