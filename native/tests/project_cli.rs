//! 仅在 CLI 进程间传递完整归档、应用和检查点。草稿可以携带同一程序的不同文本。
use faux::SourceFile;
use faux_pipeline::release::{ProjectStore, Release};
use serde_json::{Value, json};
use std::{fs, path::PathBuf, process::Command};

struct App(PathBuf);

impl Drop for App {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl App {
    fn import(label: &str, base: &Release) -> Self {
        let dir =
            std::env::temp_dir().join(format!("faux-project-cli-{label}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let app = Self(dir);
        app.save("base.json", base);
        let report = command_json(app.tool().args(["import", "base", "base.json"]));
        assert_eq!(report["version"], base.version());
        assert_eq!(report["bytecode"], json!({}));
        assert_eq!(report["compiled"], json!([]));
        fs::remove_file(app.0.join("base.json")).unwrap();
        fs::remove_dir_all(app.0.join("cache")).unwrap();
        app
    }

    fn save(&self, path: &str, release: &Release) {
        fs::write(self.0.join(path), release.encode().unwrap()).unwrap();
    }

    fn tool(&self) -> Command {
        let mut tool = Command::new(env!("CARGO_BIN_EXE_faux-live"));
        tool.current_dir(&self.0).args(["--cache", "cache"]);
        tool
    }

    fn run(&self, profile: &str, args: &[&str], actions: &[Value], ok: bool) -> Vec<Value> {
        let lines = actions
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(self.0.join("actions.jsonl"), lines).unwrap();
        let response = self
            .tool()
            .args(["--profile", profile])
            .args(args)
            .arg("actions.jsonl")
            .output()
            .unwrap();
        let text = String::from_utf8(response.stdout).unwrap();
        assert_eq!(
            response.status.success(),
            ok,
            "{text}\n{}",
            String::from_utf8_lossy(&response.stderr)
        );
        let rows = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), actions.len(), "{text}");
        rows
    }
}

fn command_json(cmd: &mut Command) -> Value {
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{cmd:?} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn prepare(path: &str, base: &Release, generation: u64) -> Value {
    json!({
        "op":"prepareArchive", "path":path, "version":base.version(),
        "projectRevision":base.project_revision().unwrap(), "generation":generation
    })
}

fn check_version(info: &Value, release: &Release) {
    assert_eq!(info["version"], release.version(), "{info}");
    assert_eq!(
        info["projectRevision"],
        release.project_revision().unwrap(),
        "{info}"
    );
}

#[test]
fn an_explicit_archive_can_attach_its_source_to_a_running_definition_only_application() {
    let project = Release::compile_project(&[SourceFile {
        path: "counter.fox".into(),
        text: "module counter : sim\nvar n:i32 = 0\nfn tick()->i32 { n+=1; n }".into(),
        is_mod: false,
    }])
    .unwrap();
    let app = App::import("attach", &project.without_project());
    app.save("complete.json", &project);
    let tick = json!({"op":"call", "entry":"counter::tick"});
    for (profile, background) in [("interpreter", false), ("jit", true)] {
        let mut actions = vec![
            tick.clone(),
            json!({
                "op":"prepareArchive","path":"complete.json","version":project.version(),
                "generation":0,"background":background,
            }),
        ];
        if background {
            actions.push(json!({"op":"finish"}));
        }
        let adopt = actions.len();
        actions.extend([json!({"op":"adopt"}), json!({"op":"project"}), tick.clone()]);
        let rows = app.run(profile, &["run", "base"], &actions, true);
        assert_eq!(rows[0]["result"], 1);
        assert!(rows[adopt]["start"].get("projectRevision").is_none());
        assert_eq!(rows[adopt - 1]["result"]["report"]["compiled"], json!([]));
        assert_eq!(rows[adopt - 1]["result"]["report"]["bytecode"], json!({}));
        assert_eq!(rows[adopt]["generation"], 1);
        check_version(&rows[adopt], &project);
        check_version(&rows[adopt + 1]["result"], &project);
        assert_eq!(rows[adopt + 2]["result"], 2);
    }
}

#[test]
fn prepare_checks_program_text_and_generation_and_offline_checkout_preserves_the_adopted_pair() {
    let files = [
        SourceFile {
            path: "service.fox".into(),
            text: include_str!("../../examples/evolving/service.fox").into(),
            is_mod: false,
        },
        SourceFile {
            path: "rule.fox".into(),
            text: include_str!("../../examples/evolving/rule.fox").replace('\n', "\r\n"),
            is_mod: true,
        },
        SourceFile {
            path: "correction.fox".into(),
            text: include_str!("../../examples/evolving/correction.fox").into(),
            is_mod: true,
        },
    ];
    let base = Release::compile_project(&files).unwrap();
    let app = App::import("service", &base);
    let mut draft = base.project_files().unwrap();
    let rule = draft.iter().position(|f| f.path == "rule.fox").unwrap();
    let mut competing = draft.clone();
    competing[rule].text = competing[rule].text.replace("value * 2", "value * 8");
    let stale = base
        .with_project_files(&competing, &Default::default(), &json!([]))
        .unwrap();
    app.save("stale.json", &stale);
    draft[rule].text.insert_str(0, "// 保留原换行\r\n");
    let comment = base
        .with_project_files(&draft, &Default::default(), &json!([]))
        .unwrap();
    assert_eq!(base.version(), comment.version());
    assert_ne!(base.project_revision(), comment.project_revision());
    app.save("comment.json", &comment);
    draft[rule].text = draft[rule].text.replace("value * 2", "value * 4");
    let next = comment
        .with_project_files(&draft, &Default::default(), &json!([]))
        .unwrap();
    assert_ne!(base.version(), next.version());
    app.save("next.json", &next);

    let call = json!({"op":"call", "entry":"service::receive", "args":["two"],"sample":true});
    let mut background = prepare("next.json", &comment, 1);
    background["background"] = json!(true);
    let mut other_program = background.clone();
    other_program["version"] = json!(next.version());
    for profile in ["interpreter", "jit"] {
        let rows = app.run(
            profile,
            &["run", "base"],
            &[
                json!({"op":"project"}),
                prepare("comment.json", &base, 0),
                json!({"op":"adopt"}),
                other_program.clone(),
                prepare("next.json", &base, 1),
                prepare("next.json", &comment, 0),
                background.clone(),
                call.clone(),
                json!({"op":"finish"}),
                json!({"op":"preview"}),
                json!({"op":"adopt"}),
                call.clone(),
                json!({"op":"checkout", "dir":profile}),
                json!({"op":"export", "dir":format!("{profile}-app")}),
                prepare("stale.json", &next, 2),
                json!({"op":"checkEdits", "version":next.version(),
                    "projectRevision":comment.project_revision(), "edits":[]}),
                json!({"op":"checkEdits", "version":next.version(),
                    "projectRevision":next.project_revision(),
                    "edits":[{"revise":"rule::weight","body":"{ value * 10 }"}]}),
            ],
            false,
        );
        assert_eq!(rows[0]["status"], "Project");
        check_version(&rows[0]["result"], &base);
        assert_eq!(rows[1]["result"]["report"]["bytecode"], json!({}));
        assert_eq!(rows[1]["result"]["report"]["compiled"], json!([]));
        check_version(&rows[2]["start"], &base);
        assert_eq!(rows[2]["status"], "Adopted");
        for stale in &rows[3..6] {
            assert_eq!(stale["status"], "Stale", "{stale}");
            check_version(stale, &comment);
            assert_eq!(stale["generation"], 1);
        }
        assert_eq!(rows[6]["status"], "Preparing");
        assert_eq!(rows[7]["result"], 5);
        check_version(&rows[7]["sample"], &comment);
        assert_eq!(rows[8]["status"], "Prepared");
        check_version(&rows[8]["result"]["report"], &next);
        assert_eq!(rows[9]["status"], "Previewed");
        check_version(&rows[10]["start"], &comment);
        assert_eq!(rows[10]["status"], "Adopted");
        check_version(&rows[10], &next);
        assert_eq!(rows[10]["generation"], 2);
        assert_eq!(rows[11]["result"], 12);
        assert_eq!(rows[12]["status"], "CheckedOut");
        check_version(&rows[12]["result"], &next);
        assert_eq!(rows[13]["status"], "Exported");
        assert_eq!(rows[14]["status"], "Conflict", "{}", rows[14]);
        assert_eq!(rows[15]["status"], "Stale");
        assert_eq!(rows[16]["status"], "Checked");
        assert_eq!(
            rows[16]["result"]["change"]["projectRevision"],
            next.project_revision().unwrap()
        );
        let (checked, files) = ProjectStore::open_draft(&app.0.join(profile)).unwrap();
        assert_eq!(checked.project_revision(), next.project_revision());
        assert_eq!(files, draft);
    }

    // 交付物含增量，按 JIT 运行必须装载 LLVM。工程查看和签出只需逻辑定义。
    let offline = || {
        let mut tool = app.tool();
        tool.args(["--profile", "jit"])
            .env("FAUX_LLVM", app.0.join("absent"));
        tool
    };
    let unsupported = offline().args(["report", "jit-app"]).output().unwrap();
    assert!(!unsupported.status.success());
    assert!(String::from_utf8_lossy(&unsupported.stderr).contains("LLVM"));
    check_version(&command_json(offline().args(["project", "jit-app"])), &next);
    let checkout = ["project", "jit-app", "offline"];
    check_version(&command_json(offline().args(checkout)), &next);
    let path = app.0.join("offline/rule.fox");
    assert_eq!(fs::read_to_string(&path).unwrap(), draft[rule].text);
    fs::write(&path, "unfinished").unwrap();
    assert!(!offline().args(checkout).output().unwrap().status.success());
    assert_eq!(fs::read_to_string(&path).unwrap(), "unfinished");
}

#[test]
fn faults_use_the_source_of_the_running_trial_or_live_instance() {
    let base = Release::compile_project(&[SourceFile {
        path: "rate.fox".into(),
        text: "module rate : sim\nfn quote(d:i32)->i32 { 9 / d }".into(),
        is_mod: false,
    }])
    .unwrap();
    let app = App::import("faults", &base);
    let mut files = base.project_files().unwrap();
    let index = files.iter().position(|f| f.path == "rate.fox").unwrap();
    let file = &mut files[index];
    file.path = "lib/费率.fox".into();
    file.text = format!("// 调整位置\r\n{}", file.text.replace('\n', "\r\n"));
    let moved = base
        .with_project_files(&files, &Default::default(), &json!([]))
        .unwrap();
    assert_eq!(moved.version(), base.version());
    assert_ne!(moved.project_revision(), base.project_revision());
    app.save("moved.json", &moved);
    files[index].text = files[index].text.replace("9 / d", "27 / d");
    let edited = moved
        .with_project_files(&files, &Default::default(), &json!([]))
        .unwrap();
    assert_ne!(edited.version(), base.version());
    app.save("edited.json", &edited);
    let origin = &base.inspect("rate::quote").unwrap()["origin"];
    let call = json!({"op":"call","entry":"rate::quote","args":[0]});
    for profile in ["interpreter", "jit"] {
        let rows = app.run(
            profile,
            &["run", "base"],
            &[
                call.clone(),
                prepare("moved.json", &base, 0),
                json!({"op":"trial","name":"lab"}),
                json!({"op":"trialCall","name":"lab","entry":"rate::quote","args":[0]}),
                json!({"op":"discardTrial","name":"lab"}),
                json!({"op":"adopt"}),
                call.clone(),
                prepare("edited.json", &moved, 1),
                json!({"op":"adopt"}),
                call.clone(),
            ],
            false,
        );
        check_version(&rows[3], &base);
        check_version(&rows[3]["trial"], &moved);
        for (i, release, line, expression) in [
            (0, &base, 2, "9 / d"),
            (3, &moved, 3, "9 / d"),
            (6, &moved, 3, "9 / d"),
            (9, &edited, 3, "27 / d"),
        ] {
            let row = &rows[i];
            assert_eq!(row["status"], "Fault", "{row}");
            let fault = &row["fault"];
            check_version(fault, release);
            assert_eq!(fault["kind"], "DivideZero");
            assert_eq!(fault["line"], line);
            assert_eq!(&fault["origin"], origin);
            let file = &release.project_files().unwrap()[index];
            let start = file.text.find(expression).unwrap();
            assert_eq!(
                fault["projectSource"],
                json!({"path":file.path,"range":{"start":start,"end":start+expression.len()}})
            );
        }
    }
}

#[test]
fn migration_fault_keeps_the_old_project_and_its_checkpoint_usable() {
    let base = Release::compile_project(&[SourceFile {
        path: "counter.fox".into(),
        text: "module counter : sim
var n:i32 = 0
fn tick()->i32 { n+=1; n }
fn convert(x:i32)->i32 { x }"
            .into(),
        is_mod: false,
    }])
    .unwrap();
    let app = App::import("migration", &base);
    let mut files = base.project_files().unwrap();
    let counter = files.iter_mut().find(|f| f.path == "counter.fox").unwrap();
    counter.text = counter
        .text
        .replace("n+=1", "n+=10")
        .replace("{ x }", "{ x/(x-1) }");
    let next = base
        .with_project_files(&files, &Default::default(), &json!([]))
        .unwrap();
    app.save("next.json", &next);
    let mut change = prepare("next.json", &base, 0);
    change["migration"] = json!([{"convert":["counter::n", "counter::n", "counter::convert"]}]);
    let tick = json!({"op":"call", "entry":"counter::tick"});
    for profile in ["interpreter", "jit"] {
        let rows = app.run(
            profile,
            &["run", "base"],
            &[
                tick.clone(),
                json!({"op":"checkpoint", "path":"old.json"}),
                change.clone(),
                json!({"op":"adopt"}),
                json!({"op":"archive", "path":"actual.json"}),
                tick.clone(),
            ],
            false,
        );
        assert_eq!(rows[0]["result"], 1);
        assert_eq!(rows[1]["status"], "Checkpointed");
        assert_eq!(rows[2]["status"], "Prepared");
        assert_eq!(rows[3]["status"], "Failed", "{}", rows[3]);
        assert!(rows[3]["error"].as_str().unwrap().contains("DivideZero"));
        assert_eq!(rows[4]["status"], "Archived");
        assert_eq!(rows[5]["result"], 2);
        for row in rows {
            check_version(&row, &base);
            assert_eq!(row["generation"], 0);
        }
        assert_eq!(
            fs::read_to_string(app.0.join("actual.json")).unwrap(),
            base.encode().unwrap()
        );
        let restarted = app.run(
            profile,
            &["resume", "base", "old.json"],
            std::slice::from_ref(&tick),
            true,
        );
        check_version(&restarted[0], &base);
        assert_eq!(restarted[0]["result"], 2);
    }
}

#[test]
fn select_a_published_archive_across_missed_versions_and_roll_back_without_losing_state() {
    let base = Release::compile_project(&[SourceFile {
        path: "counter.fox".into(),
        text: "module counter : sim
var n:i32 = 0
fn tick()->i32 { n+=1; n }
fn convert(x:i32)->i32 { x }"
            .into(),
        is_mod: false,
    }])
    .unwrap();
    let revise = |parent: &Release, from: &str, to: &str| {
        let mut files = parent.project_files().unwrap();
        let counter = files
            .iter_mut()
            .find(|file| file.path == "counter.fox")
            .unwrap();
        counter.text = counter.text.replace(from, to);
        parent
            .with_project_files(&files, &Default::default(), &json!([]))
            .unwrap()
    };
    let intermediate = revise(&base, "n+=1", "n+=5");
    let target = revise(&intermediate, "{ x }", "{ x/(x-1) }");
    let app = App::import("select", &base);
    app.save("old.json", &base);
    app.save("latest.json", &target);
    app.save("bare.json", &base.without_project());
    fs::write(app.0.join("bad.json"), b"{").unwrap();

    let choose = |path, from: &Release, generation, to: &Release| {
        let mut action = prepare(path, from, generation);
        action["op"] = json!("prepareRelease");
        action["targetVersion"] = json!(to.version());
        action["targetProjectRevision"] = json!(to.project_revision());
        action
    };
    let select = choose("latest.json", &base, 0, &target);
    let mut attempts = vec![];
    for (field, value) in [
        ("version", json!(target.version())),
        ("projectRevision", json!(target.project_revision())),
        ("generation", json!(1)),
        ("targetVersion", json!(base.version())),
        (
            "targetProjectRevision",
            json!(intermediate.project_revision()),
        ),
    ] {
        let mut wrong = select.clone();
        wrong[field] = value;
        attempts.push(wrong);
    }
    let mut missing = select.clone();
    missing
        .as_object_mut()
        .unwrap()
        .remove("targetProjectRevision");
    attempts.push(missing);
    let mut background = select.clone();
    background["background"] = json!(true);
    let mut failed = select.clone();
    failed["migration"] = json!([{"convert":["counter::n","counter::n","counter::convert"]}]);
    let attached = choose("bare.json", &base, 2, &base);
    let mut detach = attached.clone();
    detach
        .as_object_mut()
        .unwrap()
        .remove("targetProjectRevision");
    let adopt = json!({"op":"adopt"});
    let tick = json!({"op":"call","entry":"counter::tick"});
    for profile in ["interpreter", "jit"] {
        let denied = app.run(profile, &["run", "base"], &attempts, false);
        for row in denied {
            assert_eq!(row["status"], "Stale", "{row}");
            assert_eq!(row["generation"], 0);
            check_version(&row, &base);
        }
        let rows = app.run(
            profile,
            &["run", "base"],
            &[
                tick.clone(),
                prepare("latest.json", &base, 0),
                choose("bad.json", &base, 0, &target),
                failed.clone(),
                adopt.clone(),
                background.clone(),
                json!({"op":"finish"}),
                json!({"op":"preview"}),
                adopt.clone(),
                tick.clone(),
                choose("old.json", &target, 1, &base),
                adopt.clone(),
                tick.clone(),
                select.clone(),
                prepare("bare.json", &base, 2),
                attached.clone(),
                detach.clone(),
                adopt.clone(),
                tick.clone(),
            ],
            false,
        );
        assert_eq!(rows[0]["result"], 1);
        assert_eq!(rows[1]["status"], "Conflict");
        assert_eq!(rows[2]["status"], "Conflict");
        assert_eq!(rows[3]["status"], "Prepared");
        assert_eq!(rows[4]["status"], "Failed", "{}", rows[4]);
        assert!(rows[4]["error"].as_str().unwrap().contains("DivideZero"));
        assert_eq!(rows[5]["status"], "Preparing");
        assert_eq!(rows[6]["status"], "Prepared");
        assert_eq!(rows[7]["status"], "Previewed");
        for row in &rows[..8] {
            check_version(row, &base);
            assert_eq!(row["generation"], 0);
        }
        check_version(&rows[8], &target);
        assert_eq!(rows[8]["generation"], 1);
        assert_eq!(rows[9]["result"], 6);
        assert_eq!(rows[10]["status"], "Prepared");
        assert_eq!(rows[10]["result"]["report"]["compiled"], json!([]));
        assert_eq!(rows[10]["result"]["report"]["bytecode"], json!({}));
        check_version(&rows[11], &base);
        assert_eq!(rows[11]["generation"], 2);
        assert_eq!(rows[12]["result"], 7);
        assert_eq!(rows[13]["status"], "Stale");
        assert_eq!(rows[14]["status"], "Conflict");
        assert_eq!(rows[15]["status"], "Stale");
        assert_eq!(rows[16]["status"], "Prepared");
        assert_eq!(rows[17]["status"], "Adopted");
        assert_eq!(rows[17]["generation"], 3);
        assert!(rows[17].get("projectRevision").is_none());
        assert_eq!(rows[18]["result"], 8);
    }
}
