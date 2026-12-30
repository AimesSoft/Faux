//! 为桌面游戏提供可选的音轨、磁盘槽和对话消息。Faux 代码接触不到用户凭据。
//! 常规对话只返回文字或数字，显式启用工作室的项目另走受限子进程。
use crate::desktop_files::{self, DesktopFiles};
use crate::{CliArgs, host::SessionHost, protocol::HostInput, renderer::asset_path};
#[cfg(feature="tracks")]
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player as Sink};
use serde_json::{Value, json};
use std::fs;
#[cfg(feature="tracks")]
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    mpsc::{self, Receiver},
};
use std::time::{Duration, Instant};

pub fn message(name: &str, text: &str, n: i32) -> HostInput {
    HostInput::Service(name.into(), text.into(), n)
}

#[cfg(feature="tracks")]
struct Track {
    name: String,
    sink: Sink,
    volume: f32,
    target: f32,
    channel: u8,
}

#[cfg(feature="tracks")]
struct Mixer {
    stream: MixerDeviceSink,
    music: Vec<Track>,
    // 音效只保留少量最近的解码输入和独立的播放句柄。
    fx: Vec<Sink>,
    clips: std::collections::HashMap<String, Arc<[u8]>>,
    failed: std::collections::HashSet<String>,
}

#[cfg(feature="tracks")]
impl Mixer {
    fn open() -> Option<Self> {
        let stream = DeviceSinkBuilder::open_default_sink().ok()?;
        Some(Self {
            stream,
            music: Vec::new(),
            fx: Vec::new(),
            clips: Default::default(),
            failed: Default::default(),
        })
    }

    fn play(&mut self, root: &Path, channel: u8, file: &str, volume: i32) {
        let level = volume.clamp(0, 100) as f32 * 0.01;
        if channel != 2 {
            let mut reuse = false;
            for m in self.music.iter_mut().filter(|m| m.channel == channel) {
                m.target = if m.name == file {
                    reuse = true;
                    if level > 0. && m.sink.is_paused() {
                        m.sink.play();
                    }
                    level
                } else {
                    0.
                };
            }
            if reuse {
                return;
            }
        }
        if level == 0. || file.is_empty() || self.failed.contains(file) {
            return;
        }
        let source = (|| {
            if !self.clips.contains_key(file) {
                let path = asset_path(root, file).ok()?;
                if !matches!(path.extension()?.to_str()?, "wav" | "ogg")
                    || fs::metadata(&path).ok()?.len() > 32 * 1024 * 1024
                {
                    return None;
                }
                if self.clips.len() >= 40 {
                    self.clips.clear();
                }
                self.clips
                    .insert(file.into(), Arc::from(fs::read(path).ok()?));
            }
            Decoder::new(Cursor::new(self.clips.get(file)?.clone())).ok()
        })();
        let Some(source) = source else {
            eprintln!("faux-wgpu: 音频加载失败 {file}");
            self.failed.insert(file.to_owned());
            return;
        };
        let sink = Sink::connect_new(self.stream.mixer());
        if channel == 2 {
            self.fx.retain(|s| !s.empty());
            if self.fx.len() >= 12 {
                self.fx.remove(0);
            }
            sink.set_volume(level);
            sink.append(source);
            self.fx.push(sink);
        } else {
            sink.set_volume(0.);
            // 顺序解码压缩文件。保留暂停点，避免 repeat_infinite 缓存整条解码后的 PCM。
            let bytes = self.clips[file].clone();
            let next = std::iter::from_fn(move || Decoder::new(Cursor::new(bytes.clone())).ok());
            sink.append(rodio::source::from_iter(
                std::iter::once(source).chain(next),
            ));
            if self.music.len() >= 8 {
                if let Some(i) = self.music.iter().position(|m| m.target == 0.) {
                    self.music.remove(i);
                }
            }
            self.music.push(Track {
                name: file.into(),
                sink,
                volume: 0.,
                target: level,
                channel,
            });
        }
    }

    fn tick(&mut self, dt: f32) {
        for m in &mut self.music {
            m.volume += (m.target - m.volume).clamp(-dt * 0.44, dt * 0.44);
            m.sink.set_volume(m.volume);
            if m.volume == 0. && m.target == 0. && !m.sink.is_paused() {
                m.sink.pause();
            }
        }
    }
}

#[cfg(not(feature="tracks"))]
struct Mixer;
#[cfg(not(feature="tracks"))]
impl Mixer {
    fn open() -> Option<Self> { None }
    fn play(&mut self, _: &Path, _: u8, _: &str, _: i32) {}
    fn tick(&mut self, _: f32) {}
}

// 调用者必须从可信启动参数显式开启，脚本本身没有提供 URL 或读取密钥的功能。
// 同一会话的两次模型调用之间留出 1.35 秒。读信时仍能操作游戏。
// 信在等候时，关闭页面、读档或撤回会释放发件端，不再实际寄出。
#[derive(Default)]
struct MailGate(std::sync::Mutex<Option<Instant>>);
impl MailGate {
    fn reserve(&self, stopped: &Receiver<()>, gap: Duration) -> bool {
        loop {
            let delay = {
                let Ok(mut last) = self.0.lock() else {
                    return false;
                };
                if !matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                    return false;
                }
                let now = Instant::now();
                let wait = last.map_or(Duration::ZERO, |t| {
                    gap.saturating_sub(now.duration_since(t))
                });
                if wait.is_zero() {
                    *last = Some(now);
                    return true;
                }
                wait
            };
            if !matches!(
                stopped.recv_timeout(delay),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) {
                return false;
            }
        }
    }
}
struct AwaitedLetter {
    id: i32,
    reply: Receiver<Option<Value>>,
    _keep_alive: mpsc::Sender<()>,
}
struct Assistant {
    file: PathBuf,
    prompt: String,
    inflight: Option<AwaitedLetter>,
    gate: Arc<MailGate>,
}
impl Assistant {
    fn open(cli: &CliArgs) -> Option<Self> {
        let file = cli.assistant_key.clone()?;
        if !file.is_file()
            || ((cli.replay.is_some() || cli.headless_png.is_some() || !cli.send_inputs.is_empty())
                && !cli.await_reply)
            || cli.sources.iter().any(|(_, is_mod)| *is_mod)
        {
            return None;
        }
        let path = asset_path(&cli.asset_root, cli.assistant_prompt.as_deref()?).ok()?;
        let prompt = fs::read_to_string(path).ok()?;
        if prompt.len() > 8192 {
            return None;
        }
        Some(Self {
            file,
            prompt,
            inflight: None,
            gate: Arc::default(),
        })
    }
    fn begin(&mut self, request: &str, id: i32) -> bool {
        if self.inflight.is_some() || request.len() > 8192 {
            return false;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let (keep_alive, stopped) = mpsc::channel();
        let gate = Arc::clone(&self.gate);
        let prompt = self.prompt.clone();
        let user = request.to_string();
        let file = self.file.clone();
        let worker = std::thread::Builder::new()
            .name("faux-dialogue".into())
            .spawn(move || {
                if gate.reserve(&stopped, Duration::from_millis(1350)) {
                    let _ = tx.send(query(&file, &prompt, &user));
                }
            });
        if worker.is_err() {
            return false;
        }
        self.inflight = Some(AwaitedLetter {
            id,
            reply: rx,
            _keep_alive: keep_alive,
        });
        true
    }
    fn poll(&mut self, out: &mut Vec<HostInput>) {
        let Some(AwaitedLetter { id, reply: rx, .. }) = &self.inflight else {
            return;
        };
        match rx.try_recv() {
            Ok(Some(data)) => out.extend(decode(&data, *id)),
            Err(mpsc::TryRecvError::Empty) => return,
            _ => out.push(message("reply.error", "", *id)),
        }
        self.inflight = None;
    }
}

fn query(path: &Path, prompt: &str, request: &str) -> Option<Value> {
    let secret = fs::read_to_string(path).ok()?;
    let bearer = secret.trim();
    if bearer.is_empty() || bearer.len() > 256 || !bearer.is_ascii() {
        return None;
    }
    let config = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(18)))
        .timeout_connect(Some(Duration::from_secs(6)))
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let mut response = agent
        .post("https://api.deepseek.com/chat/completions")
        .header("Authorization", format!("Bearer {bearer}"))
        .send_json(json!({
            "model":"deepseek-flash", "max_tokens":320,
            "response_format":{"type":"json_object"}, "thinking":{"type":"disabled"},
            "temperature":0.55,
            "messages":[{"role":"system","content":prompt},{"role":"user","content":request}]
        }))
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let data: Value = response
        .body_mut()
        .with_config()
        .limit(65536)
        .read_json()
        .ok()?;
    let payload = data["choices"][0]["message"]["content"].as_str()?;
    let value: Value = serde_json::from_str(payload).ok()?;
    value.is_object().then_some(value)
}

fn decode(response: &Value, id: i32) -> Vec<HostInput> {
    let mut events = vec![message("reply.begin", "", id)];
    if let Some(fields) = response.as_object() {
        // 连续委托同时包含店种、航次、预算、顺序等字段。只按有效的整数项计数。
        for (name, num) in fields {
            if events.len() >= 33 {
                break;
            }
            if name.len() <= 16
                && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                && let Some(number) = num.as_i64().and_then(|n| i32::try_from(n).ok())
            {
                events.push(message("reply.field", name, number));
            }
        }
    }
    let prose = response["say"].as_str().unwrap_or("");
    let clean: String = prose
        .chars()
        .filter(|c| !c.is_control())
        .take(160)
        .collect();
    events.push(message("reply.end", &clean, id));
    events
}

#[derive(Default)]
pub struct Changes {
    pub reload: bool,
    pub fullscreen: Option<bool>,
    pub exit: bool,
    pub photo: bool,
    pub thumbnail: Option<(i32, (u32, u32))>,
    pub ime: Option<(i32, i32)>,
}

#[derive(Default)]
struct History {
    pending: Option<Vec<u8>>,
    brush: Option<Vec<u8>>,
    back: std::collections::VecDeque<Vec<u8>>,
    ahead: std::collections::VecDeque<Vec<u8>>,
}
impl History {
    fn append(&mut self, bytes: Vec<u8>) {
        self.ahead.clear();
        self.back.push_back(bytes);
        while self.back.len() > 32
            || self.back.iter().map(|a| a.len()).sum::<usize>() > 80 * 1024 * 1024
        {
            self.back.pop_front();
        }
    }
    fn mark(&mut self, host: &SessionHost) -> bool {
        let Ok(data) = host.bookmark() else {
            return false;
        };
        if data.len() > 32 * 1024 * 1024 {
            return false;
        }
        self.append(data);
        true
    }
    fn prepare(&mut self, host: &SessionHost) {
        self.pending = host.bookmark().ok().filter(|v| v.len() <= 32 * 1024 * 1024);
    }
    fn commit(&mut self) -> Option<String> {
        use base64::prelude::*;
        use std::io::Write;
        let data = self.pending.take()?;
        let mut zipped = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        let entry = zipped.write_all(&data).and_then(|_| zipped.finish()).ok();
        self.append(data);
        entry
            .filter(|e| e.len() <= 12 * 1024 * 1024)
            .map(|e| BASE64_STANDARD.encode(e))
    }
    // A single pre-build checkpoint travels with an unaccepted creation.
    // A history reset (save/load or reopening on another machine) must not reject
    // some unrelated manual action when the player presses the return arrow.
    fn reject(&mut self, host: &mut SessionHost, capsule: &str) -> bool {
        use base64::prelude::*;
        use std::io::Read;
        if capsule.len() > 16 * 1024 * 1024 {
            return false;
        }
        let Ok(bytes) = BASE64_STANDARD.decode(capsule) else {
            return false;
        };
        let read = flate2::read::ZlibDecoder::new(bytes.as_slice());
        let mut previous = Vec::new();
        if read
            .take(32 * 1024 * 1024 + 1)
            .read_to_end(&mut previous)
            .is_err()
            || previous.len() > 32 * 1024 * 1024
            || previous.is_empty()
        {
            return false;
        }
        if self.back.back() == Some(&previous) {
            return self.step(host, true);
        }
        let Ok(now) = host.bookmark() else {
            return false;
        };
        if host.rewind(&previous).is_err() {
            return false;
        }
        self.ahead.clear();
        self.ahead.push_back(now);
        true
    }
    fn step(&mut self, host: &mut SessionHost, back: bool) -> bool {
        let (here, other) = if back {
            (&mut self.back, &mut self.ahead)
        } else {
            (&mut self.ahead, &mut self.back)
        };
        let Some(last) = here.back() else {
            return false;
        };
        let Ok(this) = host.bookmark() else {
            return false;
        };
        if host.rewind(last).is_err() {
            return false;
        }
        here.pop_back();
        other.push_back(this);
        true
    }
}
pub struct Services {
    history: History,
    folio: crate::manuscript::Manuscript,
    startup_image: Option<(u8, PathBuf)>,
    mixer: Option<Mixer>,
    audio_opened: bool,
    assistant: Option<Assistant>,
    studio: Option<crate::atelier::Studio>,
    active: bool,
    started: Instant,
    files: DesktopFiles,
    last_photo: Option<Instant>,
    developing: Option<std::thread::JoinHandle<Result<String, String>>>,
}
impl Services {
    pub fn new(cli: &CliArgs) -> Self {
        Self {
            history: History::default(),
            folio: Default::default(),
            // Allow initial preferences and a journal restore to settle before
            // delivering a single explicit OS argument. Replays cannot name a file.
            startup_image: cli.open_image.clone()
                .filter(|_| cli.desktop && !cli.sources.iter().any(|(_, external)| *external))
                .map(|path| (5, path)),
            mixer: None,
            audio_opened: false,
            assistant: if cli.atelier.is_none() {
                Assistant::open(cli)
            } else {
                None
            },
            studio: crate::atelier::Studio::open(cli),
            active: false,
            started: Instant::now(),
            files: DesktopFiles::default(),
            last_photo: None,
            developing: None,
        }
    }
    pub fn photo(&mut self, root: &Path, pixels: (Vec<u8>, u32, u32)) -> Result<(), String> {
        if self.developing.is_some() {
            return Err("照片还没冲印完".into());
        }
        let root = root.to_owned();
        let (bytes, w, h) = pixels;
        let job = std::thread::Builder::new()
            .name("faux-photo".into())
            .spawn(move || {
                desktop_files::save_photo(&root, &bytes, w, h).map_err(|e| e.to_string())
            })
            .map_err(|e| e.to_string())?;
        self.developing = Some(job);
        Ok(())
    }
    fn drain_photo(&mut self, out: &mut Vec<HostInput>, wait: bool) {
        if !wait && !self.developing.as_ref().is_some_and(|p| p.is_finished()) {
            return;
        }
        if let Some(job) = self.developing.take() {
            match job.join().unwrap_or_else(|_| Err("照片线程异常".into())) {
                Ok(file) => out.push(message("photo", &file, 1)),
                Err(e) => {
                    eprintln!("faux-wgpu: 相片未写入 {e}");
                    out.push(message("photo", "", 0));
                }
            }
        }
    }
    fn drain_save(&mut self, out: &mut Vec<HostInput>, wait: bool) {
        if let Some((name, ok)) = self.files.complete(wait) {
            out.push(message("saved", &name, i32::from(ok)));
        }
    }
    pub fn poll(&mut self, out: &mut Vec<HostInput>) {
        if let Some((frames, path)) = self.startup_image.take() {
            if frames > 0 {
                self.startup_image = Some((frames-1, path));
            } else {
                self.drop_photo(&path, out);
            }
        }
        self.drain_save(out, false);
        self.drain_photo(out, false);
        if let Some(studio) = &mut self.studio {
            studio.poll(out, false);
        }
        if let Some(agent) = &mut self.assistant {
            agent.poll(out);
        }
    }
    pub fn finish_request(&mut self, out: &mut Vec<HostInput>) {
        if let Some(studio) = &mut self.studio {
            studio.poll(out, true);
        }
        if let Some(agent) = &mut self.assistant
            && let Some(letter) = agent.inflight.take()
        {
            let id = letter.id;
            match letter.reply.recv_timeout(Duration::from_secs(21)) {
                Ok(Some(data)) => out.extend(decode(&data, id)),
                _ => out.push(message("reply.error", "", id)),
            }
        }
    }
    pub fn close(&mut self, host: &SessionHost) {
        self.drain_photo(&mut Vec::new(), true);
        let _ = self.files.complete(true);
        if self.active && !host.is_faulted() && host.save_dir().is_some() {
            if let Err(e) = self.files.save(host, "journal") {
                eprintln!("faux-wgpu: 离开前保存失败 {e}");
            }
        }
    }
    pub fn allow_reveal(&mut self) {
        self.folio.allow_reveal();
    }
    pub fn drop_photo(&mut self, path: &Path, out: &mut Vec<HostInput>) {
        if self.studio.is_some() {
            self.folio.drop_photo(path, out)
        }
    }
    pub fn allow_copy(&mut self) {
        self.folio.allow_copy();
    }
    pub fn reset(&mut self) {
        self.folio = Default::default();
        if let Some(studio) = &mut self.studio {
            studio.reset();
        }
        self.history = History::default();
        self.active = false;
        if let Some(agent) = &mut self.assistant {
            agent.inflight = None;
        }
    }
    pub fn dispatch(
        &mut self,
        cli: &CliArgs,
        host: &mut SessionHost,
        signals: &[(String, String, i32)],
        out: &mut Vec<HostInput>,
    ) -> Changes {
        let mut changes = Changes::default();
        let realtime = cli.headless_png.is_none();
        if let Some(mixer) = &mut self.mixer {
            mixer.tick(self.started.elapsed().as_secs_f32().min(0.15));
        }
        self.started = Instant::now();
        for (name, body, code) in signals {
            if matches!(
                name.as_str(),
                "quit"
                    | "load"
                    | "load.prev"
                    | "exists"
                    | "preview"
                    | "preview.prev"
                    | "restart"
                    | "save"
            ) {
                self.drain_save(out, true);
            }
            match name.as_str() {
                "active" => self.active = *code != 0,
                "quit" => {
                    self.drain_photo(out, true);
                    if self.active
                        && !host.is_faulted()
                        && host.save_dir().is_some()
                        && self.files.save(host, "journal").is_err()
                    {
                        out.push(message("saved", "journal", 0));
                        break;
                    }
                    changes.exit = true;
                    break;
                }
                "fullscreen" => changes.fullscreen = Some(*code != 0),
                // 只接受当前游戏画面，脚本没有文件名、路径或屏幕读取能力。
                "thumbnail" => {
                    if changes.thumbnail.is_none()
                        && let Some(size) = crate::thumbnail::dimensions(body)
                    {
                        changes.thumbnail = Some((*code, size));
                    } else {
                        out.push(message("thumbnail", "", *code));
                    }
                }
                "photo" if !changes.photo => {
                    if self
                        .last_photo
                        .is_some_and(|t| t.elapsed() < Duration::from_millis(400))
                    {
                        out.push(message("photo", "", -1));
                    } else if host.save_dir().is_none() {
                        out.push(message("photo", "", 0));
                    } else {
                        self.last_photo = Some(Instant::now());
                        changes.photo = true;
                    }
                }
                "ime" => changes.ime = Some((body.parse().unwrap_or(0), *code)),
                "exists" => {
                    let present = self.files.exists(host, body);
                    out.push(message("slot", body, i32::from(present)));
                }
                "preview" | "preview.prev" => {
                    use desktop_files::Preview;
                    let info = host.save_dir().map_or(Preview::Missing, |root| {
                        desktop_files::preview(root, body, name == "preview.prev")
                    });
                    let status = match info {
                        Preview::Missing => "empty",
                        Preview::Broken => "broken",
                        Preview::Legacy => "legacy",
                        Preview::Page(fields) => {
                            for (key, value) in fields {
                                out.push(message(&format!("preview.{key}"), &value, *code));
                            }
                            "ok"
                        }
                    };
                    out.push(message("preview.status", status, *code));
                }
                "load" | "load.prev" => {
                    let from = self.files.load(host, body, name == "load.prev");
                    if from > 0 {
                        self.reset();
                        changes.reload = true;
                        out.clear();
                        out.push(message("loaded", body, from));
                        break;
                    }
                    out.push(message("loaded", body, 0));
                }
                "pref.read" => {
                    if let Some(root) = host.save_dir() {
                        for (key, value) in desktop_files::read_preferences(root) {
                            out.push(message("pref", &key, value));
                        }
                    }
                }
                "pref.write" => {
                    let prefs = signals
                        .iter()
                        .filter(|(n, _, _)| n == "pref")
                        .take(33)
                        .map(|(_, k, v)| (k.clone(), *v))
                        .collect();
                    let ok = host
                        .save_dir()
                        .is_some_and(|root| desktop_files::write_preferences(root, &prefs).is_ok());
                    if !ok {
                        out.push(message("pref.failed", "", 0));
                    }
                }
                "timeline.pin" => host.pin_to_present(body),
                "timeline.stage" => self.history.prepare(host),
                "timeline.commit" => {
                    if let Some(data) = self.history.commit() {
                        out.push(message("timeline.buffer", &data, 1));
                    } else {
                        out.push(message("timeline.buffer", "", 0));
                    }
                }
                "timeline.discard" => self.history.pending = None,
                "timeline.brush" => {
                    self.history.brush =
                        host.bookmark().ok().filter(|d| d.len() <= 32 * 1024 * 1024)
                }
                "timeline.drop_brush" => self.history.brush = None,
                "timeline.keep" => {
                    if let Some(data) = self.history.brush.take() {
                        self.history.append(data);
                    }
                }
                "timeline.return" => {
                    let amend = signals.iter().find(|(name, _, _)| name == "timeline.amend");
                    let restored = if body.is_empty() {
                        self.history.step(host, true)
                    } else {
                        self.history.reject(host, body)
                    };
                    if restored {
                        if let Some(studio) = &mut self.studio {
                            studio.reset();
                        }
                        self.history.pending = None;
                        self.history.brush = None;
                        out.clear();
                        out.push(message(
                            "timeline",
                            if amend.is_some() { "revise" } else { "reject" },
                            1,
                        ));
                        if let Some((_, words, _)) = amend {
                            out.push(message("amend", words, 0));
                        }
                        changes.reload = true;
                        break;
                    }
                    out.push(message("timeline", "reject", 0));
                }
                "timeline.amend" => {}
                "timeline.mark" => {
                    // Mod 需要在变更生效前留一份副本。带标签的请求等下一帧回执后再写岛。
                    if !self.history.mark(host) {
                        out.push(message("timeline", "", 0));
                    } else if !body.is_empty() && body.len() <= 96 {
                        out.push(message("timeline.marked", body, *code));
                    }
                }
                "timeline.undo" | "timeline.redo" => {
                    let back = name == "timeline.undo";
                    if self.history.step(host, back) {
                        self.history.pending = None;
                        self.history.brush = None;
                        if let Some(studio) = &mut self.studio {
                            studio.reset();
                        }
                        out.clear();
                        out.push(message("timeline", body, if back { 1 } else { 2 }));
                        changes.reload = true;
                        break;
                    }
                    out.push(message("timeline", "", 0));
                }
                "save" if realtime => {
                    if let Err(e) = self.files.schedule(host, body) {
                        eprintln!("faux-wgpu: 无法写入存档 {e}");
                        out.push(message("saved", body, 0));
                    }
                }
                "save" => {
                    let ok = self.files.save(host, body).is_ok();
                    out.push(message("saved", body, i32::from(ok)));
                }
                "restart" => {
                    if host.restart().is_ok() {
                        self.reset();
                        changes.reload = true;
                        out.clear();
                        out.push(message("restart", "", *code));
                        break;
                    }
                }
                k if k.starts_with("folio.") && self.studio.is_some() => {
                    let files = if cli.sources.iter().any(|(_, is_mod)| *is_mod) {
                        None
                    } else {
                        host.save_dir()
                    };
                    self.folio.dispatch(files, &k[6..], body, *code, out);
                }
                k if k.starts_with("forge.") => {
                    if let Some(studio) = &mut self.studio {
                        studio.dispatch(host, &k[6..], body, *code, out)
                    } else if k == "forge.ready" {
                        out.push(message("forge.ready", "", -1))
                    } else if matches!(k, "forge.run" | "forge.make" | "forge.sample") {
                        out.push(message("forge.error", "创作工作室未启动", 0))
                    }
                }
                "assistant" => out.push(message(
                    "assistant",
                    "",
                    i32::from(self.assistant.is_some()),
                )),
                "ask" => {
                    if !self
                        .assistant
                        .as_mut()
                        .is_some_and(|agent| agent.begin(body, *code))
                    {
                        out.push(message("reply.error", "", *code));
                    }
                }
                "cancel" => {
                    if let Some(agent) = &mut self.assistant {
                        agent.inflight = None;
                    }
                }
                "music" | "ambience" | "weather" | "sound" if realtime => {
                    if !self.audio_opened {
                        self.audio_opened = true;
                        self.mixer = Mixer::open();
                        if cli.replay.is_some() {
                            eprintln!(
                                "faux-wgpu: 窗口音频设备{}",
                                if self.mixer.is_some() {
                                    "已就绪"
                                } else {
                                    "不可用，静音回放"
                                }
                            );
                        }
                    }
                    if let Some(mixer) = &mut self.mixer {
                        let channel = match name.as_str() {
                            "music" => 0,
                            "ambience" => 1,
                            "weather" => 3,
                            _ => 2,
                        };
                        let level = if cli.replay.is_some() && *code > 0 {
                            1
                        } else {
                            *code
                        };
                        mixer.play(&cli.asset_root, channel, body, level);
                    }
                }
                _ => {}
            }
        }
        if !changes.reload {
            self.folio.render(out);
        }
        changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rapid_followup_waits_and_a_cancelled_letter_takes_no_turn() {
        let gate = MailGate::default();
        let gap = Duration::from_millis(18);
        let (_live, stopped) = mpsc::channel();
        let start = Instant::now();
        assert!(gate.reserve(&stopped, gap));
        let (cancel, gone) = mpsc::channel();
        drop(cancel);
        assert!(!gate.reserve(&gone, gap));
        assert!(gate.reserve(&stopped, gap));
        assert!(start.elapsed() >= gap);
    }
    #[test]
    fn scripted_inputs_stay_offline() {
        let file = std::env::temp_dir().join(format!("offline-fixture-{}", std::process::id()));
        std::fs::create_dir_all(&file).unwrap();
        std::fs::write(file.join("prompt.txt"), "Test").unwrap();
        std::fs::write(file.join("test.key"), "").unwrap();
        let mut cli = crate::parse_args_from(vec!["demo.fox".into()]).unwrap();
        cli.assistant_prompt = Some("prompt.txt".to_string());
        cli.asset_root = file.clone();
        cli.assistant_key = Some(file.join("test.key"));
        assert!(Assistant::open(&cli).is_some());
        cli.headless_png = Some(file.join("headless.png"));
        assert!(Assistant::open(&cli).is_none());
        cli.await_reply = true;
        assert!(Assistant::open(&cli).is_some());
        cli.await_reply = false;
        cli.headless_png = None;
        cli.send_inputs.push((0, "example".into()));
        assert!(Assistant::open(&cli).is_none());
        cli.sources.push(("external.fox".into(), true));
        cli.await_reply = true;
        assert!(Assistant::open(&cli).is_none());
        std::fs::remove_dir_all(file).unwrap();
    }
    #[test]
    fn long_proposal_preserves_all_valid_quantities() {
        let data = json!({"action":15,"area":1,"budget":450,"option":2,"rank_shop":1,"ranks":2,
            "orders":2,"orders_first":0,"savings":2300,"shop":0,"second":4,"third":1,"stages":3,
            "target":0,"say":"收到","trips":2,"units":3,"route":1});
        let events = decode(&data, 10);
        assert!(events.contains(&message("reply.field", "units", 3)));
        assert!(events.contains(&message("reply.field", "trips", 2)));
        assert_eq!(events.last(), Some(&message("reply.end", "收到", 10)));
    }
    #[test]
    fn suggestions_are_data() {
        let result = decode(
            &json!({"say":"收到\n会长","../quit":1,"action":3,"irrelevant":{},"budget":123456789123_i64}),
            7,
        );
        assert_eq!(
            result,
            [
                message("reply.begin", "", 7),
                message("reply.field", "action", 3),
                message("reply.end", "收到会长", 7)
            ]
        );
    }
}
