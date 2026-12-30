//! 与窗口系统解耦的模拟域会话宿主（`SessionHost`）：
//! 负责装载/重开会话、推进与故障捕获、原样重试、停用故障模组并重开、增量输出/日志提取，
//! 以及生成终端诊断文本与原生 8×8 ASCII 故障覆盖层。

use crate::protocol::{
    self, FrameCommands, HostInput, Rect2DCmd, RenderCacheScope, RenderCacheState, Text2DCmd,
};
use crate::sound;
use crate::tier2::{EngineBackend, StepTimingTotals, Tier2Session, parse_host_input_json};
use faux::code::Value;
use faux::run::{Record, Session};
use faux::save::{LoadReport, SAVE_FILE_EXTENSION};
use faux::{SourceFile, build};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// 传入 `SessionHost` 的单个源码条目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceEntry {
    pub path: String,
    pub text: String,
    pub is_mod: bool,
}

/// 模拟域故障横幅状态，供终端诊断与窗口故障覆盖层共享。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FaultBanner {
    pub frame: u64,
    pub kind: &'static str,
    pub message: String,
    pub module: String,
    pub file: String,
    pub line: u32,
    pub col: u32,
    pub function: String,
    pub is_mod: bool,
    pub disableable_mod_path: Option<String>,
    pub retry_count: u32,
    pub last_notice: Option<String>,
}

/// 单帧步进结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepOutcome {
    Advanced {
        new_output: Vec<String>,
        new_log: Vec<String>,
        view_errors: Vec<String>,
    },
    Faulted(FaultBanner),
    AlreadyFaulted,
}

/// 原样重试结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RetryOutcome {
    NotFaulted,
    Recovered {
        new_output: Vec<String>,
        new_log: Vec<String>,
        view_errors: Vec<String>,
    },
    StillFaulted(FaultBanner),
}

enum SessionBackend {
    Interp(Session),
    Tier2(Tier2Session),
}

// 以发行顺序记录成组的新增资源。缺失的只能是完整的尾部版本。
// 初值来自进程启动时的全新世界，不从其它档位、草稿或模组复制。
#[derive(Default)]
struct SaveAdditions {
    names: Vec<Vec<String>>,
    interp: Vec<Vec<faux::save::SavedResource>>,
    tier2: Vec<Vec<faux_vm::save::SavedResource>>,
}

fn capture_groups<T: Clone>(
    names: &[Vec<String>], initial: &[T], key: impl Fn(&T) -> &str,
) -> Result<Vec<Vec<T>>, String> {
    let mut used = std::collections::BTreeSet::new();
    let mut groups = Vec::new();
    for version in names {
        if version.is_empty() { return Err("新增资源组不能为空".into()); }
        let mut values = Vec::with_capacity(version.len());
        for name in version {
            if !name.contains('.') || !used.insert(name) {
                return Err("存档新增资源必须使用不重复的全名".into());
            }
            let Some(value) = initial.iter().find(|v| key(v) == name) else {
                return Err(format!("存档迁移引用了不存在的资源 {name}"));
            };
            values.push(value.clone());
        }
        groups.push(values);
    }
    Ok(groups)
}

impl SaveAdditions {
    fn capture(runtime: &SessionBackend, names: &[Vec<String>]) -> Result<Self, String> {
        if names.is_empty() {return Ok(Self::default());}
        let mut out = Self { names: names.to_vec(), ..Self::default() };
        match runtime {
            SessionBackend::Interp(s) => {
                out.interp = capture_groups(names, &s.export_save()?.resources, |r| &r.name)?;
            }
            SessionBackend::Tier2(t) => {
                out.tier2 = capture_groups(names, &t.initial_resources()?, |r| &r.name)?;
            }
        }
        Ok(out)
    }
    fn refresh(&self, inner: &SessionBackend) -> Result<Self, String> {
        Self::capture(inner, &self.names)
    }
}

pub(crate) fn extend_snapshot<T: Clone>(
    values: &mut Vec<T>, additions: &[Vec<T>], name: impl Fn(&T) -> &str,
) -> bool {
    let mut missing = None;
    for (i, stage) in additions.iter().enumerate() {
        let count = stage.iter().filter(|item| values.iter().any(|old| name(old)==name(item))).count();
        if count == 0 {missing.get_or_insert(i);}
        else if count != stage.len() || missing.is_some() {
            // 部分缺失或跳过中间版本，交给原来的严格加载校验，绝不推测和修改。
            return false;
        }
    }
    let Some(begin) = missing else {return false;};
    for stage in &additions[begin..] {values.extend_from_slice(stage);}
    true
}

/// 与窗口和 GPU 解耦的运行时会话。解释器、VM 和 Native 使用相同的迁移规则。
pub struct SessionHost {
    sources: Vec<SourceEntry>,
    setup_call: Option<String>,
    backend: EngineBackend,
    aot_cache: Option<PathBuf>,
    bundle_dir: Option<PathBuf>,
    disabled_mods: Vec<String>,
    save_dir: Option<PathBuf>,
    additions: SaveAdditions,
    pinned: Vec<String>,
    render_cache: Arc<Mutex<RenderCacheState>>,
    packs: crate::assets::Packs,
    port: Option<crate::channel::Port>,
    sound_pending: std::cell::Cell<bool>,
    inner: SessionBackend,
    printed_output: usize,
    printed_log: usize,
    fault_banner: Option<FaultBanner>,
}

/// 旧版 resource 的根记录与变量同名。迁移到 struct + var 时只改该根记录的名字，
/// 保留完整模块限定、字段和嵌套记录，类型及字段检查仍由相应后端执行。
pub fn legacy_record_type(name: &str) -> String {
    let (prefix, local) = name.rsplit_once('.').map_or(("", name), |(_, local)| (&name[..name.len()-local.len()], local));
    let mut chars = local.chars();
    let first = chars.next().map_or_else(String::new, |c| c.to_uppercase().to_string());
    format!("{prefix}{first}{}State", chars.as_str())
}

pub fn upgrade_legacy_resources(items: &mut [faux::save::SavedResource]) {
    for item in items {
        if let faux::save::EncodedValue::Record { name, .. } = &mut item.value
            && *name == item.name {
            *name = legacy_record_type(name);
        }
    }
}

pub(crate) fn merge_present<T>(values:&mut [T],current:Vec<T>,pinned:&[String],name:impl Fn(&T)->&str) {
    for resource in current {
        let key=name(&resource);
        if pinned.iter().any(|s|s==key) && let Some(old)=values.iter_mut().find(|r|name(r)==key) {
            *old=resource;
        }
    }
}

impl SessionHost {
    /// 构建并启动一个新的会话宿主（默认使用一档 `Interp` 后端，保持 100% 向后兼容）。
    #[allow(dead_code)]
    pub fn start(sources: Vec<SourceEntry>, setup_call: Option<String>) -> Result<Self, String> {
        Self::start_with_backend(sources, setup_call, EngineBackend::Interp, None)
    }

    /// 按指定后端（`Interp` / `Vm` / `Native`）与可选 AOT 缓存目录构建并启动会话宿主。
    pub fn start_with_backend(
        sources: Vec<SourceEntry>,
        setup_call: Option<String>,
        backend: EngineBackend,
        aot_cache: Option<PathBuf>,
    ) -> Result<Self, String> {
        Self::start_with_packs(sources, setup_call, backend, aot_cache, Default::default())
    }

    pub fn start_with_packs(
        sources: Vec<SourceEntry>,
        setup_call: Option<String>,
        backend: EngineBackend,
        aot_cache: Option<PathBuf>,
        packs: crate::assets::Packs,
    ) -> Result<Self, String> {
        let _scope = packs.enter();
        let disabled_mods = Vec::new();
        let save_dir = None;
        let render_cache = Arc::new(Mutex::new(RenderCacheState::default()));
        let inner = Self::build_backend(
            &sources,
            &disabled_mods,
            setup_call.as_deref(),
            save_dir.clone(),
            backend,
            aot_cache.as_deref(),
            Arc::clone(&render_cache),
        )?;
        Ok(Self {
            sources,
            setup_call,
            backend,
            aot_cache,
            bundle_dir: None,
            disabled_mods,
            save_dir,
            additions: SaveAdditions::default(),
            pinned: Vec::new(),
            render_cache,
            packs,
            port: None,
            sound_pending: std::cell::Cell::new(false),
            inner,
            printed_output: 0,
            printed_log: 0,
            fault_banner: None,
        })
    }

    /// 零源码、零 `clang` 直接从预编译 AOT 制品包目录启动会话宿主（支持 `restart()` 重建）。
    pub fn start_from_bundle(
        bundle_dir: PathBuf,
        setup_call: Option<String>,
        save_dir: Option<PathBuf>,
    ) -> Result<Self, String> {
        Self::start_from_bundle_with_options(bundle_dir, setup_call, save_dir, false)
    }

    pub fn start_from_bundle_with_options(
        bundle_dir: PathBuf,
        setup_call: Option<String>,
        save_dir: Option<PathBuf>,
        skip_setup_call: bool,
    ) -> Result<Self, String> {
        Self::start_bundle_with_packs(bundle_dir, setup_call, save_dir, skip_setup_call, Default::default())
    }

    pub fn start_bundle_with_packs(
        bundle_dir: PathBuf,
        setup_call: Option<String>,
        save_dir: Option<PathBuf>,
        skip_setup_call: bool,
        packs: crate::assets::Packs,
    ) -> Result<Self, String> {
        let _scope = packs.enter();
        let render_cache = Arc::new(Mutex::new(RenderCacheState::default()));
        let tier2 = Tier2Session::from_bundle(
            &bundle_dir,
            setup_call.as_deref(),
            skip_setup_call,
            Arc::clone(&render_cache),
            save_dir.clone(),
        )?;
        Ok(Self {
            sources: Vec::new(),
            setup_call,
            backend: EngineBackend::Native,
            aot_cache: None,
            bundle_dir: Some(bundle_dir),
            disabled_mods: Vec::new(),
            save_dir,
            additions: SaveAdditions::default(),
            pinned: Vec::new(),
            render_cache,
            packs,
            port: None,
            sound_pending: std::cell::Cell::new(false),
            inner: SessionBackend::Tier2(tier2),
            printed_output: 0,
            printed_log: 0,
            fault_banner: None,
        })
    }

    pub fn set_port(&mut self, port: Option<crate::channel::Port>) -> Result<(), String> {
        if self.is_faulted() { return Err("故障重试期间不能更换频道".into()); }
        self.port = port;
        Ok(())
    }

    /// 可以在故障时收回发送权限，保留原始输入和现有队列。
    pub fn revoke_channel(&mut self, channel: i32) -> bool {
        self.port.as_mut().is_some_and(|port| port.revoke(channel))
    }

    fn message_inputs(&mut self) -> Vec<HostInput> {
        self.port.as_mut().map(|port| port.inputs()).unwrap_or_default()
    }

    fn after_commit(&mut self) {
        self.sound_pending.set(true);
        if let Some(port) = self.port.as_mut() {
            port.acknowledge();
            match &self.inner {
                SessionBackend::Interp(s) => port.interp(&s.host_requests),
                SessionBackend::Tier2(s) => port.tier2(s.host_requests()),
            }
        }
    }

    pub fn backend(&self) -> EngineBackend {
        self.backend
    }

    pub fn tier2_step_timing(&self) -> Option<StepTimingTotals> {
        match &self.inner {
            SessionBackend::Interp(_) => None,
            SessionBackend::Tier2(tier2) => Some(tier2.step_timing()),
        }
    }

    #[allow(dead_code)]
    pub fn frame(&self) -> u64 {
        match &self.inner {
            SessionBackend::Interp(session) => session.frame(),
            SessionBackend::Tier2(tier2) => tier2.frame(),
        }
    }

    /// 读取第二档会话当前资源的副本。解释器后端可直接从 session() 只读访问。
    pub fn vm_resources(&self) -> Result<Option<Vec<faux_vm::save::SavedResource>>,String> {
        match &self.inner {
            SessionBackend::Interp(_) => Ok(None),
            SessionBackend::Tier2(t) => t.initial_resources().map(Some),
        }
    }

    pub fn supports_disk_save(&self) -> bool {
        true
    }

    /// 取得一档解释器会话引用（仅 `--backend interp` 可用）。
    #[allow(dead_code)]
    pub fn session(&self) -> &Session {
        match &self.inner {
            SessionBackend::Interp(session) => session,
            SessionBackend::Tier2(_) => {
                panic!("SessionHost::session() 仅适用于 Interp 后端，当前后端为 {}", self.backend)
            }
        }
    }

    /// 统一提取当前已提交帧的绘制命令清单（自动区分一档 `overlay` 与二档零 JSON `host_requests`），
    /// 并同步更新本会话的贴图/静态网格缓存记录（稳态无新上传时零锁开销）。
    pub fn collect_frame(&self) -> FrameCommands {
        let frame = match &self.inner {
            SessionBackend::Interp(session) => protocol::collect_frame(&session.overlay),
            SessionBackend::Tier2(tier2) => tier2.collect_frame(),
        };
        if frame.changes_cache() {
            self.render_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .record_frame(&frame);
        }
        frame
    }

    pub fn set_asset_root(&mut self, root: PathBuf) {
        self.render_cache.lock().unwrap_or_else(|e| e.into_inner()).samples.set_root(Some(root));
    }

    /// 只取一次新提交的表现请求。读档时重绘的画面不产生音频事件。
    pub fn collect_sound(&self) -> Vec<sound::Command> {
        if self.is_faulted() || !self.sound_pending.replace(false) { return vec![]; }
        let cache = self.render_cache.lock().unwrap_or_else(|e| e.into_inner());
        match &self.inner {
            SessionBackend::Interp(session) => sound::interp_commands(&session.overlay, &cache.samples),
            SessionBackend::Tier2(tier2) => sound::tier2_commands(tier2.host_requests(), &cache.samples),
        }
    }

    fn fresh_cache(&self) -> Arc<Mutex<RenderCacheState>> {
        let mut cache = RenderCacheState::default();
        cache.samples.set_root(self.render_cache.lock().unwrap_or_else(|e| e.into_inner()).samples.root());
        Arc::new(Mutex::new(cache))
    }

    pub fn set_save_dir(&mut self, dir: Option<PathBuf>) {
        self.save_dir = dir.clone();
        match &mut self.inner {
            SessionBackend::Interp(session) => session.set_save_dir(dir),
            SessionBackend::Tier2(tier2) => tier2.set_save_dir(dir),
        }
    }

    pub fn save_dir(&self) -> Option<&Path> {
        self.save_dir.as_deref()
    }

    pub fn save_additions(&mut self, names: &[Vec<String>]) -> Result<(), String> {
        self.additions = SaveAdditions::capture(&self.inner, names)?;
        Ok(())
    }

    /// Only for local history. Opening another save always restores every resource.
    pub fn pin_to_present(&mut self, key: &str) {
        if self.pinned.len() < 32 && key.len() <= 160 && !key.is_empty()
            && !self.pinned.iter().any(|s|s == key) {
            self.pinned.push(key.to_owned());
        }
    }
    pub fn bookmark(&self)->Result<Vec<u8>,String>{
        match &self.inner{
            SessionBackend::Interp(s)=>serde_json::to_vec(&s.export_save()?).map_err(|e|e.to_string()),
            SessionBackend::Tier2(t)=>t.bookmark(),
        }
    }
    pub fn rewind(&mut self,data:&[u8])->Result<(),String>{
        match &mut self.inner{
            SessionBackend::Interp(s)=>{
                let mut snap:faux::save::SaveData=serde_json::from_slice(data).map_err(|e|e.to_string())?;
                upgrade_legacy_resources(&mut snap.resources);
                extend_snapshot(&mut snap.resources, &self.additions.interp, |r| &r.name);
                if !self.pinned.is_empty() {
                    merge_present(&mut snap.resources,s.export_save()?.resources,&self.pinned,|r|&r.name);
                }
                s.import_save(&snap)?;
                self.printed_output=s.output.len();
                self.printed_log=s.log.len();
            }
            SessionBackend::Tier2(t)=>{
                t.rewind(data,&self.additions.tier2,&self.pinned)?;
                self.printed_output=t.output().len();
                self.printed_log=t.log().len();
            }
        }
        self.render_cache.lock().unwrap_or_else(|e|e.into_inner()).clear();
        self.fault_banner=None;
        Ok(())
    }

    pub fn save_slot(&self, slot: &str) -> Result<PathBuf, String> {
        match &self.inner {
            SessionBackend::Interp(session) => session.save_slot_to_disk(slot),
            SessionBackend::Tier2(tier2) => tier2.save_slot(slot),
        }
    }

    /// 从存档槽名或存档文件路径恢复会话状态（统一支持一档与二档，读档成功同时清空渲染缓存与故障态）。
    pub fn load_save(&mut self, slot_or_path: &str) -> Result<LoadReport, String> {
        match &mut self.inner {
            SessionBackend::Interp(session) => {
                let _cache_guard = RenderCacheScope::enter(&self.render_cache);
                let target_path = Path::new(slot_or_path);
                let is_slot_name = self.save_dir.is_some()
                    && !target_path.is_file()
                    && !target_path.is_absolute()
                    && !slot_or_path.contains('\\')
                    && !slot_or_path.ends_with(SAVE_FILE_EXTENSION)
                    && !slot_or_path.starts_with('.');
                let path = if is_slot_name {
                    faux::save::resolve_save_path(self.save_dir.as_deref().unwrap(), slot_or_path)?
                } else { target_path.to_owned() };
                let mut save = faux::save::read_save_file(&path)?;
                upgrade_legacy_resources(&mut save.resources);
                let changed = extend_snapshot(&mut save.resources, &self.additions.interp, |r| &r.name);
                let mut report = session.import_save(&save)?;
                if changed { report.warnings.push("已按清单补齐旧存档中的新增资源".into()); }
                self.render_cache
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clear();
                self.fault_banner = None;
                self.sound_pending.set(false);
                self.printed_output = session.output.len();
                self.printed_log = session.log.len();
                Ok(report)
            }
            SessionBackend::Tier2(tier2) => {
                let report = tier2.load_with_defaults(slot_or_path, &self.additions.tier2)?;
                self.render_cache
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clear();
                self.fault_banner = None;
                self.sound_pending.set(false);
                self.printed_output = tier2.output().len();
                self.printed_log = tier2.log().len();
                Ok(LoadReport {
                    frame: report.frame,
                    saved_mods: report.saved_mods,
                    dropped_tasks: report.dropped_tasks,
                    warnings: report.warnings,
                })
            }
        }
    }

    pub fn fault(&self) -> Option<&FaultBanner> {
        self.fault_banner.as_ref()
    }

    pub fn is_faulted(&self) -> bool {
        self.fault_banner.is_some()
    }

    pub fn disabled_mods(&self) -> &[String] {
        &self.disabled_mods
    }

    /// 推进一帧（兼容一档直接传入 `faux::code::Value`）；已处于故障态时直接返回 `AlreadyFaulted`。
    #[allow(dead_code)]
    pub fn step(&mut self, inputs: Vec<Value>) -> StepOutcome {
        if self.fault_banner.is_some() {
            return StepOutcome::AlreadyFaulted;
        }
        let _grant = crate::channel::Scope::enter(self.port.as_ref());
        let incoming = self.message_inputs();
        let ok = match &mut self.inner {
            SessionBackend::Interp(session) => {
                let _cache_guard = RenderCacheScope::enter(&self.render_cache);
                let mut decoded: Vec<_> = incoming.iter().filter_map(|input| protocol::encode_input(session, input).ok()).collect();
                decoded.extend(inputs);
                session.step(decoded)
            }
            SessionBackend::Tier2(tier2) => {
                if !inputs.is_empty() {
                    let banner = FaultBanner {
                        frame: tier2.frame(),
                        kind: "Internal",
                        message: "第二档后端请通过 step_host_inputs 传入 HostInput 事件".into(),
                        module: String::new(),
                        file: String::new(),
                        line: 0,
                        col: 0,
                        function: String::new(),
                        is_mod: false,
                        disableable_mod_path: None,
                        retry_count: 0,
                        last_notice: None,
                    };
                    self.fault_banner = Some(banner.clone());
                    return StepOutcome::Faulted(banner);
                }
                tier2.step(incoming.iter().filter_map(|e| tier2.encode_host_input(e).ok()).collect())
            }
        };
        if ok {
            self.after_commit();
            let (new_output, new_log, view_errors) = self.take_incremental();
            StepOutcome::Advanced { new_output, new_log, view_errors }
        } else {
            let banner = self.banner_from_session(0, None);
            self.fault_banner = Some(banner.clone());
            StepOutcome::Faulted(banner)
        }
    }

    /// 使用强类型 `HostInput` 推进一帧（自动适配 `Interp` / `Vm` / `Native` 三种后端）。
    pub fn step_host_inputs(&mut self, inputs: &[HostInput]) -> StepOutcome {
        if self.fault_banner.is_some() {
            return StepOutcome::AlreadyFaulted;
        }
        let _grant = crate::channel::Scope::enter(self.port.as_ref());
        let incoming = self.message_inputs();
        let ok = match &mut self.inner {
            SessionBackend::Interp(session) => {
                let mut decoded = Vec::with_capacity(inputs.len());
                for input in incoming.iter().chain(inputs) {
                    if let Ok(v) = protocol::encode_input(session, input) {
                        decoded.push(v);
                    }
                }
                let _cache_guard = RenderCacheScope::enter(&self.render_cache);
                session.step(decoded)
            }
            SessionBackend::Tier2(tier2) => {
                let mut events = Vec::with_capacity(inputs.len());
                for input in incoming.iter().chain(inputs) {
                    if let Ok(ev) = tier2.encode_host_input(input) {
                        events.push(ev);
                    }
                }
                tier2.step(events)
            }
        };
        if ok {
            self.after_commit();
            let (new_output, new_log, view_errors) = self.take_incremental();
            StepOutcome::Advanced { new_output, new_log, view_errors }
        } else {
            let banner = self.banner_from_session(0, None);
            self.fault_banner = Some(banner.clone());
            StepOutcome::Faulted(banner)
        }
    }

    /// 供无头离屏模式推进一帧：合并宿主自动生成的 `HostInput`（Resize/Tick）与 CLI `--send-input <JSON>`。
    pub fn step_headless_inputs(
        &mut self,
        prefix_inputs: &[HostInput],
        raw_json_inputs: &[String],
        suffix_inputs: &[HostInput],
    ) -> Result<StepOutcome, String> {
        if self.fault_banner.is_some() {
            return Ok(StepOutcome::AlreadyFaulted);
        }
        let _grant = crate::channel::Scope::enter(self.port.as_ref());
        let incoming = self.message_inputs();
        let ok = match &mut self.inner {
            SessionBackend::Interp(session) => {
                let mut decoded = Vec::with_capacity(
                    prefix_inputs.len() + raw_json_inputs.len() + suffix_inputs.len(),
                );
                for input in incoming.iter().chain(prefix_inputs) {
                    if let Ok(v) = protocol::encode_input(session, input) {
                        decoded.push(v);
                    }
                }
                for raw in raw_json_inputs {
                    let ev = if let Ok(input @ (HostInput::Channel(_) | HostInput::Service(..))) = parse_host_input_json(raw) {
                        protocol::encode_input(session, &input)
                    } else { session.input("wgpu.input.InputEvent", raw) }
                        .map_err(|e| format!("无效的 --send-input `{raw}`: {e}"))?;
                    decoded.push(ev);
                }
                for input in suffix_inputs {
                    if let Ok(v) = protocol::encode_input(session, input) {
                        decoded.push(v);
                    }
                }
                let _cache_guard = RenderCacheScope::enter(&self.render_cache);
                session.step(decoded)
            }
            SessionBackend::Tier2(tier2) => {
                let mut events = Vec::with_capacity(
                    prefix_inputs.len() + raw_json_inputs.len() + suffix_inputs.len(),
                );
                for input in incoming.iter().chain(prefix_inputs) {
                    if let Ok(ev) = tier2.encode_host_input(input) {
                        events.push(ev);
                    }
                }
                for raw in raw_json_inputs {
                    let parsed = parse_host_input_json(raw)
                        .map_err(|e| format!("无效的 --send-input `{raw}`: {e}"))?;
                    let ev = tier2
                        .encode_host_input(&parsed)
                        .map_err(|e| format!("编码 --send-input `{raw}` 失败: {e}"))?;
                    events.push(ev);
                }
                for input in suffix_inputs {
                    if let Ok(ev) = tier2.encode_host_input(input) {
                        events.push(ev);
                    }
                }
                tier2.step(events)
            }
        };
        if ok {
            self.after_commit();
            let (new_output, new_log, view_errors) = self.take_incremental();
            Ok(StepOutcome::Advanced { new_output, new_log, view_errors })
        } else {
            let banner = self.banner_from_session(0, None);
            self.fault_banner = Some(banner.clone());
            Ok(StepOutcome::Faulted(banner))
        }
    }

    /// 原样重试当前故障帧。
    pub fn retry(&mut self) -> RetryOutcome {
        let Some(prev) = self.fault_banner.clone() else {
            return RetryOutcome::NotFaulted;
        };
        let _grant = crate::channel::Scope::enter(self.port.as_ref());
        let recovered = match &mut self.inner {
            SessionBackend::Interp(session) => {
                let _cache_guard = RenderCacheScope::enter(&self.render_cache);
                session.retry()
            }
            SessionBackend::Tier2(tier2) => tier2.retry(),
        };
        if recovered {
            self.fault_banner = None;
            self.after_commit();
            let (new_output, new_log, view_errors) = self.take_incremental();
            RetryOutcome::Recovered { new_output, new_log, view_errors }
        } else {
            let retry_count = prev.retry_count.saturating_add(1);
            let notice = format!(
                "原样重试第 {retry_count} 次仍停在同一处（{} {}:{}:{}）",
                prev.kind,
                if prev.file.is_empty() { "<unknown>" } else { &prev.file },
                prev.line,
                prev.col
            );
            let banner = self.banner_from_session(retry_count, Some(notice));
            self.fault_banner = Some(banner.clone());
            RetryOutcome::StillFaulted(banner)
        }
    }

    /// 停用当前引发故障的模组并重开会话，返回被停用的模组路径。
    pub fn disable_faulting_mod_and_restart(&mut self) -> Result<String, String> {
        let Some(banner) = &self.fault_banner else {
            return Err("当前没有处于故障状态，无需停用模组".into());
        };
        if !banner.is_mod {
            return Err("当前故障来自本体而非模组，无法通过停用模组恢复".into());
        }
        let Some(mod_path) = banner.disableable_mod_path.clone() else {
            return Err(format!("无法定位故障模组 `{}` 对应的源文件", banner.module));
        };

        let _scope = self.packs.enter();
        let mut next_disabled = self.disabled_mods.clone();
        if !next_disabled.iter().any(|p| p == &mod_path) {
            next_disabled.push(mod_path.clone());
        }
        let new_cache = self.fresh_cache();
        let new_inner = Self::build_backend(
            &self.sources,
            &next_disabled,
            self.setup_call.as_deref(),
            self.save_dir.clone(),
            self.backend,
            self.aot_cache.as_deref(),
            Arc::clone(&new_cache),
        )
        .map_err(|err| format!("停用模组 `{mod_path}` 后重建会话失败：{err}"))?;

        self.additions = self.additions.refresh(&new_inner)?;
        self.disabled_mods = next_disabled;
        self.render_cache = new_cache;
        self.sound_pending.set(false);
        self.inner = new_inner;
        self.printed_output = 0;
        self.printed_log = 0;
        self.fault_banner = None;
        Ok(mod_path)
    }

    /// 使用当前启用的源码列表或预编译制品包目录重建会话。
    pub fn restart(&mut self) -> Result<(), String> {
        let _scope = self.packs.enter();
        let new_cache = self.fresh_cache();
        let new_inner = if let Some(bundle_dir) = &self.bundle_dir {
            let tier2 = Tier2Session::from_bundle(
                bundle_dir,
                self.setup_call.as_deref(),
                false,
                Arc::clone(&new_cache),
                self.save_dir.clone(),
            )?;
            SessionBackend::Tier2(tier2)
        } else {
            Self::build_backend(
                &self.sources,
                &self.disabled_mods,
                self.setup_call.as_deref(),
                self.save_dir.clone(),
                self.backend,
                self.aot_cache.as_deref(),
                Arc::clone(&new_cache),
            )?
        };
        self.additions = self.additions.refresh(&new_inner)?;
        self.render_cache = new_cache;
        self.sound_pending.set(false);
        self.inner = new_inner;
        self.printed_output = 0;
        self.printed_log = 0;
        self.fault_banner = None;
        Ok(())
    }

    fn build_backend(
        sources: &[SourceEntry],
        disabled_mods: &[String],
        setup_call: Option<&str>,
        save_dir: Option<PathBuf>,
        backend: EngineBackend,
        aot_cache: Option<&Path>,
        render_cache: Arc<Mutex<RenderCacheState>>,
    ) -> Result<SessionBackend, String> {
        match backend {
            EngineBackend::Interp => {
                let files: Vec<SourceFile> = sources
                    .iter()
                    .filter(|entry| !(entry.is_mod && disabled_mods.iter().any(|d| d == &entry.path)))
                    .map(|entry| SourceFile {
                        path: entry.path.clone(),
                        text: entry.text.clone(),
                        is_mod: entry.is_mod,
                    })
                    .collect();
                let built = build(&faux::library::complete(files)).map_err(|errs| errs.join("\n"))?;
                let _cache_guard = RenderCacheScope::enter(&render_cache);
                let mut session = Session::new(built.code, protocol::NATIVES)
                    .map_err(|r| format!("装载故障：{} ({}:{})", r.message, r.file, r.line))?;
                session.set_save_dir(save_dir);
                if let Some(setup) = setup_call {
                    session
                        .call(setup, vec![])
                        .map_err(|r| format!("开局故障：{} ({}:{})", r.message, r.file, r.line))?;
                }
                Ok(SessionBackend::Interp(session))
            }
            EngineBackend::Vm | EngineBackend::Native => {
                let tier2 = Tier2Session::build(
                    sources,
                    disabled_mods,
                    setup_call,
                    backend,
                    aot_cache,
                    render_cache,
                    save_dir,
                )?;
                Ok(SessionBackend::Tier2(tier2))
            }
        }
    }

    fn take_incremental(&mut self) -> (Vec<String>, Vec<String>, Vec<String>) {
        match &self.inner {
            SessionBackend::Interp(session) => {
                let new_output = session.output[self.printed_output..].to_vec();
                self.printed_output = session.output.len();
                let new_log = session.log[self.printed_log..].to_vec();
                self.printed_log = session.log.len();
                let view_errors = session.view_errors.iter().map(format_view_error).collect();
                (new_output, new_log, view_errors)
            }
            SessionBackend::Tier2(tier2) => {
                let output = tier2.output();
                let new_output = output[self.printed_output..].to_vec();
                self.printed_output = output.len();
                let log = tier2.log();
                let new_log = log[self.printed_log..].to_vec();
                self.printed_log = log.len();
                let view_errors = tier2.view_errors().to_vec();
                (new_output, new_log, view_errors)
            }
        }
    }

    fn banner_from_session(&self, retry_count: u32, last_notice: Option<String>) -> FaultBanner {
        match &self.inner {
            SessionBackend::Interp(session) => {
                if let Some(record) = session.fault() {
                    let disableable_mod_path = self.find_disableable_mod_path(record);
                    FaultBanner {
                        frame: record.frame,
                        kind: record.kind,
                        message: record.message.clone(),
                        module: record.module.clone(),
                        file: record.file.clone(),
                        line: record.line,
                        col: record.col,
                        function: record.function.clone(),
                        is_mod: record.is_mod,
                        disableable_mod_path,
                        retry_count,
                        last_notice,
                    }
                } else {
                    FaultBanner {
                        frame: session.frame(),
                        kind: "Internal",
                        message: "会话进入故障态但未提供详细记录".into(),
                        module: String::new(),
                        file: String::new(),
                        line: 0,
                        col: 0,
                        function: String::new(),
                        is_mod: false,
                        disableable_mod_path: None,
                        retry_count,
                        last_notice,
                    }
                }
            }
            SessionBackend::Tier2(tier2) => tier2.build_banner(
                |is_mod, file, module| self.find_disableable_mod_path_for(is_mod, file, module),
                retry_count,
                last_notice,
            ),
        }
    }

    fn find_disableable_mod_path(&self, record: &Record) -> Option<String> {
        self.find_disableable_mod_path_for(record.is_mod, &record.file, &record.module)
    }

    fn find_disableable_mod_path_for(&self, is_mod: bool, file: &str, module: &str) -> Option<String> {
        if !is_mod {
            return None;
        }
        let active_mods = || {
            self.sources
                .iter()
                .filter(|s| s.is_mod && !self.disabled_mods.iter().any(|d| d == &s.path))
        };
        if !file.is_empty()
            && let Some(found) = active_mods().find(|s| s.path == file)
        {
            return Some(found.path.clone());
        }
        if !module.is_empty()
            && let Some(found) = active_mods()
                .find(|s| declared_module_name(&s.text).as_deref() == Some(module))
        {
            return Some(found.path.clone());
        }
        None
    }
}

fn declared_module_name(source: &str) -> Option<String> {
    for raw_line in source.lines() {
        let without_comment = raw_line.split("//").next().unwrap_or("").trim();
        let Some(rest) = without_comment.strip_prefix("module") else {
            continue;
        };
        if !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let name = rest.trim_start().split(|c: char| c.is_whitespace() || c == ':').next()?;
        if !name.is_empty() {
            return Some(name.to_string());
        }
    }
    None
}

fn format_view_error(err: &Record) -> String {
    format!(
        "表现域错误 [{}]：{}（{} {}:{}:{}）",
        err.kind, err.message, err.function, err.file, err.line, err.col
    )
}

/// 生成面向终端（stderr）的简体中文故障诊断报告。
pub fn format_fault_stderr(banner: &FaultBanner) -> String {
    format_fault_stderr_with_options(banner, false)
}

/// 生成面向终端（stderr）的简体中文故障诊断报告，按需包含快速读档快捷键提示。
pub fn format_fault_stderr_with_options(banner: &FaultBanner, has_save_dir: bool) -> String {
    let source_label = if banner.is_mod { "模组" } else { "本体" };
    let module_name = if banner.module.is_empty() { "<未知模块>" } else { &banner.module };
    let func_name = if banner.function.is_empty() { "<未知函数>" } else { &banner.function };
    let file_name = if banner.file.is_empty() { "<未知文件>" } else { &banner.file };

    let mut lines = Vec::new();
    lines.push("================ 模拟域运行故障 ================".to_string());
    lines.push(format!("帧号：第 {} 帧", banner.frame));
    lines.push(format!("类型：{}", banner.kind));
    if let Some(mod_path) = &banner.disableable_mod_path {
        lines.push(format!("归属：{source_label}（模块 `{module_name}`，文件 `{mod_path}`）"));
    } else {
        lines.push(format!("归属：{source_label}（模块 `{module_name}`）"));
    }
    lines.push(format!("函数：{func_name}"));
    lines.push(format!("位置：{file_name}:{}:{}", banner.line, banner.col));
    lines.push(format!("原因：{}", banner.message));
    lines.push("状态：这一帧没有提交，世界停留在帧首。".to_string());
    if banner.retry_count > 0 {
        if let Some(notice) = &banner.last_notice {
            lines.push(format!("重试：{notice}"));
        } else {
            lines.push(format!("重试：已原样重试 {} 次仍停在同一处。", banner.retry_count));
        }
    }
    let mut shortcuts = vec!["[R] 原样重试"];
    if banner.disableable_mod_path.is_some() {
        shortcuts.push("[D] 停用故障模组并重开");
    }
    if has_save_dir {
        shortcuts.push("[F9] 读取 quicksave");
    }
    shortcuts.push("[Shift+R] 重开会话");
    shortcuts.push("[Esc] 退出");
    lines.push(format!("快捷键：{}", shortcuts.join("  |  ")));
    lines.push("================================================".to_string());
    lines.join("\n")
}

/// 往本帧 2D 绘制命令追加原生故障覆盖层（仅使用内置 8×8 字体支持的可见 ASCII）。
pub fn append_fault_overlay(
    frame: &mut FrameCommands,
    logical_w: f32,
    logical_h: f32,
    banner: &FaultBanner,
) {
    let lw = if logical_w.is_finite() && logical_w > 1.0 { logical_w } else { 1.0 };
    let lh = if logical_h.is_finite() && logical_h > 1.0 { logical_h } else { 1.0 };

    // 1. 全屏暗色半透明遮罩
    frame.push_rect_2d(Rect2DCmd {
        x: 0.0,
        y: 0.0,
        w: lw,
        h: lh,
        color: [0.04, 0.05, 0.08, 0.74],
        tex: -1,
        uv: [0.0, 0.0, 1.0, 1.0],
    });

    // 2. 自适应卡片尺寸（确保在小窗口如 640x480 下完全不越界）
    let margin_x = (lw * 0.05).clamp(12.0, 48.0).min((lw - 1.0) * 0.5).max(0.0);
    let margin_y = (lh * 0.05).clamp(12.0, 48.0).min((lh - 1.0) * 0.5).max(0.0);
    let card_w = (lw - margin_x * 2.0).min(720.0).max(1.0);
    let pad_x = 18.0_f32.min(card_w * 0.1);
    let inner_w = (card_w - pad_x * 2.0).max(8.0);

    let title_scale = if inner_w >= 500.0 && lh >= 340.0 { 2.0 } else { 1.5 };
    let body_scale = if inner_w >= 520.0 && lh >= 340.0 {
        1.5
    } else if inner_w >= 360.0 {
        1.25
    } else {
        1.0
    };

    let title_line_h = 10.0 * title_scale;
    let body_line_h = 12.0 * body_scale;

    let title_text = truncate_ascii(
        &format!("SIMULATION FAULT (FRAME #{})", banner.frame),
        max_chars_for(inner_w, title_scale),
    );

    let body_max_chars = max_chars_for(inner_w, body_scale);
    let source_tag = if banner.is_mod { "MOD" } else { "BASE" };
    let module_ascii = sanitize_ascii_or_fallback(&banner.module, "<unknown>");
    let func_ascii = sanitize_ascii_or_fallback(&banner.function, "<unknown>");
    let loc_base = file_basename(&banner.file);
    let loc_ascii = sanitize_ascii_or_fallback(loc_base, "<unknown>");
    let msg_ascii = ascii_fault_summary(banner);

    let mut body_lines: Vec<(String, [f32; 4])> = vec![
        (
            truncate_ascii(&format!("KIND: {}", sanitize_ascii_or_fallback(banner.kind, "Fault")), body_max_chars),
            [1.0, 0.72, 0.72, 1.0],
        ),
        (
            truncate_ascii(&format!("SOURCE: {source_tag}  MODULE: {module_ascii}"), body_max_chars),
            [0.92, 0.94, 0.98, 1.0],
        ),
        (
            truncate_ascii(&format!("FUNC: {func_ascii}"), body_max_chars),
            [0.86, 0.90, 0.96, 1.0],
        ),
        (
            truncate_ascii(&format!("LOC: {loc_ascii}:{}:{}", banner.line, banner.col), body_max_chars),
            [0.86, 0.90, 0.96, 1.0],
        ),
        (
            truncate_ascii(&format!("MSG: {msg_ascii}"), body_max_chars),
            [0.98, 0.92, 0.76, 1.0],
        ),
        (
            truncate_ascii("WORLD ROLLED BACK TO FRAME START", body_max_chars),
            [0.72, 0.86, 1.0, 1.0],
        ),
    ];

    if banner.retry_count > 0 {
        body_lines.push((
            truncate_ascii(
                &format!("RETRY #{}: STOPPED AT SAME FAULT", banner.retry_count),
                body_max_chars,
            ),
            [1.0, 0.62, 0.42, 1.0],
        ));
    }

    let action_lines: Vec<String> = if banner.disableable_mod_path.is_some() {
        vec![
            truncate_ascii("[R] RETRY  [D] DISABLE MOD & RESTART", body_max_chars),
            truncate_ascii("[SHIFT+R] RESTART  [ESC] QUIT", body_max_chars),
        ]
    } else {
        let single = "[R] RETRY  [SHIFT+R] RESTART  [ESC] QUIT";
        if single.len() <= body_max_chars {
            vec![single.to_string()]
        } else {
            vec![
                truncate_ascii("[R] RETRY", body_max_chars),
                truncate_ascii("[SHIFT+R] RESTART  [ESC] QUIT", body_max_chars),
            ]
        }
    };

    let bar_h = 6.0_f32;
    let pad_top = 14.0_f32;
    let pad_bottom = 14.0_f32;
    let title_gap = 10.0_f32;
    let sep_gap = 10.0_f32;
    let desired_h = bar_h
        + pad_top
        + title_line_h
        + title_gap
        + (body_lines.len() as f32) * body_line_h
        + sep_gap
        + 1.0
        + sep_gap
        + (action_lines.len() as f32) * body_line_h
        + pad_bottom;
    let card_h = desired_h.min((lh - margin_y * 2.0).max(1.0)).max(1.0);
    let card_x = ((lw - card_w) * 0.5).clamp(0.0, (lw - card_w).max(0.0));
    let card_y = ((lh - card_h) * 0.5).clamp(0.0, (lh - card_h).max(0.0));

    // 3. 卡片背景与红色顶边栏
    frame.push_rect_2d(Rect2DCmd {
        x: card_x,
        y: card_y,
        w: card_w,
        h: card_h,
        color: [0.09, 0.10, 0.14, 0.96],
        tex: -1,
        uv: [0.0, 0.0, 1.0, 1.0],
    });
    let top_bar_h = bar_h.min(card_h);
    frame.push_rect_2d(Rect2DCmd {
        x: card_x,
        y: card_y,
        w: card_w,
        h: top_bar_h,
        color: [0.86, 0.22, 0.24, 1.0],
        tex: -1,
        uv: [0.0, 0.0, 1.0, 1.0],
    });

    // 4. 文本排布（严格限制在卡片底部内）
    let card_bottom = card_y + card_h;
    let text_x = card_x + pad_x;
    let mut cursor_y = card_y + top_bar_h + pad_top;

    if cursor_y + 8.0 * title_scale <= card_bottom {
        frame.push_text_2d(Text2DCmd {
            x: text_x,
            y: cursor_y,
            text: title_text,
            color: [1.0, 0.95, 0.95, 1.0],
            scale: title_scale,
        });
    }
    cursor_y += title_line_h + title_gap;

    for (line, color) in body_lines {
        if cursor_y + 8.0 * body_scale > card_bottom {
            break;
        }
        frame.push_text_2d(Text2DCmd {
            x: text_x,
            y: cursor_y,
            text: line,
            color,
            scale: body_scale,
        });
        cursor_y += body_line_h;
    }

    let sep_y = cursor_y + sep_gap * 0.5;
    if sep_y + 1.0 <= card_bottom {
        frame.push_rect_2d(Rect2DCmd {
            x: text_x,
            y: sep_y,
            w: inner_w.min((card_x + card_w - text_x).max(0.0)),
            h: 1.0,
            color: [0.30, 0.34, 0.44, 0.95],
            tex: -1,
            uv: [0.0, 0.0, 1.0, 1.0],
        });
    }
    cursor_y = sep_y + 1.0 + sep_gap * 0.8;

    for action in action_lines {
        if cursor_y + 8.0 * body_scale > card_bottom {
            break;
        }
        frame.push_text_2d(Text2DCmd {
            x: text_x,
            y: cursor_y,
            text: action,
            color: [0.68, 0.96, 0.78, 1.0],
            scale: body_scale,
        });
        cursor_y += body_line_h;
    }
}

fn max_chars_for(width_px: f32, scale: f32) -> usize {
    let char_w = 8.0 * scale;
    if char_w <= 0.0 {
        return 1;
    }
    ((width_px / char_w).floor() as usize).max(1)
}

fn file_basename(path: &str) -> &str {
    if path.is_empty() {
        return "<unknown>";
    }
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
}

fn sanitize_ascii(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let code = ch as u32;
        if (0x20..=0x7E).contains(&code) {
            out.push(ch);
        } else if ch.is_whitespace() {
            out.push(' ');
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn sanitize_ascii_or_fallback(input: &str, fallback: &str) -> String {
    let cleaned = sanitize_ascii(input);
    if cleaned.is_empty() { fallback.to_string() } else { cleaned }
}

fn ascii_fault_summary(banner: &FaultBanner) -> String {
    let kind_desc = match banner.kind {
        "DivideZero" => "Integer division by zero",
        "Overflow" => "Integer overflow",
        "InvalidLocation" => "Invalid location or unwrap on none",
        "Overlap" => "Overlapping mutable arguments",
        "OutOfBounds" => "Array index out of bounds",
        "MissingKey" => "Map key not found",
        "FuelExhausted" => "Mod frame fuel exhausted",
        "Abandoned" => "Frame budget exceeded",
        "ConstantCycle" => "Cyclic constant initialization",
        "Todo" => "Reached unimplemented todo",
        "Internal" => "Internal runtime error",
        _ => "Simulation runtime fault",
    };
    let ascii_detail = sanitize_ascii(&banner.message);
    let has_alnum = ascii_detail.chars().any(|c| c.is_ascii_alphanumeric());
    if has_alnum && !ascii_detail.eq_ignore_ascii_case(kind_desc) {
        format!("{kind_desc} ({ascii_detail})")
    } else {
        kind_desc.to_string()
    }
}

fn truncate_ascii(input: &str, max_chars: usize) -> String {
    let cleaned = sanitize_ascii(input);
    let count = cleaned.chars().count();
    if count <= max_chars {
        return cleaned;
    }
    if max_chars <= 3 {
        return cleaned.chars().take(max_chars).collect();
    }
    let mut out: String = cleaned.chars().take(max_chars - 3).collect();
    out.push_str("...");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn std_entries() -> Vec<SourceEntry> {
        vec![
            SourceEntry {
                path: "std/core.fox".into(),
                text: include_str!("../../../std/core.fox").into(),
                is_mod: false,
            },
            SourceEntry {
                path: "std/shell.fox".into(),
                text: include_str!("../../../std/shell.fox").into(),
                is_mod: false,
            },
            SourceEntry {
                path: "api/input.fox".into(),
                text: include_str!("../api/input.fox").into(),
                is_mod: false,
            },
        ]
    }

    #[test]
    fn mod_divide_zero_fault_retry_and_disable_restart() {
        let base_sim = r#"
module demo.base : sim; use std.game.*

struct StateState { ticks: i32 }; var state: StateState = default
phase update

system advance in update {
    state.ticks += 1
}
"#;
        let bad_mod = r#"
module demo.bad_mod : sim; use std.game.*
use demo.base.*

system boom in update {
    if state.ticks == 2 {
        let zero = state.ticks - 2
        let _x = 10 / zero
    }
}
"#;
        let mut sources = std_entries();
        sources.push(SourceEntry { path: "game/base.fox".into(), text: base_sim.into(), is_mod: false });
        sources.push(SourceEntry { path: "mods/bad_mod.fox".into(), text: bad_mod.into(), is_mod: true });

        let mut host = SessionHost::start(sources, None).expect("start host");

        // 第 0 帧：ticks 变为 1，正常推进
        assert!(matches!(host.step(vec![]), StepOutcome::Advanced { .. }));
        assert_eq!(host.session().frame(), 1);
        assert!(!host.is_faulted());

        // 第 1 帧：advance 后 ticks == 2，bad_mod 触发除零，整帧回滚停在第 1 帧帧首
        let banner = match host.step(vec![]) {
            StepOutcome::Faulted(b) => b,
            other => panic!("expected Faulted, got {other:?}"),
        };
        assert_eq!(banner.frame, 1);
        assert_eq!(banner.kind, "DivideZero");
        assert!(banner.is_mod);
        assert_eq!(banner.module, "demo.bad_mod");
        assert_eq!(banner.disableable_mod_path.as_deref(), Some("mods/bad_mod.fox"));
        assert_eq!(banner.retry_count, 0);
        assert_eq!(host.session().frame(), 1);
        assert!(host.is_faulted());

        // 故障态下再次 step 应返回 AlreadyFaulted
        assert_eq!(host.step(vec![]), StepOutcome::AlreadyFaulted);

        // 原样重试应仍停在同一处，并递增 retry_count 与写入 last_notice
        let retried1 = match host.retry() {
            RetryOutcome::StillFaulted(b) => b,
            other => panic!("expected StillFaulted, got {other:?}"),
        };
        assert_eq!(retried1.retry_count, 1);
        assert!(retried1.last_notice.as_deref().is_some_and(|s| s.contains("原样重试第 1 次")));

        let retried2 = match host.retry() {
            RetryOutcome::StillFaulted(b) => b,
            other => panic!("expected StillFaulted, got {other:?}"),
        };
        assert_eq!(retried2.retry_count, 2);

        // 停用故障模组并重开，能够顺利推进超过原故障帧（第 1 帧 -> 第 3 帧）
        let disabled = host.disable_faulting_mod_and_restart().expect("disable mod and restart");
        assert_eq!(disabled, "mods/bad_mod.fox");
        assert_eq!(host.disabled_mods(), &["mods/bad_mod.fox".to_string()]);
        assert!(!host.is_faulted());
        assert_eq!(host.session().frame(), 0);

        for expected_frame in 1..=3 {
            assert!(matches!(host.step(vec![]), StepOutcome::Advanced { .. }));
            assert_eq!(host.session().frame(), expected_frame);
        }
    }

    #[test]
    fn base_fault_cannot_disable_mod_but_can_restart() {
        let base_sim = r#"
module demo.base_crash : sim; use std.game.*

struct StateState { step_count: i32 }; var state: StateState = default
phase update

system crash in update {
    state.step_count += 1
    if state.step_count == 1 {
        let z = state.step_count - 1
        let _x = 42 / z
    }
}
"#;
        let mut sources = std_entries();
        sources.push(SourceEntry { path: "game/crash.fox".into(), text: base_sim.into(), is_mod: false });

        let mut host = SessionHost::start(sources, None).expect("start host");
        assert_eq!(host.retry(), RetryOutcome::NotFaulted);

        let banner = match host.step(vec![]) {
            StepOutcome::Faulted(b) => b,
            other => panic!("expected Faulted, got {other:?}"),
        };
        assert!(!banner.is_mod);
        assert_eq!(banner.disableable_mod_path, None);
        assert_eq!(banner.frame, 0);

        let err = host.disable_faulting_mod_and_restart().expect_err("base fault must not disable mod");
        assert!(err.contains("本体"));

        host.restart().expect("restart base session");
        assert!(!host.is_faulted());
        assert_eq!(host.session().frame(), 0);
    }

    #[test]
    fn incremental_output_and_save_log_never_duplicate() {
        let sim = r#"
module demo.logs : sim; use std.game.*
use std.shell
use std.shell.{SaveSlot, snapshot}

struct CounterState { n: i32 }; var counter: CounterState = default
phase update

system emit in update {
    counter.n += 1
    print(format(counter.n))
    let slot = SaveSlot.custom("main")
    with ticket = shell.save_ticket(slot) {
        shell.write_save(move ticket, slot, snapshot())
    }
}
"#;
        let mut sources = std_entries();
        sources.push(SourceEntry { path: "game/logs.fox".into(), text: sim.into(), is_mod: false });

        let mut host = SessionHost::start(sources, None).expect("start host");

        match host.step(vec![]) {
            StepOutcome::Advanced { new_output, new_log, view_errors } => {
                assert_eq!(new_output, vec!["1".to_string()]);
                assert_eq!(new_log.len(), 1);
                assert!(new_log[0].contains("已存档到「main」"), "log={:?}", new_log);
                assert!(view_errors.is_empty());
            }
            other => panic!("expected Advanced on frame 0, got {other:?}"),
        }

        match host.step(vec![]) {
            StepOutcome::Advanced { new_output, new_log, view_errors } => {
                assert_eq!(new_output, vec!["2".to_string()]);
                assert_eq!(new_log.len(), 1);
                assert!(new_log[0].contains("第 1 帧"), "log={:?}", new_log);
                assert!(view_errors.is_empty());
            }
            other => panic!("expected Advanced on frame 1, got {other:?}"),
        }
    }

    #[test]
    fn fault_overlay_fits_640x480_ascii_only_and_toggles_disable_hint() {
        let mod_banner = FaultBanner {
            frame: 42,
            kind: "DivideZero",
            message: "整数除以零".into(),
            module: "mod.bad_physics".into(),
            file: "/very/long/path/to/mods/bad_physics.fox".into(),
            line: 18,
            col: 13,
            function: "mod.bad_physics.step_gravity".into(),
            is_mod: true,
            disableable_mod_path: Some("mods/bad_physics.fox".into()),
            retry_count: 2,
            last_notice: Some("原样重试第 2 次仍停在同一处".into()),
        };

        let mut mod_frame = FrameCommands::default();
        append_fault_overlay(&mut mod_frame, 640.0, 480.0, &mod_banner);
        assert!(!mod_frame.rects_2d.is_empty());
        assert!(!mod_frame.texts_2d.is_empty());

        for r in &mod_frame.rects_2d {
            assert!(r.x >= 0.0 && r.y >= 0.0, "rect out of min bounds: {r:?}");
            assert!(r.w >= 0.0 && r.h >= 0.0, "rect negative size: {r:?}");
            assert!(r.x + r.w <= 640.0 + 1e-3, "rect exceeds width: {r:?}");
            assert!(r.y + r.h <= 480.0 + 1e-3, "rect exceeds height: {r:?}");
        }

        let mut joined_mod = String::new();
        for t in &mod_frame.texts_2d {
            for ch in t.text.chars() {
                let code = ch as u32;
                assert!(
                    (0x20..=0x7E).contains(&code) || ch == '\n',
                    "non-ASCII char {ch:?} in overlay text {:?}",
                    t.text
                );
            }
            let text_w = (t.text.chars().count() as f32) * 8.0 * t.scale;
            let text_h = 8.0 * t.scale;
            assert!(t.x >= 0.0 && t.x + text_w <= 640.0 + 1e-3, "text exceeds width: {t:?}");
            assert!(t.y >= 0.0 && t.y + text_h <= 480.0 + 1e-3, "text exceeds height: {t:?}");
            joined_mod.push_str(&t.text);
            joined_mod.push('\n');
        }
        assert!(joined_mod.contains("SIMULATION FAULT (FRAME #42)"));
        assert!(joined_mod.contains("WORLD ROLLED BACK TO FRAME START"));
        assert!(joined_mod.contains("RETRY #2: STOPPED AT SAME FAULT"));
        assert!(joined_mod.contains("[R] RETRY"));
        assert!(joined_mod.contains("[D] DISABLE MOD & RESTART"));
        assert!(joined_mod.contains("[SHIFT+R] RESTART"));
        assert!(joined_mod.contains("[ESC] QUIT"));

        let base_banner = FaultBanner {
            is_mod: false,
            disableable_mod_path: None,
            retry_count: 0,
            last_notice: None,
            ..mod_banner
        };
        let mut base_frame = FrameCommands::default();
        append_fault_overlay(&mut base_frame, 640.0, 480.0, &base_banner);
        let joined_base: String = base_frame.texts_2d.iter().map(|t| t.text.as_str()).collect::<Vec<_>>().join("\n");
        assert!(joined_base.contains("[R] RETRY"));
        assert!(!joined_base.contains("[D]"));
        assert!(!joined_base.contains("RETRY #"));

        // 终端诊断文本应包含中文关键字段
        let stderr_text = format_fault_stderr(&base_banner);
        assert!(stderr_text.contains("这一帧没有提交，世界停留在帧首"));
        assert!(!stderr_text.contains("[D]"));
    }

    #[test]
    fn declared_module_name_fallback_matches_mod_source() {
        let src = "// header\nmodule  foo.bar_baz : sim; use std.game.*\nphase p\n";
        assert_eq!(declared_module_name(src).as_deref(), Some("foo.bar_baz"));

        // 验证 file 与源码 path 不一致时，兜底按源码中的 `module <name>` 声明匹配
        let base_sim = "module demo.empty : sim; use std.game.*\nphase p\n";
        let mod_sim = "module demo.fallback_mod : sim\n";
        let mut sources = std_entries();
        sources.push(SourceEntry { path: "game/empty.fox".into(), text: base_sim.into(), is_mod: false });
        sources.push(SourceEntry { path: "mods/actual_path.fox".into(), text: mod_sim.into(), is_mod: true });
        let host = SessionHost::start(sources, None).expect("start host");
        assert_eq!(
            host.find_disableable_mod_path_for(true, "different/recorded/path.fox", "demo.fallback_mod")
                .as_deref(),
            Some("mods/actual_path.fox")
        );
        assert_eq!(
            host.find_disableable_mod_path_for(false, "mods/actual_path.fox", "demo.fallback_mod"),
            None
        );
    }

    #[test]
    fn additions_require_a_whole_group_and_never_copy_a_different_slots_world() {
        let root = std::env::temp_dir().join(format!("faux-added-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let src = |fields: &str, setup: &str| {
            let mut entries = std_entries();
            entries.push(SourceEntry {
                path: "demo/add.fox".into(), is_mod: false,
                text: format!("module demo.add : sim; use std.game.*\nstruct WalletState {{ gold:i32 }}; var wallet: WalletState = default\n{fields}\nphase update\nfn setup() {{wallet.gold=36\n{setup}}}\n"),
            });
            entries
        };
        let mut old = SessionHost::start(src("", ""), Some("demo.add.setup".into())).unwrap();
        old.set_save_dir(Some(root.clone()));
        old.save_slot("early").unwrap();
        let extra = "struct BenchState { count:i32 }; var bench: BenchState = default\nstruct UsedState { count:i32 }; var used: UsedState = default";
        let mut full = SessionHost::start(src(extra, "bench.count=21"), Some("demo.add.setup".into())).unwrap();
        full.set_save_dir(Some(root.clone()));
        full.save_slot("later").unwrap();
        let mut partial = SessionHost::start(src("struct BenchState {count:i32}; var bench: BenchState = default", ""), Some("demo.add.setup".into())).unwrap();
        partial.set_save_dir(Some(root.clone()));
        partial.save_slot("broken").unwrap();
        let additions: [String; 2] = ["demo.add.bench".into(), "demo.add.used".into()];
        for backend in [EngineBackend::Interp, EngineBackend::Vm, EngineBackend::Native] {
            let mut host = SessionHost::start_with_backend(
                src(extra, "bench.count=4"), Some("demo.add.setup".into()), backend, None,
            ).unwrap();
            host.set_save_dir(Some(root.clone()));
            assert!(host.load_save("early").is_err());
            assert!(host.save_additions(&[vec!["demo.add.bad".into()]]).is_err());
            assert!(host.save_additions(&[vec![additions[0].clone()], vec![additions[0].clone()]]).is_err());
            host.save_additions(&[additions.to_vec()]).unwrap();
            let expected = host.save_slot("initial").unwrap();
            assert!(host.load_save("later").unwrap().warnings.is_empty());
            assert!(host.load_save("broken").is_err());
            assert!(!host.load_save("early").unwrap().warnings.is_empty());
            let saved = host.save_slot("restored").unwrap();
            let snapshot = |path: &Path| {
                let data = faux::save::read_save_file(path).unwrap();
                data.resources.into_iter().map(|r| (r.name, r.value)).collect::<std::collections::BTreeMap<_, _>>()
            };
            assert_eq!(snapshot(&expected), snapshot(&saved));
            host.save_additions(&[vec![additions[0].clone()],vec![additions[1].clone()]]).unwrap();
            assert!(!host.load_save("broken").unwrap().warnings.is_empty());
            host.rewind(&partial.bookmark().unwrap()).unwrap();
            let from_partial=host.save_slot("partial").unwrap();
            assert_ne!(snapshot(&expected), snapshot(&from_partial));
            host.rewind(&old.bookmark().unwrap()).unwrap();
            let from_early=host.save_slot("previous").unwrap();
            assert_eq!(snapshot(&expected), snapshot(&from_early));
            host.save_additions(&[vec![additions[1].clone()],vec![additions[0].clone()]]).unwrap();
            assert!(host.load_save("broken").is_err());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn disk_save_load_restores_resources_entities_and_preserves_save_dir_on_restart() {
        let sim = r#"
module demo.disk_save : sim; use std.game.*
use std.shell
use std.shell.{SaveSlot, snapshot}

struct Hero { hp: i32, name: Text }; impl Component for Hero {}
struct StateState { score: i32, hero_hp: i32, hero_count: i32, crash_next: bool }; var state: StateState = default
phase update

fn setup() {
    let _hero = spawn(Hero { hp: 100, name: "Aoi" })
    state.score = 10
}

system step_world in update {
    if state.crash_next {
        let zero = 0
        let _boom = 1 / zero
    }
    state.score += 5
    var count = 0
    var last_hp = 0
    for (_, h) in query1::<&Hero>() {
        h.hp -= 3
        last_hp = h.hp
        count += 1
    }
    state.hero_hp = last_hp
    state.hero_count = count
    if state.score == 20 {
        let slot = SaveSlot.custom("main")
        with ticket = shell.save_ticket(slot) {
            shell.write_save(move ticket, slot, snapshot())
        }
    }
}
"#;
        let mut sources = std_entries();
        sources.push(SourceEntry { path: "game/disk_save.fox".into(), text: sim.into(), is_mod: false });

        let save_dir = std::env::temp_dir().join(format!(
            "faux-wgpu-host-save-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));

        let mut host = SessionHost::start(sources.clone(), Some("demo.disk_save.setup".into()))
            .expect("start host");
        host.set_save_dir(Some(save_dir.clone()));
        assert_eq!(host.save_dir(), Some(save_dir.as_path()));
        assert_eq!(host.session().save_dir(), Some(save_dir.as_path()));

        // 第 0 帧：score=15, hp=97；第 1 帧：score=20, hp=94 并通过 write_save 落盘到 main
        assert!(matches!(host.step(vec![]), StepOutcome::Advanced { .. }));
        match host.step(vec![]) {
            StepOutcome::Advanced { new_log, .. } => {
                assert_eq!(new_log.len(), 1);
                assert!(new_log[0].contains("已存档到「main」"), "log={:?}", new_log);
            }
            other => panic!("expected Advanced, got {other:?}"),
        }

        let main_file = save_dir.join(format!("main{SAVE_FILE_EXTENSION}"));
        assert!(main_file.is_file(), "expected save file at {}", main_file.display());
        let saved_state = host.session().resource("state").unwrap().clone();
        let saved_data_after_step = host.session().export_save().expect("export save after step");
        assert_eq!(host.session().frame(), 2);

        // 新建 SessionHost 并按槽名加载 main（world.snapshot() 在第 1 帧系统内拍摄），验证资源与实体完全一致
        let mut restored = SessionHost::start(sources.clone(), Some("demo.disk_save.setup".into()))
            .expect("start restored host");
        restored.set_save_dir(Some(save_dir.clone()));
        let report = restored.load_save("main").expect("load slot main");
        assert_eq!(report.frame, 1);
        assert!(report.warnings.is_empty(), "warnings={:?}", report.warnings);
        assert_eq!(restored.session().frame(), 1);
        assert_eq!(restored.session().resource("state"), Some(&saved_state));
        let restored_snapshot = restored.session().snapshot();
        assert!(restored_snapshot.contains("\"hp\":94"), "snapshot={restored_snapshot}");
        assert!(restored_snapshot.contains("\"name\":\"Aoi\""), "snapshot={restored_snapshot}");

        // 推进一帧，验证实体组件与资源在读档后连续推进
        assert!(matches!(restored.step(vec![]), StepOutcome::Advanced { .. }));
        let state_json = restored.session().value_json(restored.session().resource("state").unwrap());
        assert!(state_json.contains("\"score\":25"), "state={state_json}");
        assert!(state_json.contains("\"hero_hp\":91"), "state={state_json}");
        assert!(state_json.contains("\"hero_count\":1"), "state={state_json}");

        // 通过 save_slot("snap2") 写出帧提交后的完整状态，并按文件路径直接读档验证 SaveData 完全一致
        let snap2_file = host.save_slot("snap2").expect("save_slot snap2");
        assert!(snap2_file.is_file());
        let mut by_path = SessionHost::start(sources.clone(), Some("demo.disk_save.setup".into()))
            .expect("start by_path host");
        let report_path = by_path
            .load_save(snap2_file.to_str().unwrap())
            .expect("load by file path");
        assert_eq!(report_path.frame, 2);
        assert_eq!(
            by_path.session().export_save().expect("export restored save"),
            saved_data_after_step
        );

        // restart() 后应保留 save_dir，且可继续 save_slot / load_save
        restored.restart().expect("restart host");
        assert_eq!(restored.save_dir(), Some(save_dir.as_path()));
        assert_eq!(restored.session().save_dir(), Some(save_dir.as_path()));
        assert_eq!(restored.session().frame(), 0);
        let quick_path = restored.save_slot("quicksave").expect("save_slot after restart");
        assert!(quick_path.is_file());

        // 验证故障态下读档可清空 fault_banner 并恢复运行，且 stderr 故障说明带 [F9] 提示
        let crash_sim = r#"
module demo.disk_save_fault : sim; use std.game.*
struct StateState { ticks: i32 }; var state: StateState = default
phase update
system step_it in update {
    state.ticks += 1
    if state.ticks == 2 {
        let z = state.ticks - 2
        let _x = 1 / z
    }
}
"#;
        let mut fault_sources = std_entries();
        fault_sources.push(SourceEntry {
            path: "game/fault.fox".into(),
            text: crash_sim.into(),
            is_mod: false,
        });
        let mut fault_host = SessionHost::start(fault_sources, None).expect("start fault host");
        fault_host.set_save_dir(Some(save_dir.clone()));
        assert!(matches!(fault_host.step(vec![]), StepOutcome::Advanced { .. }));
        fault_host.save_slot("quicksave").expect("save quicksave before fault");
        let banner = match fault_host.step(vec![]) {
            StepOutcome::Faulted(b) => b,
            other => panic!("expected Faulted, got {other:?}"),
        };
        assert!(fault_host.is_faulted());
        let with_f9 = format_fault_stderr_with_options(&banner, true);
        let without_f9 = format_fault_stderr_with_options(&banner, false);
        assert!(with_f9.contains("[F9] 读取 quicksave"), "stderr={with_f9}");
        assert!(!without_f9.contains("[F9]"), "stderr={without_f9}");

        let recovered = fault_host.load_save("quicksave").expect("load quicksave from fault");
        assert_eq!(recovered.frame, 1);
        assert!(!fault_host.is_faulted());

        let _ = std::fs::remove_dir_all(&save_dir);
    }
}
