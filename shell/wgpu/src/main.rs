//! Faux 跨平台原生 GPU 外壳（`faux-wgpu`）。
//! 支持窗口交互运行（winit + wgpu）与无头 GPU 离屏渲染导出 PNG（`--headless-png`）。

use faux_wgpu::{host, protocol, renderer, sound, tier2};

use host::{
    RetryOutcome, SessionHost, SourceEntry, StepOutcome, append_fault_overlay, format_fault_stderr,
    format_fault_stderr_with_options,
};
use protocol::{HostInput, filter_text_input};
use renderer::GpuRenderer;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;
use tier2::EngineBackend;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{DeviceEvent, DeviceId, ElementState, Ime, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum PresentModeArg {
    #[default]
    Vsync,
    Mailbox,
    Immediate,
}

impl PresentModeArg {
    fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "vsync" => Ok(Self::Vsync),
            "mailbox" => Ok(Self::Mailbox),
            "immediate" => Ok(Self::Immediate),
            other => Err(format!(
                "无效的 --present-mode 值 `{other}`，仅支持 vsync / mailbox / immediate"
            )),
        }
    }

    fn resolve(self, supported: &[wgpu::PresentMode]) -> wgpu::PresentMode {
        match self {
            Self::Vsync => wgpu::PresentMode::AutoVsync,
            Self::Mailbox => {
                if supported.contains(&wgpu::PresentMode::Mailbox) {
                    wgpu::PresentMode::Mailbox
                } else {
                    wgpu::PresentMode::AutoNoVsync
                }
            }
            Self::Immediate => {
                if supported.contains(&wgpu::PresentMode::Immediate) {
                    wgpu::PresentMode::Immediate
                } else {
                    wgpu::PresentMode::AutoNoVsync
                }
            }
        }
    }
}

struct CliArgs {
    sources: Vec<(String, bool)>,
    setup: Option<String>,
    backend: EngineBackend,
    aot_cache: Option<PathBuf>,
    export_aot_bundle: Option<PathBuf>,
    aot_bundle: Option<PathBuf>,
    present_mode: PresentModeArg,
    title: String,
    width: u32,
    height: u32,
    frames: u64,
    headless_png: Option<PathBuf>,
    sound_wav: Option<PathBuf>,
    step: f64,
    scale: f32,
    gpu_times: bool,
    shots: Option<(u64, u64)>,
    packs: faux_wgpu::assets::Packs,
    asset_root: PathBuf,
    save_dir: Option<PathBuf>,
    load_save: Option<String>,
    fps_cursor: bool,
    /// 哪一帧送入什么输入。
    send_inputs: Vec<(u64, String)>,
}

const USAGE: &str = "用法：
    faux-wgpu <源文件>… [--mod <模组.fx>]… [选项]
    faux-wgpu --aot-bundle <目录> [选项]
        --call <模块.函数>              开局先调用的函数
        --backend <interp|vm|native>    执行引擎后端（默认 interp）
        --aot-cache <目录>              native 后端 AOT 动态库缓存目录（默认系统临时目录 faux-wgpu-aot-cache）
        --export-aot-bundle <目录>      编译并导出零源码、零 clang 的 AOT 预编译制品包后退出
        --aot-bundle <目录>             零源码、零 clang 直接加载 AOT 预编译制品包运行
        --present-mode <模式>           窗口呈现模式：vsync（默认）/ mailbox / immediate
        --title <标题>                  窗口标题（默认 Faux）
        --width <像素>                  窗口或输出宽度（默认 960）
        --height <像素>                 窗口或输出高度（默认 600）
        --pack <名称=目录>              初始化时只读挂载，可重复，按参数顺序枚举
        --asset-root <目录>             贴图和采样的资源根目录（默认当前目录）
        --save-dir <目录>               磁盘存档沙盒目录（窗口模式启用 F5 存盘 / F9 读档，支持所有后端）
        --load-save <槽名或文件>        开局从槽名或存档文件恢复状态（支持所有后端）
        --fps-cursor                    启用第一人称光标锁定模式（点击锁定、ESC 解锁、再按 ESC 退出）
        --headless-png <文件>           不弹窗，用真实 GPU 离屏推进并导出 PNG
        --sound-wav <文件>              离屏模式下把这些帧的声音离线合成为 WAV
        --frames <帧数>                 离屏模式推进的帧数（默认 10）
        --step <秒>                     离屏模式每帧推进的秒数（默认 0.05）
        --scale <倍数>                  离屏模式一个逻辑像素占几个物理像素（默认 1，手机一般是 3）
        --gpu-times                     离屏模式最后把末帧连画许多遍，报告各绘制通道 GPU 毫秒数的中位数
        --shots <起始帧>:<间隔>         离屏模式沿途连拍，文件名在 --headless-png 后面加上帧号
        --send-input <[帧:]JSON>        离屏模式在某一帧（默认第 0 帧）注入的 InputEvent，如 30:{\"Key\":[\"KeyE\",true]}（可重复）";

/// `帧:JSON`；不写帧号就是第 0 帧。JSON 对象不会以数字加冒号开头。
fn timed_input(raw: String) -> (u64, String) {
    match raw.split_once(':').and_then(|(frame, input)| Some((frame.parse().ok()?, input.to_owned()))) {
        Some(timed) => timed,
        None => (0, raw),
    }
}

fn parse_args() -> Result<CliArgs, String> {
    parse_args_from(std::env::args().skip(1))
}

fn parse_args_from(args: impl IntoIterator<Item = String>) -> Result<CliArgs, String> {
    let mut args = args.into_iter();
    let mut cli = CliArgs {
        sources: Vec::new(),
        setup: None,
        backend: EngineBackend::Interp,
        aot_cache: None,
        export_aot_bundle: None,
        aot_bundle: None,
        present_mode: PresentModeArg::Vsync,
        title: "Faux".into(),
        width: 960,
        height: 600,
        frames: 10,
        headless_png: None,
        sound_wav: None,
        step: HEADLESS_STEP,
        scale: 1.,
        gpu_times: false,
        shots: None,
        packs: Default::default(),
        asset_root: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        save_dir: None,
        load_save: None,
        fps_cursor: false,
        send_inputs: Vec::new(),
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "--mod" => {
                let p = args.next().ok_or("--mod 缺少文件路径")?;
                cli.sources.push((p, true));
            }
            "--call" => cli.setup = Some(args.next().ok_or("--call 缺少函数名")?),
            "--backend" => {
                let raw = args.next().ok_or("--backend 缺少后端名称（interp/vm/native）")?;
                cli.backend = EngineBackend::parse(&raw)?;
            }
            "--aot-cache" => {
                cli.aot_cache = Some(PathBuf::from(args.next().ok_or("--aot-cache 缺少目录路径")?));
            }
            "--export-aot-bundle" => {
                cli.export_aot_bundle = Some(PathBuf::from(
                    args.next().ok_or("--export-aot-bundle 缺少输出目录路径")?,
                ));
            }
            "--aot-bundle" => {
                cli.aot_bundle = Some(PathBuf::from(
                    args.next().ok_or("--aot-bundle 缺少制品包目录路径")?,
                ));
            }
            "--present-mode" => {
                let raw = args
                    .next()
                    .ok_or("--present-mode 缺少模式名称（vsync/mailbox/immediate）")?;
                cli.present_mode = PresentModeArg::parse(&raw)?;
            }
            "--title" => cli.title = args.next().ok_or("--title 缺少标题")?,
            "--width" => cli.width = args.next().ok_or("--width 缺少数值")?.parse().map_err(|_| "无效 width")?,
            "--height" => cli.height = args.next().ok_or("--height 缺少数值")?.parse().map_err(|_| "无效 height")?,
            "--frames" => cli.frames = args.next().ok_or("--frames 缺少数值")?.parse().map_err(|_| "无效 frames")?,
            "--step" => {
                cli.step = args.next().ok_or("--step 缺少秒数")?.parse().map_err(|_| "无效 step")?;
                if !(cli.step > 0. && cli.step <= 1.) {
                    return Err("--step 应当在 0 到 1 秒之间".into());
                }
            }
            "--scale" => {
                cli.scale = args.next().ok_or("--scale 缺少倍数")?.parse().map_err(|_| "无效 scale")?;
                if !(cli.scale >= 0.5 && cli.scale <= 8.) {
                    return Err("--scale 应当在 0.5 到 8 之间".into());
                }
            }
            "--gpu-times" => cli.gpu_times = true,
            "--shots" => {
                let text = args.next().ok_or("--shots 缺少 <起始帧>:<间隔>")?;
                let (from, every) = text.split_once(':').ok_or("--shots 应写成 <起始帧>:<间隔>")?;
                let from = from.parse().map_err(|_| "无效 shots")?;
                let every = every.parse().ok().filter(|n| *n > 0).ok_or("无效 shots")?;
                cli.shots = Some((from, every));
            }
            "--pack" => {
                let mount = args.next().ok_or("--pack 缺少 名称=目录")?;
                let (name, path) = mount.split_once('=').ok_or("--pack 格式为 名称=目录")?;
                cli.packs.mount(name, std::path::Path::new(path))?;
            }
            "--asset-root" => cli.asset_root = PathBuf::from(args.next().ok_or("--asset-root 缺少路径")?),
            "--save-dir" => cli.save_dir = Some(PathBuf::from(args.next().ok_or("--save-dir 缺少目录路径")?)),
            "--load-save" => cli.load_save = Some(args.next().ok_or("--load-save 缺少槽名或文件路径")?),
            "--fps-cursor" => cli.fps_cursor = true,
            "--headless-png" => cli.headless_png = Some(PathBuf::from(args.next().ok_or("--headless-png 缺少路径")?)),
            "--sound-wav" => cli.sound_wav = Some(PathBuf::from(args.next().ok_or("--sound-wav 缺少路径")?)),
            "--send-input" => cli.send_inputs.push(timed_input(args.next().ok_or("--send-input 缺少 JSON 事件")?)),
            other => cli.sources.push((other.into(), false)),
        }
    }
    if cli.sound_wav.is_some() && cli.headless_png.is_none() {
        return Err("--sound-wav 要和 --headless-png 一起使用".into());
    }
    if cli.export_aot_bundle.is_some() && cli.aot_bundle.is_some() {
        return Err("不能同时指定 --export-aot-bundle 与 --aot-bundle".into());
    }
    if cli.aot_bundle.is_some() {
        if !cli.sources.is_empty() {
            return Err("--aot-bundle 模式直接加载预编译制品包，不需要传入 .fx 源文件".into());
        }
    } else if cli.sources.is_empty() {
        return Err(USAGE.into());
    }
    Ok(cli)
}

fn read_source_entries(sources: &[(String, bool)]) -> Result<Vec<SourceEntry>, String> {
    let mut entries = Vec::with_capacity(sources.len());
    for (path, is_mod) in sources {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        entries.push(SourceEntry { path: path.clone(), text, is_mod: *is_mod });
    }
    Ok(entries)
}

fn load_host(cli: &CliArgs) -> Result<SessionHost, String> {
    let mut host = if let Some(bundle_dir) = &cli.aot_bundle {
        SessionHost::start_bundle_with_packs(
            bundle_dir.clone(), cli.setup.clone(), cli.save_dir.clone(),
            cli.load_save.is_some() && cli.setup.is_none(), cli.packs.clone(),
        )?
    } else {
        let entries = read_source_entries(&cli.sources)?;
        let mut host = SessionHost::start_with_packs(
            entries,
            cli.setup.clone(),
            cli.backend,
            cli.aot_cache.clone(),
            cli.packs.clone(),
        )?;
        if let Some(dir) = &cli.save_dir {
            host.set_save_dir(Some(dir.clone()));
        }
        host
    };
    host.set_asset_root(cli.asset_root.clone());
    if let Some(target) = &cli.load_save {
        let report = host
            .load_save(target)
            .map_err(|err| format!("读取存档 `{target}` 失败：{err}"))?;
        eprintln!("faux-wgpu: 已读取存档 `{target}`（恢复到第 {} 帧）。", report.frame);
        for warning in &report.warnings {
            eprintln!("faux-wgpu: 读档告警：{warning}");
        }
    }
    Ok(host)
}

fn flush_step_logs(new_output: &[String], new_log: &[String], view_errors: &[String]) {
    for line in new_output {
        println!("{line}");
    }
    for line in new_log {
        println!("{line}");
    }
    for err in view_errors {
        eprintln!("{err}");
    }
}

fn request_adapter_with_fallback(
    instance: &wgpu::Instance,
    compatible_surface: Option<&wgpu::Surface<'_>>,
) -> Option<wgpu::Adapter> {
    pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface,
        force_fallback_adapter: false,
    }))
    .or_else(|| {
        eprintln!("faux-wgpu: 未找到硬件 GPU 适配器，自动回退软件适配器（fallback）");
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface,
            force_fallback_adapter: true,
        }))
    })
}

/// 离屏模式每帧推进的秒数。
const HEADLESS_STEP: f64 = 0.05;

/// 逐帧的通道计时汇总成中位数；通道按名字对齐，缺席的帧不计。
fn report_gpu_times(frames: &[(f64, Vec<(&'static str, f64)>)]) {
    let median = |mut values: Vec<f64>| {
        values.sort_by(f64::total_cmp);
        values.get(values.len() / 2).copied().unwrap_or(0.)
    };
    let mut names: Vec<&str> = vec![];
    for name in frames.iter().flat_map(|(_, passes)| passes).map(|(name, _)| *name) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let all = median(frames.iter().map(|(all, _)| *all).collect());
    let mut line = format!("faux-wgpu: GPU 中位数 {all:.2}ms（末帧连画 {} 遍）", frames.len());
    for name in names {
        let one = |passes: &Vec<(&str, f64)>| passes.iter().filter(|p| p.0 == name).map(|p| p.1).sum::<f64>();
        line += &format!("，{name} {:.2}", median(frames.iter().map(|(_, passes)| one(passes)).collect()));
    }
    println!("{line}");
}

fn run_headless(cli: &CliArgs, out_path: &Path) -> Result<(), String> {
    let total_start = Instant::now();
    let mut host = load_host(cli)?;
    let total_frames = cli.frames.max(1);

    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter = request_adapter_with_fallback(&instance, None)
        .ok_or("未找到可用的 GPU 适配器（Metal / Vulkan / DX12 及软件回退均不可用）")?;
    let (device, queue) = pollster::block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            required_features: if cli.gpu_times {
                adapter.features() & wgpu::Features::TIMESTAMP_QUERY
            } else {
                wgpu::Features::empty()
            },
            ..Default::default()
        },
        None,
    ))
        .map_err(|e| format!("创建 GPU 设备失败: {e}"))?;

    let mut gpu = GpuRenderer::new(
        device,
        queue,
        wgpu::TextureFormat::Rgba8Unorm,
        cli.width,
        cli.height,
        cli.width as f32 / cli.scale,
        cli.height as f32 / cli.scale,
    );
    let logical = [cli.width, cli.height].map(|v| (v as f32 / cli.scale).round() as i32);
    let (offscreen_tex, offscreen_view) = gpu.create_offscreen_target();

    let mut step_total_ns: u128 = 0;
    let mut collect_total_ns: u128 = 0;
    let mut gpu_total_ns: u128 = 0;
    let mut last_frame_cmds = protocol::FrameCommands::default();

    let mut recorder = cli.sound_wav.as_ref().map(|_| sound::Recorder::default());
    for frame_idx in 0..total_frames {
        let prefix = if frame_idx == 0 {
            vec![HostInput::Resize(logical[0], logical[1])]
        } else {
            Vec::new()
        };
        let raw_inputs = cli.send_inputs.iter().filter(|(frame, _)| *frame == frame_idx).map(|(_, input)| input.clone()).collect::<Vec<_>>();
        let suffix = [HostInput::Tick(cli.step)];

        let t_step = Instant::now();
        let outcome = host.step_headless_inputs(&prefix, &raw_inputs, &suffix)?;
        step_total_ns += t_step.elapsed().as_nanos();

        match outcome {
            StepOutcome::Advanced { new_output, new_log, view_errors } => {
                flush_step_logs(&new_output, &new_log, &view_errors);
            }
            StepOutcome::Faulted(banner) => {
                eprintln!("{}", format_fault_stderr(&banner));
                return Err(format!(
                    "第 {} 帧模拟域运行故障：{} ({}:{})",
                    banner.frame, banner.message, banner.file, banner.line
                ));
            }
            StepOutcome::AlreadyFaulted => {
                return Err("会话已处于故障状态".into());
            }
        }

        if let Some(recorder) = &mut recorder {
            recorder.frame(&host.collect_sound(), cli.step);
        }

        let t_collect = Instant::now();
        let frame_cmds = host.collect_frame();
        collect_total_ns += t_collect.elapsed().as_nanos();

        let t_gpu = Instant::now();
        gpu.render_to_view(&offscreen_view, &frame_cmds, &cli.asset_root);
        gpu.device.poll(wgpu::Maintain::Poll);
        gpu_total_ns += t_gpu.elapsed().as_nanos();

        if let Some((from, every)) = cli.shots
            && frame_idx + 1 >= from
            && (frame_idx + 1 - from) % every == 0
        {
            let name = out_path.file_stem().unwrap_or_default().to_string_lossy();
            gpu.readback_texture_to_png(&offscreen_tex, &out_path.with_file_name(format!("{name}-{:04}.png", frame_idx + 1)))?;
        }

        last_frame_cmds = frame_cmds;
    }

    gpu.readback_texture_to_png(&offscreen_tex, out_path)?;
    if let (Some(recorder), Some(path)) = (&recorder, &cli.sound_wav) {
        recorder.save(path).map_err(|e| format!("写入 {} 失败：{e}", path.display()))?;
    }
    if cli.gpu_times {
        // 连续画才能让 GPU 升到正常频率，逐帧穿插着 CPU 量会偏慢好几倍。
        gpu.benchmark(true);
        let mut gpu_times = vec![];
        for _ in 0..300 {
            gpu.render_to_view(&offscreen_view, &last_frame_cmds, &cli.asset_root);
            gpu_times.extend(gpu.gpu_passes());
        }
        let gpu_times = &gpu_times[gpu_times.len() / 3..];
        report_gpu_times(gpu_times);
    }
    let total_elapsed_ms = total_start.elapsed().as_secs_f64() * 1000.0;
    let frames_f = total_frames as f64;
    let step_avg_ms = (step_total_ns as f64 / 1e6) / frames_f;
    let collect_avg_ms = (collect_total_ns as f64 / 1e6) / frames_f;
    let gpu_avg_ms = (gpu_total_ns as f64 / 1e6) / frames_f;
    let frame_avg_ms = step_avg_ms + collect_avg_ms + gpu_avg_ms;

    let timing_summary = if let Some(t2) = host.tier2_step_timing()
        && t2.frames > 0
    {
        let t2_f = t2.frames as f64;
        let sim_avg_ms = (t2.sim_ns as f64 / 1e6) / t2_f;
        let view_avg_ms = (t2.view_ns as f64 / 1e6) / t2_f;
        format!(
            "sim={sim_avg_ms:.2}ms/f, view={view_avg_ms:.2}ms/f, collect={collect_avg_ms:.2}ms/f, gpu={gpu_avg_ms:.2}ms/f, 合计={frame_avg_ms:.2}ms/f"
        )
    } else {
        format!(
            "step_sim+view={step_avg_ms:.2}ms/f, collect={collect_avg_ms:.2}ms/f, gpu={gpu_avg_ms:.2}ms/f, 合计={frame_avg_ms:.2}ms/f"
        )
    };

    println!(
        "faux-wgpu headless [{}]: {} 帧, {} 个动态 3D 盒体, {} 个静态网格, {} 个 2D 矩形, 后处理={}, 分项耗时({}), 总耗时 {:.2}ms -> {}",
        host.backend(),
        total_frames,
        last_frame_cmds.boxes.len(),
        last_frame_cmds.draw_meshes.len(),
        last_frame_cmds.rects_2d.len(),
        last_frame_cmds.post_shader.as_ref().map(|p| p.name.as_str()).unwrap_or("none"),
        timing_summary,
        total_elapsed_ms,
        out_path.display()
    );
    Ok(())
}

struct WindowedApp {
    cli: CliArgs,
    host: SessionHost,
    window: Option<Arc<Window>>,
    surface: Option<wgpu::Surface<'static>>,
    surface_config: Option<wgpu::SurfaceConfiguration>,
    gpu: Option<GpuRenderer>,
    pending_inputs: Vec<HostInput>,
    last_frame: Instant,
    last_cursor: Option<(f64, f64)>,
    dragging: bool,
    scale_factor: f64,
    cursor_locked: bool,
    game_wants_lock: Option<bool>,
    minimized: bool,
    modifiers: ModifiersState,
    speaker: sound::Speaker,
}

impl WindowedApp {
    fn new(cli: CliArgs) -> Result<Self, String> {
        let host = load_host(&cli)?;
        Ok(Self {
            cli,
            host,
            window: None,
            surface: None,
            surface_config: None,
            gpu: None,
            pending_inputs: Vec::new(),
            last_frame: Instant::now(),
            last_cursor: None,
            dragging: false,
            scale_factor: 1.0,
            cursor_locked: false,
            game_wants_lock: None,
            minimized: false,
            modifiers: ModifiersState::empty(),
            speaker: sound::Speaker::default(),
        })
    }

    fn quick_load(&mut self) {
        match self.host.load_save("quicksave") {
            Ok(report) => {
                if let Some(gpu) = &mut self.gpu {
                    gpu.clear_mesh_cache();
                }
                self.game_wants_lock = None;
                self.pending_inputs.clear();
                let (lw, lh) = self.current_logical_dims();
                self.push_event(HostInput::Resize(lw, lh));
                eprintln!(
                    "faux-wgpu: 已读取存档 `quicksave`（恢复到第 {} 帧）。",
                    report.frame
                );
                for warning in &report.warnings {
                    eprintln!("faux-wgpu: 读档告警：{warning}");
                }
            }
            Err(err) => {
                eprintln!("faux-wgpu: 读取存档 `quicksave` 失败：{err}");
            }
        }
    }

    fn push_event(&mut self, event: HostInput) {
        self.pending_inputs.push(event);
    }

    fn logical_dims(phys_w: u32, phys_h: u32, scale: f64) -> (i32, i32) {
        let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
        let lw = ((phys_w as f64) / scale).round().max(1.0) as i32;
        let lh = ((phys_h as f64) / scale).round().max(1.0) as i32;
        (lw, lh)
    }

    fn current_logical_dims(&self) -> (i32, i32) {
        let (phys_w, phys_h) = if let Some(cfg) = &self.surface_config {
            (cfg.width.max(1), cfg.height.max(1))
        } else if let Some(window) = &self.window {
            let sz = window.inner_size();
            (sz.width.max(1), sz.height.max(1))
        } else {
            (self.cli.width.max(1), self.cli.height.max(1))
        };
        Self::logical_dims(phys_w, phys_h, self.scale_factor)
    }

    fn logical_pos(&self, phys_x: f64, phys_y: f64) -> (f64, f64) {
        let scale = if self.scale_factor.is_finite() && self.scale_factor > 0.0 {
            self.scale_factor
        } else {
            1.0
        };
        (phys_x / scale, phys_y / scale)
    }

    fn lock_cursor(&mut self) {
        if let Some(window) = &self.window {
            let grabbed = window
                .set_cursor_grab(CursorGrabMode::Locked)
                .or_else(|_| window.set_cursor_grab(CursorGrabMode::Confined))
                .is_ok();
            if grabbed {
                window.set_cursor_visible(false);
                self.cursor_locked = true;
            }
        }
    }

    fn unlock_cursor(&mut self) {
        if let Some(window) = &self.window {
            let _ = window.set_cursor_grab(CursorGrabMode::None);
            window.set_cursor_visible(true);
        }
        self.cursor_locked = false;
    }
}

impl ApplicationHandler for WindowedApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(self.cli.title.clone())
            .with_inner_size(LogicalSize::new(self.cli.width, self.cli.height));
        let window = Arc::new(event_loop.create_window(attrs).expect("create window"));
        window.set_ime_allowed(true);
        let size = window.inner_size();
        let scale = window.scale_factor();
        self.scale_factor = scale;
        let phys_w = size.width.max(1);
        let phys_h = size.height.max(1);
        let (lw, lh) = Self::logical_dims(phys_w, phys_h, scale);

        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let surface = instance.create_surface(window.clone()).expect("create surface");
        let adapter = request_adapter_with_fallback(&instance, Some(&surface))
            .expect("find GPU adapter (hardware or fallback)");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default(), None))
            .expect("create GPU device");

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .unwrap_or(caps.formats[0]);
        let present_mode = self.cli.present_mode.resolve(&caps.present_modes);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: phys_w,
            height: phys_h,
            present_mode,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let gpu = GpuRenderer::new(device, queue, format, config.width, config.height, lw as f32, lh as f32);
        self.gpu = Some(gpu);
        self.surface_config = Some(config);
        self.surface = Some(surface);
        self.window = Some(window);
        self.last_frame = Instant::now();
        self.push_event(HostInput::Resize(lw, lh));
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: DeviceId,
        event: DeviceEvent,
    ) {
        if !self.host.is_faulted()
            && self.cli.fps_cursor
            && self.cursor_locked
            && let DeviceEvent::MouseMotion { delta: (dx, dy) } = event
        {
            let sx = dx * 0.0025;
            let sy = dy * 0.0025;
            self.push_event(HostInput::PointerDelta(sx, sy));
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::ModifiersChanged(new_modifiers) => {
                self.modifiers = new_modifiers.state();
            }
            WindowEvent::Focused(false) => {
                if self.cursor_locked {
                    self.unlock_cursor();
                }
            }
            WindowEvent::Resized(new_size) => {
                if new_size.width == 0 || new_size.height == 0 {
                    self.minimized = true;
                    return;
                }
                self.minimized = false;
                if let Some(window) = &self.window {
                    self.scale_factor = window.scale_factor();
                }
                let phys_w = new_size.width;
                let phys_h = new_size.height;
                let (lw, lh) = Self::logical_dims(phys_w, phys_h, self.scale_factor);
                if let (Some(surface), Some(cfg), Some(gpu)) =
                    (&self.surface, &mut self.surface_config, &mut self.gpu)
                {
                    cfg.width = phys_w;
                    cfg.height = phys_h;
                    surface.configure(&gpu.device, cfg);
                    gpu.resize(cfg.width, cfg.height, lw as f32, lh as f32);
                }
                if !self.host.is_faulted() {
                    self.push_event(HostInput::Resize(lw, lh));
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.scale_factor = scale_factor;
                if self.minimized {
                    return;
                }
                let (phys_w, phys_h) = if let Some(cfg) = &self.surface_config {
                    (cfg.width.max(1), cfg.height.max(1))
                } else if let Some(window) = &self.window {
                    let sz = window.inner_size();
                    (sz.width.max(1), sz.height.max(1))
                } else {
                    (self.cli.width.max(1), self.cli.height.max(1))
                };
                let (lw, lh) = Self::logical_dims(phys_w, phys_h, self.scale_factor);
                if let Some(gpu) = &mut self.gpu {
                    gpu.resize(phys_w, phys_h, lw as f32, lh as f32);
                }
                if !self.host.is_faulted() {
                    self.push_event(HostInput::Resize(lw, lh));
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let down = event.state == ElementState::Pressed;
                if self.host.is_faulted() {
                    if down && !event.repeat && let PhysicalKey::Code(code) = event.physical_key {
                        match code {
                            KeyCode::KeyR if self.modifiers.shift_key() => match self.host.restart() {
                                Ok(()) => {
                                    if let Some(gpu) = &mut self.gpu {
                                        gpu.clear_mesh_cache();
                                    }
                                    self.game_wants_lock = None;
                                    self.pending_inputs.clear();
                                    let (lw, lh) = self.current_logical_dims();
                                    self.push_event(HostInput::Resize(lw, lh));
                                    let disabled = self.host.disabled_mods();
                                    if disabled.is_empty() {
                                        eprintln!("faux-wgpu: 已重开会话。");
                                    } else {
                                        eprintln!(
                                            "faux-wgpu: 已重开会话（当前已停用 {} 个模组：{}）。",
                                            disabled.len(),
                                            disabled.join(", ")
                                        );
                                    }
                                }
                                Err(err) => {
                                    eprintln!("faux-wgpu: 重开会话失败：{err}");
                                }
                            },
                            KeyCode::KeyR => match self.host.retry() {
                                RetryOutcome::Recovered { new_output, new_log, view_errors } => {
                                    flush_step_logs(&new_output, &new_log, &view_errors);
                                    self.speaker.play(&self.host.collect_sound());
                                    eprintln!("faux-wgpu: 原样重试成功，会话已恢复推进。");
                                }
                                RetryOutcome::StillFaulted(banner) => {
                                    eprintln!(
                                        "faux-wgpu: {}",
                                        banner.last_notice.as_deref().unwrap_or("原样重试仍停在同一处。")
                                    );
                                }
                                RetryOutcome::NotFaulted => {}
                            },
                            KeyCode::KeyD => {
                                if self
                                    .host
                                    .fault()
                                    .and_then(|b| b.disableable_mod_path.as_ref())
                                    .is_some()
                                {
                                    match self.host.disable_faulting_mod_and_restart() {
                                        Ok(mod_path) => {
                                            if let Some(gpu) = &mut self.gpu {
                                                gpu.clear_mesh_cache();
                                            }
                                            self.game_wants_lock = None;
                                            self.pending_inputs.clear();
                                            let (lw, lh) = self.current_logical_dims();
                                            self.push_event(HostInput::Resize(lw, lh));
                                            eprintln!(
                                                "faux-wgpu: 已停用故障模组 `{mod_path}` 并重开会话。"
                                            );
                                        }
                                        Err(err) => {
                                            eprintln!("faux-wgpu: 停用故障模组失败：{err}");
                                        }
                                    }
                                }
                            }
                            KeyCode::F9 if self.host.save_dir().is_some() => {
                                self.quick_load();
                            }
                            KeyCode::Escape => event_loop.exit(),
                            _ => {}
                        }
                    }
                    return;
                }
                if let PhysicalKey::Code(code) = event.physical_key {
                    if code == KeyCode::F5 && self.host.save_dir().is_some() {
                        if down && !event.repeat {
                            match self.host.save_slot("quicksave") {
                                Ok(path) => {
                                    eprintln!("faux-wgpu: 已写入快速存档 -> {}", path.display());
                                }
                                Err(err) => {
                                    eprintln!("faux-wgpu: 写入快速存档失败：{err}");
                                }
                            }
                        }
                        return;
                    }
                    if code == KeyCode::F9 && self.host.save_dir().is_some() {
                        if down && !event.repeat {
                            self.quick_load();
                        }
                        return;
                    }
                    if code == KeyCode::Escape && down {
                        if self.game_wants_lock == Some(false) {
                            self.push_event(HostInput::Key("Escape".into(), true));
                            return;
                        }
                        if self.cli.fps_cursor && self.cursor_locked {
                            self.unlock_cursor();
                            return;
                        }
                        event_loop.exit();
                        return;
                    }
                    self.push_event(HostInput::Key(format!("{code:?}"), down));
                }
                if down
                    && let Some(raw) = event.text.as_deref()
                    && let Some(text) = filter_text_input(raw)
                {
                    self.push_event(HostInput::Text(text));
                }
            }
            WindowEvent::Ime(Ime::Commit(text)) => {
                if self.host.is_faulted() {
                    return;
                }
                if let Some(filtered) = filter_text_input(&text) {
                    self.push_event(HostInput::Text(filtered));
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if self.host.is_faulted() {
                    return;
                }
                let down = state == ElementState::Pressed;
                if self.cli.fps_cursor && !self.cursor_locked && down && self.game_wants_lock != Some(false) {
                    self.lock_cursor();
                    return;
                }
                let idx = match button {
                    MouseButton::Left => {
                        if !self.cli.fps_cursor {
                            self.dragging = down;
                        }
                        0
                    }
                    MouseButton::Middle => 1,
                    MouseButton::Right => 2,
                    _ => 3,
                };
                self.push_event(HostInput::MouseButton(idx, down));
            }
            WindowEvent::CursorMoved { position, .. } => {
                if self.host.is_faulted() {
                    return;
                }
                if !self.cursor_locked {
                    let (lx, ly) = self.logical_pos(position.x, position.y);
                    self.push_event(HostInput::PointerPos(lx, ly));
                }
                if !self.cli.fps_cursor {
                    if let Some((last_x, last_y)) = self.last_cursor && self.dragging {
                        let dx = (position.x - last_x) * 0.005;
                        let dy = (position.y - last_y) * 0.005;
                        self.push_event(HostInput::PointerDelta(dx, dy));
                    }
                }
                self.last_cursor = Some((position.x, position.y));
            }
            WindowEvent::Touch(touch) => {
                if self.host.is_faulted() {
                    return;
                }
                let phase = match touch.phase {
                    TouchPhase::Started => 0,
                    TouchPhase::Moved => 1,
                    TouchPhase::Ended => 2,
                    TouchPhase::Cancelled => 3,
                };
                let (lx, ly) = self.logical_pos(touch.location.x, touch.location.y);
                self.push_event(HostInput::Touch(touch.id as i32, phase, lx, ly));
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if self.host.is_faulted() {
                    return;
                }
                let y = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y as f64,
                    MouseScrollDelta::PixelDelta(p) => p.y,
                };
                if y > 0.0 {
                    self.push_event(HostInput::Wheel(1));
                } else if y < 0.0 {
                    self.push_event(HostInput::Wheel(-1));
                }
            }
            WindowEvent::RedrawRequested => {
                if self.minimized {
                    return;
                }
                let now = Instant::now();
                let dt = (now - self.last_frame).as_secs_f64().clamp(0.001, 0.05);
                self.last_frame = now;

                if !self.host.is_faulted() {
                    let mut batch: Vec<HostInput> = self.pending_inputs.drain(..).collect();
                    batch.push(HostInput::Tick(dt));
                    match self.host.step_host_inputs(&batch) {
                        StepOutcome::Advanced { new_output, new_log, view_errors } => {
                            flush_step_logs(&new_output, &new_log, &view_errors);
                            self.speaker.play(&self.host.collect_sound());
                        }
                        StepOutcome::Faulted(banner) => {
                            self.unlock_cursor();
                            self.dragging = false;
                            self.pending_inputs.clear();
                            eprintln!(
                                "{}",
                                format_fault_stderr_with_options(
                                    &banner,
                                    self.host.supports_disk_save() && self.host.save_dir().is_some()
                                )
                            );
                        }
                        StepOutcome::AlreadyFaulted => {}
                    }
                }

                let mut frame_cmds = self.host.collect_frame();
                if let Some(banner) = self.host.fault() {
                    let (lw, lh) = self.current_logical_dims();
                    append_fault_overlay(&mut frame_cmds, lw as f32, lh as f32, banner);
                } else if self.cli.fps_cursor
                    && let Some(want) = frame_cmds.cursor_locked
                {
                    let prev = self.game_wants_lock;
                    self.game_wants_lock = Some(want);
                    if !want {
                        if self.cursor_locked {
                            self.unlock_cursor();
                        }
                    } else if prev == Some(false) && !self.cursor_locked {
                        self.lock_cursor();
                    }
                }

                if let (Some(surface), Some(cfg), Some(gpu)) =
                    (&self.surface, &self.surface_config, &mut self.gpu)
                {
                    match surface.get_current_texture() {
                        Ok(output) => {
                            let view = output.texture.create_view(&wgpu::TextureViewDescriptor::default());
                            gpu.render_to_view(&view, &frame_cmds, &self.cli.asset_root);
                            output.present();
                        }
                        Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                            surface.configure(&gpu.device, cfg);
                        }
                        Err(err) => eprintln!("surface error: {err:?}"),
                    }
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if !self.minimized
            && let Some(w) = &self.window
        {
            w.request_redraw();
        }
    }
}

fn main() -> ExitCode {
    let cli = match parse_args() {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("{msg}");
            return ExitCode::FAILURE;
        }
    };
    if let Some(out_dir) = &cli.export_aot_bundle {
        let t0 = Instant::now();
        let entries = match read_source_entries(&cli.sources) {
            Ok(entries) => entries,
            Err(err) => {
                eprintln!("{err}");
                return ExitCode::FAILURE;
            }
        };
        let cache_dir = cli
            .aot_cache
            .clone()
            .unwrap_or_else(tier2::default_aot_cache_dir);
        return match tier2::export_aot_bundle(&entries, cli.setup.as_deref(), &cache_dir, out_dir) {
            Ok(manifest_path) => {
                eprintln!(
                    "faux-wgpu: 已导出 AOT 预编译制品包 -> {} (清单: {}, 耗时 {:.1}ms)",
                    out_dir.display(),
                    manifest_path.display(),
                    t0.elapsed().as_secs_f64() * 1000.0,
                );
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("导出 AOT 预编译制品包失败：{err}");
                ExitCode::FAILURE
            }
        };
    }
    if let Some(out_path) = cli.headless_png.clone() {
        return match run_headless(&cli, &out_path) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("{err}");
                ExitCode::FAILURE
            }
        };
    }

    let mut app = match WindowedApp::new(cli) {
        Ok(app) => app,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };
    let event_loop = EventLoop::new().expect("create event loop");
    let outcome = event_loop.run_app(&mut app);
    app.speaker.close();
    if let Err(err) = outcome {
        eprintln!("窗口事件循环异常: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn present_mode_arg_parse_and_resolve() {
        assert_eq!(PresentModeArg::parse("vsync").unwrap(), PresentModeArg::Vsync);
        assert_eq!(PresentModeArg::parse("MAILBOX").unwrap(), PresentModeArg::Mailbox);
        assert_eq!(PresentModeArg::parse(" immediate ").unwrap(), PresentModeArg::Immediate);
        assert!(PresentModeArg::parse("fifo").is_err());

        assert_eq!(
            PresentModeArg::Vsync.resolve(&[wgpu::PresentMode::Fifo, wgpu::PresentMode::Immediate]),
            wgpu::PresentMode::AutoVsync
        );
        assert_eq!(
            PresentModeArg::Mailbox.resolve(&[wgpu::PresentMode::Fifo, wgpu::PresentMode::Mailbox]),
            wgpu::PresentMode::Mailbox
        );
        assert_eq!(
            PresentModeArg::Mailbox.resolve(&[wgpu::PresentMode::Fifo]),
            wgpu::PresentMode::AutoNoVsync
        );
        assert_eq!(
            PresentModeArg::Immediate.resolve(&[wgpu::PresentMode::Fifo, wgpu::PresentMode::Immediate]),
            wgpu::PresentMode::Immediate
        );
        assert_eq!(
            PresentModeArg::Immediate.resolve(&[wgpu::PresentMode::Fifo]),
            wgpu::PresentMode::AutoNoVsync
        );
    }

    #[test]
    fn cli_aot_bundle_args_parse_and_validate() {
        let cli = parse_args_from(
            ["--aot-bundle", "/tmp/demo-bundle", "--frames", "30"]
                .into_iter()
                .map(String::from),
        )
        .expect("aot-bundle allows zero source files");
        assert_eq!(cli.aot_bundle.as_deref(), Some(Path::new("/tmp/demo-bundle")));
        assert!(cli.sources.is_empty());
        assert_eq!(cli.frames, 30);

        let cli_export = parse_args_from(
            [
                "--export-aot-bundle",
                "/tmp/out-bundle",
                "--call",
                "voxel.world.setup",
                "world.fx",
            ]
            .into_iter()
            .map(String::from),
        )
        .expect("export-aot-bundle parses with sources");
        assert_eq!(
            cli_export.export_aot_bundle.as_deref(),
            Some(Path::new("/tmp/out-bundle"))
        );
        assert_eq!(cli_export.sources.len(), 1);

        assert!(
            parse_args_from(
                ["--aot-bundle", "/tmp/a", "--export-aot-bundle", "/tmp/b"]
                    .into_iter()
                    .map(String::from),
            )
            .is_err()
        );
        assert!(
            parse_args_from(
                ["--aot-bundle", "/tmp/a", "world.fx"]
                    .into_iter()
                    .map(String::from),
            )
            .is_err()
        );
    }
}
