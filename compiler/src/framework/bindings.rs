//! 从显式库声明取得兼容运行器的实现位置。绑定在收集声明后一次性完成。
//! 没有相应外部协议的同名函数、状态和接口仍由普通的解析与派发路径处理。
use super::query;
use crate::{
    ast::{DeclKind, File, Mode, Record, Routine, Type},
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

fn handle(file: &File, wanted: &str) -> bool {
    file.decls.iter().any(|decl| decl.external &&
        matches!(&decl.kind, DeclKind::Record { flavor: Record::Struct, name, .. } if name == wanted))
}

fn argument(routine: &Routine, expected: &str) -> bool {
    matches!(routine.params.as_slice(), [p] if p.mode == Mode::Value && p.default.is_none() && named(&p.ty, expected))
}

fn game_primitive(r: &Routine, entity: bool) -> bool {
    let [name] = r.name.as_slice() else {
        return false;
    };
    let empty = r.params.is_empty();
    let plain = r.generics.is_empty();
    let result = r.result.as_ref();
    let bound = |name: &str| {
        r.generics.len() == r.bounds.len()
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
        || !file
            .decls
            .iter()
            .any(|d| matches!(&d.kind, DeclKind::Interface { name: n, .. } if n == name))
    {
        return None;
    }
    if name == "Component" {
        return handle(file, "Entity").then_some(Record::Component);
    }
    let events = file.decls.iter().any(|d| {
        d.external
            && matches!(&d.kind, DeclKind::Routine(r)
            if r.const_generics.is_empty()
                && (r.name == ["events"] || r.name == ["emit"])
                && game_primitive(r, false))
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
                    DeclKind::Routine(r) if decl.external && r.const_generics.is_empty() => {
                        if game && game_primitive(r, entity) {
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
