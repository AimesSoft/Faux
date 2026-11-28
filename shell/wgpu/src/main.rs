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
use winit::event::{DeviceEvent, DeviceId, ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowId};

struct CliArgs {
    sources: Vec<(String, bool)>,
    setup: Option<String>,
    title: String,
    width: u32,
    height: u32,
    frames: u64,
    headless_png: Option<PathBuf>,
    asset_root: PathBuf,
    fps_cursor: bool,
    send_inputs: Vec<String>,
}

const USAGE: &str = "用法：
    faux-wgpu <源文件>… [--mod <模组.fx>]… [选项]
        --call <模块.函数>       开局先调用的函数
        --title <标题>           窗口标题（默认 Faux）
        --width <像素>           窗口或输出宽度（默认 960）
        --height <像素>          窗口或输出高度（默认 600）
        --asset-root <目录>      资源根目录，贴图只能从这里面读（默认当前目录）
        --fps-cursor             启用第一人称光标锁定模式（点击锁定、ESC 解锁、再按 ESC 退出）
        --headless-png <文件>    不弹窗，用真实 GPU 离屏推进并导出 PNG
        --frames <帧数>          离屏模式推进的帧数（默认 10）
        --send-input <JSON>      离屏模式第 0 帧注入的 InputEvent（可重复）";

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
        fps_cursor: false,
        send_inputs: Vec::new(),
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
            "--fps-cursor" => cli.fps_cursor = true,
            "--headless-png" => cli.headless_png = Some(PathBuf::from(args.next().ok_or("--headless-png 缺少路径")?)),
            "--send-input" => cli.send_inputs.push(args.next().ok_or("--send-input 缺少 JSON 事件")?),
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
    let mut session = Session::new(built.code, protocol::NATIVES).map_err(|r| format!("装载故障：{} ({}:{})", r.message, r.file, r.line))?;
    if let Some(setup) = &cli.setup {
        session
            .call(setup, vec![])
            .map_err(|r| format!("开局故障：{} ({}:{})", r.message, r.file, r.line))?;
    }
    Ok(session)
}

fn run_headless(cli: &CliArgs, out_path: &Path) -> Result<(), String> {
    let mut session = load_session(cli)?;
    for frame_idx in 0..cli.frames.max(1) {
        let mut inputs = Vec::new();
        if frame_idx == 0 {
            if let Ok(resize) = session.input("InputEvent", &format!(r#"{{"Resize":[{},{}]}}"#, cli.width, cli.height)) {
                inputs.push(resize);
            }
            for raw in &cli.send_inputs {
                let ev = session
                    .input("InputEvent", raw)
                    .map_err(|e| format!("无效的 --send-input `{raw}`: {e}"))?;
                inputs.push(ev);
            }
        }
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

    let mut gpu = GpuRenderer::new(
        device,
        queue,
        wgpu::TextureFormat::Rgba8Unorm,
        cli.width,
        cli.height,
        cli.width as f32,
        cli.height as f32,
    );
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
    scale_factor: f64,
    cursor_locked: bool,
    game_wants_lock: Option<bool>,
}

impl WindowedApp {
    fn push_event(&mut self, json: String) {
        self.pending_inputs.push(json);
    }

    fn logical_dims(phys_w: u32, phys_h: u32, scale: f64) -> (i32, i32) {
        let scale = if scale > 0.0 { scale } else { 1.0 };
        let lw = ((phys_w as f64) / scale).round().max(1.0) as i32;
        let lh = ((phys_h as f64) / scale).round().max(1.0) as i32;
        (lw, lh)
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
        let size = window.inner_size();
        let scale = window.scale_factor();
        self.scale_factor = scale;
        let phys_w = size.width.max(1);
        let phys_h = size.height.max(1);
        let (lw, lh) = Self::logical_dims(phys_w, phys_h, scale);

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
            .find(|f| !f.is_srgb())
            .unwrap_or(caps.formats[0]);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: phys_w,
            height: phys_h,
            present_mode: wgpu::PresentMode::AutoVsync,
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
        self.push_event(format!(r#"{{"Resize":[{lw},{lh}]}}"#));
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: DeviceId,
        event: DeviceEvent,
    ) {
        if self.cli.fps_cursor
            && self.cursor_locked
            && let DeviceEvent::MouseMotion { delta: (dx, dy) } = event
        {
            let sx = dx * 0.0025;
            let sy = dy * 0.0025;
            self.push_event(format!(r#"{{"PointerDelta":[{sx:.5},{sy:.5}]}}"#));
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Focused(false) => {
                if self.cursor_locked {
                    self.unlock_cursor();
                }
            }
            WindowEvent::Resized(new_size) => {
                if let Some(window) = &self.window {
                    self.scale_factor = window.scale_factor();
                }
                let phys_w = new_size.width.max(1);
                let phys_h = new_size.height.max(1);
                let (lw, lh) = Self::logical_dims(phys_w, phys_h, self.scale_factor);
                if let (Some(surface), Some(cfg), Some(gpu)) =
                    (&self.surface, &mut self.surface_config, &mut self.gpu)
                {
                    cfg.width = phys_w;
                    cfg.height = phys_h;
                    surface.configure(&gpu.device, cfg);
                    gpu.resize(cfg.width, cfg.height, lw as f32, lh as f32);
                }
                self.push_event(format!(r#"{{"Resize":[{lw},{lh}]}}"#));
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.scale_factor = scale_factor;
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
                self.push_event(format!(r#"{{"Resize":[{lw},{lh}]}}"#));
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    let down = event.state == ElementState::Pressed;
                    if code == KeyCode::Escape && down {
                        if self.game_wants_lock == Some(false) {
                            self.push_event(r#"{"Key":["Escape",true]}"#.into());
                            return;
                        }
                        if self.cli.fps_cursor && self.cursor_locked {
                            self.unlock_cursor();
                            return;
                        }
                        event_loop.exit();
                        return;
                    }
                    self.push_event(format!(r#"{{"Key":["{code:?}",{down}]}}"#));
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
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
                self.push_event(format!(r#"{{"MouseButton":[{idx},{down}]}}"#));
            }
            WindowEvent::CursorMoved { position, .. } => {
                if !self.cli.fps_cursor {
                    if let Some((lx, ly)) = self.last_cursor && self.dragging {
                        let dx = (position.x - lx) * 0.005;
                        let dy = (position.y - ly) * 0.005;
                        self.push_event(format!(r#"{{"PointerDelta":[{dx:.4},{dy:.4}]}}"#));
                    }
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
                if self.cli.fps_cursor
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
        scale_factor: 1.0,
        cursor_locked: false,
        game_wants_lock: None,
    };
    if let Err(err) = event_loop.run_app(&mut app) {
        eprintln!("窗口事件循环异常: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
