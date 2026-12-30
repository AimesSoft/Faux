//! 跨平台 AOT 动态库编译与共享世界原生混合会话封装。
//!
//! 面向宿主（例如 `shell/wgpu`），将 `clang -O3` 编译（带内容哈希缓存、Windows `/EXPORT:`
//! 与 LLVM 默认安装路径探测）及共享世界 `MixedTable` / `MixedScheduler` 封装为几行即可接入的高层句柄。

use crate::bundle::{BundleMode, SourceImage};
pub use crate::bundle::{
    BUNDLE_ABI_VERSION, BUNDLE_FORMAT_VERSION, BUNDLE_MANIFEST_FILE, BundleMeta,
};
use crate::program::{
    Image, lower_fixed_hosted, lower_shared_hosted, native_regions,
    publication::{Audit, audit_session_tables_with_regions, verify_full_aot, lower_session_tables},
    run::{Library, MixedScheduler, MixedTable},
};
use faux_exec::{
    abi::{Binding, Domain, EntryKey, EntryKind, Meter, Names, SessionPlan},
    ir::{Op, Program},
    reference::{Event, FrameMeter},
};
use faux_pipeline::Loaded;
use faux_vm::{
    ExternHandler, Failure, HostRequest, MixedEffect, MixedEntry, MixedSnapshot,
    save::{LoadReport, SaveData, SaveMeta},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
    rc::Rc,
};

/// 已编译（或命中缓存）并装载的跨平台 AOT 动态库。
pub struct AotArtifact {
    pub library: Rc<Library>,
    pub path: PathBuf,
    pub cache_hit: bool,
}

/// 查找可用的 `clang` 编译器路径：
/// 1. 优先环境变量 `FAUX_CLANG`；
/// 2. 其次系统 `PATH` 中的 `clang`；
/// 3. Windows 下自动探测 `C:\Program Files\LLVM\bin\clang.exe` 兜底。
pub fn find_clang() -> Result<PathBuf, String> {
    if cfg!(faux_static_runtime) {
        return Err("此目标仅支持构建时静态链接的原生镜像".into());
    }
    if let Some(custom) = std::env::var_os("FAUX_CLANG")
        && !custom.is_empty()
    {
        return Ok(PathBuf::from(custom));
    }
    let probe = |candidate: &Path| {
        Command::new(candidate)
            .arg("--version")
            .output()
            .is_ok_and(|out| out.status.success())
    };
    let default = PathBuf::from("clang");
    if probe(&default) {
        return Ok(default);
    }
    #[cfg(windows)]
    {
        let fallback = PathBuf::from(r"C:\Program Files\LLVM\bin\clang.exe");
        if fallback.exists() && probe(&fallback) {
            return Ok(fallback);
        }
        return Err(
            "未找到可用的 clang（已检查 PATH 与 C:\\Program Files\\LLVM\\bin\\clang.exe）".into(),
        );
    }
    #[cfg(not(windows))]
    {
        Err("未找到可用的 clang（请确认 PATH 中存在 clang 或设置 FAUX_CLANG）".into())
    }
}

/// 同时编译各个源文件，返回目标文件。任何一份失败都等其余的结束再报错。
fn compile_units(clang: &Path, dir: &Path, units: &[String]) -> Result<Vec<PathBuf>, String> {
    let started = units.iter().map(|unit| {
        let object = dir.join(unit).with_extension("o");
        let mut command = Command::new(clang);
        command.args(["-O3", "-Wno-override-module", "-c"]);
        if !cfg!(windows) { command.arg("-fPIC"); }
        command.arg(dir.join(unit)).arg("-o").arg(&object)
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());
        (object, command.spawn())
    }).collect::<Vec<_>>();
    let mut objects = vec![];
    let mut failure = None;
    for (object, child) in started {
        match child.and_then(|child| child.wait_with_output()) {
            Ok(output) if output.status.success() => objects.push(object),
            Ok(output) => { failure.get_or_insert(format!("clang 编译原生程序失败：{}", String::from_utf8_lossy(&output.stderr))); }
            Err(err) => { failure.get_or_insert(format!("无法启动 clang ({}): {err}", clang.display())); }
        }
    }
    failure.map_or(Ok(objects), Err)
}

/// 将原生镜像编译为跨平台动态库（`.dylib` / `.so` / `.dll`）并加载；按内容哈希复用 `cache_dir` 缓存。
pub fn compile_image(
    image: &Image,
    cache_dir: &Path,
    exports: &[usize],
    shared_region_symbols: bool,
) -> Result<AotArtifact, String> {
    if cfg!(faux_static_runtime) {
        return Err("此目标不在设备上编译或缓存原生镜像".into());
    }
    fs::create_dir_all(cache_dir).map_err(|err| format!("无法创建 AOT 缓存目录：{err}"))?;
    let mut sorted_exports: Vec<usize> = exports.to_vec();
    sorted_exports.sort_unstable();
    sorted_exports.dedup();
    let shared_symbols = shared_region_symbols || image.has_region_fields();
    let sealed = image.sealed_region_source();
    let hosted = image.hosted_source();

    let mut hash_input = Vec::new();
    hash_input.extend_from_slice(b"faux.aot.v1\0");
    hash_input.extend_from_slice(std::env::consts::OS.as_bytes());
    hash_input.push(0);
    hash_input.extend_from_slice(std::env::consts::ARCH.as_bytes());
    hash_input.push(0);
    hash_input.push(u8::from(shared_symbols));
    for idx in &sorted_exports {
        hash_input.extend_from_slice(&(*idx as u64).to_le_bytes());
    }
    hash_input.push(0);
    hash_input.extend_from_slice(image.ll.as_bytes());
    hash_input.push(0);
    if let Some((header, source)) = sealed {
        hash_input.extend_from_slice(header.as_bytes());
        hash_input.extend_from_slice(source.as_bytes());
    }
    hash_input.push(0);
    if let Some((header, source)) = &hosted {
        hash_input.extend_from_slice(header.as_bytes());
        hash_input.extend_from_slice(source.as_bytes());
    }
    let key = faux_pipeline::resume::digest(&hash_input);
    let short_key = &key[..key.len().min(24)];
    let dylib_path = cache_dir.join(format!("faux_aot_{short_key}.{}", std::env::consts::DLL_EXTENSION));

    let cached = || -> Result<AotArtifact, String> {
        let canonical = dylib_path
            .canonicalize()
            .map_err(|err| format!("无法解析缓存动态库路径：{err}"))?;
        let library = unsafe { Library::open(&canonical) }?;
        Ok(AotArtifact {
            library: Rc::new(library),
            path: canonical,
            cache_hit: true,
        })
    };
    if dylib_path.exists() {
        return cached();
    }

    // 同一进程的多个实例和不同进程都可能同时首次请求同一份代码。
    // 每个内容键只允许一个构建者，命中已发布文件的读者不需要缓存写权限。
    let writer = fs::File::options().read(true).write(true).create(true).truncate(false)
        .open(cache_dir.join(format!(".faux_aot_{short_key}.lock")))
        .map_err(|err| format!("无法打开 AOT 缓存锁：{err}"))?;
    writer.lock().map_err(|err| format!("无法锁定 AOT 缓存项：{err}"))?;
    if dylib_path.exists() {
        return cached();
    }

    let clang_bin = find_clang()?;
    let pid = std::process::id();
    let build_dir = cache_dir.join(format!(".build_{short_key}_{pid}"));
    let _ = fs::remove_dir_all(&build_dir);
    fs::create_dir_all(&build_dir).map_err(|err| format!("无法创建 AOT 临时目录：{err}"))?;

    let result = (|| -> Result<PathBuf, String> {
        let write = |name: &str, text: &str| {
            fs::write(build_dir.join(name), text).map_err(|err| format!("无法写入 {name}：{err}"))
        };
        write("program.ll", &image.ll)?;
        let mut units = vec!["program.ll".to_owned()];
        if let Some((header, source)) = sealed {
            write("n3.h", header)?;
            write("paired_region.c", source)?;
            units.push("paired_region.c".into());
        }
        if let Some((header, _)) = &hosted {
            write("n3.h", header)?;
            // 区域代码占编译时间的大头，分成几份同时编。
            let parts = std::thread::available_parallelism().map_or(1, |cores| cores.get().saturating_sub(1)).max(1);
            for (index, source) in image.hosted_units(parts).iter().enumerate() {
                let name = format!("hosted{index}.c");
                write(&name, source)?;
                units.push(name);
            }
        }
        let tmp_dylib = build_dir.join(format!("program.{}", std::env::consts::DLL_EXTENSION));
        let objects = compile_units(&clang_bin, &build_dir, &units)?;

        let mut clang = Command::new(&clang_bin);
        clang.args(["-O3", "-Wno-override-module"]);
        if sealed.is_some() && cfg!(windows) {
            clang.args(["-Xlinker", "/EXPORT:n6_paired_read_v2"]);
        }
        if cfg!(target_vendor = "apple") {
            clang.arg("-dynamiclib");
        } else {
            clang.arg("-shared");
        }
        if cfg!(windows) {
            // Windows MSVC CRT 不提供 128 位整数除法/取余运行时符号（__divti3 / __modti3 等），
            // 定点数除法与 i128 算术需链接 LLVM 自带的 compiler-rt builtins。
            if cfg!(target_env = "msvc") {
                clang.arg("-rtlib=compiler-rt");
            }
            for index in &sorted_exports {
                clang.arg("-Xlinker").arg(format!("/EXPORT:region{index}"));
            }
            if shared_symbols {
                clang.args([
                    "-Xlinker",
                    "/EXPORT:n6_region_load",
                    "-Xlinker",
                    "/EXPORT:n6_region_store",
                    "-Xlinker",
                    "/EXPORT:n6_region_read4",
                    "-Xlinker",
                    "/EXPORT:n6_region_distance",
                ]);
            }
        } else {
            clang.arg("-fPIC");
        }
        clang.args(&objects).arg("-o").arg(&tmp_dylib);
        if cfg!(target_os = "linux") && hosted.is_some() {
            clang.arg("-lm");
        }
        let output = clang
            .output()
            .map_err(|err| format!("无法启动 clang ({}): {err}", clang_bin.display()))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("clang 编译原生程序失败：{stderr}"));
        }
        // 临时目录就在缓存目录中。只有完整库可以出现在读者使用的路径上。
        fs::rename(&tmp_dylib, &dylib_path)
            .map_err(|err| format!("无法发布 AOT 动态库：{err}"))?;
        dylib_path
            .canonicalize()
            .map_err(|err| format!("无法找到已生成的动态库：{err}"))
    })();
    let _ = fs::remove_dir_all(&build_dir);
    let canonical = result?;
    drop(writer);
    let library = unsafe { Library::open(&canonical) }?;
    Ok(AotArtifact {
        library: Rc::new(library),
        path: canonical,
        cache_hit: false,
    })
}

fn collect_reachable(program: &Program, roots: &[String]) -> BTreeSet<String> {
    let mut visited = BTreeSet::new();
    let mut pending: Vec<String> = roots.to_vec();
    while let Some(name) = pending.pop() {
        if !visited.insert(name.clone()) {
            continue;
        }
        let Some(region) = program.regions.get(&name) else {
            continue;
        };
        for step in &region.steps {
            match &step.op {
                Op::Call(_, target, _) | Op::Start(target, _) | Op::Schedule(target, ..) => {
                    pending.push(target.clone());
                }
                Op::Next(..) => {
                    if let Some(lower) = &region.header.lower {
                        pending.push(lower.clone());
                    }
                }
                _ => {}
            }
        }
    }
    visited
}

/// 使用声明的域。普通函数不需要注册任何系统才能获得正确的入口键。
pub fn infer_domains(loaded: &Loaded) -> Names<Domain> {
    loaded.execution_domains()
}

/// 已编译、已加载并准备就绪的共享世界 AOT 模块；可反复创建独立的 [`AotSession`]。
pub struct AotModule {
    program: Program,
    image: Image,
    artifact: AotArtifact,
    pub(crate) source: SourceImage,
    code: faux_vm::Code,
    plan: SessionPlan,
    mode: BundleMode,
}

/// 入口选择和内联是两个维度。VM 装载时也可能内联，实际跨后端次数由 faux_vm::count 统计。
fn report_selection(image: &Image, plan: &SessionPlan, rejected: &[(String, String)], unavailable: &Names<String>) {
    if std::env::var_os("FAUX_AOT_REPORT").is_none() { return; }
    for name in image.hosted_entries() { eprintln!("{name}：独立原生区域入口"); }
    let mut inlines = Names::new();
    match image.selected_frames(&mut inlines) {
        Ok(_) => for (caller, callees) in inlines {
            for callee in callees { eprintln!("{caller}：原生内联 {callee}"); }
        }
        Err(reason) => eprintln!("无法核对展开帧：{reason}"),
    }
    let native = native_regions(plan);
    for (name, reason) in rejected {
        let route = if native.contains(name) { "原生桥" } else { "VM" };
        let reason = unavailable.get(name).unwrap_or(reason);
        eprintln!("{name}：没有区域入口，独立调用路径 {route}，{reason}");
    }
}

/// 共享世界的签名和布局始终存在。只给计划中的解释入口生成指令。
pub(crate) fn interpreter_code(program: &Program, image: &Image, plan: &SessionPlan) -> Result<(faux_vm::Code, faux_vm::Report), String> {
    let native = native_regions(plan);
    let (mut code, report) = faux_vm::compile_beside(program, faux_vm::Passes::ALL, faux_vm::Budget::default(), &native)?;
    if let Some(base) = image.base_ids() {
        code.set_base_ids(base.clone());
    }
    Ok((code, report))
}

impl AotModule {
    /// 将单个 `Program` 编译（或命中缓存）为共享世界 AOT 模块。
    ///
    /// - `roots`：所有入口区域名（含模拟系统、表现视图与开局函数）；
    /// - `views`：表现域入口区域名（用于区分 `Domain::View` 与 `Domain::Sim` 冻结路由）；
    /// - 可原生执行的函数全部走 `clang -O3` 编译的机器码（纯模拟函数自动启用 Region v2），
    ///   缺少原生实现时报告入口与原因，不能在执行时改选解释器。
    pub fn compile_program(
        program: &Program,
        roots: &[String],
        views: &[String],
        cache_dir: &Path,
    ) -> Result<Self, String> {
        program.check()?;
        let image = lower_shared_hosted(program, roots, true)?;
        Self::finish_program(program, roots, views, cache_dir, image)
    }

    /// 固定程序只构建封闭优化形。用于在相同运行 ABI 上测量保留换版能力的代价。
    /// 不发射替代候选。封闭优化形不能表达的操作仍由同一份程序的原生桥执行。
    pub fn compile_fixed(
        program: &Program,
        roots: &[String],
        views: &[String],
        cache_dir: &Path,
    ) -> Result<Self, String> {
        program.check()?;
        let image = lower_fixed_hosted(program, roots)?;
        Self::finish_program(program, roots, views, cache_dir, image)
    }

    fn finish_program(
        program: &Program,
        roots: &[String],
        views: &[String],
        cache_dir: &Path,
        mut image: Image,
    ) -> Result<Self, String> {
        image.attach_region_fields();

        let view_set: BTreeSet<&str> = views.iter().map(String::as_str).collect();
        let sim_roots: Vec<String> = roots
            .iter()
            .filter(|name| !view_set.contains(name.as_str()))
            .cloned()
            .collect();
        let sim_reachable = collect_reachable(program, &sim_roots);
        let view_reachable = collect_reachable(program, views);

        verify_full_aot(program, roots, &image)?;
        let mut entries = BTreeMap::new();
        for name in program.regions.keys() {
            let index = image.symbols[name];
            let binding = Binding::Signed(format!("region{index}"));
            let in_view = view_reachable.contains(name);
            let in_sim = sim_reachable.contains(name) || !in_view;
            if in_sim {
                entries.insert(
                    EntryKey {
                        region: name.clone(),
                        instance: vec![],
                        domain: Domain::Sim,
                        kind: EntryKind::Call,
                        meter: Meter::Base,
                    },
                    binding.clone(),
                );
            }
            if in_view {
                entries.insert(
                    EntryKey {
                        region: name.clone(),
                        instance: vec![],
                        domain: Domain::View,
                        kind: EntryKind::Call,
                        meter: Meter::Base,
                    },
                    binding,
                );
            }
        }
        let plan = SessionPlan {
            session: program.config.session.clone(),
            entries: entries.into_iter().collect(),
        };
        let rejected = image.bind_shared_plan(program, &plan, &BTreeMap::new())?;
        report_selection(&image, &plan, &rejected, &Names::new());
        let exports: Vec<usize> = image.symbols.values().copied().collect();
        let artifact = compile_image(&image, cache_dir, &exports, true)?;
        let (code, _) = interpreter_code(program, &image, &plan)?;
        Ok(Self {
            program: program.clone(),
            image,
            source: SourceImage::open(&artifact.path)?,
            artifact,
            code,
            plan,
            mode: BundleMode::FullAot,
        })
    }

    /// 以本体 `baseline` 构建（并缓存）共享世界 AOT 动态库，并在带模组的 `current` 上发布混合执行计划：
    /// 未被模组改动的本体函数直接执行 AOT 原生代码，被模组改代码的函数或模组新增补丁无缝在共享世界走快速 VM。
    pub fn compile_with_mods(
        baseline: &Loaded,
        current: &mut Loaded,
        kickoff: Option<&str>,
        domains: &Names<Domain>,
        cache_dir: &Path,
    ) -> Result<(Self, Audit), String> {
        let mut base_roots: Vec<String> = baseline
            .systems()
            .iter()
            .chain(baseline.views())
            .cloned()
            .collect();
        if let Some(entry) = kickoff {
            base_roots.push(entry.to_owned());
        }
        let mut image = lower_shared_hosted(&baseline.program, &base_roots, true)?;
        let table = lower_session_tables(baseline, &base_roots, &image)?;
        let audit = audit_session_tables_with_regions(
            baseline,
            current,
            &image,
            &table,
            domains,
            true,
        )?;
        let exports: Vec<usize> = image.symbols
            .values()
            .chain(table.image.symbols.values())
            .copied()
            .collect();
        let rejected = image.bind_shared_plan(&current.program, &audit.plan, &table.image.symbols)?;
        image.append_table(table.image);
        report_selection(&image, &audit.plan, &rejected, &audit.unavailable);
        let artifact = compile_image(&image, cache_dir, &exports, true)?;
        let (code, _) = interpreter_code(&current.program, &image, &audit.plan)?;
        Ok((
            Self {
                program: current.program.clone(),
                image,
                source: SourceImage::open(&artifact.path)?,
                artifact,
                code,
                plan: audit.plan.clone(),
                mode: BundleMode::BaseAotWithModVm,
            },
            audit,
        ))
    }

    pub(crate) fn from_bundle_parts(
        program: Program,
        image: Image,
        artifact: AotArtifact,
        source: SourceImage,
        code: faux_vm::Code,
        plan: SessionPlan,
        mode: BundleMode,
    ) -> Self {
        Self {
            program,
            image,
            artifact,
            source,
            code,
            plan,
            mode,
        }
    }

    pub(crate) fn image(&self) -> &Image {
        &self.image
    }

    pub(crate) fn code(&self) -> &faux_vm::Code {
        &self.code
    }

    pub fn mode(&self) -> BundleMode {
        self.mode
    }

    pub fn artifact(&self) -> &AotArtifact {
        &self.artifact
    }

    pub fn plan(&self) -> &SessionPlan {
        &self.plan
    }

    pub fn hosted_entries(&self) -> Vec<&str> {
        self.image.hosted_entries()
    }

    pub fn program(&self) -> &Program {
        &self.program
    }

    /// 实际生成字节码的函数及各自的指令数。
    pub fn bytecode_entries(&self) -> BTreeMap<&str, usize> {
        self.code.bytecode_entries().collect()
    }

    /// 由解释器执行的独立入口，及其字节码是否经过装载时优化。
    pub fn interpreted_entries(&self) -> BTreeMap<&str, bool> {
        let optimized: BTreeSet<&str> = self.code.optimized().collect();
        let native = native_regions(&self.plan);
        self.program.regions.keys().filter(|name| !native.contains(*name))
            .map(|name| (name.as_str(), optimized.contains(name.as_str()))).collect()
    }

    /// 创建绑定了可选 `ExternHandler` 的共享世界原生混合会话。
    pub fn session(&self, extern_handler: Option<ExternHandler>) -> Result<AotSession<'_>, String> {
        let table = MixedTable {
            program: &self.program,
            image: &self.image,
            library: self.artifact.library.clone(),
            sites: self.image.sites.clone().into(),
        };
        let mut session = unsafe { table.session(&self.code, &self.plan) }?;
        session.set_extern_handler(extern_handler);
        Ok(AotSession::from_mixed(session))
    }
}

/// 共享世界 AOT + VM 混合执行会话句柄：直接推进 `root` / `step` / `present` 并产出强类型 `HostRequest`。
pub struct AotSession<'a> {
    pub(crate) deferred_saves: Option<Vec<(String, String, Option<Box<SaveData>>)>>,
    pub(crate) scheduler: MixedScheduler<'a>,
    entries: BTreeMap<String, MixedEntry>,
    save_dir: Option<PathBuf>,
    pub output: Vec<String>,
    pub log: Vec<String>,
    pub overlay: Vec<faux_vm::Overlay>,
    pub host_requests: Vec<HostRequest>,
    last_segments: u64,
}

impl<'a> AotSession<'a> {
    /// 静态镜像与动态库共用同一套帧提交、表现和存档逻辑。
    pub fn from_mixed(session: faux_vm::MixedSession<'a>) -> Self {
        Self {
            scheduler: MixedScheduler::new(session),
            entries: BTreeMap::new(),
            save_dir: None,
            deferred_saves: None,
            output: Vec::new(),
            log: Vec::new(),
            overlay: Vec::new(),
            host_requests: Vec::new(),
            last_segments: 0,
        }
    }

    pub fn set_extern_handler(&mut self, handler: Option<ExternHandler>) {
        self.scheduler.session_mut().set_extern_handler(handler);
    }

    pub fn set_typed_handler(&mut self, handler: Option<faux_exec::external::TypedHandler<faux_runtime::Value>>) {
        self.scheduler.session_mut().set_typed_handler(handler);
    }

    pub fn set_save_dir(&mut self, dir: Option<PathBuf>) {
        self.save_dir = dir;
    }

    pub fn save_dir(&self) -> Option<&Path> {
        self.save_dir.as_deref()
    }

    pub fn set_save_meta(&mut self, meta: SaveMeta) {
        self.scheduler.session_mut().set_save_meta(meta);
    }

    pub fn export_save(&self) -> Result<SaveData, String> {
        self.scheduler.export_save()
    }

    /// 原子读档（R-6）：校验并恢复世界与定时器队列，成功后同步清空挂起任务、覆盖层与宿主请求。
    pub fn import_save(&mut self, save: &SaveData) -> Result<LoadReport, String> {
        let report = self.scheduler.import_save(save)?;
        self.overlay.clear();
        self.host_requests.clear();
        self.last_segments = 0;
        Ok(report)
    }

    pub fn save_slot_to_disk(&self, slot: &str) -> Result<PathBuf, String> {
        let dir = self
            .save_dir
            .as_deref()
            .ok_or_else(|| "未配置磁盘存档目录".to_string())?;
        let save = self.export_save()?;
        faux_vm::save::write_slot_to_dir(dir, slot, &save)
    }

    pub fn load_slot_from_disk(&mut self, slot: &str) -> Result<LoadReport, String> {
        let dir = self
            .save_dir
            .as_deref()
            .ok_or_else(|| "未配置磁盘存档目录".to_string())?;
        if !dir.exists() {
            let _ = faux_vm::save::resolve_save_path(dir, slot)?;
            return Err(format!("存档不存在：{}", dir.display()));
        }
        let path = faux_vm::save::resolve_save_path(dir, slot)?;
        self.load_save_file(&path)
    }

    pub fn load_save_file(&mut self, path: &Path) -> Result<LoadReport, String> {
        let save = faux_vm::save::read_save_file(path)?;
        self.import_save(&save)
    }

    pub fn take_host_requests(&mut self) -> Vec<HostRequest> {
        std::mem::take(&mut self.host_requests)
    }

    pub fn frame(&self) -> u64 {
        self.scheduler.frame()
    }

    pub fn task_count(&self) -> usize {
        self.scheduler.task_count()
    }

    pub fn runtime_ids(&self) -> &faux_runtime::RuntimeIds {
        self.scheduler.session().runtime_ids()
    }

    pub fn snapshot(&self) -> MixedSnapshot {
        self.scheduler.session().snapshot()
    }

    pub fn scheduler(&self) -> &MixedScheduler<'a> {
        &self.scheduler
    }

    fn ensure_entry(&mut self, name: &str) -> Result<(), String> {
        if !self.entries.contains_key(name) {
            let linked = self.scheduler.session().link(name)?;
            self.entries.insert(name.to_owned(), linked);
        }
        Ok(())
    }

    fn commit_effects(&mut self, effects: Vec<MixedEffect>, frame: u64, view: bool) {
        for effect in effects {
            match effect {
                MixedEffect::Print(text) => self.output.push(text),
                MixedEffect::Save(issued, slot, snap) => {
                    if let Some(outbox) = &mut self.deferred_saves {
                        outbox.push((issued, slot, snap));
                        continue;
                    }
                    let message = if issued == slot {
                        if let Some(dir) = &self.save_dir {
                            let data = match snap {
                                Some(data) => Ok(*data),
                                None => self.export_save(),
                            };
                            match data.and_then(|save| {
                                faux_vm::save::write_slot_to_dir(dir, &slot, &save)
                            }) {
                                Ok(_) => format!("第 {frame} 帧：已存档到「{slot}」"),
                                Err(err) => {
                                    format!("第 {frame} 帧：拒绝存档。无法写入「{slot}」：{err}")
                                }
                            }
                        } else {
                            format!("第 {frame} 帧：已存档到「{slot}」")
                        }
                    } else {
                        format!(
                            "第 {frame} 帧：拒绝存档。票是发给「{issued}」的，请求写的是「{slot}」"
                        )
                    };
                    self.log.push(message);
                }
                MixedEffect::Overlay(value) if view => self.overlay.push(value),
                MixedEffect::Overlay(_) => (),
                MixedEffect::HostRequest(request) => self.host_requests.push(request),
            }
        }
    }

    /// 执行开局根入口（必须在第 0 帧模拟推进之前调用）。
    pub fn root(&mut self, entry: &str, mut meter: FrameMeter) -> Result<Result<(), Failure>, String> {
        self.ensure_entry(entry)?;
        let linked = self.entries.get(entry).unwrap();
        let frame = self.scheduler.frame();
        match self.scheduler.kickoff(linked, &mut meter)? {
            Ok(effects) => {
                self.commit_effects(effects, frame, linked.view_only());
                Ok(Ok(()))
            }
            Err(failure) => Ok(Err(failure)),
        }
    }

    /// 以一次普通工作调用任意值签名，返回 None 表示工作已挂起。
    pub fn invoke(&mut self, entry: &str, args: &[serde_json::Value], meter: FrameMeter)
        -> Result<Result<Option<serde_json::Value>, Failure>, String>
    {
        self.invoke_guarded(entry, args, meter, None, || false)
    }

    pub(crate) fn invoke_guarded(&mut self, entry: &str, args: &[serde_json::Value],
        mut meter: FrameMeter, child: Option<i64>, cancelled: impl FnOnce() -> bool)
        -> Result<Result<Option<serde_json::Value>, Failure>, String>
    {
        self.ensure_entry(entry)?;
        let linked = &self.entries[entry];
        let view = linked.view_only();
        let frame = self.scheduler.frame();
        let result = self.scheduler.work(linked, args, &mut meter, child, cancelled)?;
        Ok(result.map(|(value, effects)| {
            // 同步根不建立新帧，尚未交给宿主的请求依序累积。
            self.commit_effects(effects, frame, view);
            value
        }))
    }

    /// 推进一帧模拟域系统。提交后清理上一帧的 `overlay` 与 `host_requests`，并收集本帧模拟域副作用。
    pub fn step(
        &mut self,
        systems: &[String],
        inputs: Vec<Event>,
        meter: FrameMeter,
    ) -> Result<Result<u64, Failure>, String> {
        self.step_with_progress(systems, inputs, meter, |_, _| {})
    }

    pub(crate) fn step_with_progress(
        &mut self,
        systems: &[String],
        inputs: Vec<Event>,
        mut meter: FrameMeter,
        progress: impl FnMut(Option<usize>, Option<usize>),
    ) -> Result<Result<u64, Failure>, String> {
        for name in systems {
            self.ensure_entry(name)?;
        }
        let entries = &self.entries;
        let frame = self.scheduler.frame();
        let result = self.scheduler.step_with_progress(inputs, &mut meter, systems.len(), |mixed_frame, idx| {
            let entry = &entries[&systems[idx]];
            mixed_frame.enter_root(entry)
        }, progress)?;
        match result {
            Ok((segments, effects)) => {
                self.last_segments = segments;
                self.overlay.clear();
                self.host_requests.clear();
                self.commit_effects(effects, frame, false);
                Ok(Ok(segments))
            }
            Err(failure) => Ok(Err(failure)),
        }
    }

    /// 执行当前已提交帧的表现域视图系统，并将产生的强类型 `HostRequest` 与 `overlay` 收集到会话中。
    pub fn present(
        &mut self,
        views: &[String],
        inputs: &[Event],
        meter: impl Fn() -> FrameMeter,
    ) -> Result<Vec<Failure>, String> {
        let mut linked = Vec::with_capacity(views.len());
        for name in views {
            linked.push(self.scheduler.session().link(name)?);
        }
        let frame = self.scheduler.frame().saturating_sub(1);
        let (effects, failures) =
            self.scheduler
                .present(&linked, self.last_segments, inputs, meter)?;
        self.commit_effects(effects, frame, true);
        Ok(failures)
    }
}
