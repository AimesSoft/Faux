//! 由 LLVM 发射器确认无宿主操作、参数和结果各占一个字的同步入口。
//! 入口直接消费已链接的区域字窗口，不需要位置目录和通用值转换。
use super::{Entry, Fault, Image, Library, Rc, Site, Symbols, c_void, ptr};
use crate::program::hosted::Operands;

pub(super) struct Leaf {
    entry: Entry,
    machine: Rc<crate::jit::Machine>,
}

unsafe extern "C" fn no_host(
    _: *mut c_void,
    _: u64,
    _: u64,
    _: u64,
    _: u64,
    _: *mut u64,
    _: *const u64,
) -> u32 {
    super::super::HOST_ERROR
}

impl Leaf {
    pub(super) fn link(library: &Library, image: &Image, name: &str) -> Option<Self> {
        let Symbols::Overlay(_, machines) = &library.0 else {
            return None;
        };
        let index = *image.symbols.get(name)?;
        let symbol = format!("region{index}");
        let machine = machines.get(&symbol)?;
        if !machine.leaves.contains(&index) {
            return None;
        }
        // SAFETY: 仅能指向同一编译批次中以 Entry ABI 发射且已物化的入口。
        let entry = unsafe { std::mem::transmute::<*mut c_void, Entry>(machine.address(&symbol)?) };
        Some(Self {
            entry,
            machine: machine.clone(),
        })
    }

    /// # Safety
    /// args 是当前调用点根据目标签名提供的字窗口。输入可读，输出一个字可写。
    pub(super) unsafe fn call(
        &self,
        args: &Operands,
        budget: &mut u64,
        fuel: &mut u64,
    ) -> Result<(), (Fault, Site)> {
        let mut meter = [*budget, *fuel];
        let mut site = 0;
        let mut value = 0;
        // 只传入非空的父激活标识，此类入口不创建位置，也不需要 LEAVE 回调。
        let status = unsafe {
            (self.entry)(
                ptr::null_mut(),
                meter.as_mut_ptr(),
                &mut site,
                no_host,
                &mut value,
                args.input,
                &0,
                args.install,
            )
        };
        [*budget, *fuel] = meter;
        let kind = match status {
            0 => {
                unsafe { args.output.write(value) };
                return Ok(());
            }
            1 => Fault::Overflow,
            2 => Fault::DivideZero,
            3 => Fault::Abandoned,
            4 => Fault::FuelExhausted,
            9 => Fault::Todo,
            _ => Fault::HostError,
        };
        Err((kind, self.machine.sites[site as usize].clone()))
    }
}
