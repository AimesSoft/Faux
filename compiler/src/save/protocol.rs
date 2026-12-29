//! 源码执行和装载器只为匹配标准存档协议的外部声明提供实现。
use crate::core::{Decl, Interface, Kind, Mode, Ty};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    Slot,
    Ticket,
    Snapshot,
}

impl Handle {
    pub fn from_decl(decl: &Decl) -> Option<Self> {
        if decl.id.pkg != "std.shell"
            || !decl.members.is_empty()
            || decl.extern_record == Some(false)
        {
            return None;
        }
        // 老制品中的空记录没有 externRecord 标识，继续按原有协议解释。
        Self::from_record(&decl.id.name, &decl.kind)
    }

    pub(crate) fn from_record(name: &str, kind: &Kind) -> Option<Self> {
        match (name, kind) {
            ("SaveSlot", Kind::Record) => Some(Self::Slot),
            ("SaveTicket", Kind::UniqueRecord) => Some(Self::Ticket),
            ("WorldSnapshot", Kind::Record) => Some(Self::Snapshot),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Slot => "SaveSlot",
            Self::Ticket => "SaveTicket",
            Self::Snapshot => "WorldSnapshot",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Custom,
    Issue,
    Write,
}

pub fn action(name: &str, api: &Interface, available: impl Fn(Handle) -> bool) -> Option<Action> {
    let handle = |ty: &Ty, expected: Handle| {
        matches!(ty, Ty::Named { id } if id.pkg == "std.shell" && id.name == expected.name())
            && available(expected)
    };
    let primitive = |ty: &Ty, expected: &str| matches!(ty, Ty::Prim { name } if name == expected);
    match (name, api.params.as_slice()) {
        ("SaveSlot.custom", [path])
            if path.mode == Mode::Val
                && primitive(&path.ty, "text")
                && handle(&api.result, Handle::Slot) =>
        {
            Some(Action::Custom)
        }
        ("save_ticket", [slot])
            if slot.mode == Mode::Val
                && handle(&slot.ty, Handle::Slot)
                && handle(&api.result, Handle::Ticket) =>
        {
            Some(Action::Issue)
        }
        ("write_save", [ticket, slot, state])
            if ticket.mode == Mode::Own
                && slot.mode == Mode::Val
                && state.mode == Mode::Val
                && handle(&ticket.ty, Handle::Ticket)
                && handle(&slot.ty, Handle::Slot)
                && handle(&state.ty, Handle::Snapshot)
                && primitive(&api.result, "unit") =>
        {
            Some(Action::Write)
        }
        _ => None,
    }
}

pub(crate) fn bindings(
    owner: usize,
    file: &crate::ast::File,
    resolution: &crate::resolve::Resolution,
    signatures: &crate::types::Signatures,
) -> std::collections::HashMap<crate::resolve::SymId, Action> {
    use crate::ast::{DeclKind, Record};
    let handles: Vec<_> = file
        .decls
        .iter()
        .filter_map(|decl| {
            let DeclKind::Record {
                name,
                flavor,
                fields,
            } = &decl.kind
            else {
                return None;
            };
            if !decl.external || !fields.is_empty() {
                return None;
            }
            Handle::from_record(
                name,
                &match flavor {
                    Record::Struct => Kind::Record,
                    Record::Unique => Kind::UniqueRecord,
                    _ => return None,
                },
            )
        })
        .collect();
    file.decls
        .iter()
        .enumerate()
        .filter_map(|(index, decl)| {
            let DeclKind::Routine(routine) = &decl.kind else {
                return None;
            };
            let id = resolution.decl_syms[&(owner, index)];
            let name = &resolution.symbols[id.0].name;
            if !routine.generics.is_empty()
                || crate::standard::effects("std.shell", name, decl) != Some(true)
            {
                return None;
            }
            let api = crate::emit::signature_api(resolution, &signatures.routines[&id]);
            let op = action(name, &api, |handle| handles.contains(&handle))?;
            Some((id, op))
        })
        .collect()
}
