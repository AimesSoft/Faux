//! 从显式库声明取得兼容运行器的实现位置。绑定在收集声明后一次性完成。
//! 没有相应外部协议的同名函数、状态和接口仍由普通的解析与派发路径处理。
use super::query;
use crate::{
    ast::{Claim, DeclKind, File, Imported, Mode, Record, Routine, Type},
    resolve::{Program, Resolution, SymId},
};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(crate) struct Bindings {
    pub primitives: HashSet<SymId>,
    pub columns: HashMap<SymId, Record>,
    pub store: Option<SymId>,
}

fn named(ty: &Type, name: &str) -> bool {
    matches!(ty, Type::Named { path, args, .. } if path == &[name] && args.is_empty())
}

// 显式引入的名字优先于本模块的同名声明。通配引入的优先级低于本模块。
// 这里也供仅读取声明、尚未构造解析表的工具使用。
pub(super) fn local_name(file: &File, wanted: &str) -> bool {
    for import in file.uses.iter().rev() {
        match &import.names {
            Imported::Itself if import.path.last().is_some_and(|name| name == wanted) => {
                return import.path[..import.path.len() - 1] == file.module;
            }
            Imported::Some(names) if names.iter().any(|name| name == wanted) => {
                return import.path == file.module;
            }
            _ => {}
        }
    }
    true
}

// 标准列契约只依靠空标记。带方法或关联类型的同名接口由普通派发检查。
fn marker_interface(file: &File, wanted: &str) -> bool {
    local_name(file, wanted) && file.decls.iter().any(|decl|
        matches!(&decl.kind, DeclKind::Interface { name, methods, assoc }
            if name == wanted && methods.is_empty() && assoc.is_empty()))
}

fn handle(file: &File, wanted: &str) -> bool {
    local_name(file, wanted) && file.decls.iter().any(|decl| decl.external &&
        matches!(&decl.kind, DeclKind::Record { flavor: Record::Struct, name, .. } if name == wanted))
}

fn argument(routine: &Routine, expected: &str) -> bool {
    matches!(routine.params.as_slice(), [p] if p.mode == Mode::Value && p.default.is_none() && named(&p.ty, expected))
}

// 原语有固定的状态访问规则。改写外部操作的 pure 或 touches 契约后，
// 调用必须经过普通的效果检查和宿主派发，不能在降级时丢弃这些契约。
fn compatible_contract(r: &Routine) -> bool {
    r.const_generics.is_empty() && r.claims.iter().all(|claim| matches!(claim, Claim::NoSuspend))
}

fn game_primitive(file: &File, r: &Routine, entity: bool) -> bool {
    let [name] = r.name.as_slice() else {
        return false;
    };
    let empty = r.params.is_empty();
    let plain = r.generics.is_empty();
    let result = r.result.as_ref();
    let bound = |name: &str| {
        marker_interface(file, name)
            && r.generics.len() == r.bounds.len()
            && r.generics.iter().all(|param| {
                r.bounds
                    .iter()
                    .any(|(ty, path)| ty == param && path == &[name])
            })
    };
    match name.as_str() {
        "spawn" => entity && plain && empty && result.is_some_and(|ty| named(ty, "Entity")),
        "destroy" => entity && plain && result.is_none() && argument(r, "Entity"),
        "emit" => {
            r.generics.len() == 1
                && bound("Event")
                && result.is_none()
                && argument(r, &r.generics[0])
        }
        "events" | "inputs" => {
            empty
                && r.generics.len() == 1
                && if name == "inputs" {
                    r.bounds.is_empty()
                } else {
                    bound("Event")
                }
                && matches!(result, Some(Type::Array(ty)) if named(ty, &r.generics[0]))
        }
        "pairs" => plain && empty && result.is_none(),
        _ => {
            entity
                && empty
                && result.is_none()
                && query(name) == Some(r.generics.len())
                && bound("Component")
        }
    }
}

/// 一个显式提供的模块中，运行器是否把该接口的实现视为组件或事件。
/// 供只解析声明的工具和实际编译过程共用。
pub fn column_role(file: &File, name: &str) -> Option<Record> {
    if file.module != ["std", "game"]
        || !matches!(name, "Component" | "Event")
        || !marker_interface(file, name)
    {
        return None;
    }
    if name == "Component" {
        return handle(file, "Entity").then_some(Record::Component);
    }
    let events = file.decls.iter().any(|d| {
        d.external
            && matches!(&d.kind, DeclKind::Routine(r)
            if compatible_contract(r)
                && (r.name == ["events"] || r.name == ["emit"])
                && game_primitive(file, r, false))
    });
    events.then_some(Record::Event)
}

impl Bindings {
    pub fn collect(program: &Program, res: &Resolution) -> Self {
        let mut bindings = Self::default();
        for (owner, (_, file)) in program.files.iter().enumerate() {
            let game = file.module == ["std", "game"];
            if !game && file.module != ["std", "shell"] {
                continue;
            }
            let entity = game && handle(file, "Entity");
            let snapshot = !game && handle(file, "WorldSnapshot");
            for (index, decl) in file.decls.iter().enumerate() {
                let Some(&id) = res.decl_syms.get(&(owner, index)) else {
                    continue;
                };
                match &decl.kind {
                    DeclKind::Record { name, .. }
                        if entity && name == "Entity" && decl.external =>
                    {
                        bindings.primitives.insert(id);
                    }
                    DeclKind::Routine(r) if decl.external && compatible_contract(r) => {
                        if game && game_primitive(file, r, entity) {
                            bindings.primitives.insert(id);
                        }
                        if snapshot
                            && r.name == ["snapshot"]
                            && r.params.is_empty()
                            && r.generics.is_empty()
                            && r.result
                                .as_ref()
                                .is_some_and(|ty| named(ty, "WorldSnapshot"))
                        {
                            bindings.primitives.insert(id);
                        }
                    }
                    DeclKind::Interface { name, .. } => {
                        if let Some(role) = column_role(file, name) {
                            bindings.columns.insert(id, role);
                        }
                    }
                    DeclKind::State {
                        name,
                        param: Some((param, bounds)),
                        ty: Type::Named { path, args, .. },
                        ..
                    } if entity
                        && name == "components"
                        && path == &["Map"]
                        && marker_interface(file, "Component")
                        && matches!(bounds.as_slice(), [bound] if bound == &["Component"])
                        && matches!(args.as_slice(), [key, value] if named(key, "Entity") && named(value, param)) =>
                    {
                        bindings.store = Some(id);
                    }
                    _ => {}
                }
            }
        }
        bindings
    }
}
