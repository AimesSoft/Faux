//! 每个命令重新启动工具，读写的只有发布目录、导出文件和编辑器的草稿。
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};

const SERVICE: &str = include_str!("../../examples/evolving/service.fox");
const CORRECTION: &str = include_str!("../../examples/evolving/correction.fox");

fn rule(factor: u32) -> String {
    include_str!("../../examples/evolving/rule.fox")
        .replace("\r\n", "\n")
        .replace(
            "{ value * 2 }",
            &format!("{{\n\t  // 重量来自这里，保留缩进\n\t  value * {factor}  // 系数\n}}"),
        )
        .replace('\n', "\r\n")
}

struct Workspace(PathBuf);

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Workspace {
    fn build(case: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("faux-project-{case}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let ws = Self(dir);
        fs::create_dir(ws.0.join("src")).unwrap();
        ws.write("src/service.fox", SERVICE);
        ws.write("src/rule.fox", rule(2));
        ws.write("src/correction.fox", CORRECTION);
        ws.project(&[
            "build",
            "store",
            "src",
            "service.fox",
            "--mods",
            "rule.fox",
            "correction.fox",
        ]);
        fs::remove_dir_all(ws.0.join("src")).unwrap();
        ws
    }

    fn write(&self, path: &str, text: impl AsRef<[u8]>) {
        fs::write(self.0.join(path), text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.0.join(path)).unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_faux-pipeline"))
            .current_dir(&self.0)
            .arg("release")
            .args(args)
            .output()
            .unwrap()
    }

    fn success(&self, args: &[&str]) -> Output {
        let out = self.run(args);
        assert!(out.status.success(), "{args:?} {out:?}");
        out
    }

    fn query(&self, args: &[&str]) -> Value {
        let out = self.success(args);
        serde_json::from_slice(&out.stdout).unwrap_or_else(|err| panic!("{args:?} {err} {out:?}"))
    }

    fn project(&self, args: &[&str]) -> Value {
        self.query(&[&["project"][..], args].concat())
    }

    fn reject(&self, args: &[&str]) -> Output {
        let out = self.run(&[&["project"][..], args].concat());
        assert!(
            !out.status.success() && !out.stderr.is_empty(),
            "{args:?} {out:?}"
        );
        out
    }

    fn diagnostic(&self, args: &[&str]) -> Value {
        let out = self.reject(args);
        let report: Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|err| panic!("{args:?} {err} {out:?}"));
        assert!(!report["error"].is_null(), "{report}");
        report
    }

    fn receive(&self, file: &str) -> Value {
        self.query(&["reference", file, "service::receive", r#"["two"]"#])
    }
}

fn pair(report: &Value) -> (&str, &str) {
    (
        report["version"].as_str().unwrap(),
        report["projectRevision"].as_str().unwrap(),
    )
}

#[test]
fn a_manifest_build_keeps_the_declared_order_and_cannot_replace_an_existing_export() {
    let ws = Workspace::build("manifest");
    fs::create_dir(ws.0.join("input")).unwrap();
    ws.write("input/service.fox", SERVICE);
    ws.write("input/rule.fox", rule(4));
    ws.write("input/correction.fox", CORRECTION);
    ws.write(
        "input/.faux-project.json",
        json!({"files":[
            {"path":"service.fox"},
            {"path":"rule.fox", "is_mod":true},
            {"path":"correction.fox","is_mod":true}
        ]})
        .to_string(),
    );
    ws.reject(&["build", "declared", "input", "service.fox", "--mods"]);
    ws.reject(&["build", "declared", "input", "../input/service.fox"]);
    let built = ws.project(&["build", "declared", "input"]);
    let info = ws.project(&["inspect", "declared"]);
    assert_eq!(pair(&built), pair(&info));
    ws.project(&["export", "declared", "bundle"]);
    ws.reject(&["export", "store", "bundle"]);
    assert_eq!(ws.receive("bundle"), 7);
    ws.project(&["checkout", "declared", "draft"]);
    ws.reject(&["build", "another", "draft"]);
}

#[test]
fn alternating_file_and_structured_edits_survive_independent_republication() {
    let ws = Workspace::build("reopen");
    let initial = ws.project(&["export", "store", "first"]);
    ws.project(&["export", "store", "first.source", "--source"]);
    let draft = ws.project(&["checkout", "store", "draft"]);
    assert_eq!(pair(&draft), pair(&initial));
    assert_eq!(ws.read("draft/rule.fox"), rule(2));
    // 编辑器用临时文件替换原件，原声明与调用位置仍然有效。
    ws.write("replacement", rule(4));
    fs::rename(ws.0.join("replacement"), ws.0.join("draft/rule.fox")).unwrap();
    let preview = ws.project(&["preview", "store", "draft"]);
    let files = preview["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["path"], "rule.fox");
    assert_eq!(files[0]["before"], rule(2));
    assert_eq!(files[0]["after"], rule(4));
    assert!(preview["impact"].is_object());
    let before = ws.project(&["export", "store", "before"]);
    assert_eq!(pair(&before), pair(&initial));
    assert_eq!(ws.receive("before"), 5);
    let published = ws.project(&["publish", "store", "draft"]);
    let second = ws.project(&["export", "store", "second"]);
    ws.project(&["export", "store", "second.source", "--source"]);
    assert_eq!(pair(&published), pair(&second));
    assert_ne!(pair(&initial).0, pair(&second).0);
    assert_ne!(pair(&initial).1, pair(&second).1);

    let mut definition = ws.query(&["inspect", "second", "rule::weight"]);
    let body = &mut definition["editableBody"];
    let number = body
        .pointer_mut("/block/stmts/0/kind/Expr/kind/Binary/right/kind/Int")
        .unwrap();
    assert_eq!(*number, "4");
    *number = json!("6");
    ws.write(
        "edits.json",
        json!([{"revise":"rule::weight","body":body}]).to_string(),
    );
    ws.success(&["edit", "second", "revised", "edits.json"]);
    ws.reject(&["import", "store", "revised", "--base", "first"]);
    let imported = ws.project(&["import", "store", "revised", "--base", "second"]);
    let third = ws.project(&["export", "store", "third"]);
    ws.project(&["export", "store", "third.source", "--source"]);
    let source = ws.read("third.source");
    let archive: Value = serde_json::from_str(&source).unwrap();
    assert!(archive.get("modules").is_none() && archive.get("files").is_none());
    ws.write("tampered.source", source.replace("value * 6", "value * 8"));
    ws.reject(&["import", "tampered", "tampered.source", "--source"]);
    assert_eq!(pair(&imported), pair(&third));
    assert_ne!(pair(&second).0, pair(&third).0);
    assert_ne!(pair(&second).1, pair(&third).1);

    for path in ["draft", "store"] {
        fs::remove_dir_all(ws.0.join(path)).unwrap();
    }
    for path in [
        "before",
        "revised",
        "edits.json",
        "first",
        "second",
        "third",
    ] {
        fs::remove_file(ws.0.join(path)).unwrap();
    }
    let mut identities = None;
    for (version, report, factor) in [
        ("first", &initial, 2),
        ("second", &second, 4),
        ("third", &third, 6),
    ] {
        let source = format!("{version}.source");
        ws.reject(&["import", "restored", &source]);
        let restored = ws.project(&["import", "restored", &source, "--source"]);
        assert_eq!(pair(&restored), pair(report));
        ws.project(&["checkout", "restored", "fresh"]);
        assert_eq!(ws.read("fresh/service.fox"), SERVICE);
        assert_eq!(ws.read("fresh/correction.fox"), CORRECTION);
        assert_eq!(ws.read("fresh/rule.fox"), rule(factor));
        ws.project(&["export", "restored", "copy"]);
        assert_eq!(ws.receive("copy"), factor + 3);
        let listing = ws.query(&["inspect", "copy"]);
        let packages: Vec<_> = listing["packages"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .filter(|name| matches!(*name, "service::*" | "rule::*" | "correction::*"))
            .collect();
        assert_eq!(packages, ["service::*", "rule::*", "correction::*"]);
        let inspect = |name| ws.query(&["inspect", "copy", name]);
        let weight = inspect("rule::weight");
        let layer = inspect("rule::double");
        let premium = inspect("correction::premium");
        assert_eq!(layer["layers"][0]["id"], "correction::premium");
        let current = json!([
            weight["origin"],
            layer["origin"],
            premium["origin"],
            layer["layers"]
        ]);
        assert!(current.as_array().unwrap().iter().all(|v| !v.is_null()));
        assert_eq!(identities.get_or_insert_with(|| current.clone()), &current);
        if factor != 6 {
            fs::remove_dir_all(ws.0.join("restored")).unwrap();
            fs::remove_dir_all(ws.0.join("fresh")).unwrap();
            fs::remove_file(ws.0.join("copy")).unwrap();
        }
    }
    ws.write("fresh/rule.fox", rule(8));
    ws.project(&["publish", "restored", "fresh"]);
    ws.project(&["export", "restored", "fourth"]);
    assert_eq!(ws.receive("fourth"), 11);
    assert_eq!(ws.receive("copy"), 9);
    ws.project(&["export", "restored", "bare", "--structured"]);
    ws.reject(&["import", "incomplete", "bare"]);
    ws.write(
        "retry.json",
        r#"[{"revise":"rule::weight","body":"{ value * 10 }"}]"#,
    );
    ws.success(&["edit", "bare", "updated", "retry.json"]);
    assert_eq!(ws.receive("updated"), 13);
}

#[test]
fn conflicting_publications_preserve_both_the_winner_and_the_unpublished_draft() {
    let ws = Workspace::build("conflict");
    let original = ws.project(&["checkout", "store", "a"]);
    ws.project(&["checkout", "store", "b"]);
    ws.write("a/rule.fox", rule(4));
    ws.write("b/rule.fox", rule(6));
    let winner = ws.project(&["publish", "store", "a"]);
    let stale = ws.diagnostic(&["publish", "store", "b"]);
    assert_eq!(pair(&stale["base"]), pair(&original));
    assert_eq!(pair(&stale["current"]), pair(&winner));
    assert_eq!(stale["files"][0]["after"], rule(6));
    assert_eq!(stale["publishedFiles"][0]["after"], rule(4));
    ws.reject(&["merge", "store", "b", "combined"]);
    ws.reject(&["checkout", "store", "b"]);
    assert_eq!(ws.read("b/rule.fox"), rule(6));
    ws.project(&["export", "store", "winner"]);
    assert_eq!(ws.receive("winner"), 7);
}

#[test]
fn stale_ranges_require_a_new_draft_even_when_other_files_merge_cleanly() {
    let ws = Workspace::build("merge");
    let base = ws.project(&["checkout", "store", "comments"]);
    ws.project(&["checkout", "store", "pricing"]);
    let commented = format!("// 移动后续定义的位置\r\n{}", rule(2));
    let pricing = CORRECTION.replace("+ 3", "+ 17");
    ws.write("comments/rule.fox", &commented);
    ws.write("pricing/correction.fox", &pricing);
    let current = ws.project(&["publish", "store", "comments"]);
    assert_eq!(pair(&base).0, pair(&current).0);
    assert_ne!(pair(&base).1, pair(&current).1);
    ws.reject(&["publish", "store", "pricing"]);
    let edit = json!([{"revise":"rule::weight","body":"{ value * 8 }"}]);
    let change = |snapshot: &Value| json!({"base":snapshot["version"],"projectRevision":snapshot["projectRevision"],"edits":edit});
    ws.write("edit", edit.to_string());
    ws.reject(&["merge", "store", "pricing", "with-edit", "--edits", "edit"]);
    ws.write("edit", change(&base).to_string());
    ws.reject(&["merge", "store", "pricing", "with-edit", "--edits", "edit"]);
    ws.write("edit", change(&current).to_string());
    let preview = ws.project(&["merge", "store", "pricing", "with-edit", "--edits", "edit"]);
    assert!(
        preview["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|file| file["path"] == "rule.fox"
                && file["after"].as_str().unwrap().contains("value * 8"))
    );
    assert_eq!(ws.read("with-edit/rule.fox"), commented);
    ws.project(&["merge", "store", "pricing", "merged"]);
    assert_eq!(ws.read("pricing/rule.fox"), rule(2));
    assert_eq!(ws.read("merged/rule.fox"), commented);
    assert_eq!(ws.read("merged/correction.fox"), pricing);
    let before = ws.project(&["export", "store", "before"]);
    assert_eq!(pair(&before), pair(&current));
    assert_eq!(ws.receive("before"), 5);
    ws.project(&["publish", "store", "merged"]);
    ws.reject(&["publish", "store", "with-edit", "--edits", "edit"]);
    ws.project(&["export", "store", "after"]);
    assert_eq!(ws.receive("after"), 19);
}

#[test]
fn an_invalid_batch_never_exposes_the_valid_half() {
    let ws = Workspace::build("batch");
    let original = ws.project(&["checkout", "store", "batch"]);
    ws.write("batch/rule.fox", rule(4));
    ws.write(
        "batch/correction.fox",
        CORRECTION.replace("rule.double", "rule.missing"),
    );
    let invalid = ws.diagnostic(&["preview", "store", "batch"]);
    assert_eq!(invalid["files"].as_array().unwrap().len(), 2);
    ws.diagnostic(&["publish", "store", "batch"]);
    assert_eq!(ws.read("batch/rule.fox"), rule(4));
    assert!(ws.read("batch/correction.fox").contains("rule.missing"));
    let failed = ws.project(&["export", "store", "before"]);
    assert_eq!(pair(&original), pair(&failed));
    assert_eq!(ws.receive("before"), 5);
    ws.write("batch/correction.fox", CORRECTION.replace("+ 3", "+ 7"));
    ws.project(&["publish", "store", "batch"]);
    ws.project(&["export", "store", "after"]);
    assert_eq!(ws.receive("after"), 11);
}

#[test]
fn a_move_and_a_body_change_preserve_the_same_declaration() {
    let ws = Workspace::build("move");
    ws.project(&["export", "store", "before"]);
    ws.project(&["checkout", "store", "draft"]);
    let manifest = "draft/.faux-project.json";
    let mut files: Value = serde_json::from_str(&ws.read(manifest)).unwrap();
    let input = files["files"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|file| file["path"] == "rule.fox")
        .unwrap();
    input["path"] = json!("pricing.fox");
    ws.write(manifest, files.to_string());
    ws.reject(&["publish", "store", "draft"]);
    fs::rename(ws.0.join("draft/rule.fox"), ws.0.join("draft/pricing.fox")).unwrap();
    ws.write("draft/pricing.fox", rule(8));
    ws.write("moves", r#"{"rule.fox":"pricing.fox"}"#);
    ws.project(&["publish", "store", "draft", "--moves", "moves"]);
    ws.project(&["export", "store", "after"]);
    ws.project(&["checkout", "store", "again"]);
    assert!(!ws.0.join("again/rule.fox").exists());
    assert_eq!(ws.read("again/pricing.fox"), rule(8));
    let original = ws.query(&["inspect", "before", "rule::weight"]);
    let changed = ws.query(&["inspect", "after", "rule::weight"]);
    assert_eq!(changed["origin"], original["origin"]);
    assert_ne!(changed["revision"], original["revision"]);
    assert_eq!(ws.receive("after"), 11);
}

#[test]
fn split_calls_require_a_reviewed_target_and_preserve_it_after_reopening() {
    let ws = Workspace::build("split");
    ws.project(&["checkout", "store", "draft"]);
    let split = rule(2).replace(
        "{ weight(1) } else",
        r#"{ #two weight(1) } else if message == "four" { #four weight(2) } else"#,
    );
    ws.write("draft/rule.fox", &split);
    let report = ws.diagnostic(&["preview", "store", "draft"]);
    let selector = &report["error"]["selectors"][0];
    assert_eq!(selector["clause"], "correction::premium");
    let candidates = selector["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 2);
    for key in ["two", "four"] {
        assert!(
            candidates
                .iter()
                .any(|c| c["key"] == key && c["valid"] == true)
        );
    }
    ws.reject(&["publish", "store", "draft"]);
    assert_eq!(ws.read("draft/rule.fox"), split);
    ws.write(
        "edits",
        r#"[{"retarget":"correction::premium","target":"rule::double","key":"four"}]"#,
    );
    ws.project(&["publish", "store", "draft", "--edits", "edits"]);
    ws.project(&["export", "store", "chosen", "--source"]);
    fs::remove_dir_all(ws.0.join("draft")).unwrap();
    fs::remove_file(ws.0.join("edits")).unwrap();
    fs::remove_dir_all(ws.0.join("store")).unwrap();
    ws.project(&["import", "restored", "chosen", "--source"]);
    ws.project(&["checkout", "restored", "again"]);
    assert_eq!(ws.read("again/rule.fox"), split);
    ws.project(&["export", "restored", "copy"]);
    let owner = ws.query(&["inspect", "copy", "rule::double"]);
    assert_eq!(owner["layers"][0]["key"], "four");
    assert_eq!(ws.receive("copy"), 2);
    assert_eq!(
        ws.query(&["reference", "copy", "service::receive", r#"["four"]"#]),
        7
    );
}

// 等到子进程打开写锁才替换文件，保证这次保存发生在编译之后。
#[cfg(target_os = "linux")]
#[test]
fn publication_rechecks_the_entire_input_batch_after_waiting_for_the_lock() {
    use std::{
        process::Stdio,
        time::{Duration, Instant},
    };
    let ws = Workspace::build("late-save");
    let late_save = |args: &[&str], path: &str, updated: &str| {
        let root = ws.0.join(args[1]);
        fs::create_dir_all(&root).unwrap();
        let lock_path = root.join("publish.lock");
        let lock = fs::File::options()
            .create(true)
            .append(true)
            .open(&lock_path)
            .unwrap();
        lock.lock().unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_faux-pipeline"))
            .current_dir(&ws.0)
            .args(["release", "project"])
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        let fds = format!("/proc/{}/fd", child.id());
        while !fs::read_dir(&fds)
            .unwrap()
            .flatten()
            .any(|fd| fs::read_link(fd.path()).as_ref().ok() == Some(&lock_path))
        {
            assert!(child.try_wait().unwrap().is_none(), "{args:?}");
            assert!(Instant::now() < deadline, "{args:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
        ws.write(path, updated);
        drop(lock);
        let out = child.wait_with_output().unwrap();
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("Stale"),
            "{args:?} {out:?}"
        );
        assert_eq!(ws.read(path), updated);
    };

    let initial = ws.project(&["checkout", "store", "draft"]);
    ws.write("draft/rule.fox", rule(4));
    ws.write("moves", "{}");
    ws.write("edits", "[]");
    let publish = [
        "publish", "store", "draft", "--moves", "moves", "--edits", "edits",
    ];
    late_save(&publish, "moves", r#"{"rule.fox":"price.fox"}"#);
    ws.write("moves", "{}");
    late_save(&publish, "edits", r#"[{"remove":"correction"}]"#);
    ws.write("edits", "[]");
    late_save(&publish, "draft/rule.fox", &rule(6));
    assert_eq!(pair(&ws.project(&["inspect", "store"])), pair(&initial));
    ws.project(&publish);
    ws.project(&["export", "store", "copy"]);
    assert_eq!(ws.receive("copy"), 9);

    fs::create_dir(ws.0.join("src")).unwrap();
    ws.write("src/service.fox", SERVICE);
    let build = ["build", "new", "src", "service.fox"];
    late_save(
        &build,
        "src/service.fox",
        &format!("// 新保存的原文\n{SERVICE}"),
    );
    assert!(!ws.0.join("new/current.json").exists());
    ws.project(&build);
    ws.project(&["checkout", "new", "fresh"]);
    assert_eq!(ws.read("fresh/service.fox"), ws.read("src/service.fox"));

    ws.project(&["export", "new", "other", "--source"]);
    ws.project(&["export", "store", "source", "--source"]);
    let import = ["import", "restored", "source", "--source"];
    late_save(&import, "source", &ws.read("other"));
    assert!(!ws.0.join("restored/current.json").exists());
    assert_eq!(
        pair(&ws.project(&import)),
        pair(&ws.project(&["inspect", "new"]))
    );
}

#[test]
fn a_published_fork_cannot_replace_the_shared_checkout() {
    let ws = Workspace::build("sibling");
    ws.project(&["export", "store", "first"]);
    ws.project(&["import", "mine", "first"]);
    ws.project(&["checkout", "mine", "draft"]);
    ws.write("draft/rule.fox", rule(6));
    ws.project(&["publish", "mine", "draft"]);
    ws.project(&["checkout", "mine", "sibling"]);
    ws.project(&["checkout", "store", "upstream"]);
    ws.write("upstream/correction.fox", CORRECTION.replace("+ 3", "+ 5"));
    ws.project(&["publish", "store", "upstream"]);
    let failure = ws.diagnostic(&["merge", "store", "sibling", "wrong"]);
    assert!(failure["error"].to_string().contains("共同来源"));
    assert!(!ws.0.join("wrong").exists());
    assert_eq!(ws.read("sibling/rule.fox"), rule(6));
    ws.project(&["merge", "store", "draft", "combined"]);
    ws.project(&["publish", "store", "combined"]);
    ws.project(&["export", "store", "result"]);
    assert_eq!(ws.receive("result"), 11);
}

#[test]
fn merge_reports_both_providers_before_writing_a_misbound_draft() {
    let ws = Workspace::build("providers");
    fs::create_dir(ws.0.join("provider")).unwrap();
    ws.write("provider/a.fox", "module a : sim\nfn other()->i32 { 0 }");
    ws.write("provider/b.fox", "module b : sim\nfn rate()->i32 { 2 }");
    let reader = "module reader : sim\nuse a.*\nuse b.*\nfn bill()->i32 { 9 }";
    ws.write("provider/reader.fox", reader);
    ws.project(&["build", "rates", "provider", "a.fox", "b.fox", "reader.fox"]);
    for dir in ["mine", "up"] {
        ws.project(&["checkout", "rates", dir]);
    }
    ws.write("mine/reader.fox", reader.replace('9', "rate()"));
    ws.write("up/a.fox", "module a : sim\nfn other()->i32 { 0 }\nfn rate()->i32 { 1 }");
    ws.project(&["publish", "rates", "up"]);
    let report = ws.diagnostic(&["merge", "rates", "mine", "combined"]);
    let error = report["error"].to_string();
    assert!(error.contains("a::rate") && error.contains("b::rate"), "{error}");
    assert!(!ws.0.join("combined").exists());
    ws.write("mine/reader.fox", reader.replace('9', "b.rate()"));
    ws.project(&["merge", "rates", "mine", "combined"]);
    ws.project(&["publish", "rates", "combined"]);
    ws.project(&["export", "rates", "updated"]);
    assert_eq!(ws.query(&["reference", "updated", "reader::bill", "[]"]), 2);
}
