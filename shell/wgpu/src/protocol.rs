//! 解析 Faux 表现域（`wgpu.gfx.*`）发出的原生请求，并负责向模拟域构造 `wgpu.input.InputEvent`。

use faux::code::{Float, Value};
use faux::run::{Json, Session};
use faux::vm::{Native, Request};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// 外壳侧收集的强类型输入事件，分发给 InputEvent 或 ServiceEvent。
#[derive(Clone, Debug, PartialEq)]
pub enum HostInput {
    Key(String, bool),
    PointerDelta(f64, f64),
    PointerPos(f64, f64),
    MouseButton(i32, bool),
    Wheel(i32),
    Text(String),
    Touch(i32, i32, f64, f64),
    Tick(f64),
    Resize(i32, i32),
    Channel(crate::channel::ChannelEvent),
    Service(String, String, i32),
}

/// 过滤键盘或 IME 输入中的控制字符；若结果为空则返回 `None`。
pub fn filter_text_input(raw: &str) -> Option<String> {
    let filtered: String = raw.chars().filter(|ch| !ch.is_control()).collect();
    if filtered.is_empty() { None } else { Some(filtered) }
}

fn encode_fix(v: f64) -> Result<Json, String> {
    // 先取到定点格子上再写成精确的十进制，各执行引擎收到的才是同一个数。
    let raw = crate::tier2::encode_fix_q32(v)?;
    let mut text = format!("{:.32}", raw as f64 / (1i64 << 32) as f64);
    if text.contains('.') {
        let trimmed = text.trim_end_matches('0').trim_end_matches('.');
        text.truncate(trimmed.len());
    }
    if text == "-0" || text.is_empty() {
        text.clear();
        text.push('0');
    }
    Ok(Json::Number(text))
}

fn enum_variant(name: &str, args: Vec<Json>) -> Json {
    let mut map = BTreeMap::new();
    map.insert(name.to_string(), Json::List(args));
    Json::Object(map)
}

/// 通过 `faux::run::Json` 结构化构造 `wgpu.input.InputEvent`，避免手拼 JSON 字符串带来的转义问题。
pub fn encode_input(session: &Session, input: &HostInput) -> Result<Value, String> {
    let json = match input {
        HostInput::Channel(ev) => return session.input("std.channel.ChannelEvent", &ev.json()?.to_string()),
        HostInput::Key(code, down) => {
            enum_variant("Key", vec![Json::Text(code.clone()), Json::Bool(*down)])
        }
        HostInput::PointerDelta(dx, dy) => {
            enum_variant("PointerDelta", vec![encode_fix(*dx)?, encode_fix(*dy)?])
        }
        HostInput::PointerPos(x, y) => {
            enum_variant("PointerPos", vec![encode_fix(*x)?, encode_fix(*y)?])
        }
        HostInput::MouseButton(button, down) => {
            enum_variant("MouseButton", vec![Json::Number(button.to_string()), Json::Bool(*down)])
        }
        HostInput::Wheel(delta) => {
            enum_variant("Wheel", vec![Json::Number(delta.to_string())])
        }
        HostInput::Service(channel, payload, code) => enum_variant("Service", vec![
            Json::Text(channel.clone()), Json::Text(payload.clone()), Json::Number(code.to_string())
        ]),
        HostInput::Text(text) => enum_variant("Text", vec![Json::Text(text.clone())]),
        HostInput::Touch(id, phase, x, y) => enum_variant(
            "Touch",
            vec![
                Json::Number(id.to_string()),
                Json::Number(phase.to_string()),
                encode_fix(*x)?,
                encode_fix(*y)?,
            ],
        ),
        HostInput::Tick(dt) => enum_variant("Tick", vec![encode_fix(*dt)?]),
        HostInput::Resize(w, h) => {
            enum_variant("Resize", vec![Json::Number(w.to_string()), Json::Number(h.to_string())])
        }
    };
    let event = if matches!(input, HostInput::Service(..)) {
        "wgpu.input.ServiceEvent"
    } else {
        "wgpu.input.InputEvent"
    };
    session.input_json(event, &json)
}

/// 到这个编号为止的贴图槽位归外壳自己用。
pub(crate) const RESERVED_SLOTS: i32 = i32::MIN + (1 << 20);

/// 每会话隔离的贴图与静态 3D 网格缓存状态，由 `SessionHost` 持有并在重建/读档时清空。
#[derive(Default, Debug)]
pub struct RenderCacheState {
    meshes: HashMap<i32, i32>,
    textures: HashSet<i32>,
    pub(crate) samples: crate::sound::Bank,
}

impl RenderCacheState {
    pub fn clear(&mut self) {
        self.meshes.clear();
        self.textures.clear();
    }

    pub fn is_texture_cached(&self, slot: i32) -> bool {
        self.textures.contains(&slot)
    }

    pub fn is_mesh_cached(&self, mesh_id: i32, rev: i32) -> bool {
        self.meshes.get(&mesh_id).copied() == Some(rev)
    }

    pub fn record_frame(&mut self, frame: &FrameCommands) {
        for id in &frame.removed {
            self.meshes.remove(id);
        }
        for chunk in &frame.chunks {
            self.meshes.insert(chunk.id, chunk.rev);
        }
        for tex in &frame.textures {
            if tex.slot != -1 && tex.slot > RESERVED_SLOTS {
                self.textures.insert(tex.slot);
            }
        }
        for upload in &frame.mesh_uploads {
            self.meshes.insert(upload.id, upload.rev);
        }
        for surface in &frame.surfaces {
            self.meshes.insert(surface.id, surface.rev);
        }
        // 和贴图一样提交过就算数：文件有问题也只报一次，不会每帧重读。
        for (id, _) in &frame.mesh_files {
            self.meshes.insert(*id, 0);
        }
        for set in &frame.scatters {
            self.meshes.insert(set.id, set.rev);
        }
    }
}

thread_local! {
    static ACTIVE_RENDER_CACHE: RefCell<Option<Arc<Mutex<RenderCacheState>>>> = const { RefCell::new(None) };
}

/// RAII 作用域守卫：在当前线程上为一档解释器 `NATIVES` 绑定活动会话的 `RenderCacheState`。
/// 支持嵌套绑定并在退出时恢复先前状态，保证多会话与并发测试完全隔离。
pub struct RenderCacheScope {
    prev: Option<Arc<Mutex<RenderCacheState>>>,
}

impl RenderCacheScope {
    pub fn enter(cache: &Arc<Mutex<RenderCacheState>>) -> Self {
        let prev = ACTIVE_RENDER_CACHE.with(|cell| cell.borrow_mut().replace(Arc::clone(cache)));
        Self { prev }
    }
}

impl Drop for RenderCacheScope {
    fn drop(&mut self) {
        ACTIVE_RENDER_CACHE.with(|cell| {
            *cell.borrow_mut() = self.prev.take();
        });
    }
}

/// `wgpu.gfx` 里有返回值的外部函数，创建会话时登记。颜色是 (r, g, b, a) 四元组。
/// 其余没有返回值的函数由解释器记成请求，在 `collect_frame` 里解读。
pub const NATIVES: &[(&str, Native)] = &[
    ("wgpu.gfx.Color.rgb", |args| Some(Value::Tuple([args, &[Value::Float(Float(1.0))]].concat()))),
    ("wgpu.gfx.Color.rgba", |args| Some(Value::Tuple(args.to_vec()))),
    ("wgpu.gfx.Color.mix", color_mix),
    ("std.channel.channel_available", crate::channel::interp_available),
    ("std.channel.channel_ticket", crate::channel::interp_ticket),
    ("wgpu.sound.load_sample", |args| native_sample(args, true)),
    ("wgpu.sound.sample_cached", |args| native_sample(args, false)),
    ("wgpu.gfx.texture_cached", native_texture_cached),
    ("std.assets.pack_count", |args| crate::assets::interp("pack_count", args)),
    ("std.assets.pack_name", |args| crate::assets::interp("pack_name", args)),
    ("std.assets.pack_digest", |args| crate::assets::interp("pack_digest", args)),
    ("std.assets.path_count", |args| crate::assets::interp("path_count", args)),
    ("std.assets.pack_path", |args| crate::assets::interp("pack_path", args)),
    ("std.assets.asset_status", |args| crate::assets::interp("asset_status", args)),
    ("std.assets.asset_text", |args| crate::assets::interp("asset_text", args)),
    ("std.assets.asset_bytes", |args| crate::assets::interp("asset_bytes", args)),
    ("wgpu.gfx.mesh_cached", native_mesh_cached),
];

fn color_mix(args: &[Value]) -> Option<Value> {
    let [Value::Tuple(a), Value::Tuple(b), Value::Float(Float(ratio))] = args else { return None };
    let float = |value: &Value| match value {
        Value::Float(Float(x)) => *x,
        _ => 0.0,
    };
    Some(Value::Tuple(a.iter().zip(b).map(|(a, b)| Value::Float(Float(float(a) + (float(b) - float(a)) * ratio))).collect()))
}

fn native_sample(args: &[Value], load: bool) -> Option<Value> {
    let [Value::Text(path)] = args else { return None; };
    Some(Value::Bool(ACTIVE_RENDER_CACHE.with(|cell| {
        cell.borrow().as_ref().is_some_and(|cache| {
            let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
            if load { cache.samples.load(path) } else { cache.samples.get(path).is_some() }
        })
    })))
}

fn native_texture_cached(args: &[Value]) -> Option<Value> {
    let [Value::Int(slot)] = args else { return None };
    let slot = *slot as i32;
    let cached = ACTIVE_RENDER_CACHE.with(|cell| {
        cell.borrow()
            .as_ref()
            .is_some_and(|cache| cache.lock().unwrap_or_else(|e| e.into_inner()).is_texture_cached(slot))
    });
    Some(Value::Bool(cached))
}

fn native_mesh_cached(args: &[Value]) -> Option<Value> {
    let [Value::Int(mesh_id), Value::Int(rev)] = args else { return None };
    let mesh_id = *mesh_id as i32;
    let rev = *rev as i32;
    let cached = ACTIVE_RENDER_CACHE.with(|cell| {
        cell.borrow()
            .as_ref()
            .is_some_and(|cache| cache.lock().unwrap_or_else(|e| e.into_inner()).is_mesh_cached(mesh_id, rev))
    });
    Some(Value::Bool(cached))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Projection {
    Perspective { fov_deg: f32 },
    Orthographic { height: f32 },
}

#[derive(Clone, Copy, Debug)]
pub struct CameraCmd {
    pub eye: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub projection: Projection,
}

impl Default for CameraCmd {
    fn default() -> Self {
        Self {
            eye: [0.0, 4.0, 10.0],
            yaw: 0.0,
            pitch: -0.25,
            projection: Projection::Perspective { fov_deg: 70.0 },
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct LightCmd {
    pub dir: [f32; 3],
    pub intensity: f32,
    pub ambient: f32,
}

impl Default for LightCmd {
    fn default() -> Self {
        Self { dir: [0.45, 0.85, 0.35], intensity: 1.0, ambient: 0.42 }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BoxCmd {
    pub pos: [f32; 3],
    pub size: [f32; 3],
    pub rot: [f32; 3],
    pub color: [f32; 4],
    pub tex_top: i32,
    pub tex_side: i32,
    pub tex_bottom: i32,
    pub face_mask: u8,
    /// 进哪个世界，见 `FrameCommands::layer`。
    pub layer: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct WireframeBoxCmd {
    pub pos: [f32; 3],
    pub size: [f32; 3],
    pub color: [f32; 4],
    pub layer: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct Rect2DCmd {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub color: [f32; 4],
    pub tex: i32,
    pub uv: [f32; 4],
}

#[derive(Clone, Debug)]
pub struct Text2DCmd {
    pub x: f32,
    pub y: f32,
    pub text: String,
    pub color: [f32; 4],
    pub scale: f32,
}

#[derive(Clone, Debug)]
pub enum Draw2DCmd {
    Rect(Rect2DCmd),
    Glyph(Rect2DCmd),
    Text(Text2DCmd),
    Round(RoundCmd),
    Label(LabelCmd),
}

/// 圆角矩形；`soft` 是跨在边缘上的羽化宽度。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoundCmd {
    pub rect: [f32; 4],
    pub radius: f32,
    pub soft: f32,
    pub color: [f32; 4],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LabelAt {
    /// 逻辑像素坐标，以及文字宽度的几分之几落在它左边。
    Screen([f32; 2], f32),
    World([f32; 3]),
}

#[derive(Clone, Debug, PartialEq)]
pub struct LabelCmd {
    pub at: LabelAt,
    pub text: String,
    pub size: f32,
    pub color: [f32; 4],
    pub serif: bool,
}

/// 摆放一份曲面。`pose` 是在 `FrameCommands::poses` 里的范围，没有骨骼时为空。
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceCmd {
    pub mesh: i32,
    pub pos: [f32; 3],
    pub turn: [f32; 4],
    pub scale: f32,
    pub tint: [f32; 4],
    pub extra: f32,
    pub layer: u8,
    /// 描边是 `FrameCommands::outlines` 里的第几个，从 1 数起；0 是不描。
    pub outline: u32,
    pub pose: std::ops::Range<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StripCmd {
    pub layer: u8,
    pub material: f32,
    pub points: Vec<f32>,
}

/// 换画风；`wgsl` 为空恢复内置画风。
#[derive(Clone, Debug, PartialEq)]
pub struct LookCmd {
    pub name: String,
    pub wgsl: String,
}

#[derive(Clone, Debug)]
pub struct TextureLoadCmd {
    pub slot: i32,
    pub path: String,
    pub smooth: bool,
}

#[derive(Clone, Debug)]
pub struct EnvironmentCmd {
    pub path: String,
    pub plane: f32,
    pub values: [f32; 8],
}

#[derive(Clone, Debug)]
pub struct PostShaderCmd {
    pub name: String,
    pub wgsl: String,
}

#[derive(Clone, Debug)]
pub struct MeshUploadCmd {
    pub id: i32,
    pub rev: i32,
    pub boxes: Vec<BoxCmd>,
}

// 192 rows can hold a whole 48×48 8-bit shoreline. Leave space beyond
// the first 256 rows for transient weather and small local simulations.
pub const ENVIRONMENT_SLOTS: usize = 288;

#[derive(Clone, Debug)]
pub struct FrameCommands {
    pub atmosphere: Option<[f32; 5]>,
    pub lamps: Vec<[[f32; 4]; 2]>,
    pub(crate) chunks: Vec<crate::chunk::Upload>,
    pub(crate) removed: Vec<i32>,
    pub clear_color: [f32; 4],
    pub camera: CameraCmd,
    pub light: LightCmd,
    pub textures: Vec<TextureLoadCmd>,
    pub boxes: Vec<BoxCmd>,
    pub mesh_uploads: Vec<MeshUploadCmd>,
    pub draw_meshes: Vec<i32>,
    pub wireframes: Vec<WireframeBoxCmd>,
    pub rects_2d: Vec<Rect2DCmd>,
    pub texts_2d: Vec<Text2DCmd>,
    pub draw_2d: Vec<Draw2DCmd>,
    pub post_shader: Option<PostShaderCmd>,
    pub cursor_locked: Option<bool>,
    pub(crate) surfaces: Vec<crate::surface::Upload>,
    pub(crate) scatters: Vec<crate::surface::Scatter>,
    /// 要从资源目录装载的网格文件。
    pub mesh_files: Vec<(i32, String)>,
    pub surface_draws: Vec<SurfaceCmd>,
    pub poses: Vec<f32>,
    /// 与 `draw_meshes` 一一对应：进哪个世界、用哪个描边。
    pub mesh_states: Vec<(u8, u32)>,
    pub outlines: Vec<[f32; 5]>,
    /// 当前描边，编号同 `SurfaceCmd::outline`。
    pub outline: u32,
    /// 当前绘制进哪个世界：第 0 位是真实世界，第 1 位是倒影。
    pub layer: u8,
    pub strips: Vec<StripCmd>,
    pub sparks: Vec<(u8, Vec<f32>)>,
    pub roll: f32,
    pub mirror: Option<f32>,
    /// 这一帧提交的画风；没有提交就沿用上一次的。
    pub look: Option<LookCmd>,
    pub look_params: Vec<(usize, [f32; 4])>,
    pub environment: Option<EnvironmentCmd>,
    pub environment_texture: i32,
    pub shadow_view: Option<[f32;6]>,
    pub environment_data: [[f32;4];ENVIRONMENT_SLOTS],
    pub signals: Vec<(String, String, i32)>,
}

impl Default for FrameCommands {
    fn default() -> Self {
        Self {
            chunks: Vec::new(),
            atmosphere: None,
            lamps: Vec::new(),
            removed: Vec::new(),
            clear_color: [0.46, 0.74, 0.98, 1.0],
            camera: CameraCmd::default(),
            light: LightCmd::default(),
            textures: Vec::new(),
            boxes: Vec::new(),
            mesh_uploads: Vec::new(),
            draw_meshes: Vec::new(),
            wireframes: Vec::new(),
            rects_2d: Vec::new(),
            texts_2d: Vec::new(),
            draw_2d: Vec::new(),
            post_shader: None,
            cursor_locked: None,
            surfaces: Vec::new(),
            scatters: Vec::new(),
            mesh_files: Vec::new(),
            surface_draws: Vec::new(),
            poses: Vec::new(),
            mesh_states: Vec::new(),
            outlines: Vec::new(),
            outline: 0,
            layer: 3,
            strips: Vec::new(),
            sparks: Vec::new(),
            roll: 0.0,
            mirror: None,
            look: None,
            look_params: Vec::new(),
            environment: None,
            environment_texture: -1,
            shadow_view: None,
            environment_data: [[0.;4];ENVIRONMENT_SLOTS],
            signals: Vec::new(),
        }
    }
}

// 位图文字的栅格单位为半角。行末不拆开地块坐标、数字、小数点与紧随的单位，
// 也不把中文前括号或句末标点单独留在边缘。超宽单词退回逐字断行。
fn cells(ch: char) -> usize {
    if ch.is_ascii() { 1 } else { 2 }
}

fn can_wrap(line: &[char], after: char) -> bool {
    let Some(&prev) = line.last() else { return true };
    if "，。：！？、；．…」』）】》〉”’!?%,.;:)]}".contains(after)
        || "「『（【《〈“‘([{".contains(prev)
    {
        return false;
    }
    if prev.is_ascii_alphanumeric() && after.is_ascii_alphanumeric() { return false; }
    if (prev.is_ascii_digit() && after == '.') ||
        (matches!(prev, '.' | ',' | '-' | '+' | '￥' | '¥') && after.is_ascii_digit()) {
        return false;
    }
    if after.is_ascii_digit() && matches!(prev, '第' | '×') { return false; }
    if "金天家份趟轮笔单项星枚次个年箱封日".contains(after) {
        let before = line.iter().rev().find(|c| **c != ' ');
        if before.is_some_and(|c| c.is_ascii_digit()) { return false; }
    }
    !(after == '币' && prev == '金')
}

fn layout_bitmap(text: &str, limit: usize, max_rows: usize, tail: bool) -> Vec<(Vec<char>, usize)> {
    let mut rows: Vec<(Vec<char>, usize)> = Vec::new();
    if max_rows == 0 || limit == 0 { return rows; }
    let chars: Vec<char> = text.chars().take(8192)
        .filter(|&ch| ch == '\n' || (!ch.is_control() && cells(ch) <= limit)).collect();
    if tail {
        let mut size = 0;
        let mut start = chars.len();
        for &ch in chars.iter().rev() {
            if ch == '\n' || size + cells(ch) > limit { break; }
            size += cells(ch);
            start -= 1;
        }
        return vec![(chars[start..].to_vec(), size)];
    }
    let mut at = 0;
    while at < chars.len() {
        let mut end = at;
        let mut size = 0;
        let mut previous = None;
        while end < chars.len() {
            let ch = chars[end];
            if ch == '\n' { break; }
            if end > at && can_wrap(&chars[at..end], ch) {
                previous = Some((end, size));
            }
            if size + cells(ch) > limit { break; }
            end += 1;
            size += cells(ch);
        }
        if end == chars.len() {
            rows.push((chars[at..end].to_vec(), size));
            break;
        }
        if rows.len() + 1 == max_rows {
            if chars[end..].iter().all(|c| c.is_whitespace()) || limit < 2 {
                rows.push((chars[at..end].to_vec(), size));
            } else {
                while end > at && (size + 2 > limit || chars[end - 1] == ' ') {
                    end -= 1;
                    size -= cells(chars[end]);
                }
                let mut row = chars[at..end].to_vec();
                row.push('…');
                rows.push((row, size + 2));
            }
            break;
        }
        let newline = chars[end] == '\n';
        if !newline {
            if let Some((split, used)) = previous { end = split; size = used; }
        }
        rows.push((chars[at..end].to_vec(), size));
        at = end + usize::from(newline);
        if !newline {
            while chars.get(at) == Some(&' ') { at += 1; }
        }
    }
    rows
}

impl FrameCommands {
    /// 这一帧有没有要记进 `RenderCacheState` 的内容。
    pub fn changes_cache(&self) -> bool {
        !(self.textures.is_empty()
            && self.mesh_uploads.is_empty()
            && self.chunks.is_empty()
            && self.surfaces.is_empty()
            && self.scatters.is_empty()
            && self.mesh_files.is_empty()
            && self.removed.is_empty())
    }

    pub fn push_mesh(&mut self, id: i32) {
        self.draw_meshes.push(id);
        self.mesh_states.push((self.layer, self.outline));
    }

    pub fn bitmap_text(&mut self, pos: [f32; 2], text: &str, color: [f32; 4], tex: i32,
                       height: f32, width: f32, lines: i32, align: i32) {
        if height < 1.0 || width < 1.0 || lines <= 0 { return; }
        let limit = (2.0 * width / height + 0.001).floor() as usize;
        let rows = layout_bitmap(text, limit, lines.min(128) as usize, align == 3);
        for (i, (row, n)) in rows.into_iter().enumerate() {
            let blank = width - n as f32 * height * 0.5;
            let mut x = pos[0] + match align { 1 => blank * 0.5, 2 => blank, _ => 0.0 };
            let y = pos[1] + i as f32 * (height * 1.333333).round();
            for ch in row {
                let span = cells(ch) as f32 * 0.5;
                if ch != ' ' && ch != '　' {
                    let c = u16::try_from(ch as u32).unwrap_or(0xfffe);
                    let u = (c & 255) as f32;
                    let v = (c >> 8) as f32;
                    let glyph = Rect2DCmd {
                        x: x.round(), y: y.round(), w: (x + height * span).round() - x.round(),
                        h: height.round(), color, tex,
                        uv: [u / 256.0, v / 256.0, (u + span) / 256.0, (v + 1.0) / 256.0],
                    };
                    self.rects_2d.push(glyph);
                    self.draw_2d.push(Draw2DCmd::Glyph(glyph));
                }
                x += height * span;
            }
        }
    }

    pub fn push_rect_2d(&mut self, cmd: Rect2DCmd) {
        self.rects_2d.push(cmd);
        self.draw_2d.push(Draw2DCmd::Rect(cmd));
    }

    pub fn push_text_2d(&mut self, cmd: Text2DCmd) {
        self.texts_2d.push(cmd.clone());
        self.draw_2d.push(Draw2DCmd::Text(cmd));
    }
}

impl crate::commands::Arg for Value {
    fn float(&self) -> f32 {
        as_f32(self)
    }
    fn int(&self) -> i32 {
        as_i32(self)
    }
    fn text(&self) -> &str {
        if let Value::Text(s) = self { s } else { "" }
    }
    fn color(&self) -> [f32; 4] {
        as_color(self)
    }
    fn floats(&self) -> Vec<f32> {
        let Value::Array(_, items) = self else { return Vec::new() };
        items.iter().map(|(_, v)| as_f32(v)).collect()
    }
    fn words(&self) -> Vec<u32> {
        let Value::Array(_, items) = self else { return Vec::new() };
        items.iter().map(|(_, v)| as_i32(v) as u32).collect()
    }
}

fn as_f32(v: &Value) -> f32 {
    match v {
        Value::Float(Float(x)) => *x as f32,
        Value::Int(x) => *x as f32,
        Value::Fix(x) => (*x as f64 / (1i64 << 32) as f64) as f32,
        _ => 0.0,
    }
}

fn as_i32(v: &Value) -> i32 {
    match v {
        Value::Int(x) => *x as i32,
        Value::Float(Float(x)) => *x as i32,
        _ => 0,
    }
}

fn as_text(v: &Value) -> String {
    match v {
        Value::Text(s) => s.clone(),
        _ => String::new(),
    }
}

fn as_color(v: &Value) -> [f32; 4] {
    match v {
        Value::Tuple(items) if items.len() >= 4 => [
            as_f32(&items[0]),
            as_f32(&items[1]),
            as_f32(&items[2]),
            as_f32(&items[3]),
        ],
        Value::Tuple(items) if items.len() == 3 => [as_f32(&items[0]), as_f32(&items[1]), as_f32(&items[2]), 1.0],
        _ => [1.0, 1.0, 1.0, 1.0],
    }
}

/// 零 JSON 编解码：直接把 `Session.overlay` 的强类型 Rust `Request` 流转译为本帧绘制清单。
pub fn collect_frame(requests: &[Request]) -> FrameCommands {
    let mut cmd = FrameCommands::default();
    let mut recording_mesh: Option<MeshUploadCmd> = None;
    let push_box = |cmd: &mut FrameCommands, recording: &mut Option<MeshUploadCmd>, mut b: BoxCmd| {
        b.layer = cmd.layer;
        if let Some(mesh) = recording.as_mut() {
            mesh.boxes.push(b);
        } else {
            cmd.boxes.push(b);
        }
    };
    for req in requests {
        match (req.name.as_str(), req.args.as_slice()) {
            ("wgpu.gfx.atmosphere", [seconds, fog, quality, exposure, bloom]) => {
                cmd.atmosphere = Some([
                    as_f32(seconds),
                    as_f32(fog).max(1.),
                    as_i32(quality).clamp(0, 2) as f32,
                    as_f32(exposure),
                    as_f32(bloom),
                ]);
            }
            ("wgpu.gfx.point_light", [x, y, z, r, color]) if cmd.lamps.len() < 4 => {
                cmd.lamps.push([[x, y, z, r].map(as_f32), as_color(color)]);
            }
            ("wgpu.gfx.clear", [color]) => {
                cmd.clear_color = as_color(color);
            }
            ("wgpu.gfx.camera", [ex, ey, ez, yaw, pitch, fov]) => {
                cmd.camera = CameraCmd {
                    eye: [as_f32(ex), as_f32(ey), as_f32(ez)],
                    yaw: as_f32(yaw),
                    pitch: as_f32(pitch),
                    projection: Projection::Perspective { fov_deg: as_f32(fov).clamp(20.0, 130.0) },
                };
            }
            ("wgpu.gfx.camera_orthographic", [ex, ey, ez, yaw, pitch, height]) => {
                cmd.camera = CameraCmd {
                    eye: [as_f32(ex), as_f32(ey), as_f32(ez)],
                    yaw: as_f32(yaw),
                    pitch: as_f32(pitch),
                    projection: Projection::Orthographic { height: as_f32(height) },
                };
            }
            ("wgpu.gfx.light", [dx, dy, dz, intensity, ambient]) => {
                let mut dir = [as_f32(dx), as_f32(dy), as_f32(dz)];
                let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
                if len > 1e-5 {
                    dir[0] /= len;
                    dir[1] /= len;
                    dir[2] /= len;
                }
                cmd.light = LightCmd {
                    dir,
                    intensity: as_f32(intensity),
                    ambient: as_f32(ambient),
                };
            }
            ("wgpu.gfx.load_texture", [slot, path]) => {
                cmd.textures.push(TextureLoadCmd {
                    slot: as_i32(slot),
                    path: as_text(path),
                    smooth: false,
                });
            }
            ("wgpu.gfx.forget_mesh", [id]) => cmd.removed.push(as_i32(id)),
            ("wgpu.gfx.upload_chunk", [id, rev, x, y, z, Value::Array(_, words)]) => {
                crate::chunk::collect(
                    &mut cmd,
                    as_i32(id),
                    as_i32(rev),
                    [x, y, z].map(as_i32),
                    words.iter().map(|(_, v)| as_i32(v) as u32),
                );
            }
            ("wgpu.gfx.begin_mesh", [id, rev]) => {
                if let Some(prev) = recording_mesh.take() {
                    cmd.mesh_uploads.push(prev);
                }
                recording_mesh = Some(MeshUploadCmd {
                    id: as_i32(id),
                    rev: as_i32(rev),
                    boxes: Vec::new(),
                });
            }
            ("wgpu.gfx.end_mesh", []) => {
                if let Some(mesh) = recording_mesh.take() {
                    cmd.mesh_uploads.push(mesh);
                }
            }
            ("wgpu.gfx.voxel_batch", args) if recording_mesh.is_none() => {
                let _ = crate::voxel_batch::enqueue(args, &mut cmd.mesh_uploads);
            }
            ("wgpu.gfx.draw_mesh", [id]) => {
                cmd.push_mesh(as_i32(id));
            }
            ("wgpu.gfx.draw_box", [x, y, z, sx, sy, sz, color, tt, ts, tb]) => {
                push_box(
                    &mut cmd,
                    &mut recording_mesh,
                    BoxCmd {
                        pos: [as_f32(x), as_f32(y), as_f32(z)],
                        size: [as_f32(sx), as_f32(sy), as_f32(sz)],
                        rot: [0.0, 0.0, 0.0],
                        color: as_color(color),
                        tex_top: as_i32(tt),
                        tex_side: as_i32(ts),
                        tex_bottom: as_i32(tb),
                        face_mask: 0x3F,
                        layer: 3,
                    },
                );
            }
            ("wgpu.gfx.draw_box", [x, y, z, sx, sy, sz, color, tt, ts, tb, mask]) => {
                push_box(
                    &mut cmd,
                    &mut recording_mesh,
                    BoxCmd {
                        pos: [as_f32(x), as_f32(y), as_f32(z)],
                        size: [as_f32(sx), as_f32(sy), as_f32(sz)],
                        rot: [0.0, 0.0, 0.0],
                        color: as_color(color),
                        tex_top: as_i32(tt),
                        tex_side: as_i32(ts),
                        tex_bottom: as_i32(tb),
                        face_mask: (as_i32(mask) & 0x3F) as u8,
                        layer: 3,
                    },
                );
            }
            ("wgpu.gfx.draw_box_rotated", [x, y, z, sx, sy, sz, rx, ry, rz, color, tt, ts, tb]) => {
                push_box(
                    &mut cmd,
                    &mut recording_mesh,
                    BoxCmd {
                        pos: [as_f32(x), as_f32(y), as_f32(z)],
                        size: [as_f32(sx), as_f32(sy), as_f32(sz)],
                        rot: [as_f32(rx), as_f32(ry), as_f32(rz)],
                        color: as_color(color),
                        tex_top: as_i32(tt),
                        tex_side: as_i32(ts),
                        tex_bottom: as_i32(tb),
                        face_mask: 0x3F,
                        layer: 3,
                    },
                );
            }
            ("wgpu.gfx.draw_box_rotated", [x, y, z, sx, sy, sz, rx, ry, rz, color, tt, ts, tb, mask]) => {
                push_box(
                    &mut cmd,
                    &mut recording_mesh,
                    BoxCmd {
                        pos: [as_f32(x), as_f32(y), as_f32(z)],
                        size: [as_f32(sx), as_f32(sy), as_f32(sz)],
                        rot: [as_f32(rx), as_f32(ry), as_f32(rz)],
                        color: as_color(color),
                        tex_top: as_i32(tt),
                        tex_side: as_i32(ts),
                        tex_bottom: as_i32(tb),
                        face_mask: (as_i32(mask) & 0x3F) as u8,
                        layer: 3,
                    },
                );
            }
            ("wgpu.gfx.draw_box_wireframe", [x, y, z, sx, sy, sz, color]) => {
                cmd.wireframes.push(WireframeBoxCmd {
                    pos: [as_f32(x), as_f32(y), as_f32(z)],
                    size: [as_f32(sx), as_f32(sy), as_f32(sz)],
                    color: as_color(color),
                    layer: cmd.layer,
                });
            }
            ("wgpu.gfx.set_cursor_locked", [Value::Bool(locked)]) => {
                cmd.cursor_locked = Some(*locked);
            }
            ("wgpu.gfx.draw_rect_2d", [x, y, w, h, color, tex]) => {
                cmd.push_rect_2d(Rect2DCmd {
                    x: as_f32(x),
                    y: as_f32(y),
                    w: as_f32(w),
                    h: as_f32(h),
                    color: as_color(color),
                    tex: as_i32(tex),
                    uv: [0.0, 0.0, 1.0, 1.0],
                });
            }
            ("wgpu.gfx.draw_rect_2d", [x, y, w, h, color, tex, u0, v0, u1, v1]) => {
                cmd.push_rect_2d(Rect2DCmd {
                    x: as_f32(x),
                    y: as_f32(y),
                    w: as_f32(w),
                    h: as_f32(h),
                    color: as_color(color),
                    tex: as_i32(tex),
                    uv: [as_f32(u0), as_f32(v0), as_f32(u1), as_f32(v1)],
                });
            }
            ("wgpu.gfx.draw_text_2d", [x, y, text, color]) => {
                cmd.push_text_2d(Text2DCmd {
                    x: as_f32(x),
                    y: as_f32(y),
                    text: as_text(text),
                    color: as_color(color),
                    scale: 2.0,
                });
            }
            ("wgpu.gfx.draw_text_2d", [x, y, text, color, scale]) => {
                cmd.push_text_2d(Text2DCmd {
                    x: as_f32(x),
                    y: as_f32(y),
                    text: as_text(text),
                    color: as_color(color),
                    scale: as_f32(scale),
                });
            }
            ("wgpu.gfx.bitmap_text", [x, y, txt, color, tex, height, width, lines, align]) => {
                cmd.bitmap_text([as_f32(x), as_f32(y)], &as_text(txt), as_color(color), as_i32(tex),
                                as_f32(height), as_f32(width), as_i32(lines), as_i32(align));
            }
            ("wgpu.gfx.environment_texture", [slot]) => cmd.environment_texture = as_i32(slot),
            ("wgpu.gfx.environment_data", [n,x,y,z,w]) => {
                if let Some(row)=cmd.environment_data.get_mut(as_i32(n) as usize){*row=[x,y,z,w].map(as_f32);}
            }
            ("wgpu.gfx.directional_shadow", [x,y,z,yaw,pitch,span]) => {
                cmd.shadow_view=Some([x,y,z,yaw,pitch,span].map(as_f32));
            }
            ("wgpu.gfx.environment", [path, plane, a, b, c, d, e, f, g, h]) => {
                cmd.environment = Some(crate::protocol::EnvironmentCmd {
                    path: as_text(path), plane: as_f32(plane),
                    values: [a,b,c,d,e,f,g,h].map(as_f32),
                });
            }
            ("wgpu.gfx.signal", [name, body, code]) => {
                cmd.signals.push((as_text(name), as_text(body), as_i32(code)));
            }
            ("wgpu.gfx.set_post_shader", [name, wgsl]) => {
                let src = as_text(wgsl);
                if src.trim().is_empty() {
                    cmd.post_shader = None;
                } else {
                    cmd.post_shader = Some(PostShaderCmd { name: as_text(name), wgsl: src });
                }
            }
            (name, args) => {
                if let Some(name) = name.strip_prefix("wgpu.gfx.") {
                    crate::commands::collect(&mut cmd, name, args);
                }
            }
        }
    }
    if let Some(mesh) = recording_mesh.take() {
        cmd.mesh_uploads.push(mesh);
    }
    cmd
}

#[cfg(test)]
mod tests {
    #[test]
    fn bitmap_cjk_punctuation_and_numbers() {
        fn split(text: &str, width: usize, rows: usize, tail: bool) -> Vec<String> {
            super::layout_bitmap(text, width, rows, tail).into_iter().map(|(chars, size)| {
                assert_eq!(size, chars.iter().map(|&c| super::cells(c)).sum::<usize>());
                assert!(size <= width);
                chars.into_iter().collect()
            }).collect()
        }
        assert_eq!(split("会长好。", 6, 3, false), ["会长", "好。"]);
        assert_eq!(split("她说「等」", 6, 3, false), ["她说", "「等」"]);
        assert_eq!(split("存款1234金", 8, 3, false), ["存款", "1234金"]);
        assert_eq!(split("花房D12", 6, 3, false), ["花房", "D12"]);
        assert_eq!(split("七日\n\n九日", 4, 3, false), ["七日", "", "九日"]);
        assert_eq!(split("港湾\n向东岸", 4, 1, true), ["东岸"]);
        assert_eq!(split("ABCDEF", 3, 3, false), ["ABC", "DEF"]);
        assert_eq!(split("海上升明月", 6, 1, false), ["海上…"]);
    }

    use super::*;

    #[test]
    fn fixed_inputs_keep_every_bit() {
        for v in [1.0 / 60.0, 1.0 / 120.0, -0.1, 0.0, 1278.5, -3.0, 1e-9] {
            let Ok(Json::Number(text)) = encode_fix(v) else { panic!("{v}") };
            let back = (text.parse::<f64>().unwrap() * (1i64 << 32) as f64).round() as i64;
            assert_eq!(back, crate::tier2::encode_fix_q32(v).unwrap(), "{v} -> {text}");
        }
    }
    use faux::{SourceFile, build, run::Session};

    #[test]
    fn api_and_view_mod_patch_run_through_session() {
        let file = |path: &str, text: &str, is_mod| SourceFile { path: path.into(), text: text.into(), is_mod };
        let host_sim = r#"
module demo.world : sim; use std.game.*
use wgpu.input.*

struct StateState { x: fix, jumps: i32, vw: i32, vh: i32 }; var state: StateState = default
phase input

system handle in input {
    for ev in inputs::<InputEvent>() {
        match ev {
            InputEvent.Key(k, down) => {
                if k == "Space" and down { state.jumps += 1 }
            }
            InputEvent.Tick(dt) => { state.x += dt }
            InputEvent.Resize(w, h) => {
                state.vw = w
                state.vh = h
            }
            _ => {}
        }
    }
}
"#;
        let host_view = r#"
module demo.view : view; use std.game.*
use demo.world.*
use wgpu.gfx.*

fn sky_color() -> Color {
    Color.rgb(0.4, 0.7, 1.0)
}

system draw_scene in render {
    clear(sky_color())
    camera(0.0, 2.0, 5.0, 0.0, 0.0)
    light(0.5, 1.0, 0.3)
    draw_box(f32(state.x), 0.5, 0.0, 1.0, 1.0, 1.0, Color.rgb(0.3, 0.8, 0.3))
    draw_box(1.0, 2.0, 3.0, 1.0, 1.0, 1.0, Color.rgba(0.2, 0.5, 0.9, 0.7), face_mask: 1)
}

system draw_hud in hud {
    set_cursor_locked(false)
    draw_rect_2d(10.0, 10.0, 100.0, 12.0, Color.rgba(1.0, 1.0, 1.0, 0.8))
    draw_rect_2d(20.0, 30.0, 64.0, 16.0, Color.rgb(1.0, 1.0, 1.0), 3, 0.25, 0.5, 0.75, 1.0)
}
"#;
        let view_mod = r#"
module mod_sunset : view; use std.game.*
use wgpu.gfx.*
use demo.view.sky_color

patch warm_sky on sky_color {
    around() -> Color {
        Color.mix(next(), Color.rgb(1.0, 0.45, 0.2), ratio: 0.5)
    }
}

system post_fx in hud {
    set_post_shader("warm", "// wgsl stub")
}
"#;
        let sources = vec![
            file("std/core.fox", include_str!("../../../std/core.fox"), false),
            file("std/shell.fox", include_str!("../../../std/shell.fox"), false),
            file("api/input.fox", include_str!("../api/input.fox"), false),
            file("api/gfx.fox", include_str!("../api/gfx.fox"), false),
            file("game/world.fox", host_sim, false),
            file("game/view.fox", host_view, false),
            file("mods/sunset.fox", view_mod, true),
        ];
        let built = build(&sources).unwrap_or_else(|errors| panic!("{}", errors.join("\n")));
        let mut session = Session::new(built.code, NATIVES).expect("session init");

        let inputs = [r#"{"Key":["Space",true]}"#, r#"{"Resize":[1280,720]}"#, r#"{"Tick":[0.5]}"#];
        let inputs = inputs.iter().map(|json| session.input("InputEvent", json).unwrap()).collect();
        assert!(session.step(inputs));
        assert!(session.view_errors.is_empty(), "view errors: {:?}", session.view_errors);

        let state_json = session.value_json(session.resource("state").expect("state resource"));
        assert!(state_json.contains("\"vw\":1280"), "expected vw=1280 in {state_json}");
        assert!(state_json.contains("\"vh\":720"), "expected vh=720 in {state_json}");

        let calls: Vec<&str> = session.overlay.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            calls,
            vec![
                "wgpu.gfx.clear",
                "wgpu.gfx.camera",
                "wgpu.gfx.light",
                "wgpu.gfx.draw_box",
                "wgpu.gfx.draw_box",
                "wgpu.gfx.set_cursor_locked",
                "wgpu.gfx.draw_rect_2d",
                "wgpu.gfx.draw_rect_2d",
                "wgpu.gfx.set_post_shader",
            ]
        );
        assert_eq!(session.overlay[3].args.len(), 11);
        assert_eq!(session.value_json(&session.overlay[3].args[10]), "63");
        assert_eq!(session.overlay[4].args.len(), 11);
        assert_eq!(session.value_json(&session.overlay[4].args[10]), "1");
        assert_eq!(session.overlay[5].args.len(), 1);
        assert_eq!(session.value_json(&session.overlay[5].args[0]), "false");
        assert_eq!(session.overlay[6].args.len(), 10);
        let uv_rect = &session.overlay[7];
        assert_eq!(uv_rect.args.len(), 10);
        assert_eq!(session.value_json(&uv_rect.args[5]), "3");
        assert_eq!(session.value_json(&uv_rect.args[6]), "0.25");
        assert_eq!(session.value_json(&uv_rect.args[9]), "1");

        // 天空色经模组的补丁和外壳的 Color.mix 算出来：(0.4, 0.7, 1.0) 与 (1.0, 0.45, 0.2) 各半。
        let frame = collect_frame(&session.overlay);
        for (got, want) in frame.clear_color.iter().zip([0.7, 0.575, 0.6, 1.0]) {
            assert!((got - want).abs() < 1e-5, "{:?}", frame.clear_color);
        }
        assert_eq!(frame.boxes.len(), 2);
        assert_eq!(frame.boxes[0].face_mask, 0x3F);
        assert_eq!(frame.boxes[1].face_mask, 0x01);
        assert_eq!(frame.cursor_locked, Some(false));
        assert_eq!(frame.rects_2d[0].color, [1.0, 1.0, 1.0, 0.8]);
    }

    #[test]
    fn collects_draw_commands_without_json() {
        let reqs = vec![
            Request {
                name: "wgpu.gfx.clear".into(),
                args: vec![Value::Tuple(vec![
                    Value::Float(Float(0.1)),
                    Value::Float(Float(0.2)),
                    Value::Float(Float(0.3)),
                    Value::Float(Float(1.0)),
                ])],
            },
            Request {
                name: "wgpu.gfx.draw_box".into(),
                args: vec![
                    Value::Float(Float(1.0)),
                    Value::Float(Float(2.0)),
                    Value::Float(Float(3.0)),
                    Value::Float(Float(1.0)),
                    Value::Float(Float(1.0)),
                    Value::Float(Float(1.0)),
                    Value::Tuple(vec![
                        Value::Float(Float(0.8)),
                        Value::Float(Float(0.5)),
                        Value::Float(Float(0.2)),
                        Value::Float(Float(1.0)),
                    ]),
                    Value::Int(-1),
                    Value::Int(-1),
                    Value::Int(-1),
                ],
            },
            Request {
                name: "wgpu.gfx.draw_rect_2d".into(),
                args: vec![
                    Value::Float(Float(10.0)),
                    Value::Float(Float(20.0)),
                    Value::Float(Float(100.0)),
                    Value::Float(Float(16.0)),
                    Value::Tuple(vec![
                        Value::Float(Float(1.0)),
                        Value::Float(Float(1.0)),
                        Value::Float(Float(1.0)),
                        Value::Float(Float(1.0)),
                    ]),
                    Value::Int(-1),
                ],
            },
            Request {
                name: "wgpu.gfx.draw_rect_2d".into(),
                args: vec![
                    Value::Float(Float(30.0)),
                    Value::Float(Float(40.0)),
                    Value::Float(Float(64.0)),
                    Value::Float(Float(16.0)),
                    Value::Tuple(vec![
                        Value::Float(Float(1.0)),
                        Value::Float(Float(1.0)),
                        Value::Float(Float(1.0)),
                        Value::Float(Float(1.0)),
                    ]),
                    Value::Int(5),
                    Value::Float(Float(0.125)),
                    Value::Float(Float(0.25)),
                    Value::Float(Float(0.625)),
                    Value::Float(Float(0.75)),
                ],
            },
            Request {
                name: "wgpu.gfx.draw_box".into(),
                args: vec![
                    Value::Float(Float(4.0)),
                    Value::Float(Float(5.0)),
                    Value::Float(Float(6.0)),
                    Value::Float(Float(1.0)),
                    Value::Float(Float(1.0)),
                    Value::Float(Float(1.0)),
                    Value::Tuple(vec![
                        Value::Float(Float(0.2)),
                        Value::Float(Float(0.4)),
                        Value::Float(Float(0.9)),
                        Value::Float(Float(0.6)),
                    ]),
                    Value::Int(1),
                    Value::Int(2),
                    Value::Int(3),
                    Value::Int(0x05 | 0xC0),
                ],
            },
            Request {
                name: "wgpu.gfx.set_cursor_locked".into(),
                args: vec![Value::Bool(false)],
            },
            Request {
                name: "wgpu.gfx.set_post_shader".into(),
                args: vec![Value::Text("warm".into()), Value::Text("// wgsl".into())],
            },
        ];
        let frame = collect_frame(&reqs);
        assert!((frame.clear_color[0] - 0.1).abs() < 1e-5);
        assert_eq!(frame.boxes.len(), 2);
        assert_eq!(frame.boxes[0].pos, [1.0, 2.0, 3.0]);
        assert_eq!(frame.boxes[0].face_mask, 0x3F);
        assert_eq!(frame.boxes[1].pos, [4.0, 5.0, 6.0]);
        assert_eq!(frame.boxes[1].face_mask, 0x05);
        assert_eq!(frame.cursor_locked, Some(false));
        assert_eq!(frame.rects_2d.len(), 2);
        assert_eq!(frame.rects_2d[0].uv, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(frame.rects_2d[1].tex, 5);
        assert_eq!(frame.rects_2d[1].uv, [0.125, 0.25, 0.625, 0.75]);
        assert_eq!(frame.post_shader.as_ref().map(|p| p.name.as_str()), Some("warm"));
        assert_eq!(collect_frame(&[]).cursor_locked, None);
    }

    #[test]
    fn filter_text_input_strips_control_chars() {
        assert_eq!(filter_text_input(""), None);
        assert_eq!(filter_text_input("\r\n\t\x08\x1b\x7f\0"), None);
        assert_eq!(filter_text_input(" "), Some(" ".into()));
        assert_eq!(
            filter_text_input("\x1b你好\n\"\\世界\r\t!"),
            Some("你好\"\\世界!".into())
        );
    }

    #[test]
    fn encode_input_decodes_pointer_pos_text_and_touch_in_session() {
        let file = |path: &str, text: &str, is_mod| SourceFile {
            path: path.into(),
            text: text.into(),
            is_mod,
        };
        let host_sim = r#"
module demo.input_test : sim; use std.game.*
use wgpu.input.*

struct StateState {
    px: fix,
    py: fix,
    text: Text,
    touch_id: i32,
    touch_phase: i32,
    tx: fix,
    ty: fix,
    wheel: i32,
    keys: i32,
    buttons: i32,
    dx: fix,
    dy: fix,
    dt: fix,
    vw: i32,
    vh: i32,
    service: Text,
}; var state: StateState = default

phase input

system handle in input {
    for reply in inputs::<ServiceEvent>() {
        match reply {
            ServiceEvent.Service(channel, body, code) => {
                state.service = channel + "/" + body + "/" + format(code)
            }
        }
    }
    for ev in inputs::<InputEvent>() {
        match ev {
            InputEvent.Key(k, down) => {
                if k == "KeyA" and down { state.keys += 1 }
            }
            InputEvent.PointerDelta(dx, dy) => {
                state.dx = dx
                state.dy = dy
            }
            InputEvent.PointerPos(x, y) => {
                state.px = x
                state.py = y
            }
            InputEvent.MouseButton(btn, down) => {
                if btn == 0 and down { state.buttons += 1 }
            }
            InputEvent.Wheel(step) => {
                state.wheel += step
            }
            InputEvent.Text(s) => {
                state.text = s
            }
            InputEvent.Touch(id, phase, x, y) => {
                state.touch_id = id
                state.touch_phase = phase
                state.tx = x
                state.ty = y
            }
            InputEvent.Tick(dt) => {
                state.dt = dt
            }
            InputEvent.Resize(w, h) => {
                state.vw = w
                state.vh = h
            }
        }
    }
}
"#;
        let sources = vec![
            file("std/core.fox", include_str!("../../../std/core.fox"), false),
            file("std/shell.fox", include_str!("../../../std/shell.fox"), false),
            file("api/input.fox", include_str!("../api/input.fox"), false),
            file("game/input_test.fox", host_sim, false),
            file("plugin.fox", "module plugin : sim\nenum InputEvent { Skip }\nenum ServiceEvent { Stop }", true),
        ];
        let built = build(&sources).unwrap_or_else(|errors| panic!("{}", errors.join("\n")));
        let mut session = Session::new(built.code, NATIVES).expect("session init");

        // 非有限浮点数必须被拒绝，不能进入模拟域。
        assert!(encode_input(&session, &HostInput::PointerPos(f64::NAN, 1.0)).is_err());
        assert!(encode_input(&session, &HostInput::Touch(1, 0, f64::INFINITY, 2.0)).is_err());
        assert!(encode_input(&session, &HostInput::Tick(f64::NEG_INFINITY)).is_err());
        assert!(encode_input(&session, &HostInput::Tick(2147483648.0)).is_err());

        let tricky_text = "你好\"\\世界";
        let host_inputs = [
            HostInput::Key("KeyA".into(), true),
            HostInput::PointerDelta(-0.25, 0.5),
            HostInput::PointerPos(123.5, 456.25),
            HostInput::MouseButton(0, true),
            HostInput::Wheel(-1),
            HostInput::Text(tricky_text.into()),
            HostInput::Touch(7, 2, 320.75, 180.125),
            HostInput::Tick(0.0166667),
            HostInput::Resize(1280, 720),
            HostInput::Service("slot".into(), "信箱".into(), 7),
        ];
        let decoded: Vec<Value> = host_inputs
            .iter()
            .map(|ev| encode_input(&session, ev).expect("encode HostInput"))
            .collect();

        assert!(session.step(decoded), "fault: {:?}", session.fault());

        let state = session.resource("state").expect("state resource");
        let Value::Record(_, fields) = state else {
            panic!("expected state record, got {state:?}");
        };
        assert_eq!(fields.len(), 16);
        assert!((as_f32(&fields[0]) - 123.5).abs() < 1e-4, "px={:?}", fields[0]);
        assert!((as_f32(&fields[1]) - 456.25).abs() < 1e-4, "py={:?}", fields[1]);
        assert_eq!(as_text(&fields[2]), tricky_text);
        assert_eq!(as_i32(&fields[3]), 7);
        assert_eq!(as_i32(&fields[4]), 2);
        assert!((as_f32(&fields[5]) - 320.75).abs() < 1e-4, "tx={:?}", fields[5]);
        assert!((as_f32(&fields[6]) - 180.125).abs() < 1e-4, "ty={:?}", fields[6]);
        assert_eq!(as_i32(&fields[7]), -1);
        assert_eq!(as_i32(&fields[8]), 1);
        assert_eq!(as_i32(&fields[9]), 1);
        assert!((as_f32(&fields[10]) - (-0.25)).abs() < 1e-4, "dx={:?}", fields[10]);
        assert!((as_f32(&fields[11]) - 0.5).abs() < 1e-4, "dy={:?}", fields[11]);
        // 与第二档收到的是同一个 Q32.32 值，不只是相近。
        assert!(matches!(fields[12], Value::Fix(raw) if raw == crate::tier2::encode_fix_q32(0.0166667).unwrap()), "dt={:?}", fields[12]);
        assert_eq!(as_i32(&fields[13]), 1280);
        assert_eq!(as_i32(&fields[14]), 720);
        assert_eq!(as_text(&fields[15]), "slot/信箱/7");
    }

    #[test]
    fn collects_rotated_box_wireframe_and_text_from_session() {
        let file = |path: &str, text: &str, is_mod| SourceFile {
            path: path.into(),
            text: text.into(),
            is_mod,
        };
        let host_sim = r#"
module demo.prim_sim : sim; use std.game.*
use wgpu.input.*
phase input
system noop in input {
    for _ev in inputs::<InputEvent>() {}
}
"#;
        let host_view = r#"
module demo.prim_view : view; use std.game.*
use wgpu.gfx.*

system draw_scene in render {
    draw_box(1.0, 2.0, 3.0, 1.0, 1.0, 1.0, Color.rgb(0.5, 0.5, 0.5))
    draw_box_rotated(
        4.0, 5.0, 6.0,
        2.0, 1.0, 0.5,
        0.1, 1.57, -0.25,
        Color.rgba(0.9, 0.4, 0.2, 0.8),
        1, 2, 3,
        face_mask: 21,
    )
    draw_box_wireframe(0.5, 1.5, -2.0, 1.02, 1.02, 1.02, Color.rgba(1.0, 1.0, 0.0, 0.9))
}

system draw_hud in hud {
    draw_text_2d(16.0, 24.0, "HP: 100\nFPS: 60", Color.rgb(1.0, 1.0, 1.0))
    draw_text_2d(10.0, 80.0, "DEBUG", Color.rgba(0.2, 0.9, 0.4, 0.75), 3.0)
}
"#;
        let sources = vec![
            file("std/core.fox", include_str!("../../../std/core.fox"), false),
            file("std/shell.fox", include_str!("../../../std/shell.fox"), false),
            file("api/input.fox", include_str!("../api/input.fox"), false),
            file("api/gfx.fox", include_str!("../api/gfx.fox"), false),
            file("game/prim_sim.fox", host_sim, false),
            file("game/prim_view.fox", host_view, false),
        ];
        let built = build(&sources).unwrap_or_else(|errors| panic!("{}", errors.join("\n")));
        let mut session = Session::new(built.code, NATIVES).expect("session init");
        assert!(session.step(vec![]), "fault: {:?}", session.fault());
        assert!(session.view_errors.is_empty(), "view errors: {:?}", session.view_errors);

        let frame = collect_frame(&session.overlay);
        assert_eq!(frame.boxes.len(), 2);
        assert_eq!(frame.boxes[0].pos, [1.0, 2.0, 3.0]);
        assert_eq!(frame.boxes[0].rot, [0.0, 0.0, 0.0]);
        assert_eq!(frame.boxes[0].face_mask, 0x3F);

        let rb = &frame.boxes[1];
        assert_eq!(rb.pos, [4.0, 5.0, 6.0]);
        assert_eq!(rb.size, [2.0, 1.0, 0.5]);
        assert!((rb.rot[0] - 0.1).abs() < 1e-5);
        assert!((rb.rot[1] - 1.57).abs() < 1e-5);
        assert!((rb.rot[2] - (-0.25)).abs() < 1e-5);
        assert_eq!(rb.color, [0.9, 0.4, 0.2, 0.8]);
        assert_eq!((rb.tex_top, rb.tex_side, rb.tex_bottom), (1, 2, 3));
        assert_eq!(rb.face_mask, 21);

        assert_eq!(frame.wireframes.len(), 1);
        let wf = &frame.wireframes[0];
        assert_eq!(wf.pos, [0.5, 1.5, -2.0]);
        assert_eq!(wf.size, [1.02, 1.02, 1.02]);
        assert_eq!(wf.color, [1.0, 1.0, 0.0, 0.9]);

        assert_eq!(frame.texts_2d.len(), 2);
        assert_eq!(frame.texts_2d[0].x, 16.0);
        assert_eq!(frame.texts_2d[0].y, 24.0);
        assert_eq!(frame.texts_2d[0].text, "HP: 100\nFPS: 60");
        assert_eq!(frame.texts_2d[0].color, [1.0, 1.0, 1.0, 1.0]);
        assert!((frame.texts_2d[0].scale - 2.0).abs() < 1e-5);

        assert_eq!(frame.texts_2d[1].x, 10.0);
        assert_eq!(frame.texts_2d[1].y, 80.0);
        assert_eq!(frame.texts_2d[1].text, "DEBUG");
        assert_eq!(frame.texts_2d[1].color, [0.2, 0.9, 0.4, 0.75]);
        assert!((frame.texts_2d[1].scale - 3.0).abs() < 1e-5);
    }

    #[test]
    fn collects_static_mesh_recording_and_fallback_flush() {
        let color_val = Value::Tuple(vec![
            Value::Float(Float(0.6)),
            Value::Float(Float(0.7)),
            Value::Float(Float(0.8)),
            Value::Float(Float(1.0)),
        ]);
        let box_req = |x: f64| Request {
            name: "wgpu.gfx.draw_box".into(),
            args: vec![
                Value::Float(Float(x)),
                Value::Float(Float(0.0)),
                Value::Float(Float(0.0)),
                Value::Float(Float(1.0)),
                Value::Float(Float(1.0)),
                Value::Float(Float(1.0)),
                color_val.clone(),
                Value::Int(1),
                Value::Int(2),
                Value::Int(3),
                Value::Int(0x3F),
            ],
        };
        let rot_req = |x: f64| Request {
            name: "wgpu.gfx.draw_box_rotated".into(),
            args: vec![
                Value::Float(Float(x)),
                Value::Float(Float(1.0)),
                Value::Float(Float(0.0)),
                Value::Float(Float(1.0)),
                Value::Float(Float(1.0)),
                Value::Float(Float(1.0)),
                Value::Float(Float(0.1)),
                Value::Float(Float(0.2)),
                Value::Float(Float(0.3)),
                color_val.clone(),
                Value::Int(4),
                Value::Int(5),
                Value::Int(6),
                Value::Int(0x15),
            ],
        };

        let reqs = vec![
            box_req(0.0), // 动态盒 0
            Request { name: "wgpu.gfx.begin_mesh".into(), args: vec![Value::Int(7), Value::Int(3)] },
            box_req(1.0),
            rot_req(2.0),
            Request { name: "wgpu.gfx.end_mesh".into(), args: vec![] },
            Request { name: "wgpu.gfx.draw_mesh".into(), args: vec![Value::Int(7)] },
            box_req(3.0), // 动态盒 1
            // 未显式调用 end_mesh 的帧尾兜底收集
            Request { name: "wgpu.gfx.begin_mesh".into(), args: vec![Value::Int(9), Value::Int(1)] },
            box_req(4.0),
        ];

        let frame = collect_frame(&reqs);
        assert_eq!(frame.boxes.len(), 2);
        assert_eq!(frame.boxes[0].pos[0], 0.0);
        assert_eq!(frame.boxes[1].pos[0], 3.0);
        assert_eq!(frame.draw_meshes, vec![7]);
        assert_eq!(frame.mesh_uploads.len(), 2);
        assert_eq!((frame.mesh_uploads[0].id, frame.mesh_uploads[0].rev), (7, 3));
        assert_eq!(frame.mesh_uploads[0].boxes.len(), 2);
        assert_eq!(frame.mesh_uploads[0].boxes[0].pos[0], 1.0);
        assert_eq!(frame.mesh_uploads[0].boxes[1].pos[0], 2.0);
        assert_eq!(frame.mesh_uploads[0].boxes[1].face_mask, 0x15);
        assert_eq!((frame.mesh_uploads[1].id, frame.mesh_uploads[1].rev), (9, 1));
        assert_eq!(frame.mesh_uploads[1].boxes.len(), 1);
        assert_eq!(frame.mesh_uploads[1].boxes[0].pos[0], 4.0);

        // 验证 RenderCacheState 记录与清空、以及 RenderCacheScope 隔离
        let cache_a = Arc::new(Mutex::new(RenderCacheState::default()));
        let cache_b = Arc::new(Mutex::new(RenderCacheState::default()));
        cache_a.lock().unwrap().record_frame(&frame);
        assert!(cache_a.lock().unwrap().is_mesh_cached(7, 3));
        assert!(!cache_a.lock().unwrap().is_mesh_cached(7, 4));
        assert!(cache_a.lock().unwrap().is_mesh_cached(9, 1));
        assert!(!cache_b.lock().unwrap().is_mesh_cached(7, 3));

        {
            let _ga = RenderCacheScope::enter(&cache_a);
            assert_eq!(native_mesh_cached(&[Value::Int(7), Value::Int(3)]), Some(Value::Bool(true)));
            {
                let _gb = RenderCacheScope::enter(&cache_b);
                assert_eq!(native_mesh_cached(&[Value::Int(7), Value::Int(3)]), Some(Value::Bool(false)));
            }
            assert_eq!(native_mesh_cached(&[Value::Int(7), Value::Int(3)]), Some(Value::Bool(true)));
        }
        assert_eq!(native_mesh_cached(&[Value::Int(7), Value::Int(3)]), Some(Value::Bool(false)));

        cache_a.lock().unwrap().clear();
        assert!(!cache_a.lock().unwrap().is_mesh_cached(7, 3));
    }
}
