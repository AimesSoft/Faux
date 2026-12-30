//! 标准库在每种执行方式下的结果相同：解释器 `fauxc run`、参考执行器、快速解释器、
//! 整个封好的本机代码、可以装模组的本机代码。
//!
//! `fixtures/library/` 里每个程序自己检查性质，全都成立时只打印一行“全部通过”；
//! `examples/` 里的示范程序也在这里跑，输出和旁边的 `.txt` 逐行相同。

use faux::{SourceFile, library};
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
    SourceFile { path: format!("{name}.fox"), text: text.into(), is_mod }
}

fn module(source: &SourceFile) -> String {
    source.text.lines().find_map(|line| line.strip_prefix("module ")).unwrap().split([' ', ':']).next().unwrap().into()
}

// 在只内嵌通用库的构建中，示范程序从源码目录显式提供自己引入的其余模块。
fn complete(sources: Vec<SourceFile>) -> Vec<SourceFile> {
    let extra: Vec<_> = ["voxel", "worldgen", "motion", "canvas", "rig", "cloth", "toys"]
        .into_iter()
        .filter(|name| !library::MODULES.iter().any(|(module, _)| module == name))
        .map(|name| (name, fs::read_to_string(root().join(format!("std/{name}.fox"))).unwrap()))
        .collect();
    let mut modules = library::MODULES.to_vec();
    modules.extend(extra.iter().map(|(name, source)| (*name, source.as_str())));
    library::complete_from(sources, &modules)
}

fn meter(budget: u64) -> FrameMeter {
    FrameMeter { budget, fuel: budget }
}

/// 整个程序都是本机代码、封成不能装模组的一份、可以装模组的一份。
const ALL: &[&str] = &["compare", "compare-sealed", "compare-shared"];
/// 装了模组就只有这一种；它把本机代码和解释执行混着用，最容易出岔子。
const SHARED: &[&str] = &["compare-shared"];

/// 在各种执行方式下调用最后一个本体模块的 `main`，核对输出和故障，返回输出和故障说明。
fn agree(sources: Vec<SourceFile>, budgets: &[u64], modes: &[&str]) -> (Vec<String>, Option<String>) {
    // 本体的原生版是单独编出来的，那时还不知道会装什么模组，也就没有只有模组才用的库模块。
    let alone = complete(sources.iter().filter(|source| !source.is_mod).cloned().collect());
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
    let (optimized, _) = faux_vm::compile_optimized(&loaded.program, faux_vm::Passes::ALL, Default::default()).unwrap();
    let mut fault = None;
    for budget in budgets.iter().copied().chain([BUDGET]) {
        let mut reference = Session::new(&loaded.program).unwrap();
        let expected = reference.root(&region, 0, false, meter(budget)).unwrap();
        let mut fast = code.simulation();
        let actual = fast.root::<true>(&region, meter(budget)).unwrap();
        assert_eq!(actual.as_ref().err().map(|fault| (fault.kind, &fault.site)), expected.as_ref().err().map(|fault| (fault.kind, &fault.site)), "{entry}：快速解释器在预算 {budget} 下的故障不同");
        let mut fast = optimized.simulation();
        let actual = fast.root::<true>(&region, meter(budget)).unwrap();
        assert_eq!(actual.as_ref().err().map(|fault| (fault.kind, &fault.site)), expected.as_ref().err().map(|fault| (fault.kind, &fault.site)), "{entry}：优化后的解释器在预算 {budget} 下的故障不同");
        assert_eq!(fast.output, reference.output, "{entry}：优化后的解释器的输出不同");
        if budget == BUDGET {
            assert_eq!(reference.output, output, "{entry}：参考执行器的输出不同");
            assert_eq!(fast.output, output, "{entry}：快速解释器的输出不同");
            assert_eq!(expected.is_err(), called.is_err(), "{entry}：故障不同");
            fault = called.as_ref().err().map(|record| record.message.clone());
        }
    }

    let directory = std::env::temp_dir().join(format!("faux-library-{}-{}", module(sources.last().unwrap()), std::process::id()));
    faux::emit::write(&sources, &directory.join("all")).unwrap();
    faux::emit::write(&alone, &directory.join("base")).unwrap();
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
    let path = root().join("native/tests/fixtures/library").join(format!("{name}.fox"));
    let (output, fault) = agree(vec![file(&path, false)], &[], ALL);
    assert_eq!((output, fault), (vec!["全部通过".to_owned()], None));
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
fn math() {
    passes("math");
}

#[test]
fn lists_and_statistics() {
    passes("list");
}

#[test]
fn text() {
    passes("text");
}

#[test]
fn arrays_are_values() {
    let path = root().join("native/tests/fixtures/library/arrays.fox");
    assert_eq!(agree(vec![file(&path, false)], &[37, 400, 5_000], ALL), (vec!["220800".to_owned()], None));
}

/// 越界和重叠在同一处报出，不论数组嵌在哪里。
#[test]
fn array_faults_are_reported_alike() {
    let shared = "module broken : any\nstruct Row { cells: [i32], spare: [i32] }\nfn join(a: inout [i32], b: inout [i32]) { for i in 0..b.len() { a.push(b[i]) } }\nfn rows() -> [Row] { [Row { cells: [1], spare: [2] }, Row { cells: [3, 4], spare: [5] }] }\n";
    for (name, body, fails) in [
        ("fields", "join(&rows[0].cells, &rows[0].spare); join(&rows[0].cells, &rows[1].cells)", false),
        ("write", "rows[1].cells[2] = 5", true),
        ("read", "rows[0].cells.push(rows[1].spare[1])", true),
        ("outer", "rows[at + 1].cells.push(5)", true),
        ("negative", "rows[0 - at].cells.push(5)", true),
        ("same", "join(&rows[at].cells, &rows[1].cells)", true),
        ("inside", "take(&rows[at], &rows[1].cells)", true),
    ] {
        let text = format!("{shared}fn take(a: inout Row, b: inout [i32]) {{ a.spare.push(b.len()) }}\nfn work(at: i32) -> i32 {{\n    var rows = rows()\n    {}\n    var sum = 0\n    for row in rows {{ sum += row.cells.len() * 10 + row.spare.len() }}\n    sum\n}}\nfn main() {{ print(format(work(1))) }}\n", body.replace("; ", "\n    "));
        let (output, fault) = agree(vec![inline(name, &text, false)], &[], ALL);
        assert_eq!(fault.is_some(), fails, "{name}：{output:?} {fault:?}");
    }
}

#[test]
fn bodies_and_cloth() {
    passes("body");
}

#[test]
fn chance_and_noise() {
    passes("chance");
}

#[test]
fn grids_paths_and_structures() {
    passes("space");
}

#[test]
fn vectors_and_voxels() {
    passes("voxel");
}

#[test]
fn motion_color_canvas_and_toys() {
    passes("play");
}

/// 示范程序，有的带一个模组。输出要和旁边的 `.txt` 相同，只是不计行尾空格。
fn shows(name: &str, addon: Option<&str>, budgets: &[u64]) -> String {
    let directory = root().join("examples");
    let mut sources = vec![file(&directory.join(format!("{name}.fox")), false)];
    let mut expected = directory.join(format!("{name}.txt"));
    if let Some(addon) = addon {
        sources.push(file(&directory.join(format!("mods/{addon}.fox")), true));
        expected = directory.join(format!("mods/{addon}.txt"));
    }
    let (output, fault) = agree(sources, budgets, SHARED);
    assert_eq!(fault, None);
    let output: String = output.join("\n").lines().map(|line| line.trim_end().to_owned() + "\n").collect();
    assert_eq!(output, fs::read_to_string(expected).unwrap(), "{name} 的输出变了");
    output
}

#[test]
fn examples() {
    for (name, budgets) in [("cave", &[3_000, 200_000][..]), ("dice", &[]), ("garden", &[]), ("island", &[100_000]), ("lookout", &[]), ("names", &[2_000])] {
        shows(name, None, budgets);
    }
}

/// 示范程序一个字没改，模组改的是它用到的标准库。
#[test]
fn patching_the_library_changes_the_examples() {
    for (name, addon) in [("cave", "wide_caves"), ("names", "accent"), ("island", "high_tide")] {
        let patched = shows(name, Some(addon), &[50_000]);
        assert_ne!(patched, fs::read_to_string(root().join(format!("examples/{name}.txt"))).unwrap());
    }
}

#[test]
fn a_mod_brings_its_own_library_modules() {
    let host = inline("shop", "module shop : any\nfn sign() -> Text { \"open\" }\nfn main() { print(sign()) }\n", false);
    let addon = inline("loud", "module loud : any\nuse shop.*\nuse std.text.*\npatch shout on sign { map(words) { words.upper() } }\n", true);
    assert_eq!(agree(vec![host, addon], &[5, 20], SHARED), (vec!["OPEN".to_owned()], None));
}

#[test]
fn budgets_run_out_at_the_same_place() {
    let text = "module spend : any\nuse std.bits.*\nuse std.text.*\nfn main() {\n    var n = 1\n    for i in 0..20 {\n        n = bit_xor(n * 3, i) % 1000\n        print(text_from_codes(format(n).codes()))\n    }\n}\n";
    let (output, fault) = agree(vec![inline("spend", text, false)], &[0, 1, 7, 40, 41, 42, 43, 44, 45, 46, 60], ALL);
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
        ("std.core".into(), false), ("std.bits".into(), false), ("std.text".into(), false), ("plain".into(), false), ("addon".into(), true),
    ]);
}

