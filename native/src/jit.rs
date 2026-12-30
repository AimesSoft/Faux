//! 设备上按需加载 LLVM C API。每批变更独占一个 ORC 执行会话，只有最后一个
//! 引用释放后才解除映射。原始发布物、缓存目录和进程全局符号均不写入。
use crate::program::Image;
#[cfg(not(faux_static_runtime))]
use crate::program::run::Library;
use faux_exec::{
    abi::{Names, Version},
    ir::Site,
};
use std::{collections::BTreeMap, ffi::c_void, sync::{Arc, Mutex}};
#[cfg(not(faux_static_runtime))]
use std::{
    ffi::{CStr, CString, c_char, c_int},
    path::Path,
    ptr,
};

type Handle = *mut c_void;
#[cfg(not(faux_static_runtime))]
type Text = *const c_char;
#[cfg(not(faux_static_runtime))]
type Message = *mut c_char;
#[cfg(not(faux_static_runtime))]
type Error = Handle;

#[cfg(not(faux_static_runtime))]
macro_rules! llvm {
    ($($name:ident ($($ty:ty),*) $(-> $result:ty)?;)+) => {
        #[allow(non_snake_case)]
        struct Api {
            $($name: unsafe extern "C" fn($($ty),*) $(-> $result)?,)+
            _library: Library,
        }
        impl Api {
            fn link(library: Library) -> Result<Self, String> {
                // 符号类型来自 llvm-c/{Core,Orc,LLJIT,IRReader,Transforms/PassBuilder}.h。
                unsafe {
                    Ok(Self {
                        $($name: std::mem::transmute::<Handle, unsafe extern "C" fn($($ty),*) $(-> $result)?>(
                            library.symbol(stringify!($name))?
                        ),)+
                        _library: library,
                    })
                }
            }
        }
    };
}

#[cfg(not(faux_static_runtime))]
llvm! {
    LLVMOrcCreateLLJIT(*mut Handle, Handle) -> Error;
    LLVMOrcDisposeLLJIT(Handle) -> Error;
    LLVMOrcLLJITGetMainJITDylib(Handle) -> Handle;
    LLVMOrcLLJITGetDataLayoutStr(Handle) -> Text;
    LLVMOrcLLJITGetTripleString(Handle) -> Text;
    LLVMOrcLLJITGetGlobalPrefix(Handle) -> c_char;
    LLVMOrcCreateDynamicLibrarySearchGeneratorForProcess(*mut Handle, c_char, Handle, Handle) -> Error;
    LLVMOrcJITDylibAddGenerator(Handle, Handle);
    LLVMOrcCreateNewThreadSafeContext() -> Handle;
    LLVMContextCreate() -> Handle;
    LLVMOrcDisposeThreadSafeContext(Handle);
    LLVMCreateMemoryBufferWithMemoryRangeCopy(Text, usize, Text) -> Handle;
    LLVMParseIRInContext(Handle, Handle, *mut Handle, *mut Message) -> c_int;
    LLVMDisposeMessage(Message);
    LLVMSetDataLayout(Handle, Text);
    LLVMSetTarget(Handle, Text);
    LLVMCreatePassBuilderOptions() -> Handle;
    LLVMRunPasses(Handle, Text, Handle, Handle) -> Error;
    LLVMDisposePassBuilderOptions(Handle);
    LLVMDisposeModule(Handle);
    LLVMOrcCreateNewThreadSafeModule(Handle, Handle) -> Handle;
    LLVMOrcLLJITAddLLVMIRModule(Handle, Handle, Handle) -> Error;
    LLVMOrcLLJITLookup(Handle, *mut u64, Text) -> Error;
    LLVMGetErrorMessage(Error) -> Message;
    LLVMDisposeErrorMessage(Message);
}

/// 默认交付策略和显式 JIT 初始化共用已接入的 LLVM 目标。
pub(crate) fn llvm_target() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "aarch64" => Some("AArch64"),
        "x86" | "x86_64" => Some("X86"),
        "arm" => Some("ARM"),
        "riscv64" => Some("RISCV"),
        _ => None,
    }
}

#[cfg(not(faux_static_runtime))]
impl Api {
    fn open() -> Result<Self, String> {
        // LLVM 的目标注册表是进程全局的。不同候选可并行优化，注册阶段串行。
        static REGISTER: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _register = REGISTER.lock().map_err(|_| "LLVM 初始化失败")?;
        let arch = llvm_target()
            .ok_or_else(|| format!("缺少 LLVM 目标 {}", std::env::consts::ARCH))?;
        let names = if let Some(path) = std::env::var_os("FAUX_LLVM") {
            vec![path]
        } else {
            let library = |stem: &str| {
                std::ffi::OsString::from(format!(
                    "{}{stem}.{}",
                    std::env::consts::DLL_PREFIX,
                    std::env::consts::DLL_EXTENSION
                ))
            };
            std::iter::once(library("LLVM"))
                .chain((16..=23).rev().map(|n| library(&format!("LLVM-{n}"))))
                .collect()
        };
        let mut failure = String::new();
        for name in names {
            let load = || -> Result<Self, String> {
                let api = Self::link(unsafe { Library::open(Path::new(&name)) }?)?;
                for part in [
                    "TargetInfo",
                    "Target",
                    "TargetMC",
                    "AsmPrinter",
                    "AsmParser",
                ] {
                    let init = api
                        ._library
                        .symbol(&format!("LLVMInitialize{arch}{part}"))?;
                    unsafe { std::mem::transmute::<Handle, unsafe extern "C" fn()>(init)() };
                }
                Ok(api)
            };
            match load() {
                Ok(api) => return Ok(api),
                Err(e) => failure.push_str(&format!("{name:?} {e} ")),
            }
        }
        Err(format!("无法装载 LLVM ORC：{failure}"))
    }

    fn check(&self, error: Error) -> Result<(), String> {
        if error.is_null() {
            return Ok(());
        }
        unsafe {
            let message = (self.LLVMGetErrorMessage)(error);
            let text = CStr::from_ptr(message).to_string_lossy().into_owned();
            (self.LLVMDisposeErrorMessage)(message);
            Err(format!("LLVM ORC：{text}"))
        }
    }
}

/// 同一个函数在不同批次可能具有不同调用窗口，链接时必须以实际入选的实现为准。
#[derive(Clone)]
pub(crate) struct Generated {
    pub index: usize,
    pub version: Version,
    pub heap_calls: bool,
}

pub(crate) struct Machine {
    // 批次可由别的计划继续使用。记录最初生成代码的版本号，不持有旧版定义图。
    pub(crate) version: String,
    pub(crate) entries: Names<Generated>,
    // LLJIT 一经物化只用于最后一次释放。Mutex 封存只能整体移交的对象，
    // 各会话直接读取不可变地址表，不并发访问 LLVM 句柄。
    _owner: Mutex<Batch>,
    addresses: BTreeMap<String, usize>,
    pub(crate) sites: Arc<[Site]>,
    pub(crate) scalar_entries: std::collections::BTreeSet<usize>,
}

/// 物化后尚未交给任何执行会话，所有 LLVM 对象均为独占。
pub(crate) struct Batch {
    #[cfg(not(faux_static_runtime))]
    api: Api,
    #[cfg(not(faux_static_runtime))]
    jit: Handle,
    #[cfg(faux_static_runtime)]
    _disabled: std::convert::Infallible,
    sites: Vec<Site>,
    scalar_entries: std::collections::BTreeSet<usize>,
    addresses: BTreeMap<String, usize>,
}

// SAFETY: Batch 只在下面的编译器内构造。Api 只持有本批次打开的动态库句柄和
// C 函数地址。独立的 LLJIT 已完全物化，里面没有指向宿主线程的回调或上下文。
// 可以跨线程整体移交、销毁，激活后各会话持有 Arc<Machine> 保证调用期间地址有效。
unsafe impl Send for Batch {}

impl Batch {
    pub(crate) fn activate(
        mut self,
        version: String,
        entries: Names<Generated>,
    ) -> Arc<Machine> {
        Arc::new(Machine {
            version,
            entries,
            sites: std::mem::take(&mut self.sites).into(),
            scalar_entries: std::mem::take(&mut self.scalar_entries),
            addresses: std::mem::take(&mut self.addresses),
            _owner: Mutex::new(self),
        })
    }
}

#[cfg(not(faux_static_runtime))]
impl Drop for Batch {
    fn drop(&mut self) {
        let _ = self
            .api
            .check(unsafe { (self.api.LLVMOrcDisposeLLJIT)(self.jit) });
    }
}

impl Machine {
    pub(crate) fn address(&self, symbol: &str) -> Option<Handle> {
        self.addresses.get(symbol).map(|&addr| addr as Handle)
    }

    #[cfg(faux_static_runtime)]
    pub(crate) fn compile(_: Image) -> Result<Batch, String> {
        Err("此目标不支持 JIT".into())
    }

    #[cfg(not(faux_static_runtime))]
    pub(crate) fn compile(image: Image) -> Result<Batch, String> {
        let api = Api::open()?;
        let mut jit = ptr::null_mut();
        api.check(unsafe { (api.LLVMOrcCreateLLJIT)(&mut jit, ptr::null_mut()) })?;
        let leaf_symbols = image
            .scalar_entries
            .iter()
            .filter(|(_, leaf)| **leaf)
            .map(|(index, _)| format!("leaf{index}"));
        let symbols = image
            .symbols
            .values()
            .map(|index| format!("region{index}"))
            .chain(leaf_symbols)
            .collect::<Vec<_>>();
        let mut machine = Batch {
            api,
            jit,
            sites: image.sites,
            scalar_entries: image.scalar_entries.into_keys().collect(),
            addresses: BTreeMap::new(),
        };
        let a = &machine.api;
        // ORC 接管模块，ParseIRInContext 接管缓冲区。出错时先释放仍归本方的资源。
        unsafe {
            let dylib = (a.LLVMOrcLLJITGetMainJITDylib)(jit);
            let mut generator = ptr::null_mut();
            a.check((a.LLVMOrcCreateDynamicLibrarySearchGeneratorForProcess)(
                &mut generator,
                (a.LLVMOrcLLJITGetGlobalPrefix)(jit),
                ptr::null_mut(),
                ptr::null_mut(),
            ))?;
            (a.LLVMOrcJITDylibAddGenerator)(dylib, generator);
            // 旧版 LLVM 从包装器取上下文，新版接管创建好的上下文。
            let (tsc, context) = if let Ok(address) = a
                ._library
                .symbol("LLVMOrcCreateNewThreadSafeContextFromLLVMContext")
            {
                let wrap =
                    std::mem::transmute::<Handle, unsafe extern "C" fn(Handle) -> Handle>(address);
                let context = (a.LLVMContextCreate)();
                (wrap(context), context)
            } else {
                let address = a._library.symbol("LLVMOrcThreadSafeContextGetContext")?;
                let get =
                    std::mem::transmute::<Handle, unsafe extern "C" fn(Handle) -> Handle>(address);
                let tsc = (a.LLVMOrcCreateNewThreadSafeContext)();
                (tsc, get(tsc))
            };
            let buffer = (a.LLVMCreateMemoryBufferWithMemoryRangeCopy)(
                image.ll.as_ptr().cast(),
                image.ll.len(),
                c"faux".as_ptr(),
            );
            let mut module = ptr::null_mut();
            let mut error = ptr::null_mut();
            if (a.LLVMParseIRInContext)(context, buffer, &mut module, &mut error) != 0 {
                let text = CStr::from_ptr(error).to_string_lossy().into_owned();
                (a.LLVMDisposeMessage)(error);
                (a.LLVMOrcDisposeThreadSafeContext)(tsc);
                return Err(format!("LLVM IR：{text}"));
            }
            (a.LLVMSetDataLayout)(module, (a.LLVMOrcLLJITGetDataLayoutStr)(jit));
            (a.LLVMSetTarget)(module, (a.LLVMOrcLLJITGetTripleString)(jit));
            let options = (a.LLVMCreatePassBuilderOptions)();
            let status = (a.LLVMRunPasses)(
                module,
                c"verify,default<O3>,verify".as_ptr(),
                ptr::null_mut(),
                options,
            );
            (a.LLVMDisposePassBuilderOptions)(options);
            if let Err(e) = a.check(status) {
                (a.LLVMDisposeModule)(module);
                (a.LLVMOrcDisposeThreadSafeContext)(tsc);
                return Err(e);
            }
            let wrapped = (a.LLVMOrcCreateNewThreadSafeModule)(module, tsc);
            (a.LLVMOrcDisposeThreadSafeContext)(tsc);
            a.check((a.LLVMOrcLLJITAddLLVMIRModule)(jit, dylib, wrapped))?;
            // 准备阶段强制物化，首个用户调用不会再触发编译。
            for symbol in symbols {
                let name = CString::new(symbol.as_bytes()).unwrap();
                let mut address = 0;
                a.check((a.LLVMOrcLLJITLookup)(jit, &mut address, name.as_ptr()))?;
                if address == 0 {
                    return Err(format!("JIT 入口地址为空：{symbol}"));
                }
                machine.addresses.insert(symbol, address as usize);
            }
        }
        Ok(machine)
    }
}
