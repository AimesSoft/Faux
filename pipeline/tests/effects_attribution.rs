//! `Fact::Effects` 变化记录的 `patch` 必须填来源补丁或模组名，而不是函数名。
//!
//! 效果变化的成因是织入：本体函数的声明效果是编译器在未织入的程序上算出来的，模组补丁、
//! 模组给和型加的回退体或模组新增的接口实现给它（或它的被调者）加了世界读写、`yield` 之后，
//! 闭合出来的效果就比声明值多。这些测试用"本体制品 + 单独编译的模组制品"这一组输入，和真实
//! 选版流程一致：本体制品先发布，模组对着它编译，织入时本体函数的声明效果仍是未织入时的值。
#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux_exec::abi::Fact;
use faux_pipeline::link::link_modules;
use std::path::Path;

fn emit(directory: &Path, sources: &[faux::SourceFile]) {
    let mut inputs = vec![support::runner()];
    inputs.extend_from_slice(sources);
    faux::emit::write(&inputs, directory).unwrap();
}

fn artifact(directory: &Path, name: &str) -> faux::core::Artifact {
    faux::core::decode(&std::fs::read_to_string(directory.join(name)).unwrap()).unwrap()
}

fn patches(linked: &faux_pipeline::link::Linked, name: &str) -> Vec<String> {
    linked
        .changes
        .iter()
        .find(|change| change.key == Fact::Effects(name.into()))
        .unwrap_or_else(|| panic!("缺 `{name}` 的效果变化记录"))
        .patch
        .split(',')
        .filter(|patch| !patch.is_empty())
        .map(str::to_owned)
        .collect()
}

#[test]
fn effects_changes_are_attributed_to_the_patch_that_added_them() {
    let host = faux::SourceFile {
        path: "base.fox".into(),
        is_mod: false,
        text: "module base : sim; use std.game.*\nphase active\nstruct OutState { n: i32 }; var out: OutState = default\nfn f() -> i32 { 1 }\nfn g() -> i32 { f() + 1 }\nsystem tick in active { out.n = g() }".into(),
    };
    let addon = faux::SourceFile {
        path: "addon.fox".into(),
        is_mod: true,
        text: "module addon : sim\nuse base.*\npatch bump on f { before { out.n = out.n + 1 } }".into(),
    };
    let directory = std::env::temp_dir().join(format!("faux-effects-attr-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    // 本体单独发射一次（发布的制品），再连着模组发射一次（模组制品）。
    emit(&directory.join("base"), std::slice::from_ref(&host));
    emit(&directory.join("mod"), &[host, addon]);
    let base = artifact(&directory.join("base"), "base.json");
    let modded = artifact(&directory.join("mod"), "addon.json");
    std::fs::remove_dir_all(&directory).unwrap();
    let linked = link_modules(vec![base, modded], 1, None).unwrap();
    // `f` 自己多了读写；调用 `f` 的 `g` 也跟着多。两条效果变化都只能归到 `addon::bump`。
    assert_eq!(patches(&linked, "base::f"), ["addon::bump"]);
    assert_eq!(patches(&linked, "base::g"), ["addon::bump"]);
    // `tick` 本来就读写世界，效果没变，不该留下记录。
    assert!(!linked
        .changes
        .iter()
        .any(|change| change.key == Fact::Effects("base::tick".into())));
}

#[test]
fn effects_changes_from_separate_patches_name_only_the_patch_on_that_path() {
    // 两条补丁各改一个互不相干的小函数；合流的 `g` 同时受两条影响。
    // 要求：`f1` 的变化记录只点改 `f1` 的补丁，`f2` 只点改 `f2` 的，`g` 两条都点。
    let host = faux::SourceFile {
        path: "base.fox".into(),
        is_mod: false,
        text: "module base : sim; use std.game.*\nphase active\nstruct OutState { n: i32 }; var out: OutState = default\nfn f1() -> i32 { 1 }\nfn f2() -> i32 { 2 }\nfn g() -> i32 { f1() + f2() }\nsystem tick in active { out.n = g() }".into(),
    };
    let left = faux::SourceFile {
        path: "left.fox".into(),
        is_mod: true,
        text: "module left : sim\nuse base.*\npatch bump_left on f1 { before { out.n = out.n + 1 } }".into(),
    };
    let right = faux::SourceFile {
        path: "right.fox".into(),
        is_mod: true,
        text: "module right : sim\nuse base.*\npatch bump_right on f2 { before { out.n = out.n + 1 } }".into(),
    };
    let directory = std::env::temp_dir().join(format!("faux-effects-attr-split-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    emit(&directory.join("base"), std::slice::from_ref(&host));
    emit(&directory.join("mod"), &[host, left, right]);
    let base = artifact(&directory.join("base"), "base.json");
    let left = artifact(&directory.join("mod"), "left.json");
    let right = artifact(&directory.join("mod"), "right.json");
    std::fs::remove_dir_all(&directory).unwrap();
    let linked = link_modules(vec![base, left, right], 1, None).unwrap();
    assert_eq!(patches(&linked, "base::f1"), ["left::bump_left"]);
    assert_eq!(patches(&linked, "base::f2"), ["right::bump_right"]);
    // `g` 的读写两个效果位各来自一条补丁，稳定顺序下两条都要点到。
    let mut merged = patches(&linked, "base::g");
    merged.sort();
    assert_eq!(merged, ["left::bump_left", "right::bump_right"]);
}

#[test]
fn a_program_without_mods_records_no_effects_change() {
    // 对照：不装模组时织入不会产生任何效果变化，`patch` 归因不会凭空造出记录。
    let host = faux::SourceFile {
        path: "base.fox".into(),
        is_mod: false,
        text: "module base : sim; use std.game.*\nphase active\nstruct OutState { n: i32 }; var out: OutState = default\nfn bump() { out.n = out.n + 1 }\nsystem tick in active { bump() }".into(),
    };
    let directory = std::env::temp_dir().join(format!("faux-effects-attr-clean-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    emit(&directory, std::slice::from_ref(&host));
    let base = artifact(&directory, "base.json");
    std::fs::remove_dir_all(&directory).unwrap();
    let linked = link_modules(vec![base], 1, None).unwrap();
    assert!(!linked
        .changes
        .iter()
        .any(|change| matches!(change.key, Fact::Effects(_))));
}

#[test]
fn effects_change_only_blames_patches_for_newly_added_bits() {
    // `g` 声明时已带 `read`（自己读了 `world.out.n`），未带 `write`。
    // `only_read` 给 `f1` 加读，`add_write` 给 `f2` 加写。`g` 新增的效果位只有 `write`，
    // 不能把只加 `read` 的 `only_read` 一起算到 `g` 头上。
    let host = faux::SourceFile {
        path: "base.fox".into(),
        is_mod: false,
        text: "module base : sim; use std.game.*\nphase active\nstruct OutState { n: i32 }; var out: OutState = default\nfn f1() -> i32 { 1 }\nfn f2() -> i32 { 2 }\nfn g() -> i32 { out.n + f1() + f2() }\nsystem tick in active { out.n = g() }".into(),
    };
    let only_read = faux::SourceFile {
        path: "reader.fox".into(),
        is_mod: true,
        text: "module reader : sim\nuse base.*\npatch peek on f1 { before { let _ = out.n } }".into(),
    };
    let add_write = faux::SourceFile {
        path: "writer.fox".into(),
        is_mod: true,
        text: "module writer : sim\nuse base.*\npatch store on f2 { before { out.n = 7 } }".into(),
    };
    let directory = std::env::temp_dir().join(format!("faux-effects-attr-bits-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    emit(&directory.join("base"), std::slice::from_ref(&host));
    emit(&directory.join("mod"), &[host, only_read, add_write]);
    let base = artifact(&directory.join("base"), "base.json");
    let reader = artifact(&directory.join("mod"), "reader.json");
    let writer = artifact(&directory.join("mod"), "writer.json");
    std::fs::remove_dir_all(&directory).unwrap();
    let linked = link_modules(vec![base, reader, writer], 1, None).unwrap();
    assert_eq!(patches(&linked, "base::f1"), ["reader::peek"]);
    assert_eq!(patches(&linked, "base::f2"), ["writer::store"]);
    assert_eq!(patches(&linked, "base::g"), ["writer::store"]);
}

#[test]
fn effects_added_by_mod_impl_and_suspend_patch_are_attributed() {
    // 1) 模组给接口加带世界写的 `impl` 方法，调用接口方法的本体函数多出 `write`，归因到该模组；
    // 2) 模组补丁给函数加 `yield`，多出 `suspend`，归因到该补丁。
    let host = faux::SourceFile {
        path: "base.fox".into(),
        is_mod: false,
        text: r#"module base : sim; use std.game.*
phase active
struct Mote { n: i32 }
interface Stepper { fn run(self: inout Self) -> i32 }
struct OutState { n: i32 }; var out: OutState = default
fn advance<T: Stepper>(value: inout T) -> i32 { value.run() }
fn step() -> i32 { 1 }
action run_step() { let _ = step() }
system tick in active {
    var mote = Mote { n: 1 }
    out.n = advance(&mote)
}
"#.into(),
    };
    let impl_mod = faux::SourceFile {
        path: "impl_mod.fox".into(),
        is_mod: true,
        text: r#"module impl_mod : sim
use base.*
impl Stepper for Mote {
    fn run(self: inout Self) -> i32 {
        out.n = self.n
        self.n
    }
}
"#.into(),
    };
    let pause_mod = faux::SourceFile {
        path: "pause_mod.fox".into(),
        is_mod: true,
        text: r#"module pause_mod : sim
use base.*
patch pause on step {
    before { yield }
}
"#.into(),
    };
    let directory = std::env::temp_dir().join(format!("faux-effects-attr-ext-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    emit(&directory.join("base"), std::slice::from_ref(&host));
    emit(&directory.join("mod"), &[host, impl_mod, pause_mod]);
    let base = artifact(&directory.join("base"), "base.json");
    let imp = artifact(&directory.join("mod"), "impl_mod.json");
    let pause = artifact(&directory.join("mod"), "pause_mod.json");
    std::fs::remove_dir_all(&directory).unwrap();
    let linked = link_modules(vec![base, imp, pause], 1, None).unwrap();
    assert_eq!(patches(&linked, "base::advance"), ["impl_mod"]);
    assert_eq!(patches(&linked, "base::step"), ["pause_mod::pause"]);
    assert_eq!(patches(&linked, "base::run_step"), ["pause_mod::pause"]);
}
