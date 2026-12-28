//! 表操作的静态计划。区域里只保留位置编号，见证由宿主保管到这次同步调用结束。
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Serialize, Deserialize)]
#[repr(u32)]
pub(crate) enum KeyKind { Registry = 0, I32 = 1, I64 = 2 }

#[derive(Clone, Serialize, Deserialize)]
pub(crate) enum Source {
    World(Kind, Vec<u32>),
    Bound(usize),
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) enum Action {
    Lookup(KeyKind, String),
    Put(KeyKind, String),
    Key(KeyKind),
    Probe(KeyKind),
    Field(u32),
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
            _ => Err(format!("原生表操作不支持键布局 {key}")),
        }
    }

    pub(super) fn access(&mut self, body: &mut String, base: Slot, action: Action,
        key: &str, input: &str, output: &str, site: usize, ordinal: u32) -> Lowered<Slot>
    {
        let (source, born, install) = match base {
            Slot::World(p) => (Source::World(p.kind, p.path), p.entity, p.install),
            Slot::Bound(id) => (Source::Bound(id), "0".into(), "0".into()),
            _ => return Err("动态位置不支持该来源".into()),
        };
        let tag = match &action {
            Action::Write(_) | Action::Put(..) => {
                self.image.reads_arrays_only = false;
                faux_runtime::REGION_EDIT
            }
            _ => faux_runtime::REGION_INSPECT,
        };
        let id = self.image.accesses.len();
        self.image.accesses.push(Access { source, action });
        writeln!(body, "N6_HOST_IN({tag}, {id}, {born}, {install}, {key}, call->depth, {output}, {input}, {site}, {ordinal});").unwrap();
        Ok(Slot::Bound(id))
    }
}
