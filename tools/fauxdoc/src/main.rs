mod render;
mod source;
mod symbols;

use render::{render_index, render_module};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
    process::ExitCode,
};
use symbols::{ParsedModule, SymbolIndex};

pub struct RenderedDocs {
    pub pages: BTreeMap<String, String>,
    pub index: String,
}

pub fn render_sources(sources: &[(&str, &str)]) -> Result<RenderedDocs, String> {
    let mut parsed_modules = Vec::with_capacity(sources.len());
    let mut seen_modules = BTreeSet::new();

    for (label, text) in sources {
        let parsed = ParsedModule::parse((*text).to_string())
            .map_err(|err| format!("{label}:{err}"))?;
        if !seen_modules.insert(parsed.module_name.clone()) {
            return Err(format!("模块名重复：{}", parsed.module_name));
        }
        parsed_modules.push(parsed);
    }

    parsed_modules.sort_by(|a, b| a.module_name.cmp(&b.module_name));
    let symbol_index = SymbolIndex::build(&parsed_modules);

    let mut pages = BTreeMap::new();
    for parsed in &parsed_modules {
        let page = render_module(parsed, &symbol_index);
        pages.insert(parsed.module_name.clone(), page);
    }
    let index = render_index(&parsed_modules);

    Ok(RenderedDocs { pages, index })
}

#[cfg(test)]
fn render_single(text: &str) -> Result<(String, String), String> {
    let docs = render_sources(&[("<inline>", text)])?;
    let (name, page) = docs.pages.into_iter().next().unwrap();
    Ok((name, page))
}

fn collect(path: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    if path.is_dir() {
        for item in fs::read_dir(path)? {
            let item = item?;
            if !item.file_type()?.is_symlink() {
                collect(&item.path(), files)?;
            }
        }
    } else if path.extension().is_some_and(|ext| ext == "fx") {
        files.push(path.into());
    }
    Ok(())
}

fn run_with_args(args: &[PathBuf]) -> Result<(), String> {
    if args.len() < 2 {
        return Err("用法：fauxdoc <源目录或 .fx 文件>... <输出目录>".into());
    }
    let (output, inputs) = args.split_last().unwrap();
    let mut raw_files = vec![];
    for input in inputs {
        collect(input, &mut raw_files)
            .map_err(|err| format!("读取 {}：{err}", input.display()))?;
    }
    if raw_files.is_empty() {
        let joined: Vec<_> = inputs.iter().map(|p| p.display().to_string()).collect();
        return Err(format!("{} 中没有 .fx 源文件", joined.join("、")));
    }

    // 规范化路径去重（避免重复传入同一文件或重叠目录），同时保留不同文件的重复模块名检查。
    let mut seen_paths = BTreeSet::new();
    let mut files = vec![];
    raw_files.sort();
    for file in raw_files {
        let key = fs::canonicalize(&file).unwrap_or_else(|_| file.clone());
        if seen_paths.insert(key) {
            files.push(file);
        }
    }

    let mut owned_sources = Vec::with_capacity(files.len());
    for file in &files {
        let text =
            fs::read_to_string(file).map_err(|err| format!("读取 {}：{err}", file.display()))?;
        owned_sources.push((file.display().to_string(), text));
    }
    let refs: Vec<(&str, &str)> = owned_sources
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let docs = render_sources(&refs)?;

    fs::create_dir_all(output).map_err(|err| format!("创建输出目录：{err}"))?;
    for (name, text) in &docs.pages {
        let path = output.join(format!("{name}.md"));
        fs::write(&path, text).map_err(|err| format!("写入 {}：{err}", path.display()))?;
    }
    let index_path = output.join("INDEX.md");
    fs::write(&index_path, &docs.index)
        .map_err(|err| format!("写入 {}：{err}", index_path.display()))?;
    Ok(())
}

fn run() -> Result<(), String> {
    let args: Vec<_> = env::args_os().skip(1).map(PathBuf::from).collect();
    run_with_args(&args)
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_positions_and_crlf_unicode() {
        let (_, page) = render_single(
            "module 中文 : sim\r\n/// 不属于记录\r\n\r\nstruct R {\r\n /// 说明\r\n 名称: Text = \"///🩹\", other: Map<Text, Id<R>>\r\n}\r\n/// 第一行\n/// 第二行\nfn run(参数: Text = \"{\") → Text { 参数 }\n",
        )
        .unwrap();
        assert!(page.contains("第一行\n第二行"), "{page}");
        assert!(page.contains("#### 字段 `名称`"), "{page}");
        assert!(page.contains("说明"), "{page}");
        assert!(page.contains("```fx\n名称: Text = \"///🩹\"\n```"), "{page}");
        assert!(page.contains("other: Map<Text, Id<R>>"), "{page}");
        assert!(page.contains("fn run(参数: Text = \"{\") → Text"), "{page}");
        assert!(page.contains("`Map<Text, Id<`[`R`](#struct-r)`>>`"), "{page}");
        assert!(!page.contains("不属于记录"), "{page}");
    }

    #[test]
    fn field_was_and_decl_was_extraction() {
        let src = r#"
module migration : sim

/// 玩家状态。
was legacy.Avatar struct Player {
    /// 当前生命值。
    hp was old.health: i32 = 100
    /// 显示名。
    title was name: Text = "无名"
    plain: bool
}
"#;
        let (_, page) = render_single(src).unwrap();
        assert!(page.contains("迁移自：`was legacy.Avatar`"), "{page}");
        assert!(page.contains("#### 字段 `hp`"), "{page}");
        assert!(page.contains("当前生命值。"), "{page}");
        assert!(page.contains("默认值：`100`"), "{page}");
        assert!(page.contains("迁移自：`was old.health`"), "{page}");
        assert!(page.contains("hp was old.health: i32 = 100"), "{page}");
        assert!(page.contains("#### 字段 `title`"), "{page}");
        assert!(page.contains("迁移自：`was name`"), "{page}");
        assert!(page.contains("默认值：`\"无名\"`"), "{page}");
        assert!(page.contains("#### 字段 `plain`"), "{page}");
    }

    #[test]
    fn interface_and_impl_no_duplicate_and_clean_slicing() {
        let src = r#"
module iface_demo : sim

struct Cell { x: i32, y: i32 }

/// 可格式化对象。
interface Show {
    /// 输出类型。
    type Out
    /// 转成文本。
    fn show(self: ref Self, prefix: Text) -> Self.Out
}

/// 匿名实现。
impl Show for Cell {
    /// 使用 Text 作为输出。
    type Out = Text
    /// 格式化坐标。
    fn show(self: ref Self, prefix: Text) -> Text {
        prefix
    }
}

/// 具名泛型实现。
impl<T: Show, const N: u64> Show for [T; N] as ArrayShow {
    type Out = Text
    /// 格式化数组。
    fn show(self: ref Self, prefix: Text) -> Text {
        prefix
    }
}

fn after_impl(c: Cell) -> Text {
    "ok"
}
"#;
        let (_, page) = render_single(src).unwrap();
        // 绝不能泄漏 parser 内部合成名 `$impl.0`
        assert!(!page.contains("$impl."), "发现内部合成名泄漏：\n{page}");
        // 确认 interface 完整展示关联类型、方法注释与反向实现列表
        assert!(page.contains("## 接口"), "{page}");
        assert!(page.contains("`type Out`：输出类型。"), "{page}");
        assert!(page.contains("#### 方法 `show`"), "{page}");
        assert!(page.contains("转成文本。"), "{page}");
        assert!(page.contains("#### 已有实现"), "{page}");
        assert!(page.contains("[`impl Show for Cell`](#impl-show-for-cell)"), "{page}");
        assert!(
            page.contains("[`impl<T: Show, const N: u64> Show for [T; N] as ArrayShow`](#impl-arrayshow)"),
            "{page}"
        );
        // 确认 impl 完整提取关联类型绑定、方法签名与方法注释，不含函数体，并交叉链接接口与目标类型
        assert!(page.contains("## 接口实现"), "{page}");
        assert!(page.contains("- 接口：[`Show`](#interface-show)"), "{page}");
        assert!(page.contains("- 目标类型：[`Cell`](#struct-cell)"), "{page}");
        assert!(page.contains("- 别名（`as`）：`ArrayShow`"), "{page}");
        assert!(page.contains("`T`: [`Show`](#interface-show)"), "{page}");
        assert!(page.contains("`const N` : `u64`"), "{page}");
        assert!(page.contains("`type Out` = `Text` — 使用 Text 作为输出。"), "{page}");
        assert!(page.contains("格式化坐标。"), "{page}");
        assert!(page.contains("fn show(self: ref Self, prefix: Text) -> Text"), "{page}");
        // impl 后的顶层函数仍独立存在且不重复出现 show
        assert!(page.contains("## 函数"), "{page}");
        assert!(page.contains("### `fn` `after_impl`"), "{page}");
        assert!(!page.contains("### `fn` `ArrayShow.show`"), "{page}");
    }

    #[test]
    fn all_13_decl_kinds_and_surface_syntax() {
        let src = r#"
/// 覆盖全部 13 种声明与新表层语法的测试模块。
///
/// 第二段不应出现在索引摘要中。
module full.demo : sim

extern struct Handle
extern unique struct Ticket
struct Vec2 { x: f32, y: f32 }
unique struct Token { id: u64 }
component Pos { at: Vec2 }
resource clock { tick: i64 = 0 }
event TickEvent { step: i64 }

/// 状态机枚举。
enum Mode {
    /// 空闲。
    Idle,
    /// 移动至坐标。
    Move(dest: Vec2),
    /// 兜底状态。
    Fallback(i32) else Mode.Idle
}

interface Hashable {
    type Digest
    fn hash(self: ref Self) -> Self.Digest
}

impl Hashable for Vec2 {
    type Digest = u64
    fn hash(self: ref Self) -> u64 { 0 }
}

registry Items: Vec2
const MAX_N: u64 = 16
stage seed
stage bake after seed
phase input
phase update after input

define Items.origin = Vec2 { x: 0.0, y: 0.0 }

generate populate in bake after optional seed {
    define Items["auto"] = Vec2 { x: 1.0, y: 2.0 }
}

/// 外部回调注册。
extern fn register_cb<T: Hashable, const N: u64>(
    cb: escaping fn(ref T, inout i32) -> bool,
    limit: i32 = 4,
) -> [T; N]?

fn helper(v: Vec2) -> i32 pure nosuspend touches Pos, clock {
    #calc (1 + 2)
}

task runner(id: i32) {
    yield
}

action bump(delta: i32) {
    world.clock.tick += delta
}

system tick_sys in update before optional input {
    world.clock.tick += 1
}

extend Pos {
    /// 附加标签。
    tag: Text = ""
}

extend Mode {
    /// 扩展变体。
    Boost(power: i32) else Mode.Idle
}

patch tune_helper when world.clock.tick > 0 on helper at if > then > call abs#2 {
    order after optional tune_pos
    linear around(x) -> i32 { next(x) }
    before { }
    after(res) { }
    map(v) { v + 1 }
    replace(a) { a }
    case Mode.Move(dest) { dest }
    add 2
    scale 3
    at_least 1
    at_most 10
}

patch tune_pos on helper at @12:5 {
    around { next() }
}
"#;
        let (_, page) = render_single(src).unwrap();

        // 全部细分分组标题
        for section in [
            "## 接口",
            "## 结构",
            "## 唯一结构",
            "## 组件",
            "## 资源",
            "## 事件",
            "## 枚举",
            "## 接口实现",
            "## 注册表",
            "## 常量",
            "## 数据阶段",
            "## 系统阶段",
            "## 函数",
            "## 任务",
            "## 动作",
            "## 系统",
            "## 生成器",
            "## 条目定义",
            "## 类型扩展",
            "## 补丁",
        ] {
            assert!(page.contains(section), "缺少分组 {section}\n{page}");
        }

        // Routine 泛型、常量泛型、函数类型、断言、阶段与顺序
        assert!(page.contains("`T`: [`Hashable`](#interface-hashable)"), "{page}");
        assert!(page.contains("`const N`: `u64`"), "{page}");
        assert!(page.contains("`escaping fn(ref T, inout i32) -> bool`"), "{page}");
        assert!(page.contains("`pure`、`nosuspend`、`touches` [`Pos`](#component-pos)、[`clock`](#resource-clock)"), "{page}");
        assert!(page.contains("阶段：[`update`](#phase-update)"), "{page}");
        assert!(page.contains("`before optional` [`input`](#phase-input)"), "{page}");

        // Enum 变体注释、具名负载、else 回退
        assert!(page.contains("#### 变体 `Idle`"), "{page}");
        assert!(page.contains("空闲。"), "{page}");
        assert!(page.contains("负载：`dest`: [`Vec2`](#struct-vec2)"), "{page}");
        assert!(page.contains("默认回退（`else`）：`Mode.Idle`"), "{page}");

        // Patch：when / on / at (完整选择器 & @line:col) / 全部 Advice 摘要
        assert!(page.contains("- 条件（`when`）：`world.clock.tick > 0`"), "{page}");
        assert!(page.contains("- 目标（`on`）：[`helper`](#fn-helper)"), "{page}");
        assert!(page.contains("- 落点（`at`）：`if > then > call abs#2`"), "{page}");
        assert!(page.contains("- 落点（`at`）：`@12:5`"), "{page}");
        for adv in [
            "`linear around(x)` -> `i32`",
            "`before`",
            "`after(res)`",
            "`map(v)`",
            "`replace(a)`",
            "`case Mode.Move(dest)`",
            "`add 2`",
            "`scale 3`",
            "`at_least 1`",
            "`at_most 10`",
        ] {
            assert!(page.contains(adv), "缺少补丁摘要 {adv}\n{page}");
        }

        // Define 注册表链接 & Extend 目标链接
        assert!(page.contains("- 注册表：[`Items`](#registry-items)"), "{page}");
        assert!(page.contains("- 扩展目标：[`Pos`](#component-pos)"), "{page}");
        assert!(page.contains("- 扩展目标：[`Mode`](#enum-mode)"), "{page}");
        assert!(!page.contains("$impl."), "{page}");
    }

    #[test]
    fn cross_module_links_and_index_generation() {
        let mod_a = r#"
/// 基础类型与接口。
///
/// 详细说明第二段。
module pkg.base : any

/// 可显示接口。
interface Display {
    fn render(self: ref Self) -> Text
}

struct Point { x: i32, y: i32 }

fn origin() -> Point { Point { x: 0, y: 0 } }
"#;
        let mod_b = r#"
/// 业务模块实现。
module pkg.app : sim
use pkg.base.{Display, Point, origin}

impl Display for Point {
    fn render(self: ref Self) -> Text { "pt" }
}

fn show_point<T: Display>(item: T, fallback: Point) -> Point {
    fallback
}

extend Point {
    z: i32 = 0
}

patch shift_origin on origin {
    map(p) { p }
}
"#;
        let docs = render_sources(&[("base.fx", mod_a), ("app.fx", mod_b)]).unwrap();
        let base_md = &docs.pages["pkg.base"];
        let app_md = &docs.pages["pkg.app"];
        let index_md = &docs.index;

        // interface 反向链接到跨模块 impl
        assert!(
            base_md.contains("[`impl Display for Point`](pkg.app.md#impl-display-for-point)"),
            "{base_md}"
        );
        // impl 正向链接到跨模块 interface 与目标 struct
        assert!(
            app_md.contains("- 接口：[`Display`](pkg.base.md#interface-display)"),
            "{app_md}"
        );
        assert!(
            app_md.contains("- 目标类型：[`Point`](pkg.base.md#struct-point)"),
            "{app_md}"
        );
        // 泛型约束、函数参数、返回类型、extend、patch 跨模块链接
        assert!(
            app_md.contains("`T`: [`Display`](pkg.base.md#interface-display)"),
            "{app_md}"
        );
        assert!(
            app_md.contains("[`Point`](pkg.base.md#struct-point)"),
            "{app_md}"
        );
        assert!(
            app_md.contains("- 扩展目标：[`Point`](pkg.base.md#struct-point)"),
            "{app_md}"
        );
        assert!(
            app_md.contains("- 目标（`on`）：[`origin`](pkg.base.md#fn-origin)"),
            "{app_md}"
        );

        // INDEX.md 按模块名排序（pkg.app 在 pkg.base 之前）、含执行域、首段摘要、声明分类统计
        let pos_app = index_md.find("[`pkg.app`](pkg.app.md)").unwrap();
        let pos_base = index_md.find("[`pkg.base`](pkg.base.md)").unwrap();
        assert!(pos_app < pos_base, "INDEX.md 未按模块名排序：\n{index_md}");
        assert!(index_md.contains("基础类型与接口。"), "{index_md}");
        assert!(!index_md.contains("详细说明第二段"), "{index_md}");
        assert!(index_md.contains("业务模块实现。"), "{index_md}");
        assert!(index_md.contains("`sim`"), "{index_md}");
        assert!(index_md.contains("`any`"), "{index_md}");
        assert!(index_md.contains("## 声明分类速查"), "{index_md}");
        assert!(index_md.contains("[`Display`](pkg.base.md#interface-display)"), "{index_md}");
    }

    #[test]
    fn multi_path_cli_and_two_arg_compat() {
        let base = env::temp_dir().join(format!("fauxdoc-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let dir_a = base.join("a");
        let dir_b = base.join("b");
        let out_multi = base.join("out_multi");
        let out_two = base.join("out_two");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();

        fs::write(
            dir_a.join("alpha.fx"),
            "/// 模块 A\nmodule mod_a : sim\nstruct Foo { n: i32 }\n",
        )
        .unwrap();
        fs::write(
            dir_b.join("beta.fx"),
            "/// 模块 B\nmodule mod_b : view\nuse mod_a.Foo\nfn draw(f: Foo) {}\n",
        )
        .unwrap();

        // 多路径输入：目录 + 单文件 + 输出目录
        run_with_args(&[dir_a.clone(), dir_b.join("beta.fx"), out_multi.clone()]).unwrap();
        assert!(out_multi.join("INDEX.md").exists());
        assert!(out_multi.join("mod_a.md").exists());
        assert!(out_multi.join("mod_b.md").exists());
        let mod_b_md = fs::read_to_string(out_multi.join("mod_b.md")).unwrap();
        assert!(mod_b_md.contains("[`Foo`](mod_a.md#struct-foo)"), "{mod_b_md}");

        // 两参数向后兼容
        run_with_args(&[dir_a.clone(), out_two.clone()]).unwrap();
        assert!(out_two.join("INDEX.md").exists());
        assert!(out_two.join("mod_a.md").exists());
        assert!(!out_two.join("mod_b.md").exists());

        // 参数不足报错
        assert!(run_with_args(&[dir_a.clone()]).is_err());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn patch_all_sites_and_module_alias_and_empty_module() {
        let empty = "module empty.mod : gpu\n";
        let host = r#"
module std.shell : sim
extern struct SaveSlot
enum State { A, B }
fn target() -> i32 { 1 }
fn helper(x: i32) -> i32 { x }
"#;
        let consumer = r#"
module user.mod : sim
use std.shell
use std.shell.{State, target, helper}

fn take_slot(s: shell.SaveSlot) -> shell.SaveSlot { s }

patch p_bound on target { before {} }
patch p_anchor on target at #mark { after {} }
patch p_expr on target at expr #mark { add 1 }
patch p_call on target at call helper[2] { around(x) { next(x) } }
patch p_match on target at match State { case State.A { 0 } }
patch p_init on target at init acc { map(v) { v } }
patch p_struct on target at .. > binary + > arg 1 { scale 2 }
patch p_pos on target at @3:10 { replace { 42 } }
"#;
        let docs = render_sources(&[
            ("empty.fx", empty),
            ("shell.fx", host),
            ("user.fx", consumer),
        ])
        .unwrap();

        let empty_md = &docs.pages["empty.mod"];
        assert!(empty_md.contains("执行域：`gpu`"), "{empty_md}");
        assert!(empty_md.contains("本模块没有声明。"), "{empty_md}");

        let user_md = &docs.pages["user.mod"];
        assert!(
            user_md.contains("[`shell.SaveSlot`](std.shell.md#struct-saveslot)"),
            "{user_md}"
        );
        assert!(user_md.contains("- 落点（`at`）：声明边界"), "{user_md}");
        assert!(user_md.contains("- 落点（`at`）：`#mark`"), "{user_md}");
        assert!(user_md.contains("- 落点（`at`）：`expr #mark`"), "{user_md}");
        assert!(
            user_md.contains("- 落点（`at`）：`call` [`helper`](std.shell.md#fn-helper)`[2]`"),
            "{user_md}"
        );
        assert!(
            user_md.contains("- 落点（`at`）：`match` [`State`](std.shell.md#enum-state)"),
            "{user_md}"
        );
        assert!(user_md.contains("- 落点（`at`）：`init acc`"), "{user_md}");
        assert!(
            user_md.contains("- 落点（`at`）：`.. > binary + > arg 1`"),
            "{user_md}"
        );
        assert!(user_md.contains("- 落点（`at`）：`@3:10`"), "{user_md}");

        // 重复模块名必须报错
        let dup = render_sources(&[("a.fx", empty), ("b.fx", empty)]);
        assert!(dup.is_err());
    }
}
