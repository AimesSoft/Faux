//! 图形宿主只跨线程传输输入和绘制请求。会话不能脱离提供静态入口的模块。
use crate::engine::{Module, Paths, SETUP, meter};
use faux_native::aot::AotSession;
use faux_wgpu::{
    pollster::block_on,
    protocol::{FrameCommands, HostInput, RenderCacheState},
    renderer::GpuRenderer,
    sound::{Command, from_host_requests},
    tier2::{
        Tier2Meta, collect_frame_from_host_requests, encode_tier2_input, parse_host_input_json,
        wgpu_extern_handler,
    },
    wgpu,
};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    ffi::{CStr, CString, c_char, c_void},
    fs,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Instant,
};

struct Play<'a> {
    session: AotSession<'a>,
    meta: Tier2Meta,
    cache: Arc<Mutex<RenderCacheState>>,
}

struct Frame {
    commands: FrameCommands,
    sound: Vec<Command>,
    sim: f64,
    view: f64,
}

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

impl<'a> Play<'a> {
    fn open(module: &'a Module, paths: &Paths, trace: bool) -> Result<Self, String> {
        let mut session = module.linked(trace)?;
        let meta = Tier2Meta::from_loaded(&module.loaded);
        let cache = Arc::new(Mutex::new(RenderCacheState::default()));
        session.set_extern_handler(Some(wgpu_extern_handler(
            session.runtime_ids(),
            cache.clone(),
        )));
        session.set_save_dir(Some(paths.data.join("Saves")));
        session
            .root(SETUP, meter())?
            .map_err(|e| format!("开局：{e:?}"))?;
        Ok(Self {
            session,
            meta,
            cache,
        })
    }

    fn frame(
        &mut self,
        raw: Vec<HostInput>,
        mut oracle: Option<&mut faux_exec::reference::Session<'_>>,
    ) -> Result<Frame, String> {
        let start = Instant::now();
        // 旧输入声明可能没有绝对指针、触摸或文本；不向它注入不存在的标签。
        let inputs = raw
            .iter()
            .filter(|i| {
                let Some(faux_exec::abi::Layout::Sum(tags)) =
                    self.meta.layouts.get("wgpu.input::InputEvent")
                else {
                    return true;
                };
                match i {
                    HostInput::PointerPos(..) => tags.contains_key("PointerPos"),
                    HostInput::Touch(..) => tags.contains_key("Touch"),
                    HostInput::Text(..) => tags.contains_key("Text"),
                    _ => true,
                }
            })
            .map(|i| encode_tier2_input(&self.meta, i))
            .collect::<Result<Vec<_>, _>>()?;
        let n = self
            .session
            .step(&self.meta.systems, inputs.clone(), meter())?
            .map_err(|e| format!("模拟：{e:?}"))?;
        let sim = ms(start);
        if let Some(reference) = oracle.as_mut() {
            let expected = reference
                .step(&self.meta.systems, inputs.clone(), meter())?
                .map_err(|e| format!("参考模拟：{e:?}"))?;
            let state = self.session.snapshot();
            if n != expected
                || state.resources != reference.world.resource_snapshot()
                || state.entities != reference.world.entity_snapshot()
                || state.events != reference.events
                || self.session.frame() != reference.frame
                || self.session.task_count() != reference.task_count()
                || self.session.output != reference.output
                || self.session.log != reference.log
            {
                return Err(format!("模拟状态不一致：第 {} 帧", reference.frame));
            }
        }
        let begin = Instant::now();
        let failures = self.session.present(&self.meta.views, &inputs, meter)?;
        if !failures.is_empty() {
            return Err(format!("表现：{failures:?}"));
        }
        let commands = collect_frame_from_host_requests(
            &self.session.host_requests,
            self.session.runtime_ids(),
        );
        self.cache.lock().unwrap().record_frame(&commands);
        Ok(Frame {
            commands,
            sound: from_host_requests(&self.session.host_requests),
            sim,
            view: ms(begin),
        })
    }
}

#[cfg(any(target_os = "macos", target_abi = "sim"))]
fn verify(paths: &Paths, mods: &[String], events: &Value) -> Result<(), String> {
    for enabled in [&mods[..0], mods] {
        let module = Module::load(paths, enabled)?;
        let mut game = Play::open(&module, paths, true)?;
        let mut oracle = faux_exec::reference::Session::new(&module.loaded.program)?;
        oracle
            .root(SETUP, 0, false, meter())?
            .map_err(|e| format!("参考开局：{e:?}"))?;
        for i in 0..120 {
            let mut raw = vec![];
            if i == 0 {
                raw.push(HostInput::Resize(740, 372));
            }
            if let Some(list) = events[i].as_array() {
                for x in list {
                    raw.push(parse_host_input_json(&x.to_string())?);
                }
            }
            raw.push(HostInput::Tick(1.0 / 60.0));
            game.frame(raw, Some(&mut oracle))?;
        }
        let entered = crate::symbols::take(&module.image);
        let views = game
            .meta
            .views
            .iter()
            .filter(|v| entered.contains(*v))
            .collect::<Vec<_>>();
        println!(
            "FAUX_VERIFY mods={} frames={} native_views={:?}",
            enabled.len(),
            oracle.frame,
            views
        );
    }
    println!("FAUX_VERIFY_OK");
    Ok(())
}

// 只由主线程驱动窗口；工作线程栈大小与另一种 Apple 宿主相同。
struct Worker {
    tx: mpsc::Sender<Vec<HostInput>>,
    rx: mpsc::Receiver<Result<Frame, String>>,
}

impl Worker {
    fn start(paths: Paths, mods: Vec<String>) -> Result<Self, String> {
        let (tx, inputs) = mpsc::channel();
        let (output, rx) = mpsc::sync_channel(1);
        let (signal, ready) = mpsc::sync_channel(1);
        thread::Builder::new()
            .stack_size(16 << 20)
            .spawn(move || {
                let run = || -> Result<(), String> {
                    let module = Module::load(&paths, &mods)?;
                    let mut game = Play::open(&module, &paths, false)?;
                    eprintln!(
                        "FAUX_LOAD mods={} native={} interpreted={} cache={}",
                        mods.len(),
                        module.metrics["native"].as_array().unwrap().len(),
                        module.metrics["interpreted"].as_array().unwrap().len(),
                        module.metrics["cache_hit"]
                    );
                    signal.send(Ok(())).map_err(|e| e.to_string())?;
                    for events in inputs {
                        if output.send(game.frame(events, None)).is_err() {
                            break;
                        }
                    }
                    Ok(())
                };
                if let Err(error) = run() {
                    let _ = signal.send(Err(error));
                }
            })
            .map_err(|e| e.to_string())?;
        ready.recv().map_err(|e| e.to_string())??;
        Ok(Self { tx, rx })
    }
}

struct Display {
    gpu: GpuRenderer,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    size: [u32; 4],
    assets: PathBuf,
    worker: Worker,
}

impl Display {
    unsafe fn open(layer: *mut c_void, assets: PathBuf, worker: Worker) -> Result<Self, String> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..Default::default()
        });
        // Swift 在撤下视图、释放图层以前同步销毁表面。
        let surface = unsafe {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer))
        }
        .map_err(|e| e.to_string())?;
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .ok_or("没有可用的 Metal 设备")?;
        let desc = wgpu::DeviceDescriptor {
            required_features: adapter.features() & wgpu::Features::TIMESTAMP_QUERY,
            ..Default::default()
        };
        let (device, queue) =
            block_on(adapter.request_device(&desc, None)).map_err(|e| e.to_string())?;
        let mut config = surface
            .get_default_config(&adapter, 1, 1)
            .ok_or("无法配置绘图表面")?;
        config.format = wgpu::TextureFormat::Bgra8Unorm;
        let gpu = GpuRenderer::new(device, queue, config.format, 1, 1, 1.0, 1.0);
        Ok(Self {
            gpu,
            surface,
            config,
            size: [0; 4],
            assets,
            worker,
        })
    }

    fn render(
        &mut self,
        size: [u32; 4],
        mut inputs: Vec<HostInput>,
        bench: bool,
    ) -> Result<Value, String> {
        let [w, h, pw, ph] = size;
        if size != self.size {
            self.config.width = pw;
            self.config.height = ph;
            self.surface.configure(&self.gpu.device, &self.config);
            self.gpu.resize(pw, ph, w as f32, h as f32);
        }
        let texture = match self.surface.get_current_texture() {
            Ok(tex) => tex,
            Err(
                wgpu::SurfaceError::Lost
                | wgpu::SurfaceError::Outdated
                | wgpu::SurfaceError::Timeout,
            ) => {
                self.size = [0; 4];
                return Ok(json!({"retry":true}));
            }
            Err(e) => return Err(e.to_string()),
        };
        if self.size != size {
            inputs.insert(0, HostInput::Resize(w as i32, h as i32));
            self.size = size;
        }
        self.worker.tx.send(inputs).map_err(|e| e.to_string())?;
        let frame = self.worker.rx.recv().map_err(|e| e.to_string())??;
        let sound = crate::sound::frame(&frame.sound);
        let target = texture.texture.create_view(&Default::default());
        self.gpu.benchmark(bench);
        let start = Instant::now();
        self.gpu
            .render_to_view(&target, &frame.commands, &self.assets);
        let submit = ms(start);
        let gpu = self.gpu.gpu_ms();
        if bench && gpu.is_none() {
            self.gpu.device.poll(wgpu::Maintain::Wait);
        }
        let draw = ms(start);
        texture.present();
        Ok(
            json!({"sim":frame.sim,"view":frame.view,"draw":draw,"upload":self.gpu.upload_ms,"submit":submit,
                "gpu":gpu,"wait":draw-submit,"resident":self.gpu.resident_chunks(),
                "visible":self.gpu.visible_chunks,"locked":frame.commands.cursor_locked,"sound":sound}),
        )
    }
}

thread_local! {
    static DISPLAY: RefCell<Option<Display>> = const { RefCell::new(None) };
}

fn request(layer: *mut c_void, message: Value) -> Result<Value, String> {
    let op = message["op"].as_str().ok_or("命令缺失")?;
    if op == "close" {
        DISPLAY.take();
        return Ok(Value::Null);
    }
    if op == "frame" {
        let size = serde_json::from_value(message["size"].clone()).map_err(|e| e.to_string())?;
        let mut inputs = message["events"]
            .as_array()
            .ok_or("没有输入数组")?
            .iter()
            .map(|e| parse_host_input_json(&e.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        inputs.push(HostInput::Tick(message["dt"].as_f64().ok_or("没有步长")?));
        return DISPLAY.with_borrow_mut(|slot| {
            slot.as_mut()
                .ok_or("没有图形会话")?
                .render(size, inputs, message["benchmark"] == true)
        });
    }
    let root = PathBuf::from(message["root"].as_str().ok_or("没有资源目录")?);
    let paths = Paths {
        mods: root.join("Mods"),
        data: message["data"].as_str().ok_or("没有数据目录")?.into(),
        cache: message["cache"].as_str().ok_or("没有缓存目录")?.into(),
    };
    fs::create_dir_all(&paths.cache).map_err(|e| e.to_string())?;
    let mods: Vec<String> =
        serde_json::from_value(message["mods"].clone()).map_err(|e| e.to_string())?;
    #[cfg(any(target_os = "macos", target_abi = "sim"))]
    if op == "verify" {
        verify(&paths, &mods, &message["verify"])?;
        return Ok(json!({}));
    }
    if op != "load" || layer.is_null() {
        return Err("没有绘图层".into());
    }
    let worker = Worker::start(paths, mods)?;
    DISPLAY.with_borrow_mut(|slot| {
        if let Some(current) = slot {
            current.worker = worker;
            current.gpu.clear_mesh_cache();
            current.size = [0; 4];
        } else {
            *slot = Some(unsafe { Display::open(layer, root.join("Assets"), worker) }?);
        }
        Ok(json!({}))
    })
}

/// 图层及字符串由调用者持有；显示相关操作仅从主线程调用。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn faux_surface(layer: *mut c_void, raw: *const c_char) -> *mut c_char {
    let bytes = unsafe { CStr::from_ptr(raw) }.to_bytes();
    let reply = serde_json::from_slice(bytes)
        .map_err(|e| e.to_string())
        .and_then(|msg| request(layer, msg))
        .unwrap_or_else(|e| json!({"error":e}));
    CString::new(reply.to_string()).unwrap().into_raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn faux_surface_free(ptr: *mut c_char) {
    drop(unsafe { CString::from_raw(ptr) });
}
