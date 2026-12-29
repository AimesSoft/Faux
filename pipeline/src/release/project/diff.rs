//! 对照完整版本或尚未通过检查的草稿。仅报告发生变化的文件和元数据。
use crate::release::Release;
use faux::SourceFile;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// 给出两个已保存工程之间的文件差异，包含原文与修改后的完整文本。
pub fn project_diff(base: &Release, next: &Release) -> Result<Value, String> {
    Ok(project_file_diff(
        &base.project_files()?,
        &next.project_files()?,
    ))
}

fn index(files: &[SourceFile]) -> BTreeMap<&str, (usize, &SourceFile)> {
    files
        .iter()
        .enumerate()
        .map(|(i, file)| (file.path.as_str(), (i, file)))
        .collect()
}

/// 文件顺序与本体/扩展的分界也参与检查。未编辑的文件移动位置时只列出元数据。
pub fn project_file_diff(old: &[SourceFile], new: &[SourceFile]) -> Value {
    let before = index(old);
    let after = index(new);
    let paths: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    let mut changes = vec![];
    for path in paths {
        let left = before.get(path);
        let right = after.get(path);
        if left == right {
            continue;
        }
        let mut change = json!({
            "path":path,
            "oldIndex":left.map(|(i, _)| i), "newIndex":right.map(|(i, _)| i),
            "oldMod":left.map(|(_, f)| f.is_mod), "newMod":right.map(|(_, f)| f.is_mod),
        });
        if left.map(|(_, f)| &f.text) != right.map(|(_, f)| &f.text) {
            change["before"] = json!(left.map(|(_, f)| &f.text));
            change["after"] = json!(right.map(|(_, f)| &f.text));
        }
        changes.push(change);
    }
    Value::Array(changes)
}
