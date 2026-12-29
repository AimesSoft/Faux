//! 设备上按需加载 LLVM C API。每批变更独占一个 ORC 执行会话，只有最后一个
//! 引用释放后才解除映射。原始发布物、缓存目录和进程全局符号均不写入。
use crate::program::{Image, run::Library};
use faux_exec::ir::Site;
use std::{
    collections::BTreeMap,
    ffi::{CStr, CString, c_char, c_int, c_void},
    path::Path,
    ptr,
    rc::Rc,
};

type Handle = *mut c_void;
type Text = *const c_char;
type Message = *mut c_char;
type Error = Handle;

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

impl Api {
    fn open() -> Result<Self, String> {
        let arch = match std::env::consts::ARCH {
            "aarch64" => "AArch64",
            "x86" | "x86_64" => "X86",
            "arm" => "ARM",
            "riscv64" => "RISCV",
            other => return Err(format!("缺少 LLVM 目标 {other}")),
        };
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

pub(crate) struct Machine {
    api: Api,
    jit: Handle,
    pub(crate) sites: Rc<[Site]>,
    pub(crate) scalar_entries: std::collections::BTreeSet<usize>,
    addresses: BTreeMap<String, Handle>,
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = self
            .api
            .check(unsafe { (self.api.LLVMOrcDisposeLLJIT)(self.jit) });
    }
}

impl Machine {
    pub(crate) fn address(&self, symbol: &str) -> Option<Handle> {
        self.addresses.get(symbol).copied()
    }

    pub(crate) fn compile(image: Image) -> Result<Rc<Self>, String> {
        let api = Api::open()?;
        let mut jit = ptr::null_mut();
        api.check(unsafe { (api.LLVMOrcCreateLLJIT)(&mut jit, ptr::null_mut()) })?;
        let mut machine = Self {
            api,
            jit,
            sites: image.sites.into(),
            scalar_entries: image.scalar_entries,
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
            for index in image.symbols.values() {
                let symbol = format!("region{index}");
                let name = CString::new(symbol.as_bytes()).unwrap();
                let mut address = 0;
                a.check((a.LLVMOrcLLJITLookup)(jit, &mut address, name.as_ptr()))?;
                if address == 0 {
                    return Err(format!("JIT 入口地址为空：{symbol}"));
                }
                machine.addresses.insert(symbol, address as Handle);
            }
        }
        Ok(Rc::new(machine))
    }
}
