use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

struct App(PathBuf);
impl Drop for App {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl App {
    fn from_source(test: &str, source: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("faux-live-cli-{test}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let app = App(dir);
        fs::write(app.0.join("main.fox"), source).unwrap();
        let report = app.cmd(&["build", "base", "main.fox"]);
        assert_eq!(report["bytecode"], json!({}));
        assert_eq!(report["compiled"], json!([]));
        fs::remove_file(app.0.join("main.fox")).unwrap();
        fs::remove_dir_all(app.0.join("cache")).unwrap();
        app
    }

    fn tool(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_faux-live"));
        cmd.current_dir(&self.0).args(["--cache", "cache"]);
        cmd
    }

    fn cmd(&self, args: &[&str]) -> Value {
        let result = self.tool().args(args).output().unwrap();
        assert!(
            result.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice(&result.stdout).unwrap()
    }

    fn run(&self, profile: &str, dir: &str, actions: &[Value], ok: bool) -> Vec<Value> {
        self.stream(profile, &["run", dir], actions, ok)
    }

    fn stream(&self, profile: &str, args: &[&str], actions: &[Value], ok: bool) -> Vec<Value> {
        let mut child = self
            .tool()
            .args(["--profile", profile])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        for action in actions {
            writeln!(input, "{action}").unwrap();
        }
        drop(input);
        let output = child.wait_with_output().unwrap();
        assert_eq!(
            output.status.success(),
            ok,
            "{} {}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        );
        let rows: Vec<Value> = std::str::from_utf8(&output.stdout)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(rows.len(), actions.len());
        rows
    }
}

#[test]
fn self_edit_restart_continue_editing_and_republish_without_the_project() {
    let app = App::from_source("edit", include_str!("../../examples/evolving/self_edit.fox"));
    let score = json!({"op":"call","entry":"notebook::score","args":[1]});
    let before = app.cmd(&["inspect", "base", "notebook::score"]);
    let base = fs::read(app.0.join("base/release.json")).unwrap();
    let first = app.run(
        "interpreter",
        "base",
        &[
            json!({"op":"call","entry":"notebook::revise","args":[3]}),
            json!({"op":"call","entry":"notebook::status"}),
            score.clone(),
            json!({"op":"report"}),
            json!({"op":"export","dir":"derived"}),
        ],
        true,
    );
    assert_eq!(first[0]["start"]["version"], before["version"]);
    assert_eq!(first[0]["result"], 2);
    assert_eq!(first[0]["generation"], 1);
    assert_eq!(first[1]["result"], "Adopted");
    assert_eq!(first[2]["result"], 5);
    assert!(
        first[3]["result"]["bytecode"]["notebook::score"]
            .as_u64()
            .unwrap()
            > 0
    );
    let info = app.cmd(&["inspect", "derived", "extra::bonus"]);
    assert_eq!(info["version"], first[0]["version"]);
    let literal = info["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["op"]["lit"]["v"] == 3)
        .unwrap();
    let edit = json!({"op":"prepare","change":[{"patch":"further::adjust","target":"extra::bonus","key":literal["key"],"op":"replace","value":8}]});
    let second = app.run(
        "jit",
        "derived",
        &[
            score.clone(),
            edit,
            json!({"op":"preview"}),
            json!({"op":"adopt"}),
            score.clone(),
            json!({"op":"archive","path":"portable.json"}),
            json!({"op":"republish","dir":"fresh"}),
        ],
        true,
    );
    assert_eq!(second[0]["result"], 5);
    assert_eq!(second[0]["generation"], 0);
    assert_eq!(second[1]["result"]["impact"]["base"], info["version"]);
    assert!(
        second[1]["result"]["report"]["compiled"]
            .as_array()
            .unwrap()
            .contains(&json!("notebook::score"))
    );
    assert_eq!(second[2]["status"], "Previewed");
    assert_eq!(second[3]["status"], "Adopted");
    assert_eq!(second[4]["result"], 10);
    assert_eq!(
        second[4]["version"],
        second[1]["result"]["impact"]["target"]
    );
    let imported = app.cmd(&["import", "imported", "portable.json"]);
    assert_eq!(imported["version"], second[4]["version"]);
    let report = app.cmd(&["--profile", "interpreter", "report", "fresh"]);
    assert_eq!(report["version"], imported["version"]);
    assert_eq!(report["bytecode"], json!({}));
    assert_eq!(report["compiled"], json!([]));
    assert_eq!(
        app.run("interpreter", "fresh", &[score], true)[0]["result"],
        10
    );
    assert_eq!(fs::read(app.0.join("base/release.json")).unwrap(), base);
}

#[test]
fn command_stream_survives_fault_stale_and_blocked_adoption() {
    let source = "module store : sim
var total:i32 = 2
fn tick() { total += 1 }
fn bad() { tick(); total = 1 / (total-total) }
task wait() { yield; tick() }";
    let app = App::from_source("state", source);
    let prepare = json!({"op":"prepare","change":[{"add":"module newunit : sim\nfn convert(n:i32) -> i32 { n*10 }"}],"migration":[{"convert":["store::total","store::total","newunit::convert"]}]});
    let adopt = json!({"op":"adopt"});
    let ops = [
        json!({"op":"call","entry":"store::bad"}),
        prepare.clone(),
        json!({"op":"preview"}),
        json!({"op":"call","entry":"store::tick"}),
        adopt.clone(),
        json!({"op":"call","entry":"store::wait"}),
        prepare,
        adopt.clone(),
        json!({"op":"drain"}),
        adopt,
        json!({"op":"snapshot"}),
    ];
    let rows = app.run("interpreter", "base", &ops, false);
    assert_eq!(rows[0]["status"], "Fault");
    assert_eq!(rows[2]["result"]["resources"]["store::total"], 20);
    assert_eq!(rows[4]["status"], "Stale");
    assert_eq!(rows[5]["status"], "Suspended");
    assert_eq!(rows[7]["status"], "Blocked");
    assert!(!rows[7]["blockers"].as_array().unwrap().is_empty());
    assert_eq!(rows[9]["status"], "Adopted");
    assert_eq!(rows[10]["generation"], 1);
    assert_eq!(rows[10]["result"]["resources"]["store::total"], 40);
}

#[test]
fn checkpoint_requires_drain_and_restarts_only_the_bound_version() {
    let app = App::from_source(
        "checkpoint",
        include_str!("../../examples/evolving/self_edit.fox"),
    );
    let save = json!({"op":"checkpoint","path":"saved.json"});
    let rows = app.run(
        "interpreter",
        "base",
        &[
            json!({"op":"call","entry":"notebook::change_after_wait","args":[9]}),
            save.clone(),
            json!({"op":"drain"}),
            json!({"op":"export","dir":"edited"}),
            save,
        ],
        false,
    );
    assert_eq!(rows[0]["status"], "Suspended");
    assert_eq!(rows[1]["status"], "Blocked");
    assert_eq!(rows[2]["generation"], 1);
    assert_eq!(rows[4]["status"], "Checkpointed");
    let stale = app
        .tool()
        .args(["resume", "base", "saved.json"])
        .output()
        .unwrap();
    assert!(!stale.status.success());
    let mut corrupt: Value =
        serde_json::from_slice(&fs::read(app.0.join("saved.json")).unwrap()).unwrap();
    corrupt["mail"]["last"] = json!(u64::MAX);
    fs::write(app.0.join("corrupt.json"), corrupt.to_string()).unwrap();
    let invalid = app
        .tool()
        .args(["resume", "edited", "corrupt.json"])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("变更请求序号"));
    let path = app.0.join("read.jsonl");
    fs::write(
        path,
        r#"{"op":"call","entry":"notebook::status"}
{"op":"call","entry":"notebook::score","args":[1]}
"#,
    )
    .unwrap();
    let resumed = app
        .tool()
        .args([
            "--profile",
            "jit",
            "resume",
            "edited",
            "saved.json",
            "read.jsonl",
        ])
        .output()
        .unwrap();
    assert!(
        resumed.status.success(),
        "{}",
        String::from_utf8_lossy(&resumed.stderr)
    );
    let results = std::str::from_utf8(&resumed.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(results[0]["generation"], 1);
    assert_eq!(results[0]["result"], "Adopted");
    assert_eq!(results[1]["result"], 11);
}

#[test]
fn background_selection_keeps_old_requests_live_until_explicit_adoption() {
    let app = App::from_source(
        "async",
        "module stats : sim
var total:i32 = 0
fn step()->i32 { 1 }
fn advance()->i32 { total += step(); total }",
    );
    let step = json!({"op":"call","entry":"stats::advance"});
    for profile in ["interpreter", "jit"] {
        let rows = app.run(profile, "base", &[
            json!({"op":"prepare","background":true,"change":[{"add":"module fast : sim\npatch raise on stats.step { replace() { 5 } }"}]}),
            step.clone(),
            json!({"op":"ready"}),
            step.clone(),
            json!({"op":"finish"}),
            step.clone(),
            json!({"op":"adopt"}),
            step.clone(),
        ], true);
        assert_eq!(rows[0]["status"], "Preparing");
        assert!(rows[2]["result"].is_boolean());
        assert_eq!(rows[4]["status"], "Prepared");
        assert_eq!(rows[0]["result"], rows[4]["result"]["impact"]);
        for (i, n) in [(1, 1), (3, 2), (5, 3), (7, 8)] {
            assert_eq!(rows[i]["result"], n);
            assert_eq!(rows[i]["generation"], u64::from(i == 7));
        }
    }
}

#[test]
fn panel_observes_committed_inputs_and_the_same_inline_map_as_the_cli() {
    let app = App::from_source("observe", include_str!("../../examples/evolving/panel.fox"));
    let field = "panel::State.input";
    let inspect = json!({"op":"inspect","id":field});
    let rows = app.run(
        "interpreter",
        "base",
        &[
            json!({"op":"observe","field":field,"limit":2}),
            json!({"op":"call","entry":"panel::edit","args":["abc"]}),
            json!({"op":"call","entry":"panel::edit","args":["abc"]}),
            inspect.clone(),
            json!({"op":"frames","region":"panel::edit"}),
            json!({"op":"observe","field":field,"limit":0}),
            inspect,
        ],
        true,
    );
    let window = &rows[3]["result"]["writers"]["observed"];
    assert_eq!(window["segments"][0]["writes"][0]["after"], "abc");
    assert_eq!(window["segments"][1]["writes"], json!([]));
    assert_eq!(rows[4]["result"]["version"], window["version"]);
    assert_eq!(rows[4]["result"]["frames"][0]["region"], "panel::edit");
    assert_eq!(rows[4]["result"]["backend"], "aot");
    assert_eq!(rows[4]["result"]["flavor"], "selected");
    let selected = &rows[3]["result"]["selectedImplementations"];
    assert_eq!(selected["executionId"], rows[4]["result"]["executionId"]);
    assert!(
        selected["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["region"] == "panel::edit"
                && entry["backend"] == "aot"
                && entry["frames"][0]["region"] == "panel::edit")
    );
    assert!(rows[6]["result"]["writers"]["observed"].is_null());
}

#[test]
fn command_replies_deliver_each_committed_request_once() {
    let app = App::from_source(
        "outbox",
        "module service : sim
extern fn record(n:i32)
fn send() { record(1); record(2) }
fn failed(n:i32)->i32 { record(3); 1/n }
task wait() { record(4); yield; record(5) }",
    );
    for profile in ["interpreter", "jit"] {
        let rows = app.run(
            profile,
            "base",
            &[
                json!({"op":"call","entry":"service::send"}),
                json!({"op":"call","entry":"service::failed","args":[0]}),
                json!({"op":"call","entry":"service::wait"}),
                json!({"op":"drain"}),
                json!({"op":"checkpoint","path":"saved.json"}),
            ],
            false,
        );
        assert_eq!(
            rows[0]["requests"],
            json!([{"call":"service::record","args":[1]},{"call":"service::record","args":[2]}])
        );
        let layout = json!({"params":["i32"],"result":"unit"});
        assert_eq!(rows[0]["requestLayouts"], json!([layout, layout]));
        assert_eq!(rows[1]["status"], "Fault");
        assert_eq!(rows[1]["requests"], json!([]));
        assert_eq!(rows[1]["requestLayouts"], json!([]));
        assert_eq!(
            rows[2]["requests"],
            json!([{"call":"service::record","args":[4]}])
        );
        assert_eq!(
            rows[3]["requests"],
            json!([{"call":"service::record","args":[5]}])
        );
        assert_eq!(rows[4]["status"], "Checkpointed");
        assert_eq!(rows[4]["requests"], json!([]));
    }
}

#[test]
fn committed_saves_keep_their_snapshot_and_version_and_cannot_escape_a_trial() {
    let app = App::from_source(
        "save-outbox",
        r#"module std.shell : sim
extern struct SaveSlot
extern unique struct SaveTicket
extern struct WorldSnapshot
extern fn SaveSlot.custom(path:Text)->SaveSlot
extern fn snapshot()->WorldSnapshot
extern fn save_ticket(slot:SaveSlot)->SaveTicket
extern fn write_save(ticket:own SaveTicket, slot:SaveSlot, state:WorldSnapshot)
var n:i32 = 0
fn save()->i32 {
    n += 1
    let slot=SaveSlot.custom("early")
    let before=snapshot()
    n += 10
    with t=save_ticket(slot) { write_save(move t,slot,before) }
    with t=save_ticket(slot) { write_save(move t,SaveSlot.custom("wrong"),snapshot()) }
    n
}
fn bad() { save(); n=1/(n-n) }"#,
    );
    let change = r#"module extra : sim
use std.program.*
use std.shell.{SaveSlot,save_ticket,write_save,snapshot}
fn save() {
    let slot=SaveSlot.custom("extra")
    with t=save_ticket(slot) { write_save(move t,slot,snapshot()) }
}
fn withdraw(edits:Text) {
    let _=request_adoption(build_change(edits))
    save()
}"#;
    let remove = json!([{"remove":"extra"}]).to_string();
    for profile in ["interpreter", "jit"] {
        let rows = app.run(
            profile,
            "base",
            &[
                json!({"op":"call","entry":"std.shell::save"}),
                json!({"op":"checkpoint","path":"saved.json"}),
                json!({"op":"call","entry":"std.shell::bad"}),
                json!({"op":"prepare","change":[{"add":change}]}),
                json!({"op":"trial","name":"lab","replay":[]}),
                json!({"op":"trialCall","name":"lab","entry":"extra::save"}),
                json!({"op":"promote","name":"lab"}),
                json!({"op":"adopt"}),
                json!({"op":"call","entry":"extra::withdraw","args":[remove]}),
                json!({"op":"snapshot"}),
            ],
            false,
        );
        assert_eq!(rows[0]["result"], 11);
        assert_eq!(rows[1]["status"], "Checkpointed");
        assert_eq!(rows[2]["status"], "Fault");
        assert_eq!(rows[5]["status"], "Unavailable");
        assert_eq!(rows[6]["status"], "Unavailable");
        assert_eq!(rows[6]["generation"], 0);
        assert_eq!(rows[7]["status"], "Adopted");
        assert_eq!(rows[8]["generation"], 2);
        assert_ne!(rows[8]["start"]["version"], rows[8]["version"]);
        assert_eq!(rows[9]["result"]["resources"]["std.shell::n"], 11);
        for (i, row) in rows.iter().enumerate() {
            if !matches!(i, 0 | 8) {
                assert!(row.get("saves").is_none(), "{row}");
            }
            assert!(row["trial"].get("saves").is_none());
        }
        assert_eq!(rows[0]["saves"].as_array().unwrap().len(), 2);
        let refused = &rows[0]["saves"][1];
        assert_eq!(refused["commit"], 1);
        assert_eq!(refused["index"], 1);
        assert_eq!(refused["issued"], "early");
        assert_eq!(refused["slot"], "wrong");
        assert!(refused["snapshot"].is_null());
        assert!(refused["error"].is_string());
        assert_eq!(rows[8]["saves"].as_array().unwrap().len(), 1);
        for (i, slot, n, commit) in [(0, "early", "1", 1), (8, "extra", "11", 2)] {
            let saved = &rows[i]["saves"][0];
            assert_eq!(saved["version"], rows[i]["start"]["version"]);
            assert_eq!(saved["generation"], rows[i]["start"]["generation"]);
            assert_eq!(saved["commit"], commit);
            assert_eq!(saved["index"], 0);
            assert_eq!(saved["issued"], slot);
            assert_eq!(saved["slot"], slot);
            assert!(saved["error"].is_null());
            assert_eq!(saved["format"], "fauxsave-v1");
            let world: faux_vm::save::SaveData =
                serde_json::from_str(saved["snapshot"].as_str().unwrap()).unwrap();
            let value = world
                .resources
                .iter()
                .find(|r| r.name == "std.shell.n")
                .unwrap();
            assert_eq!(json!(value.value), json!({"Int":n}));
        }
        let resumed = app.stream(
            profile,
            &["resume", "base", "saved.json"],
            &[json!({"op":"call","entry":"std.shell::save"})],
            true,
        );
        assert_eq!(resumed[0]["result"], 22);
        assert_eq!(resumed[0]["saves"][0]["commit"], 2);
    }
}

#[test]
fn queued_signatures_are_from_the_actual_site_even_if_the_arguments_are_identical() {
    let app = App::from_source(
        "generic-outbox",
        "module service : sim
extern fn post<T>(n:T)
extern fn empty<T>()->T
struct Local {}
fn send(n:i32) { post(n); let a:Local=empty() }",
    );
    let edit = "module update : sim
use service.*
use std.program.*
struct Remote {}
fn both(n:i32,m:i64) { send(n); post(m); let b:Remote=empty() }
fn withdraw(n:i64,edits:Text) {
    let _=request_adoption(build_change(edits))
    post(n)
}";
    let remove = json!([{"remove":"update"}]).to_string();
    for profile in ["interpreter", "jit"] {
        let rows = app.run(
            profile,
            "base",
            &[
                json!({"op":"prepare","change":[{"add":edit}]}),
                json!({"op":"adopt"}),
                json!({"op":"call","entry":"update::both","args":[1,1]}),
                json!({"op":"call","entry":"update::withdraw","args":[1,remove]}),
            ],
            true,
        );
        assert_eq!(rows[2]["start"]["generation"], 1);
        assert_eq!(rows[3]["start"]["version"], rows[2]["version"]);
        assert_eq!(rows[3]["start"]["generation"], 1);
        assert_eq!(rows[3]["generation"], 2);
        assert_ne!(rows[3]["version"], rows[3]["start"]["version"]);
        assert_eq!(
            rows[3]["requestLayouts"],
            json!([{"params":["i64"],"result":"unit"}])
        );
        let first = json!({"call":"service::post","args":[1]});
        assert_eq!(rows[3]["requests"], json!([first]));
        let second = json!({"call":"service::empty","args":[]});
        assert_eq!(rows[2]["requests"], json!([first, second, first, second]));
        let local = &rows[2]["requestLayouts"][1]["schema"];
        let remote = &rows[2]["requestLayouts"][3]["schema"];
        assert!(local.is_string() && remote.is_string() && local != remote);
        assert_eq!(
            rows[2]["requestLayouts"],
            json!([
                {"params":["i32"],"result":"unit"},
                {"params":[],"result":"service::Local","schema":local},
                {"params":["i64"],"result":"unit"},
                {"params":[],"result":"update::Remote","schema":remote}
            ])
        );

        // 用另一进程领取的实际请求重放同一候选。两次 empty 均返回 {}，
        // 颠倒它们必须在第二项停止，不能跳到签名相符的较晚记录。
        let replay: Vec<_> = rows[2]["requests"]
            .as_array()
            .unwrap()
            .iter()
            .zip(rows[2]["requestLayouts"].as_array().unwrap())
            .map(|(item, layout)| {
                json!({"entry":item["call"],"args":item["args"],"layout":layout,"result":{"Ok":{}}})
            })
            .collect();
        let mut reversed = replay.clone();
        reversed.swap(1, 3);
        let branch = app.run(
            profile,
            "base",
            &[
                json!({"op":"prepare","change":[{"add":edit}]}),
                json!({"op":"trial","name":"bad","replay":reversed}),
                json!({"op":"trialCall","name":"bad","entry":"update::both","args":[1,1]}),
                json!({"op":"promote","name":"bad"}),
                json!({"op":"trial","name":"good","replay":replay}),
                json!({"op":"trialCall","name":"good","entry":"update::both","args":[1,1]}),
                json!({"op":"promote","name":"good"}),
            ],
            false,
        );
        assert_eq!(branch[2]["status"], "Unavailable");
        assert_eq!(branch[2]["trial"]["remaining"], 3);
        assert_eq!(branch[3]["status"], "Unavailable");
        assert_eq!(branch[5]["status"], "Returned");
        assert_eq!(branch[5]["trial"]["remaining"], 0);
        assert_eq!(branch[6]["version"], rows[2]["version"]);
        assert_eq!(branch[6]["generation"], 1);
        assert!(branch.iter().all(|reply| reply["requests"] == json!([])));
    }
}

#[test]
fn previews_describe_candidate_closures_without_exposing_or_retaining_the_environment() {
    let app = App::from_source(
        "preview-closure",
        r#"module old : sim
var total:i32 = 7
var labels:OrderedMap<Text,i32> = OrderedMap()
fn seed() { labels["$closure"]=4; labels["capture0"]=3 }
"#,
    );
    let addon = r#"module derived : sim
struct Rule { fun:escaping fn(i32)->i32, n:i32 }
var rules:[Rule]=[]
fn upgrade(n:i32)->[Rule] { [Rule{fun:fn(x:i32) { x+n },n:2}] }
fn compute(x:i32)->i32 { rules[0].fun(x) }
"#;
    let actions = [
        json!({"op":"call","entry":"old::seed"}),
        json!({"op":"prepare","change":[{"add":addon}],"migration":[
            {"convert":["old::total","derived::rules","derived::upgrade"]},
            {"initialize":"old::total"}
        ]}),
        json!({"op":"preview"}),
        json!({"op":"closures"}),
        json!({"op":"adopt"}),
        json!({"op":"call","entry":"derived::compute","args":[5]}),
        json!({"op":"snapshot"}),
    ];
    for profile in ["interpreter", "jit"] {
        let rows = app.run(profile, "base", &actions, true);
        let preview = &rows[2]["result"]["resources"];
        assert_eq!(rows[2]["status"], "Previewed");
        assert_eq!(rows[2]["generation"], 0);
        assert_eq!(
            preview["derived::rules"],
            json!([{"fun":{"$closure":null},"n":2}])
        );
        assert_eq!(preview["old::labels"], json!({"$closure":4,"capture0":3}));
        assert_eq!(rows[3]["result"], json!([]));
        assert_eq!(rows[4]["status"], "Adopted");
        assert_eq!(rows[5]["result"], 12);
        let state = &rows[6]["result"];
        let id = state["resources"]["derived::rules"][0]["fun"]["$closure"]
            .as_u64()
            .unwrap();
        assert_eq!(state["closures"], json!([id]));
    }
}

#[test]
fn the_host_can_use_and_release_returned_closures_before_adoption() {
    use std::io::{BufRead, BufReader};
    let app = App::from_source(
        "closures",
        r#"module transforms : sim
struct Rule { run:escaping fn(i32)->i32 }
fn calc(x:i32,n:i32)->i32 { x+n }
fn make(n:i32)->Rule { Rule { run:fn(x:i32) { calc(x,n) } } }
var stored:[Rule]=[]
fn save() { stored=[make(8)] }
fn clear() { stored=[] }
fn apply(rule:Rule,x:i32)->i32 { rule.run(x) }"#,
    );
    for profile in ["interpreter", "jit"] {
        let mut child = app
            .tool()
            .args(["--profile", profile, "run", "base"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut send = |action: Value, status: &str| {
            writeln!(input, "{action}").unwrap();
            let line: Value = serde_json::from_str(&output.next().unwrap().unwrap()).unwrap();
            assert_eq!(line["status"], status, "{line}");
            line["result"].clone()
        };
        let make = json!({"op":"call","entry":"transforms::make","args":[4]});
        let apply = |rule: &Value| json!({"op":"call","entry":"transforms::apply","args":[rule,3]});
        let list = json!({"op":"closures"});
        send(json!({"op":"call","entry":"transforms::save"}), "Returned");
        for _ in 0..3 {
            let roots = send(json!({"op":"roots"}), "Roots");
            assert_eq!(
                roots["resources"]["transforms::stored"],
                "array<transforms::Rule>"
            );
            assert_eq!(send(list.clone(), "Closures"), json!([]));
        }
        let copied = send(json!({"op":"snapshot"}), "Snapshot")["resources"]["transforms::stored"]
            [0]
        .clone();
        let copy = copied["run"]["$closure"].as_u64().unwrap();
        send(json!({"op":"call","entry":"transforms::clear"}), "Returned");
        assert_eq!(send(apply(&copied), "Returned"), 11);
        send(json!({"op":"releaseClosure","id":copy}), "Released");
        assert_eq!(send(list.clone(), "Closures"), json!([]));
        let old = send(make.clone(), "Returned");
        let id = old["run"]["$closure"].as_u64().unwrap();
        assert_eq!(send(list.clone(), "Closures"), json!([id]));
        assert_eq!(send(apply(&old), "Returned"), 7);
        send(
            json!({"op":"prepare","change":[{"revise":"transforms::calc","body":"{ x*n }"}]}),
            "Prepared",
        );
        send(json!({"op":"adopt"}), "Blocked");
        send(json!({"op":"checkpoint","path":"live.json"}), "Blocked");
        assert_eq!(send(apply(&old), "Returned"), 7);
        let release = json!({"op":"releaseClosure","id":id});
        send(release.clone(), "Released");
        send(release, "Stale");
        assert_eq!(send(list, "Closures"), json!([]));
        send(json!({"op":"adopt"}), "Adopted");
        let new = send(make.clone(), "Returned");
        assert_ne!(old, new);
        send(apply(&old), "Stale");
        assert_eq!(send(apply(&new), "Returned"), 12);
        drop(input);
        assert!(!child.wait().unwrap().success());
    }
}

#[test]
fn only_source_entries_can_start_work_even_when_the_layer_has_a_machine_symbol() {
    let app = App::from_source(
        "layer",
        "module book : sim
var visits:i32 = 0
fn read(n:i32)->i32 { visits+=1; n+1 }
task job() { visits+=1 }
fn make(n:i32)->escaping fn(i32)->i32 { fn(x:i32) { x+n } }",
    );
    let report = app.cmd(&["report", "base"]);
    let lambda = report["aot"]
        .as_array()
        .unwrap()
        .iter()
        .find(|name| name.as_str().unwrap().contains("#derived"))
        .unwrap();
    for profile in ["interpreter", "jit"] {
        let rows = app.run(profile,"base",&[
            json!({"op":"prepare","change":[{"add":"module more : sim\npatch override on book.read { around(n) { next(n)+5 } }"}]}),
            json!({"op":"adopt"}),
            json!({"op":"call","entry":"book::read","args":[3]}),
            json!({"op":"call","entry":"book::read#layer1","args":[3]}),
            json!({"op":"call","entry":lambda,"args":[3,7]}),
            json!({"op":"call","entry":"$idle"}),
            json!({"op":"call","entry":"book::job"}),
            json!({"op":"snapshot"}),
        ],false);
        assert_eq!(rows[2]["result"], 9);
        for reply in &rows[3..6] {
            assert_eq!(reply["status"], "Failed", "{reply}");
            assert!(reply["error"].as_str().unwrap().contains("无效的根入口"));
        }
        assert_eq!(rows[6]["status"], "Returned");
        assert_eq!(rows[7]["result"]["resources"]["book::visits"], 2);
    }
}

#[test]
fn trial_replay_is_local_and_promotion_keeps_the_latest_real_measurements() {
    let app = App::from_source("replay", include_str!("../../examples/evolving/meter.fox"));
    let record = |n| json!({"op":"call","entry":"readings::record","args":[n]});
    let start = |name| {
        json!({"op":"trial","name":name,"replay":[
            {"entry":"readings::measure","args":[2],"result":{"Ok":10}},
            {"entry":"readings::measure","args":[2],"result":{"Ok":11}}
        ]})
    };
    let call =
        |name, n| json!({"op":"trialCall","name":name,"entry":"readings::sample","args":[n],"sample":true});
    for profile in ["interpreter", "jit"] {
        let rows = app.run(
            profile,
            "base",
            &[
                record(5),
                json!({"op":"prepare","change":[{"revise":"readings::adjust","body":"{ n*2 }"}]}),
                start("good"),
                start("wrong"),
                start("other"),
                call("good", 2),
                call("wrong", 3),
                call("wrong", 2),
                json!({"op":"promote","name":"wrong"}),
                json!({"op":"discardTrial","name":"wrong"}),
                json!({"op":"trialCall","name":"good","entry":"readings::delayed","args":[2]}),
                json!({"op":"trialDrain","name":"good","sample":true}),
                json!({"op":"trialSnapshot","name":"good"}),
                json!({"op":"snapshot"}),
                record(3),
                json!({"op":"promote","name":"good"}),
                record(4),
                json!({"op":"promote","name":"other"}),
                json!({"op":"trialSnapshot","name":"good"}),
                json!({"op":"trialRoots","name":"other"}),
                json!({"op":"discardTrial","name":"other"}),
                json!({"op":"trialRoots","name":"other"}),
            ],
            false,
        );
        assert_eq!(rows[0]["result"], 5);
        assert_eq!(rows[2]["status"], "Started");
        assert_eq!(
            rows[2]["trial"]["version"],
            rows[1]["result"]["impact"]["target"]
        );
        assert_eq!(rows[2]["trial"]["remaining"], 2);
        assert_eq!(rows[5]["result"], 25);
        assert_eq!(rows[5]["sample"]["trial"], json!({"name":"good","remaining":2}));
        assert_eq!(rows[5]["trial"]["remaining"], 1);
        assert_eq!(rows[6]["sample"]["trial"], json!({"name":"wrong","remaining":2}));
        assert_eq!(rows[6]["trial"]["remaining"], 2);
        assert_eq!(rows[11]["sample"]["trial"], json!({"name":"good","remaining":1}));
        for row in &rows[6..9] {
            assert_eq!(row["status"], "Unavailable", "{row}");
        }
        assert_eq!(rows[9]["status"], "Discarded");
        assert_eq!(rows[10]["status"], "Suspended");
        assert_eq!(rows[11]["status"], "Drained");
        assert_eq!(rows[11]["trial"]["remaining"], 0);
        assert_eq!(rows[12]["result"]["resources"]["readings::total"], 47);
        assert_eq!(rows[13]["result"]["resources"]["readings::total"], 5);
        assert_eq!(rows[14]["result"], 8);
        assert_eq!(rows[15]["status"], "Adopted");
        assert_eq!(rows[15]["version"], rows[2]["trial"]["version"]);
        assert_eq!(rows[16]["result"], 16);
        assert_eq!(rows[17]["status"], "Stale");
        assert_eq!(rows[18]["status"], "Invalid");
        assert_eq!(rows[19]["status"], "Roots");
        assert_eq!(rows[19]["result"]["version"], rows[19]["trial"]["version"]);
        assert_eq!(rows[19]["result"]["resources"]["readings::total"], "i32");
        assert_eq!(rows[20]["status"], "Discarded");
        assert_eq!(rows[21]["status"], "Invalid");
        for row in rows {
            assert_eq!(row["requests"], json!([]));
        }
    }
}

#[test]
fn sample_the_accepted_version_even_when_a_call_adopts_or_faults() {
    let app = App::from_source(
        "sample",
        include_str!("../../examples/evolving/self_edit.fox"),
    );
    for profile in ["interpreter", "jit"] {
        let rows = app.run(
            profile,
            "base",
            &[
                json!({"op":"report"}),
                json!({"op":"call","entry":"notebook::revise","args":[3],"sample":true}),
                json!({"op":"report"}),
                json!({"op":"call","entry":"notebook::score","args":[1],"sample":true}),
                json!({"op":"call","entry":"notebook::score","args":[i32::MAX],"sample":true}),
                json!({"op":"drain","sample":true}),
                json!({"op":"call","entry":"notebook::score","args":[2]}),
            ],
            false,
        );
        assert_eq!(rows[1]["generation"], 1);
        assert_ne!(rows[1]["version"], rows[1]["sample"]["version"]);
        assert_eq!(rows[3]["result"], 5);
        assert_eq!(rows[4]["status"], "Fault");
        assert_eq!(rows[5]["sample"]["input"], json!({"drain":true}));
        assert!(rows[6].get("sample").is_none());
        assert_eq!(rows[6]["result"], 6);
        let mut end = 0;
        for i in [1, 3, 4, 5] {
            let data = &rows[i]["sample"];
            let report = &rows[if i == 1 { 0 } else { 2 }]["result"];
            assert_eq!(data["executionId"], report["execution_id"]);
            assert_eq!(data["profile"], report["profile"]);
            assert_eq!(data["version"], rows[i]["start"]["version"]);
            assert_eq!(data["generation"], rows[i]["start"]["generation"]);
            let begin = data["intervalNs"][0].as_u64().unwrap();
            assert!(begin >= end);
            end = data["intervalNs"][1].as_u64().unwrap();
            assert!(end >= begin);
            assert_eq!(data["counts"].is_object(), faux_vm::count::ENABLED);
        }
        assert_eq!(
            rows[3]["sample"]["input"],
            json!({"entry":"notebook::score","args":[1]})
        );
        if faux_vm::count::ENABLED {
            let counts = &rows[3]["sample"]["counts"];
            if profile == "jit" {
                assert_eq!(counts["ops"], 0);
                assert!(!counts["jit_regions"].as_object().unwrap().is_empty());
            } else {
                assert!(counts["ops"].as_u64().unwrap() > 0);
            }
        }
    }
}

#[test]
fn prepared_structured_change_reopens_and_runs_with_its_original_version() {
    use faux_pipeline::release::Release;

    let app = App::from_source(
        "documents",
        "module inputs : sim\nfn total(n:i32)->i32 { n }",
    );
    app.run(
        "interpreter",
        "base",
        &[json!({"op":"archive","path":"base.json"})],
        true,
    );
    let read = |name| Release::decode(&fs::read_to_string(app.0.join(name)).unwrap()).unwrap();
    let base = read("base.json");
    let sum = vec!["n"; 60].join(" + ");
    let addon =
        format!("module edits : sim\npatch sum on inputs.total {{ replace(n) {{ {sum} }} }}");
    let (change, expected) = base.preview(&json!([{"add":addon}])).unwrap();
    let actions = [
        json!({"op":"prepare","change":change}),
        json!({"op":"adopt"}),
        json!({"op":"call","entry":"inputs::total","args":[7],"sample":true}),
        json!({"op":"archive","path":"saved.json"}),
    ];
    for profile in ["jit", "interpreter"] {
        let rows = app.run(profile, "base", &actions, true);
        assert_eq!(rows[2]["result"], 420);
        assert_eq!(rows[2]["sample"]["version"], expected.version());
        assert_eq!(read("saved.json").version(), expected.version());
    }
}

#[test]
fn deeply_nested_records_restore_with_the_other_profile_and_after_republication() {
    use faux_native::delivery::Checkpoint;
    use faux_pipeline::evolution::Error;
    // Record、fields 和字段对使存档深度大于同一值在程序定义中的深度。
    let depth = 77;
    let mut source = String::from("module records : sim\nstruct Leaf { value:i32=7 }\n");
    let mut ty = "Leaf".to_owned();
    for i in 0..depth {
        source.push_str(&format!("struct Layer{i} {{ inner:{ty}={ty} {{}} }}\n"));
        ty = format!("Layer{i}");
    }
    let field = format!("root{}.value", ".inner".repeat(depth));
    source.push_str(&format!(
        "var root:{ty}=default\nfn advance()->i32 {{ {field}+=1; {field} }}"
    ));
    let app = App::from_source("deep-checkpoint", &source);
    let call = json!({"op":"call","entry":"records::advance"});
    let actions = [
        call.clone(),
        json!({"op":"prepare","change":[{"patch":"update::bonus","target":"records::advance","key":"$entry","op":"add","value":3}]}),
        json!({"op":"adopt"}),
        call.clone(),
        json!({"op":"checkpoint","path":"saved.json"}),
        json!({"op":"export","dir":"edited"}),
        json!({"op":"republish","dir":"fresh"}),
    ];
    let rows = app.run("interpreter", "base", &actions, true);
    assert_eq!(rows[0]["result"], 8);
    assert_eq!(rows[3]["result"], 12);
    let mut bytes = fs::read(app.0.join("saved.json")).unwrap();
    assert!(faux_pipeline::release::json_depth(&bytes) > 256);
    Checkpoint::decode(&bytes).unwrap();
    bytes.push(b'0');
    assert!(matches!(Checkpoint::decode(&bytes), Err(Error::Failed(_))));
    let excessive = format!("{}0{}", "[".repeat(1041), "]".repeat(1041));
    assert!(matches!(
        Checkpoint::decode(excessive.as_bytes()),
        Err(Error::Failed(message)) if message.contains("1040")
    ));
    fs::write(app.0.join("call.jsonl"), call.to_string()).unwrap();
    for (profile, dir) in [("jit", "edited"), ("interpreter", "fresh")] {
        let reply = app.cmd(&[
            "--profile", profile, "resume", dir, "saved.json", "call.jsonl",
        ]);
        assert_eq!(reply["generation"], 1);
        assert_eq!(reply["version"], rows[3]["version"]);
        assert_eq!(reply["result"], 13);
    }
}

#[test]
fn renamed_fields_survive_cross_profile_restart_and_full_republication() {
    let app = App::from_source(
        "rename-fields",
        "module ledger : sim\nstruct Account { rank:i32=2 }\nvar account:Account=default",
    );
    let addon = |name: &str, field: &str, initial: i32, scale: i32| {
        format!(
            "module {name} : sim\nuse ledger.*\nextend Account {{ {field}:i32={initial} }}\nfn book(n:i32)->i32 {{ account.{field}+={scale}*n; account.{field} }}"
        )
    };
    let source = addon("source", "amount", 7, 1);
    let target = addon("target", "qty", 99, 2);
    let latest = addon("latest", "total", 100, 3);
    let book = |name: &str, n| json!({"op":"call","entry":format!("{name}::book"),"args":[n]});
    let movement = |remove: &str, add: &str, from: &str, to: &str| {
        json!({
            "op":"prepare", "background":true, "change":[{"remove":remove},{"add":add}],
            "migration":[{"relocateField":["ledger::Account",from,to]}]
        })
    };
    let resume = |mode: &str, dir: &str, saved: &str, actions: &[Value]| {
        app.stream(mode, &["resume", dir, saved], actions, true)
    };
    let adopt = json!({"op":"adopt"});
    let finish = json!({"op":"finish"});
    let snapshot = json!({"op":"snapshot"});
    for (start, other) in [("interpreter", "jit"), ("jit", "interpreter")] {
        let modified = format!("modified-{start}");
        let edited = format!("edited-{start}");
        let full = format!("full-{start}");
        let first = app.run(
            start,
            "base",
            &[
                json!({"op":"prepare","change":[{"add":source}]}),
                adopt.clone(),
                movement("source", &target, "amount", "qty"),
                book("source", 3),
                finish.clone(),
                json!({"op":"preview"}),
                adopt.clone(),
                book("target", 5),
                snapshot.clone(),
                json!({"op":"export","dir":modified}),
                json!({"op":"checkpoint","path":"first.json"}),
            ],
            true,
        );
        assert_eq!(first[3]["result"], 10);
        assert_eq!(first[7]["result"], 20);
        assert_eq!(
            first[8]["result"]["resources"]["ledger::account"],
            json!({"rank":2,"qty":20})
        );
        let second = resume(
            other,
            &modified,
            "first.json",
            &[
                book("target", 2),
                movement("target", &latest, "qty", "total"),
                finish.clone(),
                adopt.clone(),
                book("latest", 3),
                snapshot.clone(),
                json!({"op":"export","dir":edited}),
                json!({"op":"checkpoint","path":"second.json"}),
                json!({"op":"republish","dir":full}),
            ],
        );
        assert_eq!(second[0]["result"], 24);
        assert_eq!(second[4]["result"], 33);
        assert_eq!(
            second[5]["result"]["resources"]["ledger::account"],
            json!({"rank":2,"total":33})
        );
        let actions = [book("latest", 3), snapshot.clone(), json!({"op":"report"})];
        let incremental = resume(start, &edited, "second.json", &actions);
        let rebuilt = resume(start, &full, "second.json", &actions);
        assert_eq!(incremental[0]["result"], 42);
        assert_eq!(incremental[0]["generation"], 3);
        assert_eq!(incremental[..2], rebuilt[..2]);
        let report = &incremental[2]["result"];
        if start == "jit" {
            assert!(
                report["compiled"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("latest::book"))
            );
            assert_eq!(report["bytecode"], json!({}));
        } else {
            assert!(report["bytecode"]["latest::book"].as_u64().unwrap() > 0);
            assert_eq!(report["compiled"], json!([]));
        }
        assert_eq!(rebuilt[2]["result"]["compiled"], json!([]));
        assert_eq!(rebuilt[2]["result"]["bytecode"], json!({}));
    }
}

#[test]
fn faux_retries_a_record_move_with_an_explicit_legacy_key_schema() {
    let app = App::from_source(
        "move-records",
        r#"module manager : sim
use std.program.*
var ticket:i64=0
fn upgrade(edits:Text, rules:Text) { ticket=request_migration(build_change(edits), rules) }
fn status()->Text { read_property(adoption_result(ticket),"/status") }"#,
    );
    let old = r#"module source : sim
enum Rank { Z(i32), A(i32) }
struct Item { qty:i32 }
var scores:OrderedMap<Rank,i32> = OrderedMap()
var rows:[Item]=[]
fn seed() { rows.push(Item{qty:7}); scores[Rank.A(0)]=2; scores[Rank.Z(0)]=1 }
fn read()->i32 { var n=0; for (_,v) in scores { n=n*10+v }; n }"#;
    let new = r#"module source : sim
enum Rank { A(i32), Z(i32) }
enum Legacy { Z(i32), A(i32) }
struct Sample { amount:i32, active:bool=true }
var total:i32=0
var measurements:[Sample]=[]
fn wrong(xs:OrderedMap<Rank,i32>)->i32 { var n=0; for (_,v) in xs { n=n*10+v }; n }
fn convert(xs:OrderedMap<Legacy,i32>)->i32 { var n=0; for (_,v) in xs { n=n*10+v }; n }
fn tick()->i32 { measurements[0].amount+=3; measurements[0].amount+total }"#;
    let upgrade = |entry: &str| {
        let edits = json!([{"remove":"source"},{"add":new}]);
        let rules = json!([
            {"convert":["source::scores","source::total",entry]},
            {"relocate":["source::rows","source::measurements"]},
            {"relocate":["source::Item","source::Sample"]},
            {"relocateField":["source::Item","qty","amount"]}
        ]);
        json!({"op":"call","entry":"manager::upgrade","args":[edits.to_string(),rules.to_string()]})
    };
    let call = |name: &str| json!({"op":"call","entry":name});
    for (start, other) in [("jit", "interpreter"), ("interpreter", "jit")] {
        let edited = format!("edited-{start}");
        let full = format!("republished-{start}");
        let rows = app.run(
            start,
            "base",
            &[
                json!({"op":"prepare","change":[{"add":old}]}),
                json!({"op":"adopt"}),
                call("source::seed"),
                upgrade("source::wrong"),
                call("manager::status"),
                call("source::read"),
                upgrade("source::convert"),
                call("manager::status"),
                call("source::tick"),
                json!({"op":"export","dir":edited}),
                json!({"op":"checkpoint","path":"save.json"}),
                json!({"op":"republish","dir":full}),
            ],
            true,
        );
        assert_eq!(rows[4]["result"], "Blocked");
        assert_eq!(rows[5]["generation"], 1);
        assert_eq!(rows[5]["result"], 12);
        assert_eq!(rows[7]["result"], "Adopted");
        assert_eq!(rows[8]["result"], 22);
        let resume = |dir: &str| {
            app.stream(
                other,
                &["resume", dir, "save.json"],
                &[call("source::tick"), json!({"op":"snapshot"}), json!({"op":"report"})],
                true,
            )
        };
        let incremental = resume(&edited);
        let rebuilt = resume(&full);
        assert_eq!(incremental[..2], rebuilt[..2]);
        assert_eq!(rebuilt[0]["generation"], 2);
        assert_eq!(rebuilt[0]["version"], rows[8]["version"]);
        assert_eq!(rebuilt[0]["result"], 25);
        assert_eq!(
            rebuilt[1]["result"]["resources"]["source::measurements"],
            json!([{"active":true,"amount":13}])
        );
        assert_eq!(rebuilt[2]["result"]["compiled"], json!([]));
        assert_eq!(rebuilt[2]["result"]["bytecode"], json!({}));
    }
}

#[test]
fn trial_sampling_and_inspection_follow_the_branch_across_its_own_update() {
    let app = App::from_source(
        "branch-sample",
        include_str!("../../examples/evolving/self_edit.fox"),
    );
    for profile in ["interpreter", "jit"] {
        let rows=app.run(profile,"base",&[
            json!({"op":"prepare","change":[{"revise":"notebook::score","body":"{ n+2 }"}]}),
            json!({"op":"trial","name":"lab"}),
            json!({"op":"trialReport","name":"lab"}),
            json!({"op":"trialCall","name":"lab","entry":"notebook::change_after_wait","args":[5],"sample":true}),
            json!({"op":"trialDrain","name":"lab","sample":true}),
            json!({"op":"trialReport","name":"lab"}),
            json!({"op":"trialCall","name":"lab","entry":"notebook::score","args":[1],"sample":true}),
            json!({"op":"trialCall","name":"lab","entry":"notebook::score","args":[i32::MAX],"sample":true}),
            json!({"op":"trialFrames","name":"lab","region":"notebook::score"}),
            json!({"op":"trialInspect","name":"lab","id":"notebook::score"}),
            json!({"op":"trialCall","name":"lab","entry":"notebook::describe","args":["notebook::score"]}),
            json!({"op":"call","entry":"notebook::score","args":[1],"sample":true}),
            json!({"op":"promote","name":"lab"}),
            json!({"op":"discardTrial","name":"lab"}),
            json!({"op":"trialDrain","name":"lab","sample":true}),
            json!({"op":"trialFrames","name":"lab","region":"notebook::score"}),
            json!({"op":"trialInspect","name":"lab"}),
            json!({"op":"trialReport","name":"lab"}),
        ],false);
        assert_eq!(rows[1]["result"], rows[2]["result"]);
        assert_eq!(rows[3]["status"], "Suspended");
        assert_eq!(rows[4]["status"], "Drained");
        assert_eq!(rows[4]["trial"]["generation"], 1);
        assert_ne!(rows[2]["result"]["version"], rows[5]["result"]["version"]);
        assert_eq!(rows[6]["result"], 8);
        assert_eq!(rows[7]["status"], "Fault");
        let mut end = 0;
        for (idx, report_idx, generation) in [(3, 2, 0), (4, 2, 0), (6, 5, 1), (7, 5, 1)] {
            let row = &rows[idx];
            let entry = &row["sample"];
            let report = &rows[report_idx]["result"];
            assert_eq!(entry["version"], report["version"]);
            assert_ne!(entry["version"], row["version"]);
            assert_eq!(entry["generation"], generation);
            assert_eq!(entry["executionId"], report["execution_id"]);
            assert_eq!(entry["profile"], report["profile"]);
            assert_eq!(entry["trial"], json!({"name":"lab","remaining":0}));
            let begin = entry["intervalNs"][0].as_u64().unwrap();
            assert!(begin >= end);
            end = entry["intervalNs"][1].as_u64().unwrap();
            assert!(end >= begin);
            assert_eq!(entry["counts"].is_object(), faux_vm::count::ENABLED);
        }
        assert_eq!(rows[4]["sample"]["input"], json!({"drain":true}));
        assert_eq!(
            rows[6]["sample"]["input"],
            json!({"entry":"notebook::score","args":[1]})
        );
        if faux_vm::count::ENABLED {
            let counts = &rows[6]["sample"]["counts"];
            if profile == "jit" {
                assert_eq!(counts["ops"], 0);
                assert_eq!(counts["jit_regions"]["notebook::score"]["calls"], 1);
            } else {
                assert!(counts["ops"].as_u64().unwrap() > 0);
            }
        }
        let frames = &rows[8]["result"];
        assert_eq!(frames["version"], rows[5]["result"]["version"]);
        assert_eq!(frames["executionId"], rows[6]["sample"]["executionId"]);
        assert_eq!(frames["backend"], profile);
        assert_eq!(
            rows[9]["result"],
            serde_json::from_str::<Value>(rows[10]["result"].as_str().unwrap()).unwrap()
        );
        assert_eq!(rows[9]["result"]["layers"][0]["id"], "extra::bonus");
        assert!(rows[10].get("sample").is_none());
        assert_eq!(rows[11]["result"], 2);
        assert!(rows[11]["sample"].get("trial").is_none());
        assert_eq!(rows[12]["status"], "Stale");
        assert_eq!(rows[13]["status"], "Discarded");
        for row in &rows[14..] {
            assert_eq!(row["status"], "Invalid");
            assert!(row.get("sample").is_none());
        }
        for row in &rows {
            assert_eq!(row["generation"], 0);
            assert_eq!(row["version"], rows[0]["start"]["version"]);
        }
    }
}

#[test]
fn program_and_tool_inspect_the_same_candidate_before_either_prepares_code() {
    let app = App::from_source(
        "review",
        include_str!("../../examples/evolving/self_edit.fox"),
    );
    let base = app.cmd(&["report", "base"]);
    let edits =
        json!([{"patch":"growth::twice","target":"notebook::score","op":"scale","value":2}]);
    let name = "growth::twice";
    let check = json!({"op":"checkEdits","version":base["version"],"name":name,"edits":edits});
    for profile in ["interpreter", "jit"] {
        let rows = app.run(
            profile,
            "base",
            &[
                check.clone(),
                json!({"op":"call","entry":"notebook::review","args":[edits.to_string(),name]}),
                json!({"op":"report"}),
                json!({"op":"call","entry":"notebook::score","args":[1]}),
            ],
            true,
        );
        let review = &rows[0]["result"];
        assert_eq!(rows[0]["status"], "Checked");
        assert_eq!(review["candidate"]["id"], name);
        assert_eq!(
            review,
            &serde_json::from_str::<Value>(rows[1]["result"].as_str().unwrap()).unwrap()
        );
        assert_eq!(rows[2]["result"]["bytecode"], json!({}));
        assert_eq!(rows[2]["result"]["compiled"], json!([]));
        assert_eq!(rows[3]["result"], 2);
        let next = app.run(
            profile,
            "base",
            &[
                json!({"op":"prepare","change":review["change"]}),
                check.clone(),
                json!({"op":"adopt"}),
                check.clone(),
                json!({"op":"call","entry":"notebook::score","args":[1]}),
            ],
            false,
        );
        assert_eq!(next[0]["result"]["impact"], review["impact"]);
        assert_eq!(&next[1]["result"], review);
        assert_eq!(next[2]["version"], review["candidate"]["version"]);
        assert_eq!(next[3]["status"], "Stale");
        assert_eq!(next[4]["result"], 4);
    }
}

#[test]
fn timed_drain_resumes_with_the_old_version_and_converts_only_committed_progress() {
    let app = App::from_source(
        "deadline",
        "module counter : sim
var n:i32=0
var divisor:i32=0
fn tick() { n+=1 }
fn repair() { divisor=2 }
task wait() { tick(); yield; tick(); yield; tick(); n+=8/divisor }",
    );
    let prepare = json!({"op":"prepare","change":[
        {"revise":"counter::tick","body":"{ n+=100 }"},
        {"add":"module units : sim\nfn tenths(n:i32)->i32 { n*10 }"}
    ],"migration":[{"convert":["counter::n","counter::n","units::tenths"]}]});
    let drain = json!({"op":"drainAndAdopt","timeoutMs":30000});
    for profile in ["interpreter", "jit"] {
        let rows = app.run(
            profile,
            "base",
            &[
                json!({"op":"call","entry":"counter::wait"}),
                prepare.clone(),
                json!({"op":"drainAndAdopt","timeoutMs":0}),
                json!({"op":"snapshot"}),
                drain.clone(),
                json!({"op":"snapshot"}),
                json!({"op":"call","entry":"counter::repair"}),
                drain.clone(),
                json!({"op":"snapshot"}),
                json!({"op":"call","entry":"counter::tick"}),
                json!({"op":"snapshot"}),
            ],
            false,
        );
        assert_eq!(rows[0]["status"], "Suspended");
        assert_eq!(rows[2]["status"], "Blocked");
        assert!(rows[2]["blockers"].as_array().unwrap().len() >= 2);
        assert_eq!(rows[3]["result"]["resources"]["counter::n"], 1);
        assert_eq!(rows[4]["status"], "Fault");
        assert_eq!(rows[4]["fault"]["kind"], "DivideZero");
        assert_eq!(rows[5]["result"]["resources"]["counter::n"], 2);
        assert_eq!(rows[6]["status"], "Returned");
        assert!(
            rows[..7]
                .iter()
                .all(|r| r["generation"] == 0 && r["version"] == rows[0]["version"])
        );
        assert_eq!(rows[7]["status"], "Adopted");
        assert_eq!(rows[7]["generation"], 1);
        assert_eq!(rows[8]["result"]["resources"]["counter::n"], 70);
        assert_eq!(rows[10]["result"]["resources"]["counter::n"], 170);
    }
}

#[test]
fn missing_session_objects_do_not_claim_a_plan_belongs_to_another_instance() {
    let app = App::from_source("missing", "module calc : sim\nfn step()->i32 { 1 }");
    let actions = [
        json!({"op":"ready"}),
        json!({"op":"finish"}),
        json!({"op":"preview"}),
        json!({"op":"trial","name":"lost"}),
        json!({"op":"trialCall","name":"lost","entry":"calc::step","sample":true}),
        json!({"op":"promote","name":"lost"}),
        json!({"op":"prepare","background":true,"change":[{"revise":"calc::step","body":"{ 9 }"}]}),
        json!({"op":"adopt"}),
        json!({"op":"finish"}),
        json!({"op":"adopt"}),
        json!({"op":"call","entry":"calc::step"}),
    ];
    for profile in ["jit", "interpreter"] {
        let rows = app.run(profile, "base", &actions, false);
        for (i, input) in [
            (0, "preparation"), (1, "preparation"), (2, "plan"), (3, "plan"),
            (4, "trial"), (5, "trial"), (7, "plan"),
        ] {
            assert_eq!(rows[i]["status"], "Invalid");
            assert_eq!(rows[i]["input"], input);
            assert_eq!(rows[i]["generation"], 0);
            assert!(!rows[i]["error"].as_str().unwrap().contains("另一个实例"));
        }
        assert!(rows[3]["error"].as_str().unwrap().contains("prepare"));
        assert_eq!(rows[4]["trial"], json!({"name":"lost","closed":true}));
        assert!(rows[4].get("sample").is_none());
        assert!(rows[7]["error"].as_str().unwrap().contains("finish"));
        assert_eq!(rows[8]["status"], "Prepared");
        assert_eq!(rows[9]["status"], "Adopted");
        assert_eq!(rows[10]["result"], 9);
    }
}

#[test]
fn recorded_requests_cannot_reinterpret_the_same_number_after_an_enum_reordering() {
    let source = "module api : sim
enum Mode { First, Second }
extern fn record(modes:[Mode])
fn send(m:Mode) { record([m]) }";
    let app = App::from_source("typed-replay", source);
    let swapped = source.replace("First, Second", "Second, First");
    let input = json!([{"$tag":0}]);
    for profile in ["interpreter", "jit"] {
        let sent = app.run(
            profile,
            "base",
            &[json!({"op":"call","entry":"api::send","args":input})],
            true,
        );
        let args = &sent[0]["requests"][0]["args"];
        assert_eq!(args, &json!([input]));
        let layout = &sent[0]["requestLayouts"][0];
        let replay =
            json!([{"entry":"api::record","args":args,"layout":layout,"result":{"Ok":{}}}]);
        let checked = app.run(
            profile,
            "base",
            &[
                json!({"op":"prepare","change":[{"remove":"api"},{"add":swapped}]}),
                json!({"op":"trial","name":"bad","replay":replay}),
                json!({"op":"trialCall","name":"bad","entry":"api::send","args":input}),
                json!({"op":"promote","name":"bad"}),
            ],
            false,
        );
        assert_eq!(checked[2]["status"], "Unavailable");
        assert_eq!(checked[2]["trial"]["remaining"], 1);
        assert_eq!(checked[3]["status"], "Unavailable");
        assert_eq!(checked[3]["generation"], 0);
        assert_eq!(
            layout,
            &app.cmd(&["inspect", "base", "api::record"])["externalLayouts"][0]
        );
    }
}
