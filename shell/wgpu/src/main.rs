//! Faux 跨平台原生 GPU 外壳（`faux-wgpu`）。
//! 支持窗口交互运行（winit + wgpu）与无头 GPU 离屏渲染导出 PNG（`--headless-png`）。

mod protocol;
mod renderer;

use faux::{SourceFile, build, run::Session};
use protocol::collect_frame;
use renderer::GpuRenderer;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

struct CliArgs {
    sources: Vec<(String, bool)>,
    setup: Option<String>,
    title: String,
    width: u32,
    height: u32,
    frames: u64,
    headless_png: Option<PathBuf>,
    asset_root: PathBuf,
}

const USAGE: &str = "用法：
    faux-wgpu <源文件>… [--mod <模组.fx>]… [选项]
        --call <模块.函数>       开局先调用的函数
        --title <标题>           窗口标题（默认 Faux）
        --width <像素>           窗口或输出宽度（默认 960）
        --height <像素>          窗口或输出高度（默认 600）
        --asset-root <目录>      贴图相对路径的基准目录（默认当前目录）
        --headless-png <文件>    不弹窗，用真实 GPU 离屏推进并导出 PNG
        --frames <帧数>          离屏模式推进的帧数（默认 10）";

fn parse_args() -> Result<CliArgs, String> {
    let mut args = std::env::args().skip(1);
    let mut cli = CliArgs {
        sources: Vec::new(),
        setup: None,
        title: "Faux".into(),
        width: 960,
        height: 600,
        frames: 10,
        headless_png: None,
        asset_root: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Err(USAGE.into()),
            "--mod" => {
                let p = args.next().ok_or("--mod 缺少文件路径")?;
                cli.sources.push((p, true));
            }
            "--call" => cli.setup = Some(args.next().ok_or("--call 缺少函数名")?),
            "--title" => cli.title = args.next().ok_or("--title 缺少标题")?,
            "--width" => cli.width = args.next().ok_or("--width 缺少数值")?.parse().map_err(|_| "无效 width")?,
            "--height" => cli.height = args.next().ok_or("--height 缺少数值")?.parse().map_err(|_| "无效 height")?,
            "--frames" => cli.frames = args.next().ok_or("--frames 缺少数值")?.parse().map_err(|_| "无效 frames")?,
            "--asset-root" => cli.asset_root = PathBuf::from(args.next().ok_or("--asset-root 缺少路径")?),
            "--headless-png" => cli.headless_png = Some(PathBuf::from(args.next().ok_or("--headless-png 缺少路径")?)),
            other => cli.sources.push((other.into(), false)),
        }
    }
    if cli.sources.is_empty() {
        return Err(USAGE.into());
    }
    Ok(cli)
}

fn load_session(cli: &CliArgs) -> Result<Session, String> {
    let mut files = Vec::new();
    for (path, is_mod) in &cli.sources {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        files.push(SourceFile { path: path.clone(), text, is_mod: *is_mod });
    }
    let built = build(&files).map_err(|errs| errs.join("\n"))?;
    let mut session = Session::new(built.code).map_err(|r| format!("装载故障：{} ({}:{})", r.message, r.file, r.line))?;
    if let Some(setup) = &cli.setup {
        session
            .call(setup, vec![])
            .map_err(|r| format!("开局故障：{} ({}:{})", r.message, r.file, r.line))?;
    }
    Ok(session)
}

fn run_headless(cli: &CliArgs, out_path: &Path) -> Result<(), String> {
    let mut session = load_session(cli)?;
    for _ in 0..cli.frames.max(1) {
        let mut inputs = Vec::new();
        if let Ok(tick) = session.input("InputEvent", r#"{"Tick":[0.05]}"#) {
            inputs.push(tick);
        }
        if !session.step(inputs) {
            if let Some(f) = session.fault() {
                return Err(format!("第 {} 帧运行故障：{} ({}:{})", f.frame, f.message, f.file, f.line));
            }
            return Err("会话在第 0 帧后停止".into());
        }
    }
    if !session.view_errors.is_empty() {
        for err in &session.view_errors {
            eprintln!("表现域错误：{} ({}:{})", err.message, err.file, err.line);
        }
    }

    let frame_cmds = collect_frame(&session.overlay);
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
    }))
    .ok_or("未找到可用的原生 GPU 适配器（Metal / Vulkan / DX12）")?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default(), None))
        .map_err(|e| format!("创建 GPU 设备失败: {e}"))?;

    let mut gpu = GpuRenderer::new(device, queue, wgpu::TextureFormat::Rgba8Unorm, cli.width, cli.height);
    gpu.render_to_png(&frame_cmds, &cli.asset_root, out_path)?;
    println!(
        "faux-wgpu headless: {} 帧, {} 个 3D 盒体, {} 个 2D 矩形, 后处理={} -> {}",
        cli.frames.max(1),
        frame_cmds.boxes.len(),
        frame_cmds.rects_2d.len(),
        frame_cmds.post_shader.as_ref().map(|p| p.name.as_str()).unwrap_or("none"),
        out_path.display()
    );
    Ok(())
}

struct WindowedApp {
    cli: CliArgs,
    session: Session,
    window: Option<Arc<Window>>,
    surface: Option<wgpu::Surface<'static>>,
    surface_config: Option<wgpu::SurfaceConfiguration>,
    gpu: Option<GpuRenderer>,
    pending_inputs: Vec<String>,
    last_frame: Instant,
    last_cursor: Option<(f64, f64)>,
    dragging: bool,
}

impl WindowedApp {
    fn push_event(&mut self, json: String) {
        self.pending_inputs.push(json);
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
        let size = window.inner_size();

        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let surface = instance.create_surface(window.clone()).expect("create surface");
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .expect("find GPU adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default(), None))
            .expect("create GPU device");

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .unwrap_or(caps.formats[0]);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let gpu = GpuRenderer::new(device, queue, format, config.width, config.height);
        self.gpu = Some(gpu);
        self.surface_config = Some(config);
        self.surface = Some(surface);
        self.window = Some(window);
        self.last_frame = Instant::now();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(new_size) => {
                if let (Some(surface), Some(cfg), Some(gpu)) =
                    (&self.surface, &mut self.surface_config, &mut self.gpu)
                {
                    cfg.width = new_size.width.max(1);
                    cfg.height = new_size.height.max(1);
                    surface.configure(&gpu.device, cfg);
                    gpu.resize(cfg.width, cfg.height);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    let down = event.state == ElementState::Pressed;
                    if code == KeyCode::Escape && down {
                        event_loop.exit();
                        return;
                    }
                    self.push_event(format!(r#"{{"Key":["{code:?}",{down}]}}"#));
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let down = state == ElementState::Pressed;
                let idx = match button {
                    MouseButton::Left => {
                        self.dragging = down;
                        0
                    }
                    MouseButton::Middle => 1,
                    MouseButton::Right => 2,
                    _ => 3,
                };
                self.push_event(format!(r#"{{"MouseButton":[{idx},{down}]}}"#));
            }
            WindowEvent::CursorMoved { position, .. } => {
                if let Some((lx, ly)) = self.last_cursor && self.dragging {
                    let dx = (position.x - lx) * 0.005;
                    let dy = (position.y - ly) * 0.005;
                    self.push_event(format!(r#"{{"PointerDelta":[{dx:.4},{dy:.4}]}}"#));
                }
                self.last_cursor = Some((position.x, position.y));
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let step = match delta {
                    MouseScrollDelta::LineDelta(_, y) => if y > 0.0 { 1 } else { -1 },
                    MouseScrollDelta::PixelDelta(p) => if p.y > 0.0 { 1 } else { -1 },
                };
                self.push_event(format!(r#"{{"Wheel":[{step}]}}"#));
            }
            WindowEvent::RedrawRequested => {
                let now = Instant::now();
                let dt = (now - self.last_frame).as_secs_f64().clamp(0.001, 0.05);
                self.last_frame = now;

                let mut decoded = Vec::new();
                for raw in self.pending_inputs.drain(..) {
                    if let Ok(v) = self.session.input("InputEvent", &raw) {
                        decoded.push(v);
                    }
                }
                if let Ok(tick) = self.session.input("InputEvent", &format!(r#"{{"Tick":[{dt:.4}]}}"#)) {
                    decoded.push(tick);
                }
                let _ = self.session.step(decoded);
                let frame_cmds = collect_frame(&self.session.overlay);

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
        if let Some(w) = &self.window {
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
    if let Some(out_path) = cli.headless_png.clone() {
        return match run_headless(&cli, &out_path) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("{err}");
                ExitCode::FAILURE
            }
        };
    }

    let session = match load_session(&cli) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };
    let event_loop = EventLoop::new().expect("create event loop");
    let mut app = WindowedApp {
        cli,
        session,
        window: None,
        surface: None,
        surface_config: None,
        gpu: None,
        pending_inputs: Vec::new(),
        last_frame: Instant::now(),
        last_cursor: None,
        dragging: false,
    };
    if let Err(err) = event_loop.run_app(&mut app) {
        eprintln!("窗口事件循环异常: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
