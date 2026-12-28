//! An async handoff. A draft is private until both build and the callbacks
//! finish on a disposable copy. Rendering never waits on a network request.
use super::*;
use crate::{
    CliArgs, host::SessionHost, protocol::HostInput, renderer::asset_path, services::message,
};
use base64::prelude::*;
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::Duration,
};

#[derive(Deserialize)]
pub struct Stamp {
    pub id: i32,
    pub name: String,
    path: String,
    pub w: u32,
    pub h: u32,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub eyes: Option<[i32; 4]>,
    #[serde(default)]
    pub hat: bool,
    #[serde(default)]
    pub wing: bool,
    #[serde(default)]
    pub seat: Option<i32>,
}
#[derive(Deserialize)]
pub struct Catalog {
    pub materials: Vec<String>,
    #[serde(default)]
    pub tiles: bool,
    pub stamps: Vec<Stamp>,
    #[serde(skip)]
    pub pictures: BTreeMap<i32, String>,
    #[serde(default)]
    pub examples: Vec<Example>,
    #[serde(default)]
    pub guides: Vec<Example>,
}
#[derive(Deserialize)]
pub struct Example {
    pub name: String,
    pub source: String,
    #[serde(default)]
    pub tags: Vec<String>,
}
pub struct Network {
    pub key: PathBuf,
    pub prompt: String,
    pub http: ureq::Agent,
    pub(super) search: search::Search,
    pub running: std::sync::Mutex<()>,
}
impl Network {
    fn open(cli: &CliArgs) -> Option<Self> {
        if std::env::var_os("STARHARBOR_LOCAL").as_deref() == Some(std::ffi::OsStr::new("1"))
            || cli.sources.iter().any(|(_, is_mod)| *is_mod)
            || !cli.await_reply
                && (cli.replay.is_some()
                    || cli.headless_png.is_some()
                    || !cli.send_inputs.is_empty())
        {
            return None;
        }
        let key = cli.assistant_key.clone()?;
        let len = key.metadata().ok()?.len();
        if len < 8 || len > 260 {
            return None;
        }
        let path = asset_path(&cli.asset_root, cli.assistant_prompt.as_deref()?).ok()?;
        let prompt = fs::read_to_string(path).ok()?;
        if prompt.len() > 32768 || prompt.is_empty() {
            return None;
        }
        let http = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .max_redirects(0)
                .timeout_global(Some(Duration::from_secs(85)))
                .timeout_connect(Some(Duration::from_secs(8)))
                .build(),
        );
        Some(Network {
            key,
            prompt,
            http,
            search: search::Search::default(),
            running: Default::default(),
        })
    }
}
impl Catalog {
    fn open(cli: &CliArgs) -> Result<Self, String> {
        let root = &cli.asset_root;
        let path = asset_path(root, cli.atelier.as_deref().ok_or("缺少画册")?)?;
        let raw = fs::read(path).map_err(|_| "无法打开画册")?;
        if raw.len() > 2 * 1024 * 1024 {
            return Err("画册过大".into());
        }
        let mut list: Self = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
        if list.stamps.len() > 255 || list.materials.len() != 64 {
            return Err("画册编号越界".into());
        }
        if list.guides.len() > 32
            || list.guides.iter().any(|g| {
                g.source.len() > 8192
                    || g.name.len() > 96
                    || g.tags.len() > 100
                    || g.tags.iter().any(|tag| tag.is_empty() || tag.len() > 100)
            })
        {
            return Err("工坊参考页超出篇幅限制".into());
        }
        if list.tiles {
            for m in 1..=63 {
                for (wall, face) in ["top", "side"].iter().enumerate() {
                    let path = asset_path(root, &format!("assets/matter/{face}{m}.png"))?;
                    let bytes =
                        fs::read(path).map_err(|_| format!("缺少材料 {m} 的{face}面原画"))?;
                    let mut uri = crate::thumbnail::PREFIX.to_owned();
                    BASE64_STANDARD.encode_string(&bytes, &mut uri);
                    let image = crate::thumbnail::decode(&uri)?;
                    if image.width() != 20 || image.height() != if wall == 0 { 20 } else { 12 } {
                        return Err("材料纹理尺寸不正确".into());
                    }
                    list.pictures.insert(-m * 2 - wall as i32, uri);
                }
            }
        }
        for stamp in &list.stamps {
            let path = asset_path(root, &stamp.path)?;
            if !(1..=255).contains(&stamp.id)
                || !stamp.path.ends_with(".png")
                || list.pictures.contains_key(&stamp.id)
                || !(1..=96).contains(&stamp.w)
                || !(1..=96).contains(&stamp.h)
            {
                return Err(format!("素材 {} 的信息有误", stamp.id));
            }
            let data = fs::read(path).map_err(|_| format!("找不到素材 {}", stamp.name))?;
            if data.len() > 60000 {
                return Err("点阵原画过大".into());
            }
            let mut uri = crate::thumbnail::PREFIX.to_string();
            BASE64_STANDARD.encode_string(&data, &mut uri);
            let img = crate::thumbnail::decode(&uri)?;
            if img.width() != stamp.w || img.height() != stamp.h {
                return Err(format!("素材 {} 的尺寸不匹配", stamp.id));
            }
            list.pictures.insert(stamp.id, uri);
        }
        Ok(list)
    }
}
pub struct Site {
    pub focus: i32,
    pub mark: i32,
    pub target: i32,
    pub area: Option<[i32; 4]>,
    pub cells: Vec<i32>,
    pub request: String,
    pub contract: Option<serde_json::Value>,
    pub ledger: String,
    pub retune: bool,
    pub pin: Option<Pin>,
    pub footing: Foundation,
    pub origin: Foundation,
    pub plot: Option<[i32; 4]>,
}
pub struct Draft {
    pub slot: i32,
    pub title: String,
    pub code: String,
    pub report: String,
    pub work: Work,
    pub notes: serde_json::Value,
    pub site: Option<Site>,
}
pub enum Status {
    Stage(i32, String),
    Motif(i32),
    Sketch(String, i32),
    Outline(sketch::Trace),
    Unfinished(String, i32, String),
    Speak(String),
    Complete(Draft),
    Fault(String),
}
#[derive(Clone)]
pub struct Context {
    pub catalogue: Arc<Catalog>,
    pub network: Option<Arc<Network>>,
    pub project: Project,
    pub request: String,
    pub slot: i32,
    pub send: Sender<Status>,
    pub stop: Arc<AtomicBool>,
}
impl Context {
    pub fn stage(&self, id: i32, title: impl Into<String>) {
        let _ = self.send.send(Status::Stage(id, title.into()));
    }
    pub fn cancelled(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}
struct Waiting {
    rx: Receiver<Status>,
    stop: Arc<AtomicBool>,
    mode: i32,
    slot: i32,
}
impl Drop for Waiting {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
#[derive(Serialize, Deserialize)]
struct Queue {
    events: VecDeque<Effect>,
    mode: i32,
    slot: i32,
    report: String,
}
impl Queue {
    // 存档可编辑，永远不把来自回执的字符串作为通道名或资源路径执行。
    fn read(text: &str, count: i32) -> Option<Self> {
        if text.len() >= MAX_PACKET as usize || count < 1 {
            return None;
        }
        let mut queue: Self = serde_json::from_str(text).ok()?;
        if !(0..128).contains(&queue.slot)
            || !(0..=LAST_MODE).contains(&queue.mode)
            || queue.events.len() > 85020
            || count as usize > queue.events.len()
            || queue.report.len() > 1024
        {
            return None;
        }
        let skip = queue.events.len() - count as usize;
        queue.events.drain(..skip);
        for e in &queue.events {
            let v = e.v;
            let valid = match e.k.as_str() {
                "cell" => (0..BANK * 2).contains(&v),
                "masonry" => {
                    (0..64 * 262144).contains(&v)
                        && v % 512 >= 256
                        && v / 512 % 512 >= 256
                        && !e.s.is_empty()
                        && e.s.len() <= 64
                }
                "prop" => {
                    (0..AREA as i32 * 65536).contains(&v)
                        && v % 65536 < 33792
                        && v % 1024 <= MAX_ART
                }
                "shelf" => (0..SIZE as i32 * 512).contains(&v),
                "visit" => (0..AREA as i32 * 256).contains(&v) && (4..=240).contains(&(v % 256)),
                "fscale" => (0..SIZE as i32 * 1024).contains(&v) && v % 1024 <= 600,
                "beam" => (0..SIZE as i32 * 256).contains(&v),
                "plaque" => (0..SIZE as i32).contains(&v) && e.s.len() <= 512,
                "jump" => (0..AREA as i32 * 32).contains(&v),
                "leap" => (0..32 * 32).contains(&v) && (1..=15).contains(&(v % 32)),
                "actor" => {
                    (0..SIZE as i32 * 32).contains(&v)
                        && e.s.parse::<i32>().is_ok_and(|dress| {
                            (1..512).contains(&(dress % 1024))
                                && (20..=600).contains(&(dress / 1024 % 1024))
                                && (0..=900).contains(&(dress / 1048576))
                        })
                }
                "retire" => (0..32).contains(&v),
                "score" => (0..100000000).contains(&v) && e.s.len() <= 512,
                "bubble" => (0..SIZE as i32).contains(&v) && e.s.len() <= 512,
                "chime" => (1..8).contains(&v),
                "scale" => (0..AREA as i32 * 1024).contains(&v),
                "lamp" => (0..AREA as i32 * 256).contains(&v),
                "burst" => (0..SIZE as i32 * 16).contains(&v),
                "bind" => (256..512).contains(&(v / 1024)) && (256..512).contains(&(v % 1024)),
                "paint" => {
                    (256..=MAX_ART).contains(&v)
                        && e.s.len() < 60000
                        && crate::thumbnail::decode(&e.s)
                            .is_ok_and(|im| im.width() <= 96 && im.height() <= 96)
                }
                "value" => (0..512).contains(&v) && e.s.parse::<i32>().is_ok(),
                "rule" => (0..16384).contains(&v),
                "step" | "say" => e.s.len() <= 512,
                "note" => (0..AREA as i32).contains(&v) && e.s.len() <= 512,
                _ => false,
            };
            if !valid {
                return None;
            }
        }
        Some(queue)
    }
}
pub struct Studio {
    catalogue: Arc<Catalog>,
    network: Option<Arc<Network>>,
    waiting: Option<Waiting>,
    clock: Option<Waiting>,
    relay: relay::Lane,
    offer: Option<Draft>,
    delivering: Option<Queue>,
}
fn send(out: &mut Vec<HostInput>, k: &str, s: &str, n: i32) {
    out.push(message(&format!("forge.{k}"), s, n));
}
impl Studio {
    pub fn open(cli: &CliArgs) -> Option<Self> {
        cli.atelier.as_ref()?;
        let book = match Catalog::open(cli) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("faux-wgpu: 工作室未启动：{e}");
                return None;
            }
        };
        Some(Self {
            catalogue: Arc::new(book),
            network: Network::open(cli).map(Arc::new),
            waiting: None,
            clock: None,
            relay: relay::Lane::default(),
            offer: None,
            delivering: None,
        })
    }
    pub fn reset(&mut self) {
        self.waiting = None;
        self.clock = None;
        self.relay = relay::Lane::default();
        self.offer = None;
        self.delivering = None;
    }
    pub fn dispatch(
        &mut self,
        host: &SessionHost,
        kind: &str,
        body: &str,
        n: i32,
        out: &mut Vec<HostInput>,
    ) {
        let mode = match kind {
            "ready" => {
                send(out, "ready", "", i32::from(self.network.is_some()));
                return;
            }
            "stop" => {
                self.waiting = None;
                self.offer = None;
                if self.delivering.as_ref().is_some_and(|q| q.mode == 0) {
                    self.delivering = None;
                }
                return;
            }
            "land" => {
                if let Some(d) = self.offer.take() {
                    self.start(d, 0, out)
                } else {
                    send(out, "error", "这次试做还没准备好。", 0)
                }
                return;
            }
            "resume" => {
                self.reset();
                self.delivering = Queue::read(body, n);
                if self.delivering.is_some() {
                    self.deliver(0, out);
                } else {
                    send(out, "error", "上次施工记录已损坏，岛上完成的部分还在。", 0);
                }
                return;
            }
            "more" => {
                self.deliver(n, out);
                return;
            }
            "run" | "revise" | "make" | "sample" | "refresh" => 0,
            "tick" => 1,
            "hit" => 2,
            "edits" => 3,
            "use" => 4,
            "pad" => 5,
            _ => return,
        };
        let mut pending_draft = None;
        if kind == "refresh" {
            let Some(prior) = self.offer.take() else {
                send(out, "error", "没有可复验的草稿。", 0);
                return;
            };
            pending_draft = Some(prior);
        }
        let slot = if let Some(d) = &pending_draft {
            d.slot
        } else if mode == 2 || mode == 5 {
            n / 4096
        } else {
            n
        };
        if (!(0..128).contains(&slot) && !(kind == "make" && slot == -1)) || body.len() > MAX_SOURCE
        {
            send(
                out,
                if mode == 0 { "error" } else { "lost" },
                "作品或编号超出了范围",
                slot,
            );
            return;
        }
        if mode != 0 && (self.clock.is_some() || self.delivering.is_some()) {
            send(out, "idle", "", slot);
            return;
        }
        if mode == 0 {
            self.waiting = None;
            self.offer = None;
        }
        let mut project = match host.vm_resources().and_then(|snapshot| match snapshot {
            Some(resources) => Project::from_vm(&resources),
            None => Project::from_session(host.session()),
        }) {
            Ok(v) => v,
            Err(e) => {
                send(out, if mode == 0 { "error" } else { "lost" }, &e, slot);
                return;
            }
        };
        project.board.stamps.extend(self.catalogue.pictures.clone());
        project.board.seats = self
            .catalogue
            .stamps
            .iter()
            .filter_map(|s| s.seat.map(|n| (s.id, n)))
            .collect();
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let pending = Some(Waiting {
            rx,
            mode,
            slot,
            stop: stop.clone(),
        });
        if mode == 0 {
            self.waiting = pending;
        } else {
            self.clock = pending;
        }
        let mut request = body.to_string();
        if let Some(site) = pending_draft.as_ref().and_then(|d| d.site.as_ref()) {
            request = site.request.clone();
            project.focus = site.focus;
            project.mark = site.mark;
            project.target = site.target;
            project.board.focus = [site.focus / 48 - 24, site.focus % 48 - 24];
            project.board.footing = site.footing;
            project.board.pin = site.pin;
            project.region = site.area;
            project.board.area = site.area;
            project.selection = site.cells.clone();
            project.board.selection = site.cells.clone();
        }
        let ctx = Context {
            catalogue: self.catalogue.clone(),
            network: self.network.clone(),
            project,
            request,
            slot,
            send: tx.clone(),
            stop,
        };
        let action = kind.to_owned();
        let lane = self.relay.clone();
        std::thread::spawn(move || {
            let result = if let Some(draft) = pending_draft {
                let contract = draft.site.as_ref().and_then(|s| s.contract.as_ref());
                agent::prove(
                    &ctx,
                    draft.slot,
                    &draft.title,
                    &draft.code,
                    &draft.report,
                    contract,
                )
                .map(Status::Complete)
            } else if mode == 0 {
                agent::compose(&ctx, &action)
            } else {
                Self::replay(ctx.project, mode, slot, n % 4096, lane).map(Status::Complete)
            };
            let _ = tx.send(result.unwrap_or_else(Status::Fault));
        });
    }
    fn replay(
        mut p: Project,
        mode: i32,
        slot: i32,
        touch: i32,
        lane: relay::Lane,
    ) -> Result<Draft, String> {
        p.surround(slot);
        p.board.maker = slot + 1;
        if mode == 5 {
            if !(1..=5).contains(&touch) {
                return Err("按键编号无效。".into());
            }
            p.board.pad = touch;
        }
        if mode == 4 {
            if p.brush_slot != slot || p.brush.is_empty() {
                return Err("没有收到有效笔画。".into());
            }
            p.board.brush = std::mem::take(&mut p.brush);
        }
        if mode == 3 {
            let begin = p.offsets.get(slot as usize).copied().unwrap_or(0);
            p.board.edits = p.hand_log.split_off(begin);
        }
        p.board.bindings = p.bindings(slot);
        p.board.players = p.players(slot);
        if mode == 2 && p.tapped >= 0 && p.tapped / 32 == slot {
            p.board.tapped = Some(p.tapped % 32);
        }
        let part = p
            .pieces
            .into_iter()
            .find(|e| e.id == slot as usize && e.active)
            .ok_or("这件作品已暂停")?;
        p.board.tick = part.tick.saturating_add(i32::from(mode == 1));
        part.anchor(&mut p.board);
        p.board.pin = None;
        if mode == 2 && (0..2304).contains(&touch) {
            p.board.touch = Some([touch / 48 - 24, touch % 48 - 24]);
        }
        let work = lane.call(Job {
            code: part.source,
            state: part.state,
            world: p.board,
            mode,
            ..Job::default()
        })?;
        Ok(Draft {
            slot,
            title: String::new(),
            code: String::new(),
            report: String::new(),
            work,
            notes: serde_json::Value::Null,
            site: None,
        })
    }
    pub fn poll(&mut self, out: &mut Vec<HostInput>, wait: bool) {
        self.poll_lane(out, wait, true);
        self.poll_lane(out, wait, false);
    }
    fn poll_lane(&mut self, out: &mut Vec<HostInput>, wait: bool, background: bool) {
        let mut lane = if background {
            self.clock.take()
        } else {
            self.waiting.take()
        };
        while let Some(p) = &lane {
            let next = if wait {
                p.rx.recv_timeout(Duration::from_secs(94))
                    .unwrap_or_else(|_| Status::Fault("与工作室的连接中断了".into()))
            } else {
                match p.rx.try_recv() {
                    Ok(v) => v,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(_) => Status::Fault("工作室意外中断".into()),
                }
            };
            let mode = p.mode;
            let slot = p.slot;
            match next {
                Status::Stage(n, line) => send(out, "stage", &line, n),
                Status::Motif(id) => send(out, "motif", "", id),
                Status::Outline(map) => Self::outline(out, map),
                Status::Sketch(body, size) => send(out, "sketch", &body, size),
                Status::Unfinished(code, id, reason) => {
                    send(out, "failure", &reason, id);
                    send(out, "unfinished", &code, id);
                }
                Status::Speak(reply) => {
                    lane = None;
                    send(out, "speak", &reply, slot);
                }
                Status::Fault(e) => {
                    lane = None;
                    if mode == 0
                        && let Some(row) = e
                            .split_once("第 ")
                            .and_then(|(_, s)| s.split_whitespace().next())
                            .and_then(|s| s.parse::<i32>().ok())
                    {
                        send(out, "row", "", row);
                    }
                    send(out, if mode == 0 { "error" } else { "lost" }, &e, slot);
                }
                Status::Complete(draft) => {
                    lane = None;
                    if mode == 0 {
                        self.preview(&draft, out);
                        self.offer = Some(draft);
                    } else {
                        self.start(draft, mode, out);
                    }
                }
            }
        }
        if background {
            self.clock = lane;
        } else {
            self.waiting = lane;
        }
    }
    fn outline(out: &mut Vec<HostInput>, map: sketch::Trace) {
        send(out, "outline", "", map.count);
        for value in map.marks {
            send(out, "point", "", value);
        }
    }
    fn preview(&self, d: &Draft, out: &mut Vec<HostInput>) {
        Self::outline(out, sketch::trace(&d.work.effects));
        let mut stamps = std::collections::BTreeSet::new();
        let mut low = [48, 48];
        let mut high = [-1, -1];
        let mut count = 0;
        let mut sketch = None;
        if let Some(g) = &d.work.gift
            && g.picture < 256
        {
            send(out, "motif", "", g.picture);
            stamps.insert(g.picture);
        }
        for e in &d.work.effects {
            let k = match e.k.as_str() {
                "cell" => {
                    count += 1;
                    e.v % BANK / 2048
                }
                "prop" => {
                    let id = e.v % 1024;
                    if id > 0 && id < 256 && stamps.len() < 8 && stamps.insert(id) {
                        send(out, "motif", "", id);
                    }
                    e.v / 65536
                }
                "actor" => {
                    let id = e.s.parse::<i32>().unwrap_or(0) % 1024;
                    if id > 0 && id < 256 && stamps.len() < 8 && stamps.insert(id) {
                        send(out, "motif", "", id);
                    }
                    e.v / 1024
                }
                "shelf" => {
                    let id = e.v % 512;
                    if id > 0 && id < 256 && stamps.len() < 8 && stamps.insert(id) {
                        send(out, "motif", "", id);
                    }
                    e.v / 16384
                }
                "beam" => e.v / 8192,
                "lamp" => e.v / 256,
                "note" => e.v,
                "paint" => {
                    if sketch.is_none() {
                        sketch = Some(e);
                    }
                    continue;
                }
                _ => continue,
            };
            if !(0..2304).contains(&k) {
                continue;
            }
            low[0] = low[0].min(k / 48);
            low[1] = low[1].min(k % 48);
            high[0] = high[0].max(k / 48);
            high[1] = high[1].max(k % 48);
        }
        if let Some(e) = sketch
            && let Ok(im) = crate::thumbnail::decode(&e.s)
        {
            send(out, "sketch", &e.s, (im.width() * 128 + im.height()) as i32);
        }
        if high[0] >= 0 {
            send(
                out,
                "bounds",
                "",
                (low[0] * 48 + low[1]) * 4096 + high[0] * 48 + high[1],
            );
        }
        send(out, "offer", &d.title, count);
    }
    fn start(&mut self, d: Draft, mode: i32, out: &mut Vec<HostInput>) {
        let w = d.work;
        let id = d.slot;
        let size = w.effects.len() as i32;
        if mode == 0 {
            let live = d.site.as_ref().is_some_and(|s| s.retune);
            send(out, if live { "retune" } else { "begin" }, &d.title, id);
            if let Some(s) = d.site {
                send(out, "foundation", "", s.origin.code());
                send(out, "ledger", &s.ledger, id);
                send(out, "parcel", "", plot_code(s.plot));
            }
            if let Some(g) = &w.gift {
                send(out, "gift", &g.name, g.picture + g.radius * 512);
            }
            send(out, "script", &d.code, size);
        } else {
            send(out, "sync", "", id + 128 * (mode - 1));
        }
        send(out, "memory", &w.state, w.seed as i32);
        if mode == 0 {
            send(out, "watch", "", i32::from(w.has_edit));
            send(out, "pad", "", i32::from(w.has_pad));
        }
        send(out, "pace", "", w.interval + 1024 * i32::from(w.has_touch));
        self.delivering = Some(Queue {
            events: w.effects.into(),
            slot: id,
            report: d.report,
            mode,
        });
        if (mode == 0 || size > 96)
            && size > 0
            && let Some(queue) = &self.delivering
            && let Ok(data) = serde_json::to_string(queue)
        {
            send(out, "receipt", &data, size);
        }
        self.deliver(if mode == 0 { 0 } else { 96 }, out);
    }

    fn deliver(&mut self, n: i32, out: &mut Vec<HostInput>) {
        let Some(q) = &mut self.delivering else {
            send(out, "empty", "", 0);
            return;
        };
        let mut budget = n.clamp(0, 192);
        while budget > 0
            && let Some(e) = q.events.pop_front()
        {
            budget -= 1;
            match e.k.as_str() {
                "paint" => {
                    if let Ok(img) = crate::thumbnail::decode(&e.s) {
                        let size = img.width() * 128 + img.height();
                        let alphabet =
                            b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz-_";
                        let image = img.to_rgba8();
                        let alpha = image
                            .as_raw()
                            .chunks(24)
                            .map(|pixels| {
                                let mask = pixels
                                    .chunks_exact(4)
                                    .enumerate()
                                    .fold(0usize, |bits, (i, pixel)| {
                                        bits | (usize::from(pixel[3] > 63) << i)
                                    });
                                char::from(alphabet[mask])
                            })
                            .collect::<String>();
                        let mut lo = [image.width(), image.height()];
                        let mut hi = [0, 0];
                        for (x, y, pixel) in image.enumerate_pixels() {
                            if pixel[3] > 63 {
                                lo[0] = lo[0].min(x);
                                lo[1] = lo[1].min(y);
                                hi[0] = hi[0].max(x + 1);
                                hi[1] = hi[1].max(y + 1);
                            }
                        }
                        send(out, "mask", &alpha, e.v);
                        if hi[0] > 0 {
                            send(
                                out,
                                "extent",
                                "",
                                (((lo[0] * 128 + lo[1]) * 128 + hi[0]) * 128 + hi[1]) as i32,
                            );
                        }
                        send(out, "paint", &e.s, e.v * 16384 + size as i32);
                    }
                }
                "value" => {
                    send(out, "register", "", e.v);
                    send(out, "value", "", e.s.parse().unwrap_or_default());
                }
                "step" => {
                    if q.mode == 0 {
                        send(out, "step", &e.s, q.events.len() as i32);
                        break;
                    }
                }
                "say" if q.mode == 0 => q.report = e.s,
                "actor" => {
                    if let Ok(dress) = e.s.parse() {
                        send(out, "dress", "", dress);
                        send(out, "actor", "", e.v);
                    }
                }
                "retire" | "score" | "bubble" | "chime" | "bind" | "say" | "note" | "burst"
                | "jump" | "leap" | "scale" | "cell" | "prop" | "lamp" | "shelf" | "beam" | "plaque"
                | "fscale" | "visit" | "masonry" | "rule" => send(out, &e.k, &e.s, e.v),
                _ => {}
            }
        }
        if q.events.is_empty() {
            send(
                out,
                if q.mode == 0 { "done" } else { "idle" },
                &q.report,
                q.slot,
            );
            self.delivering = None;
        } else {
            send(out, "remaining", "", q.events.len() as i32);
        }
    }
}
