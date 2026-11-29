use crate::ir::{Fun, Module, Sig, Ty, Val, int};
use crate::number::guard;
use faux_runtime::{FieldSpan, Place, RegionEntry, Root};
use faux_vm::{MixedNativeContext, MixedSession};
use std::ptr;

const PTR: Ty = Ty::Ptr;
const WORD: Ty = Ty::I(64);
const U32: Ty = Ty::I(32);
const INVALID_LOCATION: i32 = 1;

#[repr(C)]
pub struct FieldAccess {
    pub binding: usize,
    pub born: u64,
    pub install: u64,
    pub component: u32,
    pub kind: u32,
    pub value: u64,
}

pub struct LinkedFields {
    component: u32,
    spans: Vec<FieldSpan>,
}

impl LinkedFields {
    pub fn link(
        session: &MixedSession<'_>,
        component: &str,
        fields: &[&str],
    ) -> faux_runtime::Result<Self> {
        let ids = session.runtime_ids();
        let component = ids
            .components
            .resolve(component)
            .ok_or(faux_runtime::Fault::InvalidLocation)?;
        let spans = fields
            .iter()
            .map(|field| {
                let id = ids
                    .fields
                    .resolve(field)
                    .ok_or(faux_runtime::Fault::InvalidLocation)?;
                let span = session.link_field_span(component, &[id])?;
                if span.width() != 1 {
                    return Err(faux_runtime::Fault::InvalidLocation);
                }
                Ok(span)
            })
            .collect::<faux_runtime::Result<_>>()?;
        Ok(Self { component, spans })
    }

    pub fn access(
        &self,
        ctx: &mut MixedNativeContext<'_, '_>,
        root: &Place,
        binding: usize,
        entry: RegionEntry,
        value: &mut u64,
    ) -> faux_runtime::Result<u32> {
        let Root::Component(born, component, install) = root.root else {
            return Err(faux_runtime::Fault::InvalidLocation);
        };
        if component != self.component || !root.path.is_empty() {
            return Err(faux_runtime::Fault::InvalidLocation);
        }
        let slot = ctx.world().entity_slot(born).map_err(|fault| match fault {
            faux_exec::model::Fault::InvalidLocation => faux_runtime::Fault::InvalidLocation,
            _ => unreachable!("实体槽解析返回非位置故障"),
        })?;
        let page = u64::from(slot.slot) / 64;
        let fields: Vec<_> = self.spans.iter().map(|span| (span, page)).collect();
        let mut data = FieldAccess {
            binding,
            born,
            install,
            component,
            kind: 2,
            value: *value,
        };
        let status = ctx.with_region(&fields, entry, ptr::from_mut(&mut data).cast())?;
        *value = data.value;
        Ok(status)
    }
}

fn word(value: i128) -> Val {
    int(64, value)
}

fn read(fun: &mut Fun, base: &Val, byte: i128, ty: Ty) -> Val {
    let cell = fun.byte_offset(base, &word(byte), ty);
    fun.read(&cell)
}

fn invalid(fun: &mut Fun, cmp: &str, left: &Val, right: &Val) {
    let failed = fun.cmp(cmp, left, right);
    guard(fun, &failed, INVALID_LOCATION);
}

pub fn field_image() -> String {
    let mut module = Module::default();
    let memcpy = Sig(PTR, vec![PTR, PTR, WORD]);
    module.declare("memcpy", Sig(PTR, vec![PTR, PTR, WORD]));
    for (name, store) in [("n6_region_load", false), ("n6_region_store", true)] {
        let mut fun = Fun::new(name, Sig(U32, vec![PTR, PTR]));
        let context = fun.arg(0);
        let data = fun.arg(1);
        let binding = read(&mut fun, &data, 0, WORD);
        let count = read(&mut fun, &context, 16, WORD);
        invalid(&mut fun, "uge", &binding, &count);
        let kind = read(&mut fun, &data, 28, U32);
        invalid(&mut fun, "ne", &kind, &int(32, 2));
        let install = read(&mut fun, &data, 16, WORD);
        invalid(&mut fun, "eq", &install, &word(0));
        let born = read(&mut fun, &data, 8, WORD);
        let birth_index = fun.bin("sub", &born, &word(1));
        let births = read(&mut fun, &context, 56, WORD);
        invalid(&mut fun, "uge", &birth_index, &births);
        let fields = read(&mut fun, &context, 8, PTR);
        let field_offset = fun.bin("shl", &binding, &word(5));
        let field = fun
            .byte_offset(&fields, &field_offset, WORD)
            .address()
            .clone();
        let field_component = read(&mut fun, &field, 16, U32);
        let root_component = read(&mut fun, &data, 24, U32);
        invalid(&mut fun, "ne", &field_component, &root_component);
        let rows = read(&mut fun, &context, 48, PTR);
        let row_offset = fun.bin("shl", &birth_index, &word(2));
        let row_cell = fun.byte_offset(&rows, &row_offset, U32);
        let row = fun.read(&row_cell);
        invalid(&mut fun, "eq", &row, &int(32, 0));
        let row = fun.cast("zext", &row, WORD);
        let page_number = fun.bin("lshr", &row, &word(6));
        let expected_page = read(&mut fun, &field, 8, WORD);
        invalid(&mut fun, "ne", &page_number, &expected_page);
        let row = fun.bin("and", &row, &word(63));
        let pages = read(&mut fun, &context, 0, PTR);
        let page_index = read(&mut fun, &field, 0, WORD);
        let page_offset = fun.bin("shl", &page_index, &word(5));
        let page = fun
            .byte_offset(&pages, &page_offset, WORD)
            .address()
            .clone();
        let stamps = read(&mut fun, &page, 0, PTR);
        let stamp_cell = fun.offset(&stamps, &row);
        let stamp = fun.read(&stamp_cell);
        invalid(&mut fun, "ne", &stamp, &install);
        let words = read(&mut fun, &page, 8, PTR);
        let stride = read(&mut fun, &page, 24, WORD);
        let row_start = fun.bin("mul", &row, &stride);
        let offset = read(&mut fun, &field, 24, WORD);
        let index = fun.bin("add", &row_start, &offset);
        let cell = fun.offset(&words, &index);
        let value_cell = fun.byte_offset(&data, &word(32), WORD);
        if store {
            let dirty = read(&mut fun, &context, 24, PTR);
            let dirty_index = fun.bin("lshr", &page_index, &word(6));
            let dirty_cell = fun.offset(&dirty, &dirty_index);
            let dirty_word = fun.read(&dirty_cell);
            let bit_index = fun.bin("and", &page_index, &word(63));
            let bit = fun.bin("shl", &word(1), &bit_index);
            let already = fun.bin("and", &dirty_word, &bit);
            let clean = fun.cmp("eq", &already, &word(0));
            let backup = fun.block();
            let write = fun.block();
            fun.branch(&clean, backup, write);
            fun.enter(backup);
            let before = read(&mut fun, &page, 16, PTR);
            let bytes = fun.bin("shl", &stride, &word(9));
            fun.call("memcpy", &memcpy, &[&before, &words, &bytes]);
            let changed = fun.bin("or", &dirty_word, &bit);
            fun.store(&dirty_cell, &changed);
            fun.jump(write);
            fun.enter(write);
            let value = fun.read(&value_cell);
            fun.store(&cell, &value);
        } else {
            let value = fun.read(&cell);
            fun.store(&value_cell, &value);
        }
        fun.ret(&int(32, 0));
        module.add(fun);
    }
    module.finish()
}
