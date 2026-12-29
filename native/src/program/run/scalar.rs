//! 同步区域与增量机器码共用参数字和两本账。只有发射器确认无一般桥请求，
//! 且所有反向调用均能在本会话链接为标量区域时才允许直接转接。
use super::{
    BTreeMap, Entry, Fault, HostedEntry, Image, Library, Op, Program, Rc, Symbols, Ty, c_void, ptr,
    rt,
};
use crate::program::{TABLE_CALL, hosted, scalar};
use faux_vm::count::{self, Bridge as Profile, Direction};

pub(super) const FAULT: u32 = 44;

/// C 侧只读取第一个字段。描述符和机器码引用都由本会话持有。
#[repr(C)]
pub(super) struct Stub {
    data: hosted::Entry,
    edge: unsafe extern "C" fn(*const Stub) -> u32,
    failure: extern "C" fn(*const rt::RegionContextV2, *const Stub, u64, u32) -> u32,
    bridge: Option<Bridge>,
    pub(super) profile: Profile,
}

impl Stub {
    pub(super) fn new(id: usize, bridge: Option<Bridge>, profile: Profile) -> Rc<Self> {
        Rc::new(Self {
            data: hosted::Entry {
                id,
                fields: ptr::null(),
                sums: ptr::null(),
                components: ptr::null(),
                arrays: ptr::null(),
                tables: ptr::null(),
                spans: ptr::null(),
                slots: ptr::null(),
                guards: ptr::null(),
                buffer_count: 0,
                input_item: 0,
                queries: 0,
                literal_count: 0,
            },
            edge: record_edge,
            failure: report_failure,
            bridge,
            profile,
        })
    }

    pub(super) fn slot(self: &Rc<Self>) -> (rt::RegionEntryV2, *const hosted::Entry) {
        let code = if count::ENABLED && self.bridge.is_some() { profiled } else { self.target() };
        (code, Rc::as_ptr(self).cast())
    }

    fn target(&self) -> rt::RegionEntryV2 {
        if let Some(bridge) = &self.bridge {
            bridge.leaf.unwrap_or(enter)
        } else {
            super::interpreted_entry
        }
    }
}

extern "C" fn profiled(context: *const rt::RegionContextV2, data: *mut c_void) -> u32 {
    // SAFETY: 仅计数版 Stub::slot 使用此入口，会话在调用期间持有描述符。
    let stub = unsafe { &*(*data.cast::<hosted::Call>()).entry.cast::<Stub>() };
    let _span = stub.profile.enter();
    (stub.target())(context, data)
}

pub(super) struct Bridge {
    entry: Entry,
    leaf: Option<rt::RegionEntryV2>,
    machine: std::sync::Arc<crate::jit::Machine>,
    jit: faux_vm::count::JitEntry,
    targets: Vec<Option<(rt::RegionEntryV2, hosted::Entry, Profile)>>,
}

impl Bridge {
    pub(super) fn link(
        library: &Library,
        image: &Image,
        program: &Program,
        name: &str,
        indices: &BTreeMap<String, usize>,
        entries: &[HostedEntry],
    ) -> Option<Self> {
        let Symbols::Overlay(_, machines) = &library.0 else {
            return None;
        };
        let index = *image.symbols.get(name)?;
        let symbol = format!("region{index}");
        let machine = machines.get(&symbol)?;
        if !machine.scalar_entries.contains(&index) {
            return None;
        }
        let mut targets = vec![];
        for (pc, step) in program.regions[name].steps.iter().enumerate() {
            let target = match &step.op {
                Op::Call(_, name, _) => name,
                Op::Next(..) => return None,
                _ => continue,
            };
            let region = &program.regions[target];
            let sig = &region.header.signature;
            let callee = &entries[*indices.get(target)?];
            // 只复用独立标量叶。缓冲、查询、事件、位置和继续调用均走普通会话桥。
            if !sig
                .params
                .iter()
                .all(|(_, ty)| matches!(ty, Ty::Value(t) if scalar(&program.config.layouts[t])))
                || !scalar(&program.config.layouts[&sig.result])
                || callee.lowering.param_words != sig.params.len()
                || callee.lowering.result_words != 1
                || callee.lowering.root
                || callee.data.queries != 0
                || callee.data.buffer_count != 0
                || callee.lowering.inputs.is_some()
                || !region.steps.iter().all(|s| {
                    matches!(
                        s.op,
                        Op::Int(..)
                            | Op::Const(..)
                            | Op::Numeric(..)
                            | Op::Add(..)
                            | Op::Add64(..)
                            | Op::Arithmetic32(..)
                            | Op::Convert(..)
                            | Op::Mark
                            | Op::Charge(..)
                            | Op::Equal(..)
                            | Op::Less(..)
                            | Op::Copy(..)
                            | Op::Local(..)
                            | Op::ReadOnlyLocal(..)
                            | Op::Read(..)
                            | Op::TakeLocal(..)
                            | Op::Write(..)
                            | Op::Return(..)
                            | Op::Jump(..)
                            | Op::Back(..)
                            | Op::Branch(..)
                    )
                })
            {
                return None;
            }
            targets.resize_with(pc + 1, || None);
            // 复制只读描述符，不持有尚在填表的 entries 的别名。
            let site = &program.regions[name].steps[pc].site;
            let profile = Profile::link_call(name, site, target, Direction::JitToAot,
                Some((callee.lowering.param_words, callee.lowering.result_words)));
            targets[pc] = Some((callee.code, callee.data, profile));
        }
        // SAFETY: 仅能指向同一编译批次中以 Entry ABI 发射且已物化的入口。
        let entry = unsafe { std::mem::transmute::<*mut c_void, Entry>(machine.address(&symbol)?) };
        // leaf 与普通入口由同一批次物化，只有无下游调用的标量叶提供 RegionEntryV2。
        let leaf = machine
            .address(&format!("leaf{index}"))
            .map(|p| unsafe { std::mem::transmute::<*mut c_void, rt::RegionEntryV2>(p) });
        Some(Self {
            entry,
            leaf,
            machine: machine.clone(),
            jit: faux_vm::count::JitEntry::link(name, true),
            targets,
        })
    }
}

struct Active<'a> {
    context: *const rt::RegionContextV2,
    caller: &'a hosted::Call,
    bridge: &'a Bridge,
    nested_status: u32,
}

unsafe extern "C" fn reverse(
    opaque: *mut c_void,
    _: u64,
    op: u64,
    pc: u64,
    metered: u64,
    result: *mut u64,
    extra: *const u64,
) -> u32 {
    if op as i64 != TABLE_CALL as i64 {
        return super::super::HOST_ERROR;
    }
    // SAFETY: 发射器为 TABLE_CALL 放入当前两本账和与选定目标签名相符的参数。
    // 这里不跨反向调用持有运行时世界或其两本账的借用。
    unsafe {
        let active = &mut *opaque.cast::<Active<'_>>();
        let (code, entry, profile) = active.bridge.targets[pc as usize].as_ref().unwrap();
        let [meter, _, params, _] = extra.cast::<[usize; 4]>().read();
        let meter = meter as *mut [u64; 2];
        rt::RegionContextV2::set_meter(active.context, meter.read());
        let mut nested = hosted::Call {
            entry,
            params: params as *const u64,
            result,
            metered: metered as u32,
            depth: active.caller.depth + 1,
            ..*active.caller
        };
        let _span = profile.enter();
        faux_vm::count::machine_edge(false);
        active.nested_status = code(active.context, ptr::from_mut(&mut nested).cast());
        meter.write(rt::RegionContextV2::meter(active.context));
        active.nested_status
    }
}

extern "C" fn enter(context: *const rt::RegionContextV2, data: *mut c_void) -> u32 {
    // SAFETY: 仅 Stub::slot 在持有 Bridge 时安装本入口。传入窗口均在本次同步调用内有效。
    unsafe {
        let caller = &*data.cast::<hosted::Call>();
        let bridge = (*caller.entry.cast::<Stub>()).bridge.as_ref().unwrap();
        let mut active = Active {
            context,
            caller,
            bridge,
            nested_status: 0,
        };
        let mut meter = rt::RegionContextV2::meter(context);
        let mut site = 0;
        // 非空父激活使生成代码无需 LEAVE。此类入口不会创建可逃逸位置。
        faux_vm::count::machine_edge(true);
        bridge.jit.visit(false);
        let status = (bridge.entry)(
            ptr::from_mut(&mut active).cast(),
            meter.as_mut_ptr(),
            &mut site,
            reverse,
            caller.result,
            caller.params,
            &0,
            caller.metered.into(),
        );
        rt::RegionContextV2::set_meter(context, meter);
        if status == 0 || active.nested_status != 0 {
            return status;
        }
        report_failure(context, caller.entry.cast(), site, status)
    }
}

extern "C" fn report_failure(
    context: *const rt::RegionContextV2,
    stub: *const Stub,
    site: u64,
    status: u32,
) -> u32 {
    // SAFETY: 当前会话持有 Stub 和与该故障位点表同批物化的机器码。
    unsafe {
        let bridge = (*stub).bridge.as_ref().unwrap();
        let kind = match status {
            1 => Fault::Overflow,
            2 => Fault::DivideZero,
            3 => Fault::Abandoned,
            4 => Fault::FuelExhausted,
            5 => Fault::InvalidLocation,
            6 => Fault::AlreadyInstalled,
            7 => Fault::OverlappingInout,
            9 => Fault::Todo,
            super::super::STACK_INDEX_BOUNDS => Fault::OutOfBounds,
            super::super::MISSING_KEY => Fault::MissingKey,
            _ => Fault::HostError,
        };
        let mut fault = Some((kind, bridge.machine.sites[site as usize].clone()));
        rt::region_v2_host(context, FAULT, ptr::from_mut(&mut fault).cast())
    }
}

/// 标量叶没有下一跳或宿主指令。为其发射直接符合 RegionEntryV2 的调用窗口，
/// 与原入口在同一 ORC 模块优化。普通入口仍然供根工作和通用调用使用。
pub(in crate::program) fn leaf_adapter(index: usize) -> crate::ir::Fun {
    use crate::{
        ir::{self, Fun, Sig, Val, int},
        program::{PTR, STATUS, WORD, abi, word},
    };
    use std::mem::offset_of;
    fn load(fun: &mut Fun, base: &Val, offset: usize, ty: ir::Ty) -> Val {
        let address = fun.byte_offset(base, &word(offset), ty);
        fun.read(&address)
    }

    let mut fun = Fun::new(&format!("leaf{index}"), Sig(STATUS, vec![PTR, PTR]));
    let ctx = fun.arg(0);
    let call = fun.arg(1);
    let stub = load(&mut fun, &call, offset_of!(hosted::Call, entry), PTR);
    if faux_vm::count::ENABLED {
        let edge = load(&mut fun, &stub, offset_of!(Stub, edge), PTR);
        fun.indirect(&edge, &Sig(STATUS, vec![PTR]), &[&stub]);
    }
    let args = load(&mut fun, &call, offset_of!(hosted::Call, params), PTR);
    let out = load(&mut fun, &call, offset_of!(hosted::Call, result), PTR);
    let metered = load(&mut fun, &call, offset_of!(hosted::Call, metered), STATUS);
    let metered = fun.cast("zext", &metered, WORD);
    let meter = fun.words(2);
    let site = fun.words(1);
    let mut counters = vec![];
    for (i, offset) in rt::RegionContextV2::METER_OFFSETS.into_iter().enumerate() {
        let ptr = load(&mut fun, &ctx, offset, PTR);
        let active = fun.offset(&ptr, &word(0));
        let local = fun.offset(&meter, &word(i));
        let value = fun.read(&active);
        fun.store(&local, &value);
        counters.push((active, local));
    }
    // 传非空父激活跳过 LEAVE。只有无需宿主桥和 TABLE_CALL 的叶能进入此入口。
    let null = ir::null();
    let status = fun.call(
        &format!("region{index}"),
        &abi(),
        &[&null, &meter, &site, &null, &out, &args, &site, &metered],
    );
    for (active, local) in counters {
        let value = fun.read(&local);
        fun.store(&active, &value);
    }
    let success = fun.block();
    let failure = fun.block();
    let ok = fun.cmp("eq", &status, &int(32, 0));
    fun.branch(&ok, success, failure);
    fun.enter(success);
    fun.ret(&status);
    fun.enter(failure);
    let report = load(&mut fun, &stub, offset_of!(Stub, failure), PTR);
    let site = load(&mut fun, &site, 0, WORD);
    let result = fun.indirect(
        &report,
        &Sig(STATUS, vec![PTR, PTR, WORD, STATUS]),
        &[&ctx, &stub, &site, &status],
    );
    fun.ret(&result);
    fun
}

unsafe extern "C" fn record_edge(stub: *const Stub) -> u32 {
    // SAFETY: 只有同批次的标量叶入口调用，当前会话持有描述符与所选机器码。
    unsafe { (*stub).bridge.as_ref().unwrap().jit.visit(false) };
    faux_vm::count::machine_edge(true);
    0
}
