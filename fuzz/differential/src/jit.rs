use super::*;
use faux_exec::{
    model::{Place, Root},
    reference::{FrameMeter, Session as Oracle},
};
use faux_native::program::{lower, run::Session as Native};
#[cfg(not(feature = "aot"))]
mod machine {
    use super::*;
    use faux_native::program::run::Bridge;
    use std::cell::RefCell;
    use std::ffi::{CStr, CString, c_char, c_void};
    use std::ptr;

    type Handle = *mut c_void;
    type Entry = unsafe extern "C" fn(
        Handle,
        *mut u64,
        *mut u64,
        Bridge,
        *mut u64,
        *const u64,
        *const u64,
        u64,
    ) -> u32;
    thread_local! { static ENTRIES: RefCell<BTreeMap<usize,Entry>> = RefCell::default(); }
    pub(super) unsafe extern "C" fn dispatch(
        index: usize,
        ctx: Handle,
        meter: *mut u64,
        site: *mut u64,
        bridge: Bridge,
        result: *mut u64,
        args: *const u64,
        activation: *const u64,
        metered: u64,
    ) -> u32 {
        let call = ENTRIES.with_borrow(|entries| entries[&index]);
        unsafe { call(ctx, meter, site, bridge, result, args, activation, metered) }
    }
    unsafe extern "C" {
        fn LLVMLinkInMCJIT();
        fn LLVMContextCreate() -> Handle;
        fn LLVMContextDispose(context: Handle);
        fn LLVMCreateMemoryBufferWithMemoryRangeCopy(
            text: *const c_char,
            size: usize,
            name: *const c_char,
        ) -> Handle;
        fn LLVMParseIRInContext(
            context: Handle,
            buffer: Handle,
            module: *mut Handle,
            error: *mut *mut c_char,
        ) -> i32;
        fn LLVMCreateJITCompilerForModule(
            engine: *mut Handle,
            module: Handle,
            opt: u32,
            error: *mut *mut c_char,
        ) -> i32;
        fn LLVMGetFunctionAddress(engine: Handle, name: *const c_char) -> u64;
        fn LLVMDisposeExecutionEngine(engine: Handle);
        #[cfg_attr(target_arch = "x86_64", link_name = "LLVMInitializeX86TargetInfo")]
        #[cfg_attr(target_arch = "aarch64", link_name = "LLVMInitializeAArch64TargetInfo")]
        fn init_info();
        #[cfg_attr(target_arch = "x86_64", link_name = "LLVMInitializeX86Target")]
        #[cfg_attr(target_arch = "aarch64", link_name = "LLVMInitializeAArch64Target")]
        fn init_target();
        #[cfg_attr(target_arch = "x86_64", link_name = "LLVMInitializeX86TargetMC")]
        #[cfg_attr(target_arch = "aarch64", link_name = "LLVMInitializeAArch64TargetMC")]
        fn init_mc();
        #[cfg_attr(target_arch = "x86_64", link_name = "LLVMInitializeX86AsmPrinter")]
        #[cfg_attr(target_arch = "aarch64", link_name = "LLVMInitializeAArch64AsmPrinter")]
        fn init_printer();
    }
    pub(super) struct Engine {
        context: Handle,
        engine: Handle,
    }
    impl Engine {
        pub(super) fn new(image: &faux_native::program::Image) -> Self {
            unsafe {
                let context = LLVMContextCreate();
                let buffer = LLVMCreateMemoryBufferWithMemoryRangeCopy(
                    image.ll.as_ptr().cast(),
                    image.ll.len(),
                    c"program".as_ptr(),
                );
                let mut error = ptr::null_mut();
                let mut module = ptr::null_mut();
                let mut engine = ptr::null_mut();
                assert_eq!(
                    LLVMParseIRInContext(context, buffer, &mut module, &mut error),
                    0,
                    "解析 LLVM 失败：{:?}",
                    CStr::from_ptr(error)
                );
                assert_eq!(
                    LLVMCreateJITCompilerForModule(&mut engine, module, 0, &mut error),
                    0,
                    "机器码生成失败：{:?}",
                    CStr::from_ptr(error)
                );
                ENTRIES.with_borrow_mut(|entries| {
                    entries.clear();
                    for index in image.symbols.values() {
                        let name = CString::new(format!("region{index}")).unwrap();
                        let address = LLVMGetFunctionAddress(engine, name.as_ptr());
                        assert_ne!(address, 0, "原生入口缺失");
                        entries.insert(
                            *index,
                            std::mem::transmute::<usize, Entry>(address as usize),
                        );
                    }
                });
                Self { context, engine }
            }
        }
    }
    impl Drop for Engine {
        fn drop(&mut self) {
            ENTRIES.with_borrow_mut(|entries| entries.clear());
            unsafe {
                LLVMDisposeExecutionEngine(self.engine);
                LLVMContextDispose(self.context);
            }
        }
    }

    pub(super) fn init() {
        unsafe {
            LLVMLinkInMCJIT();
            init_info();
            init_target();
            init_mc();
            init_printer();
        }
    }
}

fn check(dir: &Path, seed: u64) -> Result<u64, String> {
    let files = generate(seed);
    emit::write(&files, dir)?;
    let artifacts = files
        .iter()
        .map(|file| {
            core::decode(
                &fs::read_to_string(dir.join(Path::new(&file.path).with_extension("json")))
                    .unwrap(),
            )
        })
        .collect::<Result<_, _>>()?;
    let script: Script = serde_json::from_value(json!({"frames":3})).unwrap();
    let loaded = load_modules(artifacts, 1, &script)?;
    let program = &loaded.program;
    let mut systems = vec!["sample::step".to_owned()];
    if program.regions.contains_key("sample::recv") {
        systems.push("sample::recv".into());
    }
    let image = lower(program, &systems)?;
    assert!(!image.symbols.is_empty(), "没有原生入口");
    #[cfg(not(feature = "aot"))]
    let _engine = machine::Engine::new(&image);
    #[cfg(not(feature = "aot"))]
    let mut native = unsafe { Native::linked(program, &image, machine::dispatch)? };
    #[cfg(feature = "aot")]
    let library = {
        let ir = dir.join("program.ll");
        let shared = dir.join("program.so");
        fs::write(&ir, &image.ll).map_err(|error| format!("写入原生输入失败：{error}"))?;
        let status = Command::new("clang")
            .args(["-shared", "-fPIC", "-O2", "-Wno-override-module"])
            .arg(ir)
            .arg("-o")
            .arg(&shared)
            .status()
            .expect("无法启动 clang");
        assert!(status.success(), "clang 编译失败");
        unsafe { faux_native::program::run::Library::open(&shared)? }
    };
    #[cfg(feature = "aot")]
    let mut native = unsafe { Native::new(program, &image, &library)? };
    let mut oracle = Oracle::new(program)?;
    for _ in 0..3 {
        let actual = native.step(&systems, vec![], script.budget, script.fuel);
        let expected = oracle.step(
            &systems,
            vec![],
            FrameMeter {
                budget: script.budget,
                fuel: script.fuel,
            },
        )?;
        let tuple = |fault: faux_exec::reference::ExecutionFault| {
            (fault.kind, fault.frame, fault.segment, fault.site)
        };
        let actual = actual.err().map(tuple);
        let expected = expected.err().map(tuple);
        if actual != expected
            || native.frame() != oracle.frame
            || native.entities() != oracle.world.entity_snapshot()
            || native.events != oracle.events
            || native.task_count() != oracle.task_count()
            || native.output != oracle.output
            || native.overlay != oracle.overlay
            || native.log != oracle.log
        {
            return Err(format!("状态或故障不同：{actual:?} ≠ {expected:?}"));
        }
        for name in program.config.resources.keys() {
            let actual = native.resource(name);
            let expected = oracle
                .world
                .read(&Place {
                    root: Root::Resource(name.clone()),
                    path: vec![],
                })
                .unwrap();
            if !same(&actual, &expected) {
                return Err(format!("资源 {name} 不同：{actual} ≠ {expected}"));
            }
        }
        if expected.is_some() {
            break;
        }
    }
    Ok(native.interpreted_segments as u64)
}
pub fn batch(dir: &Path, start: u64, end: u64) {
    #[cfg(not(feature = "aot"))]
    machine::init();
    let mut counts = BTreeMap::new();
    let mut mixed = 0;
    for seed in start..end {
        let outcome = match check(dir, seed) {
            Ok(segments) => {
                mixed += u64::from(segments != 0);
                "一致".to_owned()
            }
            Err(error) => error,
        };
        let count = counts
            .entry(format!("{}:{outcome}", seed % 12))
            .or_insert(0u64);
        if *count == 0 && outcome != "一致" {
            println!("{}", json!({"seed":seed,"error":outcome}));
        }
        *count += 1;
    }
    println!(
        "{}",
        json!({"start":start,"end":end,"counts":counts,"mixed":mixed})
    );
}
