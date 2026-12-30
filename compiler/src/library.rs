//! 按引入关系补齐内嵌标准库。关闭 embedded-game 时由应用显式提供运行器和展示库。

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
        pub const MODULES: &[(&str, &str)] = &[$($(#[$attr])* ($name, include_str!(concat!("../../std/", $name, ".fox")))),*];
    };
}
#[cfg(not(faux_structured_only))]
modules! {
    "core" "program" "edit" "io" "tasks"
    #[cfg(feature = "embedded-game")] "game"
    "bits" "math" "list" "text" "hash" "stats" "vec" "random" "noise" "grid" "collections" "path"
    #[cfg(feature = "embedded-game")] "voxel"
    #[cfg(feature = "embedded-game")] "worldgen"
    "names"
    #[cfg(feature = "embedded-game")] "motion"
    "color"
    #[cfg(feature = "embedded-game")] "canvas"
    #[cfg(feature = "embedded-game")] "rig"
    #[cfg(feature = "embedded-game")] "cloth"
    "machine"
    #[cfg(feature = "embedded-game")] "toys"
    #[cfg(feature = "embedded-game")] "assets"
    #[cfg(feature = "embedded-game")] "channel"
    #[cfg(feature = "embedded-game")] "shell"
    #[cfg(feature = "embedded-game")] "tide"
}

#[cfg(faux_structured_only)]
pub fn complete(sources: Vec<SourceFile>) -> Vec<SourceFile> {
    sources
}

#[cfg(not(faux_structured_only))]
/// 补上源文件里用到而没有给出的标准库模块，连同它们自己用到的。补上的模块排在最前面，算作本体；
/// 已经给出的模块（哪怕内容不同）不再补，所以宿主可以带上自己改过的版本。
pub fn complete(sources: Vec<SourceFile>) -> Vec<SourceFile> {
    complete_from(sources, MODULES)
}

#[cfg(not(faux_structured_only))]
/// 从宿主提供的标准库目录补齐依赖。目录决定可用的模块和补入顺序。
pub fn complete_from(sources: Vec<SourceFile>, modules: &[(&str, &str)]) -> Vec<SourceFile> {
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
        modules.iter().position(|(module, _)| *module == name)
    };
    let mut wanted = BTreeSet::new();
    let mut queue = imports.iter().filter_map(dependency).collect::<Vec<_>>();
    queue.extend(modules.iter().position(|(module, _)| *module == "core"));
    while let Some(index) = queue.pop() {
        let (name, text) = modules[index];
        if !given.contains(&format!("std.{name}")) && wanted.insert(index)
            && let Some((_, uses)) = header(text)
        {
            queue.extend(uses.iter().filter_map(dependency));
        }
    }
    let mut complete = wanted.into_iter().map(|index| {
        let (name, text) = modules[index];
        SourceFile {
            path: format!("std/{name}.fox"),
            text: text.into(),
            is_mod: false,
        }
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
