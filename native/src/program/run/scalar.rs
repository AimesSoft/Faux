//! 同步区域与增量机器码共用参数字和两本账。只有发射器确认无一般桥请求，
//! 且所有反向调用均能在本会话链接为标量区域时才允许直接转接。
use super::{
    BTreeMap, Entry, Fault, HostedEntry, Image, Library, Op, Program, Rc, Symbols, Ty, c_void, ptr,
    rt,
};
use crate::program::{TABLE_CALL, hosted, scalar};

pub(super) const FAULT: u32 = 44;

/// C 侧只读取第一个字段。描述符和机器码引用都由本会话持有。
#[repr(C)]
pub(super) struct Stub {
    data: hosted::Entry,
    bridge: Option<Bridge>,
}

impl Stub {
    pub(super) fn new(id: usize, bridge: Option<Bridge>) -> Rc<Self> {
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
            bridge,
        })
    }

    pub(super) fn slot(self: &Rc<Self>) -> (rt::RegionEntryV2, *const hosted::Entry) {
        let code: rt::RegionEntryV2 = if self.bridge.is_some() {
            enter
        } else {
            super::interpreted_entry
        };
        (code, Rc::as_ptr(self).cast())
    }
}

pub(super) struct Bridge {
    entry: Entry,
    machine: Rc<crate::jit::Machine>,
    targets: Vec<Option<(rt::RegionEntryV2, hosted::Entry)>>,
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
            targets[pc] = Some((callee.code, callee.data));
        }
        // SAFETY: 仅能指向同一编译批次中以 Entry ABI 发射且已物化的入口。
        let entry = unsafe { std::mem::transmute::<*mut c_void, Entry>(machine.address(&symbol)?) };
        Some(Self {
            entry,
            machine: machine.clone(),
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
        let (code, entry) = active.bridge.targets[pc as usize].as_ref().unwrap();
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
