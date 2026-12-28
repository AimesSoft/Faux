//! 表操作的静态计划。区域里只保留位置编号，见证由宿主保管到这次同步调用结束。
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
pub(crate) enum KeyKind { Registry, I32, I64, Value(String) }

impl KeyKind {
    pub(super) fn encoding(&self) -> Option<u32> {
        match self { Self::Registry => Some(0), Self::I32 => Some(1), Self::I64 => Some(2), Self::Value(_) => None }
    }

    pub(super) fn operand(&self, words: &str) -> String {
        if matches!(self, Self::Value(_)) { format!("(uint64_t)(uintptr_t){words}") }
        else { format!("{words}[0]") }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Source {
    World(Kind, Vec<u32>),
    Bound(usize),
    Parameter(usize),
    Local,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) enum Action {
    Local(String, Option<usize>),
    Snapshot,
    Replace(Option<usize>),
    Keys(String),
    Length,
    Advance,
    Push(String),
    Iterate(KeyKind),
    Remove(KeyKind, String),
    Discard(KeyKind),
    Lookup(KeyKind, String),
    Put(KeyKind, String),
    PutMap(KeyKind, Option<usize>),
    Key(KeyKind),
    Probe(KeyKind),
    Field(u32),
    Index,
    Disjoint(Source),
    Read(String),
    Write(String),
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Access {
    pub source: Source,
    pub action: Action,
}

impl Emitter<'_> {
    pub(super) fn map_key(&self, layout: &str) -> Lowered<KeyKind> {
        let Layout::Map(key, _) = self.layout(layout) else { return Err("动态表的布局不是表".into()) };
        match self.layout(key) {
            Layout::RegistryId(_) => Ok(KeyKind::Registry),
            Layout::I32 => Ok(KeyKind::I32),
            Layout::I64 => Ok(KeyKind::I64),
            _ => {
                self.width(key)?;
                Ok(KeyKind::Value(key.clone()))
            }
        }
    }

    pub(super) fn access(&mut self, body: &mut String, base: Slot, action: Action,
        key: &str, input: &str, output: &str, site: usize, ordinal: u32) -> Lowered<Slot>
    {
        let (source, born, install) = match base {
            Slot::MapValue(_) => (Source::Local, "0".into(), "0".into()),
            Slot::World(p) => (Source::World(p.kind, p.path), p.entity, p.install),
            Slot::Bound(source) => (source, "0".into(), "0".into()),
            _ => return Err("动态位置不支持该来源".into()),
        };
        let tag = match &action {
            Action::Push(_) | Action::Write(_) | Action::Put(..) | Action::Remove(..) | Action::Discard(_) | Action::Replace(_) | Action::PutMap(..) => {
                self.image.reads_arrays_only = false;
                faux_runtime::REGION_EDIT
            }
            _ => faux_runtime::REGION_INSPECT,
        };
        let id = self.image.accesses.len();
        self.image.accesses.push(Access { source, action });
        writeln!(body, "N6_HOST_IN({tag}, {id}, {born}, {install}, {key}, call->depth, {output}, {input}, {site}, {ordinal});").unwrap();
        Ok(Slot::Bound(Source::Bound(id)))
    }
}
