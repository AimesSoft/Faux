//! 标准库的源文件随编译器一起发布。程序 `use` 到哪个 `std` 模块，就补上哪个；没用到的不读也不编译。

use crate::{SourceFile, ast::{Imported, Use}};
#[cfg(not(faux_structured_only))]
use crate::{ast::Path, lexer, parser};
#[cfg(not(faux_structured_only))]
use std::collections::BTreeSet;

#[cfg(faux_structured_only)]
pub const MODULES: &[(&str, &str)] = &[];

#[cfg(not(faux_structured_only))]
macro_rules! modules {
    ($($(#[$attr:meta])* $name:literal)*) => {
        /// 标准库的全部模块：模块名和源码。
        pub const MODULES: &[(&str, &str)] = &[$($(#[$attr])* ($name, include_str!(concat!("../../std/", $name, ".fx")))),*];
    };
}
#[cfg(not(faux_structured_only))]
modules! {
    "core" "program" "io" "tasks"
    #[cfg(feature = "embedded-game")] "game"
    "bits" "math" "list" "text" "hash" "stats" "vec" "random" "noise" "grid" "collections" "path"
    "voxel" "worldgen" "names" "motion" "color" "canvas" "rig" "cloth" "machine" "toys" "assets" "channel" "shell" "tide"
}

#[cfg(faux_structured_only)]
pub fn complete(sources: Vec<SourceFile>) -> Vec<SourceFile> {
    sources
}

#[cfg(not(faux_structured_only))]
/// 补上源文件里用到而没有给出的标准库模块，连同它们自己用到的。补上的模块排在最前面，算作本体；
/// 已经给出的模块（哪怕内容不同）不再补，所以宿主可以带上自己改过的版本。
pub fn complete(sources: Vec<SourceFile>) -> Vec<SourceFile> {
    let mut given = BTreeSet::new();
    let mut imports = vec![];
    for source in &sources {
        if let Some((module, uses)) = header(&source.text) {
            given.insert(module.join("."));
            imports.extend(uses);
        }
    }
    let dependency = |import: &Use| {
        let name = standard_module(import, |path| given.contains(&path.join(".")))?;
        MODULES.iter().find(|(module, _)| *module == name).map(|(module, _)| *module)
    };
    let mut wanted = BTreeSet::new();
    let mut queue = imports.iter().filter_map(dependency).collect::<Vec<_>>();
    queue.push("core");
    while let Some(name) = queue.pop() {
        if !given.contains(&format!("std.{name}")) && wanted.insert(name)
            && let Some((_, uses)) = header(source(name).expect("队列只含内嵌模块"))
        {
            queue.extend(uses.iter().filter_map(dependency));
        }
    }
    let mut complete = MODULES.iter().filter(|(name, _)| wanted.contains(name)).map(|(name, text)| SourceFile {
        path: format!("std/{name}.fx"),
        text: (*text).into(),
        is_mod: false,
    }).collect::<Vec<_>>();
    complete.extend(sources);
    complete
}

pub(crate) fn source(name: &str) -> Option<&'static str> {
    MODULES.iter().find(|(module, _)| *module == name).map(|(_, source)| *source)
}

/// 标准调度器的候选注册表。实际降级与读取还要核对条目类型。
pub fn scheduler_registry(module: &str, name: &str) -> bool {
    module == "std.game" && matches!(name, "Phases" | "Systems")
}

pub use crate::framework::{column_role, scheduled_registries, scheduled_registry};

/// 类型下标实现使用基础库的关联位置。普通同名接口不需要这份依赖。
pub fn needs_index_prelude(file: &crate::ast::File) -> bool {
    file.decls.iter().any(|decl|
        matches!(&decl.kind, crate::ast::DeclKind::Impl { store: Some(_), .. }))
}

/// 与解析器的引入表一致：`use std.x.y` 优先取同名模块，找不到时才是 std.x 的成员。
/// 已给出的下级包不会隐式取得父包的运行器或其他依赖。
pub fn standard_module(import: &Use, supplied: impl FnOnce(&[String]) -> bool) -> Option<&str> {
    match import.path.as_slice() {
        [std, name] if std == "std" => Some(name),
        [std, name, _] if std == "std" && matches!(import.names, Imported::Itself)
            && !supplied(&import.path) => Some(name),
        _ => None,
    }
}

#[cfg(not(faux_structured_only))]
fn header(text: &str) -> Option<(Path, Vec<Use>)> {
    // 补库不吞掉语法错误，后续全文件解析仍负责报告其位置。
    parser::imports(lexer::lex(text).ok()?).ok()
}
