//! 标准库在每种执行方式下的结果相同：解释器 `fauxc run`、参考执行器、快速解释器、
//! 整个封好的本机代码、可以装模组的本机代码。
//!
//! `fixtures/library/` 里每个程序自己检查性质，全都成立时只打印一行“全部通过”；
//! `std/examples/` 里的示范程序也在这里跑，输出和旁边的 `.txt` 逐行相同。

use faux::{SourceFile, library::complete};
use faux_exec::reference::{FrameMeter, Session};
use faux_pipeline::{Script, load_modules};
use serde_json::json;
use std::{fs, path::{Path, PathBuf}, process::Command};

const BUDGET: u64 = 400_000_000;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn file(path: &Path, is_mod: bool) -> SourceFile {
    SourceFile { path: path.display().to_string(), text: fs::read_to_string(path).unwrap(), is_mod }
}

fn inline(name: &str, text: &str, is_mod: bool) -> SourceFile {
    SourceFile { path: format!("{name}.fx"), text: text.into(), is_mod }
}

fn module(source: &SourceFile) -> String {
    source.text.lines().find_map(|line| line.strip_prefix("module ")).unwrap().split([' ', ':']).next().unwrap().into()
}

fn meter(budget: u64) -> FrameMeter {
    FrameMeter { budget, fuel: budget }
}

/// 在各种执行方式下调用最后一个本体模块的 `main`，核对输出和故障，返回输出和故障说明。
fn agree(sources: Vec<SourceFile>, budgets: &[u64]) -> (Vec<String>, Option<String>) {
    let sources = complete(sources);
    let (hosts, mods): (Vec<_>, Vec<_>) = sources.iter().cloned().partition(|source| !source.is_mod);
    let entry = format!("{}.main", module(hosts.last().unwrap()));

    let built = faux::build(&sources).unwrap_or_else(|errors| panic!("{}", errors.join("\n")));
    let mut session = faux::run::Session::new(built.code, &[]).unwrap();
    let called = session.call(&entry, vec![]);
    let output = session.output.clone();

    let script: Script = serde_json::from_value(json!({"frames": 0, "call": entry, "budget": BUDGET, "fuel": BUDGET})).unwrap();
    let artifacts = faux::emit_artifacts(&sources).unwrap();
    let loaded = load_modules(artifacts, hosts.len(), &script).unwrap();
    let region = entry.replace(".main", "::main");
    let code = faux_vm::compile(&loaded.program).unwrap();
    let mut fault = None;
    for budget in budgets.iter().copied().chain([BUDGET]) {
        let mut reference = Session::new(&loaded.program).unwrap();
        let expected = reference.root(&region, 0, false, meter(budget)).unwrap();
        let mut fast = code.simulation();
        let actual = fast.root::<true>(&region, meter(budget)).unwrap();
        assert_eq!(actual.as_ref().err().map(|fault| (fault.kind, &fault.site)), expected.as_ref().err().map(|fault| (fault.kind, &fault.site)), "{entry}：快速解释器在预算 {budget} 下的故障不同");
        if budget == BUDGET {
            assert_eq!(reference.output, output, "{entry}：参考执行器的输出不同");
            assert_eq!(fast.output, output, "{entry}：快速解释器的输出不同");
            assert_eq!(expected.is_err(), called.is_err(), "{entry}：故障不同");
            fault = called.as_ref().err().map(|record| record.message.clone());
        }
    }

    let directory = std::env::temp_dir().join(format!("faux-library-{}-{}", module(sources.last().unwrap()), std::process::id()));
    faux::emit::write(&sources, &directory.join("all")).unwrap();
    faux::emit::write(&hosts, &directory.join("base")).unwrap();
    let modes: &[&str] = if mods.is_empty() { &["compare", "compare-sealed", "compare-shared"] } else { &["compare-shared"] };
    for budget in budgets.iter().copied().chain([BUDGET]) {
        let script = directory.join("script.json");
        fs::write(&script, json!({"frames": 0, "call": entry, "budget": budget, "fuel": budget}).to_string()).unwrap();
        for mode in modes {
            let mut command = Command::new(env!("CARGO_BIN_EXE_program"));
            command.arg(mode).arg(directory.join("all")).arg(&script).arg(directory.join(mode));
            if *mode == "compare-shared" {
                command.arg("--baseline").arg(directory.join("base"));
            }
            command.args(hosts.iter().map(module));
            if !mods.is_empty() {
                command.arg("--mods").args(mods.iter().map(module));
            }
            let result = command.output().unwrap();
            let message = String::from_utf8_lossy(&result.stderr);
            // 开局故障一致时也以失败退出，报的是这个故障本身。
            assert!(
                result.status.success() || message.lines().any(|line| line.starts_with("开局故障：") || line.starts_with("开局调用故障：")),
                "{entry}：{mode} 在预算 {budget} 下不一致\n{message}"
            );
            if budget == BUDGET {
                assert_eq!(result.status.success(), fault.is_none(), "{entry}：{mode}\n{message}");
            }
        }
    }
    fs::remove_dir_all(&directory).unwrap();
    (output, fault)
}

/// 一个自查程序：所有执行方式都一致，而且全部通过。
fn passes(name: &str) {
    let path = root().join("native/tests/fixtures/library").join(format!("{name}.fx"));
    let (output, fault) = agree(vec![file(&path, false)], &[]);
    assert_eq!((output, fault), (vec!["全部通过".to_owned()], None));
}

/// 预期会报故障的一段代码。
fn faults(uses: &str, body: &str) -> String {
    let text = format!("module broken : any\n{uses}\nfn main() {{\n{body}\n}}\n");
    let (_, fault) = agree(vec![inline("broken", &text, false)], &[]);
    fault.expect("应当报故障")
}

#[test]
fn bits() {
    passes("bits");
}

#[test]
fn text_codes() {
    passes("codes");
}

#[test]
fn library_shaped_code() {
    passes("generic");
}

#[test]
fn budgets_run_out_at_the_same_place() {
    let text = "module spend : any\nuse std.bits.*\nuse std.text.*\nfn main() {\n    var n = 1\n    for i in 0..20 {\n        n = bit_xor(n * 3, i) % 1000\n        print(text_from_codes(format(n).codes()))\n    }\n}\n";
    let (output, fault) = agree(vec![inline("spend", text, false)], &[0, 1, 7, 40, 41, 42, 43, 44, 45, 46, 60]);
    assert_eq!((output.len(), fault), (20, None));
}

#[test]
fn only_used_modules_are_added() {
    let plain = inline("plain", "module plain : any\n// use std.bits\nfn main() { print(\"好\") }\n", false);
    let names = |sources: Vec<SourceFile>| complete(sources).iter().map(module).collect::<Vec<_>>();
    assert_eq!(names(vec![plain.clone()]), ["std.core", "plain"]);
    let own = inline("own", "module std.bits : any\nfn mine() {}\n", false);
    let user = inline("user", "module user : any\nuse std.bits.{mine}\nfn main() { mine() }\n", false);
    assert_eq!(names(vec![own, user]), ["std.core", "std.bits", "user"]);
    let addon = inline("addon", "module addon : any\nuse std.text.*\n", true);
    let all = complete(vec![plain, addon]);
    assert_eq!(all.iter().map(|source| (module(source), source.is_mod)).collect::<Vec<_>>(), [
        ("std.core".into(), false), ("std.text".into(), false), ("plain".into(), false), ("addon".into(), true),
    ]);

    let mut listed = faux::library::MODULES.iter().map(|(name, _)| format!("{name}.fx")).collect::<Vec<_>>();
    let mut present = fs::read_dir(root().join("std")).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".fx")).collect::<Vec<_>>();
    listed.sort();
    present.sort();
    assert_eq!(listed, present, "std/ 里的模块没有都列进 library.rs");
}

