//! 运行中的程序在已有扩展内追加子句。重发后再次修订该子句，保留原文件和引入来源。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::{ProjectStore, Release};
use serde_json::{Value, json};
use std::{fs, path::Path};

const CHARGE: &str = "billing::charge";
const BONUS: &str = "policy::bonus";
const PATH: &str = "extensions/费用.fox";
const POLICY: &str = "module policy : sim\r\n// 固定费用\r\nfn fee()->i32 {\r\n\t3\r\n}\r\npatch existing on billing.charge { map(n) { n+fee() } }\r\n";

const BILLING: &str = r#"module billing : sim
use std.program.*
var ticket:i64=0
var pending:Text=""
var report:Text=""
fn charge(n:i32)->i32 { n+1 }
fn status()->Text { read_property(adoption_result(ticket),"/status") }
fn during()->Text { pending }
fn impact()->Text { report }
fn submit(change:Text)->i32 {
    report=analyze_change(change)
    if read_property(report,"/base")!=current_program() { return -1 }
    ticket=request_adoption(change)
    pending=status()
    charge(2)
}
fn append(delta:i32)->i32 {
    let owner=inspect_definition("billing::charge")
    if read_property(owner,"/layers/0/id")!="policy::existing" { return -2 }
    submit(patch_integer("policy::bonus",read_property(owner,"/id"),"$entry","add",delta))
}
fn amend(delta:Text)->i32 {
    let clause=inspect_definition("policy::bonus")
    if read_property(clause,"/editableTarget/owner")!="billing::charge" { return -3 }
    let body=read_property(clause,"/editableBody")
    let path="/block/stmts/0/kind/Expr/kind/Binary/right/kind/Int"
    let edited=replace_property(body,path,quote_text(delta))
    submit(revise_definition(read_property(clause,"/id"),edited))
}"#;

fn initial() -> Release {
    let files =
        [("billing.fox", BILLING, false), (PATH, POLICY, true)].map(|(path, text, is_mod)| {
            SourceFile {
                path: path.into(),
                text: text.into(),
                is_mod,
            }
        });
    Release::compile_project(&files).unwrap()
}

fn change(mut invoke: impl FnMut(&str, &[Value]) -> Value, append: bool) -> Value {
    let (entry, delta, old, new) = if append {
        ("billing::append", json!(4), 6, 10)
    } else {
        ("billing::amend", json!("7"), 10, 13)
    };
    assert_eq!(invoke(CHARGE, &[json!(2)]), old);
    assert_eq!(invoke(entry, &[delta]), old);
    assert_eq!(invoke("billing::during", &[]), "Pending");
    assert_eq!(invoke("billing::status", &[]), "Adopted");
    assert_eq!(invoke(CHARGE, &[json!(2)]), new);
    let text = invoke("billing::impact", &[]);
    let report: Value = serde_json::from_str(text.as_str().unwrap()).unwrap();
    let kind = if append { "added" } else { "changed" };
    assert!(
        report[kind]
            .as_array()
            .unwrap()
            .iter()
            .any(|id| id == BONUS),
        "{report}"
    );
    assert_eq!(report["reintroduced"], json!([]));
    report
}

fn reference(base: &Release, append: bool) -> Release {
    let mut live = base.instantiate().unwrap();
    let report = change(|name, args| live.invoke(name, args).unwrap(), append);
    let result = live.current_release().unwrap();
    assert_eq!(report["base"], base.version());
    assert_eq!(report["target"], result.version());
    assert_eq!(
        report["baseProjectRevision"],
        base.project_revision().unwrap()
    );
    assert_eq!(
        report["targetProjectRevision"],
        result.project_revision().unwrap()
    );
    assert_ne!(base.project_revision(), result.project_revision());
    for name in [
        "billing::*",
        CHARGE,
        "billing::append",
        "policy::*",
        "policy::fee",
        "policy::existing",
    ] {
        let origin = base.inspect(name).unwrap()["origin"].clone();
        assert!(!origin.is_null(), "{name}");
        assert_eq!(result.inspect(name).unwrap()["origin"], origin, "{name}");
    }
    let layers = result.inspect(CHARGE).unwrap()["layers"].clone();
    assert_eq!(layers.as_array().unwrap().len(), 2);
    assert_eq!(layers[0]["id"], "policy::existing");
    assert_eq!(layers[1]["id"], BONUS);
    let clause = result.inspect(BONUS).unwrap();
    if append {
        assert!(base.inspect(BONUS).is_err());
        assert_eq!(clause["introducedBody"], clause["editableBody"]);
    } else {
        let previous = base.inspect(BONUS).unwrap();
        assert_eq!(clause["origin"], previous["origin"]);
        assert_eq!(clause["introducedBody"], previous["editableBody"]);
        assert_ne!(clause["editableBody"], previous["editableBody"]);
    }
    // 第二次申请和全量构建只依赖第一版写回的源码工程。
    let source = Release::decode_project(&result.encode_project().unwrap()).unwrap();
    assert_eq!(source.encode().unwrap(), result.encode().unwrap());
    source
}

fn checkout(base: &Release, current: &Release, dir: &Path) -> String {
    ProjectStore::checkout_release(current, dir).unwrap();
    let (opened, files) = ProjectStore::open_draft(dir).unwrap();
    assert_eq!(opened.version(), current.version());
    assert_eq!(opened.project_revision(), current.project_revision());
    let mut expected = base.project_files().unwrap();
    let text = fs::read_to_string(dir.join(PATH)).unwrap();
    let suffix = text.strip_prefix(POLICY).unwrap();
    assert_eq!(suffix.matches("patch bonus on billing.charge").count(), 1);
    assert!(!suffix.replace("\r\n", "").contains('\n'));
    expected.iter_mut().find(|f| f.path == PATH).unwrap().text = text.clone();
    assert_eq!(files, expected);
    text
}

#[test]
fn a_live_extension_accepts_a_new_clause_and_can_revise_it_after_republication() {
    let first = initial();
    let second = reference(&first, true);
    let third = reference(&second, false);
    let root = std::env::temp_dir().join(format!("faux-project-addition-{}", std::process::id()));
    let cache = root.join("build");
    let seed = root.join("seed");
    for (release, expected) in [(&first, 6), (&second, 10), (&third, 13)] {
        let exe = Executable::build_program(
            release.clone(),
            Default::default(),
            &cache,
            Profile::default(),
        )
        .unwrap();
        assert!(exe.report().compiled.is_empty() && exe.report().bytecode.is_empty());
        if expected == 6 {
            exe.export(&seed).unwrap();
        }
        assert_eq!(
            Instance::new(exe)
                .unwrap()
                .invoke(CHARGE, &[json!(2)])
                .unwrap(),
            expected
        );
    }
    for profile in [Profile::Interpreter, Profile::Jit] {
        let dir = root.join(format!("{profile:?}"));
        let republished = dir.join("published");
        let mut appended = String::new();
        for (append, app, base, next) in [
            (true, &seed, &first, &second),
            (false, &republished, &second, &third),
        ] {
            let exe = Executable::load(app, profile).unwrap();
            assert!(exe.report().compiled.is_empty() && exe.report().bytecode.is_empty());
            assert_eq!(exe.release().project_revision(), base.project_revision());
            let mut live = Instance::new(exe).unwrap();
            let report = change(|name, args| live.invoke(name, args).unwrap(), append);
            assert_eq!(report["target"], next.version());
            assert_eq!(
                report["targetProjectRevision"],
                next.project_revision().unwrap()
            );
            assert_eq!(
                live.current_release().encode().unwrap(),
                next.encode().unwrap()
            );
            let plan = live.executable().report();
            // 最外层仍执行已有子句。新增或修订的 bonus 位于它与原函数体之间。
            assert!(plan.aot.contains("policy::fee") && plan.aot.contains(CHARGE));
            let inner = format!("{CHARGE}#layer1");
            match profile {
                Profile::Interpreter => {
                    assert!(plan.bytecode.contains_key(&inner) && plan.compiled.is_empty())
                }
                Profile::Jit => assert!(
                    (plan.compiled.contains(&inner) || plan.reused_jit.contains(&inner))
                        && plan.bytecode.is_empty()
                ),
            }
            let draft = dir.join(if append { "appended" } else { "revised" });
            let text = checkout(&first, live.current_release(), &draft);
            if append {
                appended = text;
                live.executable().republish(&republished, &cache).unwrap();
            } else {
                let suffix = appended.strip_prefix(POLICY).unwrap();
                assert_eq!(suffix.matches('4').count(), 1);
                assert_eq!(text, format!("{POLICY}{}", suffix.replace('4', "7")));
            }
        }
    }
    fs::remove_dir_all(root).unwrap();
}
