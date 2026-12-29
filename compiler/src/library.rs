//! 标准库的源文件随编译器一起发布。程序 `use` 到哪个 `std` 模块，就补上哪个；没用到的不读也不编译。

use crate::SourceFile;
use std::collections::BTreeSet;

macro_rules! modules {
    ($($(#[$attr:meta])* $name:literal)*) => {
        /// 标准库的全部模块：模块名和源码。
        pub const MODULES: &[(&str, &str)] = &[$($(#[$attr])* ($name, include_str!(concat!("../../std/", $name, ".fx")))),*];
    };
}
modules! {
    "core" "program" "io" "tasks"
    #[cfg(feature = "embedded-game")] "game"
    "bits" "math" "list" "text" "hash" "stats" "vec" "random" "noise" "grid" "collections" "path"
    "voxel" "worldgen" "names" "motion" "color" "canvas" "rig" "cloth" "machine" "toys" "assets" "channel" "shell" "tide"
}

/// 补上源文件里用到而没有给出的标准库模块，连同它们自己用到的。补上的模块排在最前面，算作本体；
/// 已经给出的模块（哪怕内容不同）不再补，所以宿主可以带上自己改过的版本。
pub fn complete(sources: Vec<SourceFile>) -> Vec<SourceFile> {
    let given = sources.iter().filter_map(|source| declared(&source.text)).collect::<BTreeSet<_>>();
    let mut wanted = BTreeSet::new();
    let mut queue = sources.iter().flat_map(|source| used(&source.text)).collect::<Vec<_>>();
    queue.push("core");
    while let Some(name) = queue.pop() {
        if !given.contains(name) && wanted.insert(name) {
            queue.extend(used(source(name).expect("队列只含内嵌模块")));
        }
    }
    let mut complete = MODULES.iter().filter(|(name, _)| wanted.contains(name)).map(|(name, text)| SourceFile {
        path: format!("std/{name}.fx"),
        text: (*text).into(),
        is_mod: false,
    }).collect::<Vec<_>>();
    drop(given);
    complete.extend(sources);
    complete
}

pub(crate) fn source(name: &str) -> Option<&'static str> {
    MODULES.iter().find(|(module, _)| *module == name).map(|(_, source)| *source)
}

/// 标准调度器把这两个注册表编入调度表，其他注册表仍是普通程序数据。
pub fn scheduler_registry(module: &str, name: &str) -> bool {
    module == "std.game" && matches!(name, "Phases" | "Systems")
}

/// 这个文件自己是哪个标准库模块。
fn declared(text: &str) -> Option<&'static str> {
    text.lines().find_map(|line| line.strip_prefix("module std.")).and_then(known)
}

fn used(text: &str) -> impl Iterator<Item = &'static str> + '_ {
    // 同一行可以用分号隔开几条声明。
    text.split(['\n', ';']).filter_map(|line| {
        line.trim_start().strip_prefix("use")?.trim_start().strip_prefix("std.")
    }).filter_map(known)
}

fn known(rest: &str) -> Option<&'static str> {
    let name = rest.split(|c: char| !c.is_alphanumeric() && c != '_').next()?;
    MODULES.iter().map(|(module, _)| *module).find(|module| *module == name)
}
