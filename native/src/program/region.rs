use crate::ir::{Fun, Module, Sig, Ty, Val, int};
use crate::number::guard;
use faux_exec::abi::Layout;
use faux_exec::ir::Program;
use faux_runtime::{FieldSpan, Place, RegionEntry, Root};
use faux_runtime::{RuntimeIds, Step, Value};
use faux_vm::{MixedNativeContext, MixedSession};
use std::collections::BTreeMap;
use std::ptr;

const PTR: Ty = Ty::Ptr;
const WORD: Ty = Ty::I(64);
const U32: Ty = Ty::I(32);
const INVALID_LOCATION: i32 = 1;

pub(super) struct SealedPairs {
    entry: faux_runtime::RegionEntryV2,
    fields: BTreeMap<(faux_runtime::Kind, u32), (faux_runtime::RegionPlanV2, faux_runtime::RegionFieldV2, [u32; 2])>,
}

#[repr(C)]
struct PairedRead {
    field: faux_runtime::RegionFieldV2,
    born: [u64; 2],
    install: [u64; 2],
    start: u64,
    operations: [u32; 4],
    words: [[u64; 2]; 2],
}

impl SealedPairs {
    pub(super) fn link(program: &Program, ids: &RuntimeIds, world: &faux_runtime::Fast,
        entry: faux_runtime::RegionEntryV2) -> Self {
        use faux_runtime::Kind;
        let layouts = &program.config.layouts;
        let declarations = program.config.components.iter()
            .map(|(name, layout)| (Kind::Component(ids.components.resolve(name).unwrap()), layout))
            .chain(program.config.resources.iter().map(|(name, (layout, _))|
                (Kind::Resource(ids.resources.resolve(name).unwrap()), layout)));
        let mut fields = BTreeMap::new();
        for (kind, layout) in declarations {
            let Layout::Record(members) = &layouts[layout] else { continue };
            for (name, layout) in members {
                let Layout::Record(words) = &layouts[layout] else { continue };
                if words.len() != 2 || !words.values().all(|id| super::scalar(&layouts[id])) { continue; }
                let id = ids.fields.resolve(name).unwrap();
                let mut plan = world.region_plan_v2();
                if let Ok(field) = world.link_region_field_v2(&mut plan, kind, &[id]) {
                    // 世界按布局的成员顺序存放记录，两个字依次对应两个成员。
                    let mut keys = words.keys().map(|key| ids.fields.resolve(key).unwrap());
                    let keys = [keys.next().unwrap(), keys.next().unwrap()];
                    assert_eq!(field.width, 2, "成对读取字段宽度不符");
                    fields.insert((kind, id), (plan, field, keys));
                }
            }
        }
        Self { entry, fields }
    }

    pub(super) fn read(&mut self, world: &mut faux_runtime::Fast, roots: [&Place; 2],
        id: u32, start: usize, steps: &[faux_exec::ir::Step], meter: &mut [u64; 2],
    ) -> Option<Result<[Value; 2], u32>> {
        use faux_runtime::Kind;
        let identify = |place: &Place| match place.root {
            Root::Resource(id) => (Kind::Resource(id), 0, 0),
            Root::Component(born, id, install) => (Kind::Component(id), born, install),
            Root::Local(..) => unreachable!("局部根不进入记录页区域"),
        };
        if roots.iter().any(|place| !place.path.is_empty() || matches!(place.root, Root::Local(..))) {
            return None;
        }
        let [(kind, left, left_install), (other, right, right_install)] = roots.map(identify);
        if kind != other { return None; }
        let (plan, field, keys) = self.fields.get_mut(&(kind, id))?;
        let mut args = PairedRead {
            field: *field, born: [left, right], install: [left_install, right_install],
            start: start as u64, operations: std::array::from_fn(|index| steps[start + index].site.ordinal),
            words: [[0; 2]; 2],
        };
        let mut fault = faux_runtime::RegionFaultV2::default();
        let [budget, fuel] = meter;
        let result = world.with_region_v2(plan, None, budget, fuel, &mut fault, self.entry,
            ptr::from_mut(&mut args).cast()).expect("成对读取计划不属于执行世界");
        Some(match result {
            0 => Ok(args.words.map(|words| Value::Record(keys.iter().copied().zip(words.map(Value::Word)).collect()))),
            faux_runtime::REGION_V2_FAULT => Err((fault.site - args.start + 1) as u32),
            _ => unreachable!("成对读取区域退出状态不符：{result}"),
        })
    }
}

#[cfg(test)]
mod sealed_tests {
    use super::*;
    use faux_runtime::{Declaration, Fast, Kind, Layout};
    use std::{fs, process::Command};

    #[test]
    fn paired_reads_validate_old_install_in_order() {
        let program: Program = r#"{"session":"pair","entry":"main","layouts":{"i32":"I32","bool":"Bool","cell":{"Record":{"x":"i32","y":"i32"}},"reef":{"Record":{"cell":"cell"}}},"resources":{"reef":["reef",{"cell":{"x":3,"y":5}}]},"components":{"reef":"reef"},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"result":{"Value":"i32"}},"lower":null,"owner":null}
start:3 - Int ["result",1]
next:0 - Int ["result",2]
last:7 - Int ["result",3]
end:0 - Return "result"
"#.parse().unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let output = root.join("generated/test-region-v2");
        fs::create_dir_all(&output).unwrap();
        let library = output.join(format!("pair.{}", std::env::consts::DLL_EXTENSION));
        let mut clang = Command::new(crate::aot::find_clang().unwrap());
        clang.arg(if cfg!(target_vendor = "apple") { "-dynamiclib" } else { "-shared" });
        if cfg!(windows) { clang.args(["-Xlinker", "/EXPORT:n6_paired_read_v2"]); }
        assert!(clang.arg("-O3").arg("-I").arg(root.join("../runtime/include"))
            .arg(root.join("src/program/paired_region.c")).arg("-o").arg(&library)
            .status().unwrap().success());
        let library = unsafe { super::super::run::Library::open(&library).unwrap() };
        let entry = unsafe { std::mem::transmute::<*mut std::ffi::c_void, faux_runtime::RegionEntryV2>(
            library.symbol("n6_paired_read_v2").unwrap()) };
        let ids = super::super::runtime_ids(&program);
        let field = ids.fields.resolve("cell").unwrap();
        let x = ids.fields.resolve("x").unwrap();
        let y = ids.fields.resolve("y").unwrap();
        let declaration = Declaration { base: Layout::Record(vec![(field,
            Layout::Record(vec![(x, Layout::Word), (y, Layout::Word)]))]), extensions: vec![] };
        let value = Value::Record([(x, Value::Word(3)), (y, Value::Word(5))].into());
        let record = Value::Record([(field, value.clone())].into());
        let mut world = Fast::default();
        world.declare(Kind::Component(0), &declaration);
        world.declare(Kind::Resource(0), &declaration);
        let resource = world.resource(0, &record);
        let births = [world.spawn(), world.spawn()];
        let [left, right] = births.map(|born| Place { root: world.install(born, 0, &record).unwrap(), path: vec![] });
        let mut pairs = SealedPairs::link(&program, &ids, &world, entry);
        let mut meter = [8, 5];
        let steps = &program.regions["main"].steps;
        for roots in [[&left, &right], [&resource, &resource]] {
            assert_eq!(pairs.read(&mut world, roots, field, 0, steps, &mut meter),
                Some(Ok([value.clone(), value.clone()])));
        }
        world.detach(births[1], 0).unwrap();
        world.install(births[1], 0, &record).unwrap();
        assert_eq!(pairs.read(&mut world, [&left, &right], field, 0, steps, &mut meter), Some(Err(3)));
        world.destroy(births[0]).unwrap();
        assert_eq!(pairs.read(&mut world, [&left, &right], field, 0, steps, &mut meter), Some(Err(1)));
        assert_eq!(meter, [8, 5]);
    }
}

pub(crate) struct PairFields {
    pairs: BTreeMap<(u32, u32), ([u32; 2], [FieldSpan; 2])>,
    entry: RegionEntry,
}

impl PairFields {
    pub(crate) fn link(
        program: &Program,
        ids: &RuntimeIds,
        entry: RegionEntry,
        span: impl Fn(u32, &[u32]) -> faux_runtime::Result<FieldSpan>,
    ) -> Self {
        let layouts = &program.config.layouts;
        let mut pairs = BTreeMap::new();
        for (name, layout) in &program.config.components {
            let Layout::Record(fields) = &layouts[layout] else {
                continue;
            };
            let component = ids.components.resolve(name).unwrap();
            for (name, layout) in fields {
                let Layout::Record(fields) = &layouts[layout] else {
                    continue;
                };
                if fields.len() != 2 || !fields.values().all(|child| super::scalar(&layouts[child]))
                {
                    continue;
                }
                let field = ids.fields.resolve(name).unwrap();
                let mut keys = fields.keys().map(|key| ids.fields.resolve(key).unwrap());
                let keys = [keys.next().unwrap(), keys.next().unwrap()];
                let [Ok(first), Ok(second)] = keys.map(|key| span(component, &[field, key])) else {
                    continue;
                };
                if first.width() == 1 && second.width() == 1 {
                    pairs.insert((component, field), (keys, [first, second]));
                }
            }
        }
        Self { pairs, entry }
    }

    pub(crate) fn read(
        &self,
        roots: [&Place; 2],
        field: u32,
        slot: impl FnMut(u64) -> faux_runtime::Result<faux_runtime::EntitySlot>,
        borrow: impl FnOnce(
            &[(&FieldSpan, u64)],
            RegionEntry,
            *mut std::ffi::c_void,
        ) -> faux_runtime::Result<u32>,
    ) -> Option<Result<[Value; 2], u32>> {
        let Root::Component(_, component, _) = roots[0].root else {
            return None;
        };
        let (keys, spans) = self.pairs.get(&(component, field))?;
        let data = prepare_read4(component, roots, slot).ok()?;
        // 缺页不能抢先覆盖前一根的语义故障；无区域借用时按原操作顺序执行。
        let result = read4([&spans[0], &spans[1]], data, |bindings, data| {
            borrow(bindings, self.entry, data)
        })
        .ok()?;
        Some(
            result
                .map(|[left_first, left_second, right_first, right_second]| {
                    [[left_first, left_second], [right_first, right_second]].map(|words| {
                        Value::Record(keys.iter().copied().zip(words.map(Value::Word)).collect())
                    })
                })
                .map_err(|index| 1 + 2 * (index as u32 / 2)),
        )
    }

    pub(crate) fn distance(
        &self,
        roots: [&Place; 2],
        component: u32,
        field: u32,
        slot: impl FnMut(u64) -> faux_runtime::Result<faux_runtime::EntitySlot>,
        metered: bool,
        borrow: impl FnOnce(&[(&FieldSpan, u64)], *mut std::ffi::c_void) -> faux_runtime::Result<u32>,
    ) -> Option<(u32, u64)> {
        let (_, [x, y]) = self.pairs.get(&(component, field))?;
        let [(left, left_page), (right, right_page)] = prepare_read4(component, roots, slot).ok()?;
        let fields = [(x, left_page), (y, left_page), (x, right_page), (y, right_page)];
        let mut data = DistanceAccess { coords: [left, left, right, right], metered: metered.into(), value: 0 };
        let status = borrow(&fields, ptr::from_mut(&mut data).cast()).ok()?;
        Some((status, data.value))
    }
}

pub(crate) fn read_pair_ordered(
    roots: [&Place; 2],
    field: u32,
    project: impl Fn(&Place, Step) -> faux_runtime::Result<Place>,
    read: impl Fn(&Place) -> faux_runtime::Result<Value>,
) -> Result<[Value; 2], u32> {
    let read_one = |root, status: u32| {
        let field = project(root, Step::Field(field)).map_err(|_| status)?;
        read(&field).map_err(|_| status + 1)
    };
    Ok([read_one(roots[0], 1)?, read_one(roots[1], 3)?])
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FieldAccess {
    pub binding: usize,
    pub born: u64,
    pub install: u64,
    pub component: u32,
    pub kind: u32,
    pub value: u64,
}

#[repr(C)]
struct DistanceAccess {
    coords: [FieldAccess; 4],
    metered: u64,
    value: u64,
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
        Self::link_paths(
            session,
            component,
            &fields.iter().map(std::slice::from_ref).collect::<Vec<_>>(),
        )
    }

    pub fn link_paths(
        session: &MixedSession<'_>,
        component: &str,
        fields: &[&[&str]],
    ) -> faux_runtime::Result<Self> {
        let ids = session.runtime_ids();
        let component = ids
            .components
            .resolve(component)
            .ok_or(faux_runtime::Fault::InvalidLocation)?;
        let spans = fields
            .iter()
            .map(|field| {
                let path = field
                    .iter()
                    .map(|name| {
                        ids.fields
                            .resolve(name)
                            .ok_or(faux_runtime::Fault::InvalidLocation)
                    })
                    .collect::<faux_runtime::Result<Vec<_>>>()?;
                let span = session.link_field_span(component, &path)?;
                if span.width() != 1 {
                    return Err(faux_runtime::Fault::InvalidLocation);
                }
                Ok(span)
            })
            .collect::<faux_runtime::Result<_>>()?;
        Ok(Self { component, spans })
    }

    /// # Safety
    /// `entry` 必须是 `n6_region_read4`，四个输入槽按段内语义顺序排列。
    pub unsafe fn read4(
        &self,
        ctx: &mut MixedNativeContext<'_, '_>,
        roots: [&Place; 2],
        entry: RegionEntry,
    ) -> faux_runtime::Result<Result<[u64; 4], usize>> {
        let [first, second] = self.spans.as_slice() else {
            return Err(faux_runtime::Fault::InvalidLocation);
        };
        let data = prepare_read4(self.component, roots, |born| {
            ctx.world()
                .entity_slot(born)
                .map_err(|_| faux_runtime::Fault::InvalidLocation)
        })?;
        read4([first, second], data, |fields, data| {
            ctx.with_region(fields, entry, data)
        })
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

pub(crate) fn prepare_read4(
    expected: u32,
    roots: [&Place; 2],
    mut slot: impl FnMut(u64) -> faux_runtime::Result<faux_runtime::EntitySlot>,
) -> faux_runtime::Result<[(FieldAccess, u64); 2]> {
    let [left, right] = roots.map(|place| {
        let Root::Component(born, component, install) = place.root else {
            return Err(faux_runtime::Fault::InvalidLocation);
        };
        if component != expected || !place.path.is_empty() {
            return Err(faux_runtime::Fault::InvalidLocation);
        }
        let page = u64::from(slot(born)?.slot) / 64;
        Ok((
            FieldAccess {
                binding: 0,
                born,
                install,
                component,
                kind: 2,
                value: 0,
            },
            page,
        ))
    });
    Ok([left?, right?])
}

pub(crate) fn read4(
    [first, second]: [&FieldSpan; 2],
    [(left, left_page), (right, right_page)]: [(FieldAccess, u64); 2],
    borrow: impl FnOnce(&[(&FieldSpan, u64)], *mut std::ffi::c_void) -> faux_runtime::Result<u32>,
) -> faux_runtime::Result<Result<[u64; 4], usize>> {
    let fields = [
        (first, left_page),
        (second, left_page),
        (first, right_page),
        (second, right_page),
    ];
    let mut data = [left, left, right, right];
    let status = borrow(&fields, data.as_mut_ptr().cast())?;
    if status == 0 {
        Ok(Ok(data.map(|access| access.value)))
    } else {
        Ok(Err(status as usize - 1))
    }
}

fn word(value: i128) -> Val {
    int(64, value)
}

fn read(fun: &mut Fun, base: &Val, byte: i128, ty: Ty) -> Val {
    let cell = fun.byte_offset(base, &word(byte), ty);
    fun.read(&cell)
}

fn field_access(fun: &mut Fun, context: &Val, data: &Val, binding: &Val, store: bool, status: i32) {
    let invalid = |fun: &mut Fun, cmp: &str, left: &Val, right: &Val| {
        let failed = fun.cmp(cmp, left, right);
        guard(fun, &failed, status);
    };
    let count = read(fun, context, 16, WORD);
    invalid(fun, "uge", binding, &count);
    let kind = read(fun, data, 28, U32);
    invalid(fun, "ne", &kind, &int(32, 2));
    let install = read(fun, data, 16, WORD);
    invalid(fun, "eq", &install, &word(0));
    let born = read(fun, data, 8, WORD);
    let fields = read(fun, context, 8, PTR);
    let field_offset = fun.bin("shl", binding, &word(5));
    let field = fun
        .byte_offset(&fields, &field_offset, WORD)
        .address()
        .clone();
    let field_component = read(fun, &field, 16, U32);
    let root_component = read(fun, data, 24, U32);
    invalid(fun, "ne", &field_component, &root_component);
    let row = fun.call("n6_region_slot", &Sig(U32, vec![PTR, WORD]), &[context, &born]);
    invalid(fun, "eq", &row, &int(32, 0));
    let row = fun.cast("zext", &row, WORD);
    let page_number = fun.bin("lshr", &row, &word(6));
    let expected_page = read(fun, &field, 8, WORD);
    invalid(fun, "ne", &page_number, &expected_page);
    let row = fun.bin("and", &row, &word(63));
    let pages = read(fun, context, 0, PTR);
    let page_index = read(fun, &field, 0, WORD);
    let page_offset = fun.bin("shl", &page_index, &word(5));
    let page = fun
        .byte_offset(&pages, &page_offset, WORD)
        .address()
        .clone();
    let stamps = read(fun, &page, 0, PTR);
    let stamp_cell = fun.offset(&stamps, &row);
    let stamp = fun.read(&stamp_cell);
    invalid(fun, "ne", &stamp, &install);
    let words = read(fun, &page, 8, PTR);
    let stride = read(fun, &page, 24, WORD);
    let row_start = fun.bin("mul", &row, &stride);
    let offset = read(fun, &field, 24, WORD);
    let index = fun.bin("add", &row_start, &offset);
    let cell = fun.offset(&words, &index);
    let value_cell = fun.byte_offset(data, &word(32), WORD);
    if store {
        let dirty = read(fun, context, 24, PTR);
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
        let before = read(fun, &page, 16, PTR);
        let bytes = fun.bin("shl", &stride, &word(9));
        fun.call(
            "memcpy",
            &Sig(PTR, vec![PTR, PTR, WORD]),
            &[&before, &words, &bytes],
        );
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
}

pub fn field_image() -> String {
    let mut module = Module::default();
    module.declare("memcpy", Sig(PTR, vec![PTR, PTR, WORD]));
    // 与 n3_slot 同步。前缀内直接取行，较大的出生号交给当前世界解析。
    let mut slot = Fun::new("n6_region_slot", Sig(U32, vec![PTR, WORD]));
    let context = slot.arg(0);
    let born = slot.arg(1);
    let index = slot.bin("sub", &born, &word(1));
    let births = read(&mut slot, &context, 56, WORD);
    let dense = slot.cmp("ult", &index, &births);
    let direct = slot.block();
    let overflow = slot.block();
    slot.branch(&dense, direct, overflow);
    slot.enter(direct);
    let rows = read(&mut slot, &context, 48, PTR);
    let offset = slot.bin("shl", &index, &word(2));
    let cell = slot.byte_offset(&rows, &offset, U32);
    let row = slot.read(&cell);
    slot.ret(&row);
    slot.enter(overflow);
    let sparse = read(&mut slot, &context, 64, PTR);
    let lookup = read(&mut slot, &context, 72, PTR);
    let row = slot.indirect(&lookup, &Sig(U32, vec![PTR, WORD]), &[&sparse, &born]);
    slot.ret(&row);
    module.add(slot);
    for (name, store) in [("n6_region_load", false), ("n6_region_store", true)] {
        let mut fun = Fun::new(name, Sig(U32, vec![PTR, PTR]));
        let context = fun.arg(0);
        let data = fun.arg(1);
        let binding = read(&mut fun, &data, 0, WORD);
        field_access(&mut fun, &context, &data, &binding, store, INVALID_LOCATION);
        fun.ret(&int(32, 0));
        module.add(fun);
    }
    let mut fun = Fun::new("n6_region_read4", Sig(U32, vec![PTR, PTR]));
    let context = fun.arg(0);
    let data = fun.arg(1);
    for index in 0..4 {
        let slot = fun
            .byte_offset(&data, &word(index * 40), WORD)
            .address()
            .clone();
        field_access(
            &mut fun,
            &context,
            &slot,
            &word(index),
            false,
            index as i32 + 1,
        );
    }
    fun.ret(&int(32, 0));
    module.add(fun);
    let mut fun = Fun::new("n6_region_distance", Sig(U32, vec![PTR, PTR]));
    let context = fun.arg(0);
    let data = fun.arg(1);
    let mut coordinates = Vec::new();
    for index in 0..4 {
        let slot = fun.byte_offset(&data, &word(index * 40), WORD).address().clone();
        field_access(&mut fun, &context, &slot, &word(index), false, 1 + 2 * (index as i32 / 2));
        let value = read(&mut fun, &slot, 32, WORD);
        let value = fun.cast("trunc", &value, Ty::I(16));
        coordinates.push(fun.cast("sext", &value, U32));
    }
    let metered = read(&mut fun, &data, 160, WORD);
    let debit = |fun: &mut Fun, offset, status| {
        let ptr = read(fun, &context, offset, PTR);
        let cell = fun.offset(&ptr, &word(0));
        let balance = fun.read(&cell);
        let empty = fun.cmp("eq", &balance, &word(0));
        guard(fun, &empty, status);
        let remaining = fun.bin("sub", &balance, &word(1));
        fun.store(&cell, &remaining);
    };
    let charge = |fun: &mut Fun, status| {
        debit(fun, 32, status);
        let active = fun.cmp("ne", &metered, &word(0));
        let fuel = fun.block();
        let done = fun.block();
        fun.branch(&active, fuel, done);
        fun.enter(fuel);
        debit(fun, 40, status + 1);
        fun.jump(done);
        fun.enter(done);
    };
    charge(&mut fun, 4);
    let mut abs = |axis: usize, status| {
        let zero = int(32, 0);
        let delta = fun.bin("sub", &coordinates[axis], &coordinates[axis + 2]);
        charge(&mut fun, status);
        let neg = fun.bin("sub", &zero, &delta);
        let negative = fun.cmp("slt", &delta, &zero);
        fun.select(&negative, &neg, &delta)
    };
    let dx = abs(0, 6);
    let dy = abs(1, 8);
    let result = fun.bin("add", &dx, &dy);
    let result = fun.cast("zext", &result, WORD);
    let out = fun.byte_offset(&data, &word(168), WORD);
    fun.store(&out, &result);
    fun.ret(&int(32, 0));
    module.add(fun);
    module.finish()
}
