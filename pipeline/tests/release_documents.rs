use faux::SourceFile;
use faux_pipeline::release::{Change, Release, decode_document};
use serde_json::{Value, json};

fn base() -> Release {
    Release::compile(&[SourceFile {
        text: "module inputs : sim\nfn total(n:i32)->i32 { n }".into(),
        path: "inputs.fox".into(),
        is_mod: false,
    }])
    .unwrap()
}

#[test]
fn deep_structured_changes_and_releases_round_trip_through_the_same_bytes() {
    let base = base();
    let sum = vec!["n"; 60].join(" + ");
    let addition =
        format!("module edits : sim\npatch sum on inputs.total {{ replace(n) {{ {sum} }} }}");
    let (change, edited) = base.preview(&json!([{"add":addition}])).unwrap();
    let body = serde_json::to_vec(&change).unwrap();
    assert!(serde_json::from_slice::<Change>(&body).is_err());
    let decoded: Change = decode_document(&body).unwrap();
    assert_eq!(body, serde_json::to_vec(&decoded).unwrap());
    let next = base.derive(&decoded).unwrap();
    assert_eq!(edited.version(), next.version());
    let published = next.encode().unwrap();
    let reopened = Release::decode(&published).unwrap();
    assert_eq!(published, reopened.encode().unwrap());
    assert_eq!(edited.version(), reopened.version());
    let observation = reopened.observe("inputs::total", &[json!(7)]).unwrap();
    assert_eq!(json!(observation)["result"], 420);
}

#[test]
fn strings_are_opaque_and_json_syntax_and_the_depth_limit_are_still_checked() {
    let text = json!({ "name": "\\\"{[]}".repeat(500), "path": "[{\\".repeat(500) });
    let encoded = serde_json::to_string(&text).unwrap();
    assert_eq!(decode_document::<Value>(encoded.as_bytes()).unwrap(), text);
    let nested = |n| format!("{}{encoded}{}", "[".repeat(n), "]".repeat(n));
    let deep = nested(200);
    assert_eq!(
        decode_document::<Value>(deep.as_bytes())
            .unwrap()
            .to_string(),
        deep
    );
    assert!(decode_document::<Value>(format!("{deep} true").as_bytes()).is_err());
    assert!(
        decode_document::<Value>(nested(300).as_bytes())
            .unwrap_err()
            .contains("嵌套")
    );
    assert!(decode_document::<Value>(b"[[[}}}").is_err());
    assert!(decode_document::<Value>(br#""unterminated\"#).is_err());
}

#[test]
fn too_deep_edits_fail_before_publishing_an_unreadable_version() {
    let base = base();
    let body = vec!["n"; 250].join(" + ");
    let module =
        format!("module edits : sim\npatch sum on inputs.total {{ replace(n) {{ {body} }} }}");
    let edit = json!([{"add":module}]);
    assert!(base.edit(&edit).err().unwrap().contains("嵌套"));
    let unit = SourceFile {
        path: "inputs.fox".into(),
        text: format!("module inputs : sim\nfn total(n:i32)->i32 {{ {body} }}"),
        is_mod: false,
    };
    assert!(Release::compile(&[unit]).err().unwrap().contains("嵌套"));
    let mut tree = Value::Null;
    for _ in 0..300 {
        tree = Value::Array(vec![tree]);
    }
    assert!(base.edit(&tree).err().unwrap().contains("嵌套"));
    assert_eq!(
        json!(base.observe("inputs::total", &[json!(7)]).unwrap())["result"],
        7
    );
}

#[test]
fn nested_calls_and_boolean_expressions_run_after_reopening() {
    let file = SourceFile {
        path: "nested.fox".into(),
        text: format!(
            "module nested : sim
            fn step(n:i32)->i32 {{ n + 1 }}
            fn calls(n:i32)->i32 {{ {}n{} }}
            fn flag(x:bool)->bool {{ {}x }}",
            "step(".repeat(44),
            ")".repeat(44),
            "not ".repeat(71)
        ),
        is_mod: false,
    };
    let publication = Release::compile(&[file]).unwrap().encode().unwrap();
    let program = Release::decode(&publication).unwrap();
    let run = |entry, value| json!(program.observe(entry, &[value]).unwrap())["result"].clone();
    assert_eq!(run("nested::calls", json!(2)), 46);
    assert_eq!(run("nested::flag", json!(true)), false);
}

#[test]
fn offline_and_running_tools_share_the_document_limit_and_candidate_checks() {
    use std::{fs, process::Command};
    let path = std::env::temp_dir().join(format!("faux-deep-preview-{}", std::process::id()));
    fs::create_dir_all(&path).unwrap();
    let mut text = String::from("module packets : sim\n");
    let mut value = json!(52);
    let mut ty = String::from("i32");
    for index in 0..134 {
        let name = format!("Box{index}");
        text.push_str(&format!("struct {name} {{ payload:{ty} }}\n"));
        ty = name;
        value = json!({"payload":value});
    }
    text.push_str(&format!("fn echo(value:{ty})->{ty} {{ value }}"));
    let base = Release::compile(&[SourceFile {
        path: "gone.fox".into(),
        text,
        is_mod: false,
    }])
    .unwrap();
    let bytes = base.encode().unwrap();
    fs::write(path.join("app"), &bytes).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_faux-pipeline"))
            .current_dir(&path)
            .args(["release"])
            .args(args)
            .output()
            .unwrap()
    };
    let read = |args: &[&str]| {
        let out = run(args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        decode_document::<Value>(&out.stdout).unwrap()
    };
    let args = format!("[{value}]");
    assert_eq!(read(&["reference", "app", "packets::echo", &args]), value);
    assert_eq!(
        read(&["observe", "app", "packets::echo", &args])["result"],
        value
    );
    for command in ["observe", "reference"] {
        for bad in [
            format!("{args} false"),
            format!("{}0{}", "[".repeat(257), "]".repeat(257)),
        ] {
            assert!(
                !run(&[command, "app", "packets::echo", &bad])
                    .status
                    .success()
            );
        }
    }
    let edits = json!([{"revise":"packets::echo","body":"{ let saved = value; saved }"}]);
    fs::write(path.join("edits"), edits.to_string()).unwrap();
    let expected = base.preview_report(&edits, "packets::echo").unwrap();
    assert_eq!(
        read(&["preview", "app", "edits", "packets::echo"]),
        expected
    );
    assert_eq!(
        read(&["preview", "app", "edits"]),
        base.preview_report(&edits, "").unwrap()
    );
    let missing = read(&["preview", "app", "edits", "packets::absent"]);
    assert!(missing["error"].is_string());
    assert_eq!(missing["version"], base.version());
    let change = expected["change"].to_string();
    let repeated = change.replacen('{', r#"{"base":"duplicate","#, 1);
    fs::write(path.join("duplicate"), repeated).unwrap();
    assert!(
        !run(&["derive", "app", "discard", "duplicate"])
            .status
            .success()
    );
    assert!(!path.join("discard").exists());
    fs::write(path.join("change"), change).unwrap();
    assert!(run(&["derive", "app", "next", "change"]).status.success());
    assert_eq!(read(&["reference", "next", "packets::echo", &args]), value);
    assert_eq!(fs::read_to_string(path.join("app")).unwrap(), bytes);
    fs::remove_dir_all(path).unwrap();
}
