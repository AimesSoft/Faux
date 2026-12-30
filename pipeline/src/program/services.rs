//! 标准服务只接管满足协议的外部声明。签名或返回枚举被改写时，先交回普通
//! 外调派发，避免把文件写入、子任务接纳等不可撤销的操作做完才发现结果不匹配。
use crate::{Loaded, lower};
use faux::core::{Decl, Mode};
use faux_exec::abi::Layout;
use std::collections::BTreeSet;

fn contract(decl: &Decl) -> Option<(&'static [&'static str], &'static str)> {
    Some(match (decl.id.pkg.as_str(), decl.id.name.as_str()) {
        ("std.io", "read_file") => (&["text"], "std.io::Submission"),
        ("std.io", "write_file") => (&["text", "array<i32>"], "std.io::Submission"),
        ("std.io", "tcp_exchange") => (&["text", "array<i32>", "i32"], "std.io::Submission"),
        ("std.io", "unix_millis") => (&[], "std.io::Submission"),
        ("std.io", "poll_io" | "cancel_io") => (&["i64"], "std.io::Completion"),
        ("std.io", "pending_io") => (&[], "array<i64>"),
        ("std.tasks", "start_child") => (&["text", "text"], "std.tasks::Child"),
        ("std.tasks", "on_cancel") => (&["text", "text"], "bool"),
        ("std.tasks", "cancel_child" | "forget_child") => (&["i64"], "bool"),
        ("std.tasks", "poll_child") => (&["i64"], "std.tasks::ChildResult"),
        ("std.program", "current_program") => (&[], "text"),
        ("std.program", "direct_calls") => (&["text", "text"], "array<text>"),
        (
            "std.program",
            "inspect_definition" | "inspect_frames" | "build_change" | "analyze_change" | "quote_text",
        ) => (&["text"], "text"),
        ("std.program", "observe_field") => (&["text", "i32"], "text"),
        ("std.program", "revise_definition" | "read_property" | "preview_edits") => (&["text", "text"], "text"),
        ("std.program", "replace_property") => (&["text", "text", "text"], "text"),
        ("std.program", "patch_integer") => (&["text", "text", "text", "text", "i32"], "text"),
        ("std.program", "compose_changes") => (&["array<text>"], "text"),
        ("std.program", "request_adoption") => (&["text"], "i64"),
        ("std.program", "request_migration") => (&["text", "text"], "i64"),
        ("std.program", "adoption_result") => (&["i64"], "text"),
        ("std.program", "forget_result") => (&["i64"], "unit"),
        _ => return None,
    })
}

fn result_layout(loaded: &Loaded, result: &str) -> bool {
    let required: &[(&str, &str)] = match result {
        "std.io::Submission" | "std.tasks::Child" => &[("Ok", "i64"), ("Error", "text")],
        "std.io::Completion" => &[
            ("Ok", "array<i32>"),
            ("Error", "text"),
            ("Pending", "i64"),
            ("Cancelled", "i64"),
            ("Unknown", "i64"),
        ],
        "std.tasks::ChildResult" => &[
            ("Done", "text"),
            ("Failed", "text"),
            ("Pending", "i64"),
            ("Cancelled", "i64"),
            ("Unknown", "i64"),
        ],
        _ => return true,
    };
    // 允许库扩展返回类型，宿主实际产生的每一种分支及其负载都必须存在。
    matches!(loaded.program.config.layouts.get(result), Some(Layout::Sum(arms))
        if required.iter().all(|(key, ty)| arms.get(*key).is_some_and(|actual| actual == ty)))
}

pub(super) fn result_type(decl: &Decl) -> Option<&'static str> {
    let (params, result) = contract(decl)?;
    (faux::standard::compatible_effects(decl)
        && decl.generics.is_empty()
        && decl.api.params.len() == params.len()
        && decl.api.params.iter().zip(params).all(|(slot, expected)| {
            slot.mode == Mode::Val && lower::layout(&slot.ty).as_deref() == Ok(*expected)
        })
        && lower::layout(&decl.api.result).as_deref() == Ok(result))
    .then_some(result)
}

fn methods(loaded: &Loaded, pkg: &str) -> BTreeSet<String> {
    loaded
        .linked
        .decls
        .range(format!("{pkg}::")..)
        .take_while(|(_, decl)| decl.id.pkg == pkg)
        .filter(|(_, d)| result_type(d).is_some_and(|result| result_layout(loaded, result)))
        .map(|(entry, _)| entry.clone())
        .collect()
}

/// 参考宿主和原生实例在绑定回调和换版时按相同的声明与布局选择标准 I/O 服务。
pub fn io_methods(loaded: &Loaded) -> BTreeSet<String> {
    methods(loaded, "std.io")
}

pub(crate) fn task_methods(loaded: &Loaded) -> BTreeSet<String> {
    methods(loaded, "std.tasks")
}

#[cfg(test)]
mod tests {
    use super::*;
    use faux::core::Kind;

    #[test]
    fn installed_standard_libraries_match_the_service_contracts() {
        let files = faux::library::complete(vec![faux::SourceFile {
            path: "client.fox".into(),
            text: "module client : sim
                use std.io.*
                use std.tasks.*
                use std.program.*
                fn run() {}"
                .into(),
            is_mod: false,
        }]);
        let published = crate::release::Release::compile(&files).unwrap();
        let loaded = published.load_program(Default::default()).unwrap();
        for pkg in ["std.io", "std.program", "std.tasks"] {
            let module = published.modules().iter().find(|m| m.pkg == pkg).unwrap();
            for d in &module.decls {
                if d.kind == Kind::Function && d.body.is_none() {
                    let result =
                        result_type(d).unwrap_or_else(|| panic!("标准库外调契约失配 {:?}", d.id));
                    assert!(
                        result_layout(&loaded, result),
                        "标准库返回类型失配 {:?}",
                        d.id
                    );
                }
            }
        }
    }
}
