//! 第二档执行引擎（快速字节码 VM / LLVM AOT 原生动态库）在 `shell/wgpu` 中的适配层。
//!
//! - 通过 `wgpu_load_options` 将 `wgpu.gfx::Color` 声明为 4 通道 `f64` 记录布局；
//! - 通过 `wgpu_extern_handler` 以零 JSON 方式履行 `Color.rgb` / `Color.rgba` / `Color.mix`；
//! - 通过 `encode_tier2_input` 将 `HostInput` 精确编码为 `faux_exec::reference::Event`；
//! - 通过 `collect_frame_from_host_requests` 直接将强类型 `faux_vm::HostRequest` 转为 `FrameCommands`；
//! - 封装 `Tier2Session`，统一管理 `Vm` 与 `Native`（支持无模组整程序 AOT 与有模组本体缓存 AOT + 模组 VM 混合执行）。

use crate::host::{FaultBanner, SourceEntry};

use crate::protocol::{
    BoxCmd, CameraCmd, FrameCommands, HostInput, LightCmd, MeshUploadCmd, PostShaderCmd,
    Projection, Rect2DCmd, RenderCacheState, Text2DCmd, TextureLoadCmd, WireframeBoxCmd,
};
use faux::SourceFile;
use faux_exec::{
    abi::{Layout, Names},
    ir::Program,
    model::Fault,
    reference::{Event, ExecutionFault, FrameMeter},
};
use faux_native::{
    aot::{AotModule, AotSession, find_clang, infer_domains},
    bundle::{BundleMeta, BundleMode},
};
use faux_pipeline::{FaultInfo, FaultMap, Loaded, Script, load_modules_with_options};
use faux_runtime::{RuntimeIds, Value as RtValue};
use faux_vm::{
    Code, ExternHandler, Failure, HostRequest, Simulation,
    save::{LoadReport as Tier2LoadReport, SAVE_FILE_EXTENSION as TIER2_SAVE_FILE_EXTENSION, SaveMeta},
};
use serde_json::{Map as JsonMap, Value as JsonValue, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

fn upgrade_legacy_resources(items: &mut [faux_vm::save::SavedResource]) {
    for item in items {
        if let faux_vm::save::EncodedValue::Record { name, .. } = &mut item.value
            && *name == item.name {
            *name = crate::host::legacy_record_type(name);
        }
    }
}

/// 每帧充裕的执行预算与模组燃料，避免复杂体素场景（如 9,216 格世界生成与千级方块渲染）触发小预算限流。
pub const TIER2_BUDGET: u64 = 500_000_000;
pub const TIER2_FUEL: u64 = 100_000_000;

/// 外壳可选执行引擎后端。默认 `Interp` 保持 100% 向后兼容。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum EngineBackend {
    #[default]
    Interp,
    Vm,
    Native,
}

impl EngineBackend {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "interp" => Ok(Self::Interp),
            "vm" => Ok(Self::Vm),
            "native" | "aot" => Ok(Self::Native),
            other => Err(format!(
                "无效的 --backend 值 `{other}`，仅支持 interp / vm / native"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Interp => "interp",
            Self::Vm => "vm",
            Self::Native => "native",
        }
    }
}

impl fmt::Display for EngineBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 默认 AOT 动态库磁盘缓存目录（位于系统临时目录下 `faux-wgpu-aot-cache`）。
pub fn default_aot_cache_dir() -> PathBuf {
    std::env::temp_dir().join("faux-wgpu-aot-cache")
}

pub use crate::layout::wgpu_load_options;

/// 返回零 JSON 的 `wgpu.gfx::{Color.{rgb,rgba,mix}, texture_cached, mesh_cached}` 同步外部函数处理器（供 VM 与 Native AOT 共用）。
pub fn wgpu_extern_handler(
    ids: &RuntimeIds,
    render_cache: Arc<Mutex<RenderCacheState>>,
) -> ExternHandler {
    let lanes = [
        ids.fields.resolve("0"),
        ids.fields.resolve("1"),
        ids.fields.resolve("2"),
        ids.fields.resolve("3"),
    ];
    Arc::new(move |name: &str, args: &[RtValue]| match name {
        name if name.starts_with("std.channel::") => crate::channel::tier2(name, args),
        name if name.starts_with("std.assets::") => crate::assets::tier2(name, args),
        "wgpu.gfx::Color.rgb" => Some((|| {
            let [Some(f0), Some(f1), Some(f2), Some(f3)] = lanes else {
                return Err("缺少 wgpu.gfx::Color 字段布局".into());
            };
            let [RtValue::Word(r), RtValue::Word(g), RtValue::Word(b)] = args else {
                return Err("Color.rgb 需要 3 个 f32 参数".into());
            };
            let vals = [
                f64::from(f32::from_bits(*r as u32)).to_bits(),
                f64::from(f32::from_bits(*g as u32)).to_bits(),
                f64::from(f32::from_bits(*b as u32)).to_bits(),
                1.0f64.to_bits(),
            ];
            Ok(RtValue::Record(
                [f0, f1, f2, f3]
                    .into_iter()
                    .zip(vals)
                    .map(|(id, bits)| (id, RtValue::Word(bits)))
                    .collect(),
            ))
        })()),
        "wgpu.gfx::Color.rgba" => Some((|| {
            let [Some(f0), Some(f1), Some(f2), Some(f3)] = lanes else {
                return Err("缺少 wgpu.gfx::Color 字段布局".into());
            };
            let [
                RtValue::Word(r),
                RtValue::Word(g),
                RtValue::Word(b),
                RtValue::Word(a),
            ] = args
            else {
                return Err("Color.rgba 需要 4 个 f32 参数".into());
            };
            let vals = [
                f64::from(f32::from_bits(*r as u32)).to_bits(),
                f64::from(f32::from_bits(*g as u32)).to_bits(),
                f64::from(f32::from_bits(*b as u32)).to_bits(),
                f64::from(f32::from_bits(*a as u32)).to_bits(),
            ];
            Ok(RtValue::Record(
                [f0, f1, f2, f3]
                    .into_iter()
                    .zip(vals)
                    .map(|(id, bits)| (id, RtValue::Word(bits)))
                    .collect(),
            ))
        })()),
        "wgpu.gfx::Color.mix" => Some((|| {
            let [Some(f0), Some(f1), Some(f2), Some(f3)] = lanes else {
                return Err("缺少 wgpu.gfx::Color 字段布局".into());
            };
            let [
                RtValue::Record(first),
                RtValue::Record(second),
                RtValue::Word(ratio),
            ] = args
            else {
                return Err("Color.mix 需要 (Color, Color, f32)".into());
            };
            let t = f64::from(f32::from_bits(*ratio as u32));
            let mut out = BTreeMap::new();
            for lane in [f0, f1, f2, f3] {
                let (Some(RtValue::Word(a)), Some(RtValue::Word(b))) =
                    (first.get(&lane), second.get(&lane))
                else {
                    return Err("Color 字段必须是 f64".into());
                };
                let mixed = f64::from_bits(*a) + (f64::from_bits(*b) - f64::from_bits(*a)) * t;
                out.insert(lane, RtValue::Word(mixed.to_bits()));
            }
            Ok(RtValue::Record(out))
        })()),
        "wgpu.sound::load_sample" | "wgpu.sound::sample_cached" => {
            let [RtValue::Text(path)] = args else { return Some(Err("音效接口需要相对路径".into())); };
            let mut cache = render_cache.lock().unwrap_or_else(|e| e.into_inner());
            let ok = if name == "wgpu.sound::load_sample" { cache.samples.load(path) } else { cache.samples.get(path).is_some() };
            Some(Ok(RtValue::Word(u64::from(ok))))
        }
        "wgpu.gfx::texture_cached" => Some((|| {
            let [RtValue::Word(slot)] = args else {
                return Err("texture_cached 需要 1 个 i32 参数".into());
            };
            let cached = render_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_texture_cached(*slot as i32);
            Ok(RtValue::Word(u64::from(cached)))
        })()),
        "wgpu.gfx::mesh_cached" => Some((|| {
            let [RtValue::Word(mesh_id), RtValue::Word(rev)] = args else {
                return Err("mesh_cached 需要 2 个 i32 参数".into());
            };
            let cached = render_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_mesh_cached(*mesh_id as i32, *rev as i32);
            Ok(RtValue::Word(u64::from(cached)))
        })()),
        _ => None,
    })
}

pub(crate) fn encode_fix_q32(v: f64) -> Result<i64, String> {
    if !v.is_finite() {
        return Err(format!("fix 输入包含非有限浮点数：{v}"));
    }
    let scaled = (v * ((1u64 << 32) as f64)).round();
    if scaled < (i64::MIN as f64) || scaled > (i64::MAX as f64) {
        return Err(format!("fix 输入超出 Q32.32 表示范围：{v}"));
    }
    Ok(scaled as i64)
}

/// 第二档会话所需的轻量元数据（与前端 `Loaded` 解耦，可由 `Loaded` 或 AOT 制品包 `BundleMeta` 构造）。
#[derive(Clone, Debug)]
pub struct Tier2Meta {
    pub systems: Vec<String>,
    pub views: Vec<String>,
    pub layouts: BTreeMap<String, Layout>,
    pub fault_map: FaultMap,
    pub unit_enums: BTreeMap<String, Vec<String>>,
    pub mods: Vec<String>,
}

impl Tier2Meta {
    pub fn from_loaded(loaded: &Loaded) -> Self {
        Self {
            systems: loaded.systems().to_vec(),
            views: loaded.views().to_vec(),
            layouts: loaded.program.config.layouts.clone(),
            fault_map: loaded.fault_map(),
            unit_enums: loaded.unit_enums(),
            mods: loaded.mods(),
        }
    }

    pub fn from_bundle(meta: &BundleMeta, program: &Program) -> Self {
        Self {
            systems: meta.systems.clone(),
            views: meta.views.clone(),
            layouts: program.config.layouts.clone(),
            fault_map: meta.fault_map.clone(),
            unit_enums: meta.unit_enums.clone(),
            mods: meta.mods.clone(),
        }
    }

    pub fn save_meta(&self) -> SaveMeta {
        SaveMeta {
            mods: self.mods.clone(),
            unit_enums: self.unit_enums.clone(),
        }
    }
}

fn find_input_event_layout(meta: &Tier2Meta) -> Result<(&str, &Names<String>), String> {
    if let Some((name, Layout::Sum(cases))) = meta.layouts.get_key_value("wgpu.input::InputEvent") {
        return Ok((name.as_str(), cases));
    }
    if let Some((name, Layout::Sum(cases))) = meta
        .layouts
        .iter()
        .find(|(k, v)| k.ends_with("::InputEvent") && matches!(v, Layout::Sum(_)))
    {
        return Ok((name.as_str(), cases));
    }
    Err("当前程序未声明 wgpu.input::InputEvent 布局".into())
}

fn pack_variant_payload(
    meta: &Tier2Meta,
    cases: &Names<String>,
    variant: &str,
    fields: Vec<JsonValue>,
) -> Result<JsonValue, String> {
    let payload_ty = cases
        .get(variant)
        .ok_or_else(|| format!("InputEvent 缺少变体 `{variant}`"))?;
    let payload_layout = meta
        .layouts
        .get(payload_ty)
        .ok_or_else(|| format!("InputEvent 变体 `{variant}` 缺少载荷布局 `{payload_ty}`"))?;
    let payload = match payload_layout {
        Layout::Record(expected_fields) => {
            if expected_fields.len() != fields.len() {
                return Err(format!(
                    "InputEvent.{variant} 参数个数不匹配：布局期望 {} 个，实际 {} 个",
                    expected_fields.len(),
                    fields.len()
                ));
            }
            let mut map = JsonMap::with_capacity(fields.len());
            for (idx, val) in fields.into_iter().enumerate() {
                map.insert(idx.to_string(), val);
            }
            JsonValue::Object(map)
        }
        _ => {
            if fields.len() != 1 {
                return Err(format!(
                    "InputEvent.{variant} 期望单值载荷，实际收到 {} 个字段",
                    fields.len()
                ));
            }
            fields.into_iter().next().unwrap()
        }
    };
    let mut outer = JsonMap::with_capacity(1);
    outer.insert(variant.to_owned(), payload);
    Ok(JsonValue::Object(outer))
}

/// 将强类型 `HostInput` 精确编码为第二档 `faux_exec::reference::Event`（校验 `Layout::Sum` 与 Q32.32 `fix` 编码）。
pub fn encode_tier2_input(meta: &Tier2Meta, input: &HostInput) -> Result<Event, String> {
    if let HostInput::Channel(ev) = input {
        return Ok(Event { layout: "std.channel::ChannelEvent".into(), value: ev.json()? });
    }
    let (layout_name, cases) = if matches!(input, HostInput::Service(..)) {
        let Some((name, Layout::Sum(cases))) = meta.layouts.get_key_value("wgpu.input::ServiceEvent") else {
            return Err("当前程序未声明 wgpu.input::ServiceEvent 布局".into());
        };
        (name.as_str(), cases)
    } else {
        find_input_event_layout(meta)?
    };
    let (variant, fields) = match input {
        HostInput::Channel(_) => unreachable!(),
        HostInput::Key(code, down) => ("Key", vec![json!(code), json!(down)]),
        HostInput::PointerDelta(dx, dy) => (
            "PointerDelta",
            vec![json!(encode_fix_q32(*dx)?), json!(encode_fix_q32(*dy)?)],
        ),
        HostInput::PointerPos(x, y) => (
            "PointerPos",
            vec![json!(encode_fix_q32(*x)?), json!(encode_fix_q32(*y)?)],
        ),
        HostInput::MouseButton(button, down) => ("MouseButton", vec![json!(button), json!(down)]),
        HostInput::Wheel(delta) => ("Wheel", vec![json!(delta)]),
        HostInput::Service(channel, payload, code) => ("Service", vec![json!(channel), json!(payload), json!(code)]),
        HostInput::Text(text) => ("Text", vec![json!(text)]),
        HostInput::Touch(id, phase, x, y) => (
            "Touch",
            vec![
                json!(id),
                json!(phase),
                json!(encode_fix_q32(*x)?),
                json!(encode_fix_q32(*y)?),
            ],
        ),
        HostInput::Tick(dt) => ("Tick", vec![json!(encode_fix_q32(*dt)?)]),
        HostInput::Resize(w, h) => ("Resize", vec![json!(w), json!(h)]),
    };
    let value = pack_variant_payload(meta, cases, variant, fields)?;
    Ok(Event {
        layout: layout_name.to_owned(),
        value,
    })
}

/// 解析 `--send-input <JSON>`（如 `{"Key":["KeyE",true]}`、`{"PointerPos":[586,561]}`）为强类型 `HostInput`。
pub fn parse_host_input_json(raw: &str) -> Result<HostInput, String> {
    let parsed: JsonValue =
        serde_json::from_str(raw).map_err(|err| format!("JSON 解析失败：{err}"))?;
    let Some(obj) = parsed.as_object() else {
        return Err("InputEvent JSON 必须是单键对象".into());
    };
    if obj.len() != 1 {
        return Err("InputEvent JSON 必须只包含一个变体键".into());
    }
    let (variant, payload) = obj.iter().next().unwrap();
    let args: Vec<&JsonValue> = match payload {
        JsonValue::Array(items) => items.iter().collect(),
        single => vec![single],
    };
    let need_i32 = |v: &JsonValue, field: &str| -> Result<i32, String> {
        let n = v
            .as_i64()
            .ok_or_else(|| format!("{variant}.{field} 必须是整数"))?;
        i32::try_from(n).map_err(|_| format!("{variant}.{field} 超出 i32 范围"))
    };
    let need_f64 = |v: &JsonValue, field: &str| -> Result<f64, String> {
        let n = v
            .as_f64()
            .ok_or_else(|| format!("{variant}.{field} 必须是数值"))?;
        if !n.is_finite() {
            return Err(format!("{variant}.{field} 不能是非有限浮点数"));
        }
        Ok(n)
    };
    let need_bool = |v: &JsonValue, field: &str| -> Result<bool, String> {
        v.as_bool()
            .ok_or_else(|| format!("{variant}.{field} 必须是布尔值"))
    };
    let need_str = |v: &JsonValue, field: &str| -> Result<String, String> {
        v.as_str()
            .map(ToOwned::to_owned)
            .ok_or_else(|| format!("{variant}.{field} 必须是字符串"))
    };

    match (variant.as_str(), args.as_slice()) {
        ("Key", [code, down]) => Ok(HostInput::Key(
            need_str(code, "0")?,
            need_bool(down, "1")?,
        )),
        ("PointerDelta", [dx, dy]) => Ok(HostInput::PointerDelta(
            need_f64(dx, "0")?,
            need_f64(dy, "1")?,
        )),
        ("PointerPos", [x, y]) => Ok(HostInput::PointerPos(
            need_f64(x, "0")?,
            need_f64(y, "1")?,
        )),
        ("MouseButton", [btn, down]) => Ok(HostInput::MouseButton(
            need_i32(btn, "0")?,
            need_bool(down, "1")?,
        )),
        ("Wheel", [delta]) => Ok(HostInput::Wheel(need_i32(delta, "0")?)),
        ("Service", [channel, body, code]) => Ok(HostInput::Service(need_str(channel, "0")?, need_str(body, "1")?, need_i32(code, "2")?)),
        ("Text", [text]) => Ok(HostInput::Text(need_str(text, "0")?)),
        ("Touch", [id, phase, x, y]) => Ok(HostInput::Touch(
            need_i32(id, "0")?,
            need_i32(phase, "1")?,
            need_f64(x, "2")?,
            need_f64(y, "3")?,
        )),
        ("Tick", [dt]) => Ok(HostInput::Tick(need_f64(dt, "0")?)),
        ("Channel", [peer, channel, seq, status, data]) => {
            let data = data.as_array().ok_or("Channel.data 需要字节数组")?;
            if data.len() > crate::channel::MAX_BYTES { return Err("频道载荷超限".into()); }
            let bytes = data.iter().map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok())
                .ok_or("Channel.data 字节超出范围")).collect::<Result<_,_>>()?;
            Ok(HostInput::Channel(crate::channel::ChannelEvent {
                peer: need_i32(peer,"peer")?, channel: need_i32(channel,"channel")?,
                sequence: seq.as_i64().ok_or("Channel.sequence 需要整数")?,
                status: need_i32(status,"status")?, data: bytes,
            }))
        }
        ("Resize", [w, h]) => Ok(HostInput::Resize(
            need_i32(w, "0")?,
            need_i32(h, "1")?,
        )),
        _ => Err(format!(
            "未知的 InputEvent 变体 `{variant}` 或参数个数（{}）不匹配",
            args.len()
        )),
    }
}

#[inline]
fn rt_as_f32(v: &RtValue) -> f32 {
    match v {
        RtValue::Word(bits) => f32::from_bits(*bits as u32),
        _ => 0.0,
    }
}

#[inline]
fn rt_as_f64_as_f32(v: &RtValue) -> f32 {
    match v {
        RtValue::Word(bits) => f64::from_bits(*bits) as f32,
        _ => 0.0,
    }
}

#[inline]
fn rt_as_i32(v: &RtValue) -> i32 {
    match v {
        RtValue::Word(bits) => *bits as i32,
        _ => 0,
    }
}

#[inline]
fn rt_as_bool(v: &RtValue) -> bool {
    match v {
        RtValue::Word(bits) => *bits != 0,
        _ => false,
    }
}

#[inline]
fn rt_as_text(v: &RtValue) -> String {
    match v {
        RtValue::Text(s) => s.clone(),
        _ => String::new(),
    }
}

#[inline]
fn rt_as_color(v: &RtValue, lanes: [Option<u32>; 4]) -> [f32; 4] {
    let RtValue::Record(map) = v else {
        return [1.0, 1.0, 1.0, 1.0];
    };
    if let [Some(f0), Some(f1), Some(f2), Some(f3)] = lanes {
        return [
            map.get(&f0).map_or(1.0, rt_as_f64_as_f32),
            map.get(&f1).map_or(1.0, rt_as_f64_as_f32),
            map.get(&f2).map_or(1.0, rt_as_f64_as_f32),
            map.get(&f3).map_or(1.0, rt_as_f64_as_f32),
        ];
    }
    let mut out = [1.0f32; 4];
    for (slot, val) in out.iter_mut().zip(map.values()) {
        *slot = rt_as_f64_as_f32(val);
    }
    out
}

/// 带上颜色字段编号的参数。
struct Lane<'a> {
    value: &'a RtValue,
    lanes: [Option<u32>; 4],
}

impl crate::commands::Arg for Lane<'_> {
    fn float(&self) -> f32 {
        rt_as_f32(self.value)
    }
    fn int(&self) -> i32 {
        rt_as_i32(self.value)
    }
    fn text(&self) -> &str {
        if let RtValue::Text(s) = self.value { s } else { "" }
    }
    fn color(&self) -> [f32; 4] {
        rt_as_color(self.value, self.lanes)
    }
    fn floats(&self) -> Vec<f32> {
        let RtValue::Array(items) = self.value else { return Vec::new() };
        items.iter().map(rt_as_f32).collect()
    }
    fn words(&self) -> Vec<u32> {
        let RtValue::Array(items) = self.value else { return Vec::new() };
        items.iter().map(|v| rt_as_i32(v) as u32).collect()
    }
}

/// 零 JSON 编解码：直接把第二档强类型 `faux_vm::HostRequest` 流转译为本帧 `FrameCommands`。
/// 完整支持全部 `wgpu.gfx::*` 请求（含静态网格录制/绘制），并统一经 `push_rect_2d` / `push_text_2d` 保留严格 2D Z-order。
pub fn collect_frame_from_host_requests(
    requests: &[HostRequest],
    ids: &RuntimeIds,
) -> FrameCommands {
    let lanes = [
        ids.fields.resolve("0"),
        ids.fields.resolve("1"),
        ids.fields.resolve("2"),
        ids.fields.resolve("3"),
    ];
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
        match (req.call.as_str(), req.args.as_slice()) {
            ("wgpu.gfx::atmosphere", [seconds, fog, quality, exposure, bloom]) => {
                cmd.atmosphere = Some([
                    rt_as_f32(seconds),
                    rt_as_f32(fog).max(1.),
                    rt_as_i32(quality).clamp(0, 2) as f32,
                    rt_as_f32(exposure),
                    rt_as_f32(bloom),
                ]);
            }
            ("wgpu.gfx::point_light", [x, y, z, r, color]) if cmd.lamps.len() < 4 => {
                cmd.lamps
                    .push([[x, y, z, r].map(rt_as_f32), rt_as_color(color, lanes)]);
            }
            ("wgpu.gfx::clear", [color]) => {
                cmd.clear_color = rt_as_color(color, lanes);
            }
            ("wgpu.gfx::camera", [ex, ey, ez, yaw, pitch, fov]) => {
                cmd.camera = CameraCmd {
                    eye: [rt_as_f32(ex), rt_as_f32(ey), rt_as_f32(ez)],
                    yaw: rt_as_f32(yaw),
                    pitch: rt_as_f32(pitch),
                    projection: Projection::Perspective { fov_deg: rt_as_f32(fov).clamp(20.0, 130.0) },
                };
            }
            ("wgpu.gfx::camera_orthographic", [ex, ey, ez, yaw, pitch, height]) => {
                cmd.camera = CameraCmd {
                    eye: [rt_as_f32(ex), rt_as_f32(ey), rt_as_f32(ez)],
                    yaw: rt_as_f32(yaw),
                    pitch: rt_as_f32(pitch),
                    projection: Projection::Orthographic { height: rt_as_f32(height) },
                };
            }
            ("wgpu.gfx::light", [dx, dy, dz, intensity, ambient]) => {
                let mut dir = [rt_as_f32(dx), rt_as_f32(dy), rt_as_f32(dz)];
                let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
                if len > 1e-5 {
                    dir[0] /= len;
                    dir[1] /= len;
                    dir[2] /= len;
                }
                cmd.light = LightCmd {
                    dir,
                    intensity: rt_as_f32(intensity),
                    ambient: rt_as_f32(ambient),
                };
            }
            ("wgpu.gfx::load_texture", [slot, path]) => {
                cmd.textures.push(TextureLoadCmd {
                    slot: rt_as_i32(slot),
                    path: rt_as_text(path),
                    smooth: false,
                });
            }
            ("wgpu.gfx::forget_mesh", [id]) => cmd.removed.push(rt_as_i32(id)),
            ("wgpu.gfx::upload_chunk", [id, rev, x, y, z, RtValue::Array(words)]) => {
                crate::chunk::collect(
                    &mut cmd,
                    rt_as_i32(id),
                    rt_as_i32(rev),
                    [x, y, z].map(rt_as_i32),
                    words.iter().map(|v| rt_as_i32(v) as u32),
                );
            }
            ("wgpu.gfx::begin_mesh", [id, rev]) => {
                if let Some(prev) = recording_mesh.take() {
                    cmd.mesh_uploads.push(prev);
                }
                recording_mesh = Some(MeshUploadCmd {
                    id: rt_as_i32(id),
                    rev: rt_as_i32(rev),
                    boxes: Vec::new(),
                });
            }
            ("wgpu.gfx::end_mesh", []) => {
                if let Some(mesh) = recording_mesh.take() {
                    cmd.mesh_uploads.push(mesh);
                }
            }
            ("wgpu.gfx::voxel_batch", args) if recording_mesh.is_none() => {
                let _ = crate::voxel_batch::enqueue(args, &mut cmd.mesh_uploads);
            }
            ("wgpu.gfx::draw_mesh", [id]) => {
                cmd.push_mesh(rt_as_i32(id));
            }
            ("wgpu.gfx::draw_box", [x, y, z, sx, sy, sz, color, tt, ts, tb]) => {
                push_box(
                    &mut cmd,
                    &mut recording_mesh,
                    BoxCmd {
                        pos: [rt_as_f32(x), rt_as_f32(y), rt_as_f32(z)],
                        size: [rt_as_f32(sx), rt_as_f32(sy), rt_as_f32(sz)],
                        rot: [0.0, 0.0, 0.0],
                        color: rt_as_color(color, lanes),
                        tex_top: rt_as_i32(tt),
                        tex_side: rt_as_i32(ts),
                        tex_bottom: rt_as_i32(tb),
                        face_mask: 0x3F,
                        layer: 3,
                    },
                );
            }
            ("wgpu.gfx::draw_box", [x, y, z, sx, sy, sz, color, tt, ts, tb, mask]) => {
                push_box(
                    &mut cmd,
                    &mut recording_mesh,
                    BoxCmd {
                        pos: [rt_as_f32(x), rt_as_f32(y), rt_as_f32(z)],
                        size: [rt_as_f32(sx), rt_as_f32(sy), rt_as_f32(sz)],
                        rot: [0.0, 0.0, 0.0],
                        color: rt_as_color(color, lanes),
                        tex_top: rt_as_i32(tt),
                        tex_side: rt_as_i32(ts),
                        tex_bottom: rt_as_i32(tb),
                        face_mask: (rt_as_i32(mask) & 0x3F) as u8,
                        layer: 3,
                    },
                );
            }
            (
                "wgpu.gfx::draw_box_rotated",
                [x, y, z, sx, sy, sz, rx, ry, rz, color, tt, ts, tb],
            ) => {
                push_box(
                    &mut cmd,
                    &mut recording_mesh,
                    BoxCmd {
                        pos: [rt_as_f32(x), rt_as_f32(y), rt_as_f32(z)],
                        size: [rt_as_f32(sx), rt_as_f32(sy), rt_as_f32(sz)],
                        rot: [rt_as_f32(rx), rt_as_f32(ry), rt_as_f32(rz)],
                        color: rt_as_color(color, lanes),
                        tex_top: rt_as_i32(tt),
                        tex_side: rt_as_i32(ts),
                        tex_bottom: rt_as_i32(tb),
                        face_mask: 0x3F,
                        layer: 3,
                    },
                );
            }
            (
                "wgpu.gfx::draw_box_rotated",
                [x, y, z, sx, sy, sz, rx, ry, rz, color, tt, ts, tb, mask],
            ) => {
                push_box(
                    &mut cmd,
                    &mut recording_mesh,
                    BoxCmd {
                        pos: [rt_as_f32(x), rt_as_f32(y), rt_as_f32(z)],
                        size: [rt_as_f32(sx), rt_as_f32(sy), rt_as_f32(sz)],
                        rot: [rt_as_f32(rx), rt_as_f32(ry), rt_as_f32(rz)],
                        color: rt_as_color(color, lanes),
                        tex_top: rt_as_i32(tt),
                        tex_side: rt_as_i32(ts),
                        tex_bottom: rt_as_i32(tb),
                        face_mask: (rt_as_i32(mask) & 0x3F) as u8,
                        layer: 3,
                    },
                );
            }
            ("wgpu.gfx::draw_box_wireframe", [x, y, z, sx, sy, sz, color]) => {
                cmd.wireframes.push(WireframeBoxCmd {
                    pos: [rt_as_f32(x), rt_as_f32(y), rt_as_f32(z)],
                    size: [rt_as_f32(sx), rt_as_f32(sy), rt_as_f32(sz)],
                    color: rt_as_color(color, lanes),
                    layer: cmd.layer,
                });
            }
            ("wgpu.gfx::set_cursor_locked", [locked]) => {
                cmd.cursor_locked = Some(rt_as_bool(locked));
            }
            ("wgpu.gfx::draw_rect_2d", [x, y, w, h, color, tex]) => {
                cmd.push_rect_2d(Rect2DCmd {
                    x: rt_as_f32(x),
                    y: rt_as_f32(y),
                    w: rt_as_f32(w),
                    h: rt_as_f32(h),
                    color: rt_as_color(color, lanes),
                    tex: rt_as_i32(tex),
                    uv: [0.0, 0.0, 1.0, 1.0],
                });
            }
            ("wgpu.gfx::draw_rect_2d", [x, y, w, h, color, tex, u0, v0, u1, v1]) => {
                cmd.push_rect_2d(Rect2DCmd {
                    x: rt_as_f32(x),
                    y: rt_as_f32(y),
                    w: rt_as_f32(w),
                    h: rt_as_f32(h),
                    color: rt_as_color(color, lanes),
                    tex: rt_as_i32(tex),
                    uv: [rt_as_f32(u0), rt_as_f32(v0), rt_as_f32(u1), rt_as_f32(v1)],
                });
            }
            ("wgpu.gfx::draw_text_2d", [x, y, text, color]) => {
                cmd.push_text_2d(Text2DCmd {
                    x: rt_as_f32(x),
                    y: rt_as_f32(y),
                    text: rt_as_text(text),
                    color: rt_as_color(color, lanes),
                    scale: 2.0,
                });
            }
            ("wgpu.gfx::draw_text_2d", [x, y, text, color, scale]) => {
                cmd.push_text_2d(Text2DCmd {
                    x: rt_as_f32(x),
                    y: rt_as_f32(y),
                    text: rt_as_text(text),
                    color: rt_as_color(color, lanes),
                    scale: rt_as_f32(scale),
                });
            }
            ("wgpu.gfx::bitmap_text", [x, y, txt, color, tex, height, width, lines, align]) => {
                cmd.bitmap_text([rt_as_f32(x), rt_as_f32(y)], &rt_as_text(txt), rt_as_color(color, lanes), rt_as_i32(tex),
                                rt_as_f32(height), rt_as_f32(width), rt_as_i32(lines), rt_as_i32(align));
            }
            ("wgpu.gfx::environment_texture", [slot]) => cmd.environment_texture = rt_as_i32(slot),
            ("wgpu.gfx::environment_data", [n,x,y,z,w]) => {
                if let Some(row)=cmd.environment_data.get_mut(rt_as_i32(n) as usize){*row=[x,y,z,w].map(rt_as_f32);}
            }
            ("wgpu.gfx::directional_shadow", [x,y,z,yaw,pitch,span]) => {
                cmd.shadow_view=Some([x,y,z,yaw,pitch,span].map(rt_as_f32));
            }
            ("wgpu.gfx::environment", [path, plane, a, b, c, d, e, f, g, h]) => {
                cmd.environment = Some(crate::protocol::EnvironmentCmd {
                    path: rt_as_text(path), plane: rt_as_f32(plane),
                    values: [a,b,c,d,e,f,g,h].map(rt_as_f32),
                });
            }
            ("wgpu.gfx::signal", [name, body, code]) => {
                cmd.signals.push((rt_as_text(name), rt_as_text(body), rt_as_i32(code)));
            }
            ("wgpu.gfx::set_post_shader", [name, wgsl]) => {
                let src = rt_as_text(wgsl);
                if src.trim().is_empty() {
                    cmd.post_shader = None;
                } else {
                    cmd.post_shader = Some(PostShaderCmd {
                        name: rt_as_text(name),
                        wgsl: src,
                    });
                }
            }
            (name, args) => {
                if let Some(name) = name.strip_prefix("wgpu.gfx::") {
                    let args: Vec<_> = args.iter().map(|value| Lane { value, lanes }).collect();
                    crate::commands::collect(&mut cmd, name, &args);
                }
            }
        }
    }
    if let Some(mesh) = recording_mesh.take() {
        cmd.mesh_uploads.push(mesh);
    }
    cmd
}

struct OwnedVmSession {
    sim: ManuallyDrop<Simulation<'static>>,
    code_ptr: *mut Code,
}

impl OwnedVmSession {
    fn new(
        code: Code,
        render_cache: Arc<Mutex<RenderCacheState>>,
        save_meta: SaveMeta,
        save_dir: Option<PathBuf>,
    ) -> Self {
        let code_ptr = Box::into_raw(Box::new(code));
        // SAFETY: `code_ptr` 指向堆上有效且不再移动的 `Code`，直到 `Drop` 中
        // 先销毁 `self.sim` 后才会通过 `Box::from_raw` 回收。
        let code_ref: &'static Code = unsafe { &*code_ptr };
        let mut sim = code_ref.simulation();
        let handler = wgpu_extern_handler(sim.runtime_ids(), render_cache);
        sim.set_extern_handler(Some(handler));
        sim.set_save_meta(save_meta);
        sim.set_save_dir(save_dir);
        Self {
            sim: ManuallyDrop::new(sim),
            code_ptr,
        }
    }
}

impl Drop for OwnedVmSession {
    fn drop(&mut self) {
        // SAFETY: 先销毁借用 `code_ptr` 的 `Simulation`，再释放堆上的 `Code`。
        unsafe {
            ManuallyDrop::drop(&mut self.sim);
            drop(Box::from_raw(self.code_ptr));
        }
    }
}

struct OwnedAotSession {
    session: ManuallyDrop<AotSession<'static>>,
    module_ptr: *mut AotModule,
}

impl OwnedAotSession {
    fn new(
        module: AotModule,
        render_cache: Arc<Mutex<RenderCacheState>>,
        save_meta: SaveMeta,
        save_dir: Option<PathBuf>,
    ) -> Result<Self, String> {
        let module_ptr = Box::into_raw(Box::new(module));
        // SAFETY: `module_ptr` 指向堆上固定地址的 `AotModule`；若 `session()` 返回 Err，
        // 立刻回收 `module_ptr`；成功时由 `Drop` 严格先销毁 `session` 再回收 `module_ptr`。
        let module_ref: &'static AotModule = unsafe { &*module_ptr };
        match module_ref.session(None) {
            Ok(mut session) => {
                let handler = wgpu_extern_handler(session.runtime_ids(), render_cache);
                session.set_extern_handler(Some(handler));
                session.set_save_meta(save_meta);
                session.set_save_dir(save_dir);
                Ok(Self {
                    session: ManuallyDrop::new(session),
                    module_ptr,
                })
            }
            Err(err) => {
                unsafe { drop(Box::from_raw(module_ptr)) };
                Err(err)
            }
        }
    }
}

impl Drop for OwnedAotSession {
    fn drop(&mut self) {
        // SAFETY: 先销毁借用 `module_ptr` 的 `AotSession`，再释放堆上的 `AotModule`。
        unsafe {
            ManuallyDrop::drop(&mut self.session);
            drop(Box::from_raw(self.module_ptr));
        }
    }
}

enum Tier2Runtime {
    Vm(OwnedVmSession),
    Native(OwnedAotSession),
}

/// 第二档会话累计的 `sim`（模拟域）与 `view`（表现域）精确分项耗时。
#[derive(Clone, Copy, Debug, Default)]
pub struct StepTimingTotals {
    pub sim_ns: u128,
    pub view_ns: u128,
    pub frames: u64,
}

/// 第二档会话封装：承载轻量 `Tier2Meta` 与 `Vm` / `Native` 运行实例，支持磁盘存档互通、AOT 制品包直载、故障定位、重试与帧请求采集。
pub struct Tier2Session {
    meta: Tier2Meta,
    runtime: Tier2Runtime,
    render_cache: Arc<Mutex<RenderCacheState>>,
    last_inputs: Vec<Event>,
    last_fault: Option<ResolvedTier2Fault>,
    last_view_errors: Vec<String>,
    timing: StepTimingTotals,
}

#[derive(Clone, Debug)]
pub struct ResolvedTier2Fault {
    pub frame: u64,
    pub kind: &'static str,
    pub message: String,
    pub info: FaultInfo,
}

fn fault_label_and_message(kind: Fault) -> (&'static str, &'static str) {
    match kind {
        Fault::InvalidLocation => ("InvalidLocation", "无效位置或空值解包"),
        Fault::OutOfBounds => ("OutOfBounds", "数组下标越界"),
        Fault::MissingKey => ("MissingKey", "映射键不存在"),
        Fault::OverlappingInout => ("Overlap", "可变参数发生位置重叠"),
        Fault::Overflow => ("Overflow", "算术溢出"),
        Fault::DivideZero => ("DivideZero", "整数除以零"),
        Fault::AlreadyInstalled => ("AlreadyInstalled", "组件已安装到实体"),
        Fault::FuelExhausted => ("FuelExhausted", "模组帧燃料耗尽"),
        Fault::Abandoned => ("Abandoned", "帧预算耗尽"),
        Fault::Todo => ("Todo", "执行到未实现的 todo"),
        Fault::HostError => ("HostError", "宿主外部函数调用失败"),
    }
}

fn resolve_entry_name(program: &Program, raw: &str) -> Result<String, String> {
    if program.regions.contains_key(raw) {
        return Ok(raw.to_owned());
    }
    if let Some((module, func)) = raw.rsplit_once('.') {
        let qualified = format!("{module}::{func}");
        if program.regions.contains_key(&qualified) {
            return Ok(qualified);
        }
    }
    Err(format!("找不到开局函数 `{raw}`"))
}

fn tier2_script() -> Script {
    Script {
        frames: 0,
        call: None,
        inputs: Vec::new(),
        budget: TIER2_BUDGET,
        fuel: TIER2_FUEL,
        depth: 1024,
    }
}

fn tier2_meter() -> FrameMeter {
    FrameMeter {
        budget: TIER2_BUDGET,
        fuel: TIER2_FUEL,
    }
}

fn format_tier2_fault_short(fault_map: &FaultMap, failure: &Failure, frame: u64) -> String {
    let resolved = resolve_failure(fault_map, failure, frame);
    let file = resolved.info.file.as_deref().unwrap_or("<unknown>");
    let line = resolved.info.line.unwrap_or(0);
    format!("{} ({file}:{line})", resolved.message)
}

fn resolve_failure(fault_map: &FaultMap, failure: &Failure, frame: u64) -> ResolvedTier2Fault {
    let exec_fault = ExecutionFault {
        kind: failure.kind,
        frame,
        segment: failure.segment,
        site: failure.site.clone(),
    };
    let info = fault_map.resolve_fault_info(&exec_fault);
    let (kind, msg) = fault_label_and_message(failure.kind);
    ResolvedTier2Fault {
        frame,
        kind,
        message: msg.to_owned(),
        info,
    }
}

fn format_view_failure(fault_map: &FaultMap, failure: &Failure, frame: u64) -> String {
    let resolved = resolve_failure(fault_map, failure, frame);
    let file = resolved.info.file.as_deref().unwrap_or("<unknown>");
    let line = resolved.info.line.unwrap_or(0);
    let col = resolved.info.col.unwrap_or(0);
    let func = if resolved.info.module.is_empty() {
        resolved.info.function.clone()
    } else {
        format!("{}.{}", resolved.info.module, resolved.info.function)
    };
    format!(
        "表现域错误 [{}]：{}（{} {file}:{line}:{col}）",
        resolved.kind, resolved.message, func
    )
}

/// 将源码（含可选模组）编译并导出为零源码、零 `clang` 直载的 AOT 预编译制品包目录。
pub fn export_aot_bundle(
    sources: &[SourceEntry],
    setup_call: Option<&str>,
    aot_cache: &Path,
    out_dir: &Path,
) -> Result<PathBuf, String> {
    let mut base_files = Vec::new();
    let mut mod_files = Vec::new();
    for entry in sources {
        let sf = SourceFile {
            path: entry.path.clone(),
            text: entry.text.clone(),
            is_mod: entry.is_mod,
        };
        if entry.is_mod {
            mod_files.push(sf);
        } else {
            base_files.push(sf);
        }
    }
    if base_files.is_empty() {
        return Err("缺少本体源文件，无法导出 AOT 预编译制品包".into());
    }
    let has_mods = !mod_files.is_empty();
    base_files.extend(mod_files);
    let all_files = faux::library::complete(base_files);
    let base_files: Vec<SourceFile> = all_files.iter().filter(|file| !file.is_mod).cloned().collect();
    let hosts = base_files.len();

    let script = tier2_script();
    let options = wgpu_load_options();

    let all_artifacts = faux::emit_artifacts(&all_files).map_err(|errs| errs.join("\n"))?;
    let mut loaded = load_modules_with_options(all_artifacts, hosts, &script, None, &options)?;
    faux_exec::check::check(&loaded.program)?;

    let setup_entry = setup_call
        .map(|raw| resolve_entry_name(&loaded.program, raw))
        .transpose()?;

    let module = if has_mods {
        let base_artifacts =
            faux::emit_artifacts(&base_files).map_err(|errs| errs.join("\n"))?;
        let baseline =
            load_modules_with_options(base_artifacts, hosts, &script, None, &options)?;
        let domains = infer_domains(&loaded);
        let (module, _audit) = AotModule::compile_with_mods(
            &baseline,
            &mut loaded,
            setup_entry.as_deref(),
            &domains,
            aot_cache,
        )?;
        module
    } else {
        let mut root_set = BTreeSet::new();
        let mut roots = Vec::new();
        for name in loaded
            .systems()
            .iter()
            .chain(loaded.views())
            .chain(setup_entry.iter())
        {
            if root_set.insert(name.clone()) {
                roots.push(name.clone());
            }
        }
        AotModule::compile_program(&loaded.program, &roots, loaded.views(), aot_cache)?
    };

    let bundle_meta = BundleMeta {
        systems: loaded.systems().to_vec(),
        views: loaded.views().to_vec(),
        call_entry: setup_entry,
        mods: loaded.mods(),
        unit_enums: loaded.unit_enums(),
        fault_map: loaded.fault_map(),
    };
    module.export_bundle(out_dir, &bundle_meta)
}

impl Tier2Session {
    pub fn build(
        sources: &[SourceEntry],
        disabled_mods: &[String],
        setup_call: Option<&str>,
        backend: EngineBackend,
        aot_cache_dir: Option<&Path>,
        render_cache: Arc<Mutex<RenderCacheState>>,
        save_dir: Option<PathBuf>,
    ) -> Result<Self, String> {
        let mut base_files = Vec::new();
        let mut mod_files = Vec::new();
        for entry in sources {
            if entry.is_mod && disabled_mods.iter().any(|d| d == &entry.path) {
                continue;
            }
            let sf = SourceFile {
                path: entry.path.clone(),
                text: entry.text.clone(),
                is_mod: entry.is_mod,
            };
            if entry.is_mod {
                mod_files.push(sf);
            } else {
                base_files.push(sf);
            }
        }
        if base_files.is_empty() {
            return Err("缺少本体源文件，无法启动第二档会话".into());
        }
        let has_mods = !mod_files.is_empty();
        base_files.extend(mod_files);
        let all_files = faux::library::complete(base_files);
        let base_files: Vec<SourceFile> = all_files.iter().filter(|file| !file.is_mod).cloned().collect();
        let hosts = base_files.len();

        let script = tier2_script();
        let options = wgpu_load_options();

        let t0 = Instant::now();
        let all_artifacts = faux::emit_artifacts(&all_files).map_err(|errs| errs.join("\n"))?;
        let mut loaded = load_modules_with_options(all_artifacts, hosts, &script, None, &options)?;
        faux_exec::check::check(&loaded.program)?;

        let setup_entry = setup_call
            .map(|raw| resolve_entry_name(&loaded.program, raw))
            .transpose()?;

        let (runtime, meta) = match backend {
            EngineBackend::Vm => {
                let meta = Tier2Meta::from_loaded(&loaded);
                let (code, _) = faux_vm::compile_optimized(&loaded.program, faux_vm::Passes::ALL, faux_vm::Budget::default())?;
                let mut vm = OwnedVmSession::new(
                    code,
                    Arc::clone(&render_cache),
                    meta.save_meta(),
                    save_dir,
                );
                if let Some(entry) = setup_entry.as_deref() {
                    match vm.sim.root::<true>(entry, tier2_meter())? {
                        Ok(()) => {}
                        Err(failure) => {
                            return Err(format!(
                                "开局故障：{}",
                                format_tier2_fault_short(&meta.fault_map, &failure, 0)
                            ));
                        }
                    }
                }
                eprintln!(
                    "faux-wgpu: backend=vm, ready={:.1}ms",
                    t0.elapsed().as_secs_f64() * 1000.0
                );
                (Tier2Runtime::Vm(vm), meta)
            }
            EngineBackend::Native => {
                let cache_dir = aot_cache_dir
                    .map(Path::to_path_buf)
                    .unwrap_or_else(default_aot_cache_dir);
                let aot_start = Instant::now();
                let (module, mode_label) = if has_mods {
                    let base_artifacts =
                        faux::emit_artifacts(&base_files).map_err(|errs| errs.join("\n"))?;
                    let baseline =
                        load_modules_with_options(base_artifacts, hosts, &script, None, &options)?;
                    let domains = infer_domains(&loaded);
                    let (module, audit) = AotModule::compile_with_mods(
                        &baseline,
                        &mut loaded,
                        setup_entry.as_deref(),
                        &domains,
                        &cache_dir,
                    )?;
                    let label = format!(
                        "Base AOT + Mod VM, signed={}, checked={}",
                        audit.signed, audit.checked
                    );
                    (module, label)
                } else {
                    let mut root_set = BTreeSet::new();
                    let mut roots = Vec::new();
                    for name in loaded
                        .systems()
                        .iter()
                        .chain(loaded.views())
                        .chain(setup_entry.iter())
                    {
                        if root_set.insert(name.clone()) {
                            roots.push(name.clone());
                        }
                    }
                    let module = AotModule::compile_program(
                        &loaded.program,
                        &roots,
                        loaded.views(),
                        &cache_dir,
                    )?;
                    (module, "Full AOT".to_owned())
                };

                let meta = Tier2Meta::from_loaded(&loaded);
                let artifact = module.artifact();
                let cache_tag = if artifact.cache_hit { "hit" } else { "miss" };
                let clang_info = if artifact.cache_hit {
                    "cached".to_owned()
                } else {
                    find_clang()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|_| "clang".to_owned())
                };
                let dylib_name = artifact
                    .path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("<dylib>");
                eprintln!(
                    "faux-wgpu: backend=native ({mode_label}), cache={cache_tag}, aot={:.1}ms, total={:.1}ms, clang={clang_info}, dylib={dylib_name}",
                    aot_start.elapsed().as_secs_f64() * 1000.0,
                    t0.elapsed().as_secs_f64() * 1000.0,
                );

                let mut native = OwnedAotSession::new(
                    module,
                    Arc::clone(&render_cache),
                    meta.save_meta(),
                    save_dir,
                )?;
                if let Some(entry) = setup_entry.as_deref() {
                    match native.session.root(entry, tier2_meter())? {
                        Ok(()) => {}
                        Err(failure) => {
                            return Err(format!(
                                "开局故障：{}",
                                format_tier2_fault_short(&meta.fault_map, &failure, 0)
                            ));
                        }
                    }
                }
                (Tier2Runtime::Native(native), meta)
            }
            EngineBackend::Interp => {
                return Err("内部错误：Tier2Session 不支持 Interp 后端".into());
            }
        };

        Ok(Self {
            meta,
            runtime,
            render_cache,
            last_inputs: Vec::new(),
            last_fault: None,
            last_view_errors: Vec::new(),
            timing: StepTimingTotals::default(),
        })
    }

    /// 零源码、零 `pipeline`、零 `clang` 直接加载 AOT 预编译制品包并创建原生会话。
    pub fn from_bundle(
        bundle_dir: &Path,
        setup_override: Option<&str>,
        skip_setup_call: bool,
        render_cache: Arc<Mutex<RenderCacheState>>,
        save_dir: Option<PathBuf>,
    ) -> Result<Self, String> {
        let t0 = Instant::now();
        let (module, bundle_meta) = AotModule::load_bundle(bundle_dir)?;
        let meta = Tier2Meta::from_bundle(&bundle_meta, module.program());
        let mode_label = match module.mode() {
            BundleMode::FullAot => "Full AOT",
            BundleMode::BaseAotWithModVm => "Base AOT + Mod VM",
        };
        let raw_setup = setup_override.or(bundle_meta.call_entry.as_deref());
        let setup_entry = raw_setup
            .map(|raw| resolve_entry_name(module.program(), raw))
            .transpose()?;

        let mut native = OwnedAotSession::new(
            module,
            Arc::clone(&render_cache),
            meta.save_meta(),
            save_dir,
        )?;
        let load_ms = t0.elapsed().as_secs_f64() * 1000.0;
        if !skip_setup_call
            && let Some(entry) = setup_entry.as_deref()
        {
            match native.session.root(entry, tier2_meter())? {
                Ok(()) => {}
                Err(failure) => {
                    return Err(format!(
                        "开局故障：{}",
                        format_tier2_fault_short(&meta.fault_map, &failure, 0)
                    ));
                }
            }
        }
        eprintln!(
            "faux-wgpu: backend=native (AOT Bundle), load={load_ms:.1}ms, mode={mode_label}, bundle={}",
            bundle_dir.display(),
        );

        Ok(Self {
            meta,
            runtime: Tier2Runtime::Native(native),
            render_cache,
            last_inputs: Vec::new(),
            last_fault: None,
            last_view_errors: Vec::new(),
            timing: StepTimingTotals::default(),
        })
    }

    pub fn set_save_dir(&mut self, dir: Option<PathBuf>) {
        match &mut self.runtime {
            Tier2Runtime::Vm(vm) => vm.sim.set_save_dir(dir),
            Tier2Runtime::Native(native) => native.session.set_save_dir(dir),
        }
    }

    pub fn save_dir(&self) -> Option<&Path> {
        match &self.runtime {
            Tier2Runtime::Vm(vm) => vm.sim.save_dir(),
            Tier2Runtime::Native(native) => native.session.save_dir(),
        }
    }

    pub fn save_slot(&self, slot: &str) -> Result<PathBuf, String> {
        match &self.runtime {
            Tier2Runtime::Vm(vm) => vm.sim.save_slot_to_disk(slot),
            Tier2Runtime::Native(native) => native.session.save_slot_to_disk(slot),
        }
    }

    pub(crate) fn bookmark(&self)->Result<Vec<u8>,String>{
        let data=match &self.runtime {
            Tier2Runtime::Vm(vm)=>vm.sim.export_save()?,
            Tier2Runtime::Native(n)=>n.session.export_save()?,
        };
        serde_json::to_vec(&data).map_err(|e|e.to_string())
    }
    pub(crate) fn rewind(&mut self,bytes:&[u8],additions:&[Vec<faux_vm::save::SavedResource>],pinned:&[String])->Result<(),String>{
        let mut save:faux_vm::save::SaveData=serde_json::from_slice(bytes).map_err(|e|e.to_string())?;
        upgrade_legacy_resources(&mut save.resources);
        crate::host::extend_snapshot(&mut save.resources,additions,|r|&r.name);
        if !pinned.is_empty(){
            crate::host::merge_present(&mut save.resources,self.initial_resources()?,pinned,|r|&r.name);
        }
        match &mut self.runtime {
            Tier2Runtime::Vm(vm)=>vm.sim.import_save(&save)?,
            Tier2Runtime::Native(n)=>n.session.import_save(&save)?,
        };
        self.last_fault=None;
        self.last_view_errors.clear();
        self.render_cache.lock().unwrap_or_else(|e|e.into_inner()).clear();
        Ok(())
    }
    pub fn initial_resources(&self) -> Result<Vec<faux_vm::save::SavedResource>, String> {
        Ok(match &self.runtime {
            Tier2Runtime::Vm(vm) => vm.sim.export_save()?.resources,
            Tier2Runtime::Native(n) => n.session.export_save()?.resources,
        })
    }

    /// 从存档槽名或存档文件路径原子恢复第二档会话，成功后清空渲染缓存并立即刷新表现域。
    pub fn load_with_defaults(&mut self, slot_or_path: &str,
        additions: &[Vec<faux_vm::save::SavedResource>]) -> Result<Tier2LoadReport, String> {
        let target_path = Path::new(slot_or_path);
        let is_slot_name = self.save_dir().is_some()
            && !target_path.is_file()
            && !target_path.is_absolute()
            && !slot_or_path.contains('\\')
            && !slot_or_path.ends_with(TIER2_SAVE_FILE_EXTENSION)
            && !slot_or_path.starts_with('.');
        let path = if is_slot_name {
            faux_vm::save::resolve_save_path(self.save_dir().unwrap(), slot_or_path)?
        } else { target_path.to_owned() };
        let mut save = faux_vm::save::read_save_file(&path)?;
        upgrade_legacy_resources(&mut save.resources);
        let changed = crate::host::extend_snapshot(&mut save.resources, additions, |r| &r.name);
        let mut report = match &mut self.runtime {
            Tier2Runtime::Vm(vm) => vm.sim.import_save(&save)?,
            Tier2Runtime::Native(native) => native.session.import_save(&save)?,
        };
        if changed { report.warnings.push("已按清单补齐旧存档中的新增资源".into()); }

        // 读档成功后立刻清空贴图/静态网格缓存并刷新表现域，保持与一档读档后画面立即可见一致。
        self.render_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.last_fault = None;
        self.last_view_errors.clear();
        let restored_frame = self.frame();
        if !self.meta.views.is_empty() && restored_frame > 0 {
            let view_frame = restored_frame.saturating_sub(1);
            let views = &self.meta.views;
            match &mut self.runtime {
                Tier2Runtime::Vm(vm) => match vm.sim.present::<true>(views, 0, tier2_meter()) {
                    Ok(faults) => {
                        for f in &faults {
                            self.last_view_errors.push(format_view_failure(
                                &self.meta.fault_map,
                                f,
                                view_frame,
                            ));
                        }
                    }
                    Err(err) => {
                        self.last_view_errors
                            .push(format!("表现域执行失败：{err}"));
                    }
                },
                Tier2Runtime::Native(native) => {
                    match native.session.present(views, &[], tier2_meter) {
                        Ok(faults) => {
                            for f in &faults {
                                self.last_view_errors.push(format_view_failure(
                                    &self.meta.fault_map,
                                    f,
                                    view_frame,
                                ));
                            }
                        }
                        Err(err) => {
                            self.last_view_errors
                                .push(format!("表现域执行失败：{err}"));
                        }
                    }
                }
            }
        }
        Ok(report)
    }

    pub fn step_timing(&self) -> StepTimingTotals {
        self.timing
    }

    #[cfg(test)]
    pub fn meta(&self) -> &Tier2Meta {
        &self.meta
    }

    pub fn frame(&self) -> u64 {
        match &self.runtime {
            Tier2Runtime::Vm(vm) => vm.sim.frame(),
            Tier2Runtime::Native(native) => native.session.frame(),
        }
    }

    pub fn output(&self) -> &[String] {
        match &self.runtime {
            Tier2Runtime::Vm(vm) => &vm.sim.output,
            Tier2Runtime::Native(native) => &native.session.output,
        }
    }

    pub fn log(&self) -> &[String] {
        match &self.runtime {
            Tier2Runtime::Vm(vm) => &vm.sim.log,
            Tier2Runtime::Native(native) => &native.session.log,
        }
    }

    pub fn view_errors(&self) -> &[String] {
        &self.last_view_errors
    }

    pub fn host_requests(&self) -> &[HostRequest] {
        match &self.runtime {
            Tier2Runtime::Vm(vm) => &vm.sim.host_requests,
            Tier2Runtime::Native(native) => &native.session.host_requests,
        }
    }

    pub fn runtime_ids(&self) -> &RuntimeIds {
        match &self.runtime {
            Tier2Runtime::Vm(vm) => vm.sim.runtime_ids(),
            Tier2Runtime::Native(native) => native.session.runtime_ids(),
        }
    }

    pub fn collect_frame(&self) -> FrameCommands {
        collect_frame_from_host_requests(self.host_requests(), self.runtime_ids())
    }

    pub fn encode_host_input(&self, input: &HostInput) -> Result<Event, String> {
        encode_tier2_input(&self.meta, input)
    }

    /// 推进一帧模拟域并执行表现域视图；返回 `true` 表示帧已提交，`false` 表示模拟域故障回滚。
    pub fn step(&mut self, inputs: Vec<Event>) -> bool {
        self.last_inputs = inputs.clone();
        self.run_step_with(inputs)
    }

    /// 原样重试当前故障帧（使用上一次保存的输入事件）。
    pub fn retry(&mut self) -> bool {
        let inputs = self.last_inputs.clone();
        self.run_step_with(inputs)
    }

    fn run_step_with(&mut self, inputs: Vec<Event>) -> bool {
        self.last_view_errors.clear();
        let current_frame = self.frame();
        let systems = &self.meta.systems;
        let views = &self.meta.views;
        match &mut self.runtime {
            Tier2Runtime::Vm(vm) => {
                let t_sim = Instant::now();
                match vm.sim.step::<true>(systems, inputs, tier2_meter()) {
                    Ok(Ok(segments)) => {
                        self.timing.sim_ns += t_sim.elapsed().as_nanos();
                        self.last_fault = None;
                        if !views.is_empty() {
                            let t_view = Instant::now();
                            match vm.sim.present::<true>(views, segments, tier2_meter()) {
                                Ok(faults) => {
                                    for f in &faults {
                                        self.last_view_errors.push(format_view_failure(
                                            &self.meta.fault_map,
                                            f,
                                            current_frame,
                                        ));
                                    }
                                }
                                Err(err) => {
                                    self.last_view_errors
                                        .push(format!("表现域执行失败：{err}"));
                                }
                            }
                            self.timing.view_ns += t_view.elapsed().as_nanos();
                        }
                        self.timing.frames += 1;
                        true
                    }
                    Ok(Err(failure)) => {
                        self.last_fault =
                            Some(resolve_failure(&self.meta.fault_map, &failure, current_frame));
                        false
                    }
                    Err(err) => {
                        self.last_fault = Some(internal_fault(current_frame, err));
                        false
                    }
                }
            }
            Tier2Runtime::Native(native) => {
                let t_sim = Instant::now();
                match native.session.step(systems, inputs.clone(), tier2_meter()) {
                    Ok(Ok(_segments)) => {
                        self.timing.sim_ns += t_sim.elapsed().as_nanos();
                        self.last_fault = None;
                        if !views.is_empty() {
                            let t_view = Instant::now();
                            match native.session.present(views, &inputs, tier2_meter) {
                                Ok(faults) => {
                                    for f in &faults {
                                        self.last_view_errors.push(format_view_failure(
                                            &self.meta.fault_map,
                                            f,
                                            current_frame,
                                        ));
                                    }
                                }
                                Err(err) => {
                                    self.last_view_errors
                                        .push(format!("表现域执行失败：{err}"));
                                }
                            }
                            self.timing.view_ns += t_view.elapsed().as_nanos();
                        }
                        self.timing.frames += 1;
                        true
                    }
                    Ok(Err(failure)) => {
                        self.last_fault =
                            Some(resolve_failure(&self.meta.fault_map, &failure, current_frame));
                        false
                    }
                    Err(err) => {
                        self.last_fault = Some(internal_fault(current_frame, err));
                        false
                    }
                }
            }
        }
    }

    pub fn build_banner(
        &self,
        disableable_mod_path: impl FnOnce(bool, &str, &str) -> Option<String>,
        retry_count: u32,
        last_notice: Option<String>,
    ) -> FaultBanner {
        if let Some(resolved) = &self.last_fault {
            let file = resolved.info.file.clone().unwrap_or_default();
            let mod_path = disableable_mod_path(resolved.info.is_mod, &file, &resolved.info.module);
            let function = if resolved.info.module.is_empty() {
                resolved.info.function.clone()
            } else if resolved.info.function.is_empty() {
                resolved.info.module.clone()
            } else {
                format!("{}.{}", resolved.info.module, resolved.info.function)
            };
            FaultBanner {
                frame: resolved.frame,
                kind: resolved.kind,
                message: resolved.message.clone(),
                module: resolved.info.module.clone(),
                file,
                line: resolved.info.line.unwrap_or(0),
                col: resolved.info.col.unwrap_or(0),
                function,
                is_mod: resolved.info.is_mod,
                disableable_mod_path: mod_path,
                retry_count,
                last_notice,
            }
        } else {
            FaultBanner {
                frame: self.frame(),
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
}

fn internal_fault(frame: u64, message: String) -> ResolvedTier2Fault {
    ResolvedTier2Fault {
        frame,
        kind: "Internal",
        message,
        info: FaultInfo {
            kind: "Internal".into(),
            frame,
            module: String::new(),
            function: String::new(),
            file: None,
            line: None,
            col: None,
            is_mod: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{RetryOutcome, SessionHost, StepOutcome};
    use crate::protocol::Draw2DCmd;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn unique_aot_cache(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "faux-wgpu-tier2-test-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn base_api_entries() -> Vec<SourceEntry> {
        vec![
            SourceEntry {
                path: "std/core.fx".into(),
                text: include_str!("../../../std/core.fx").into(),
                is_mod: false,
            },
            SourceEntry {
                path: "std/shell.fx".into(),
                text: include_str!("../../../std/shell.fx").into(),
                is_mod: false,
            },
            SourceEntry {
                path: "api/input.fx".into(),
                text: include_str!("../api/input.fx").into(),
                is_mod: false,
            },
            SourceEntry {
                path: "api/gfx.fx".into(),
                text: include_str!("../api/gfx.fx").into(),
                is_mod: false,
            },
        ]
    }

    fn assert_f32_close(a: f32, b: f32, label: &str) {
        assert!(
            (a - b).abs() <= 1e-4,
            "{label} 不一致：left={a}, right={b}"
        );
    }

    fn assert_arr3_close(a: [f32; 3], b: [f32; 3], label: &str) {
        for i in 0..3 {
            assert_f32_close(a[i], b[i], &format!("{label}[{i}]"));
        }
    }

    fn assert_arr4_close(a: [f32; 4], b: [f32; 4], label: &str) {
        for i in 0..4 {
            assert_f32_close(a[i], b[i], &format!("{label}[{i}]"));
        }
    }

    fn assert_frame_commands_eq(left: &FrameCommands, right: &FrameCommands, tag: &str) {
        assert_arr4_close(left.clear_color, right.clear_color, &format!("{tag}.clear"));
        assert_arr3_close(left.camera.eye, right.camera.eye, &format!("{tag}.cam.eye"));
        assert_f32_close(left.camera.yaw, right.camera.yaw, &format!("{tag}.cam.yaw"));
        assert_f32_close(left.camera.pitch, right.camera.pitch, &format!("{tag}.cam.pitch"));
        assert_eq!(left.camera.projection, right.camera.projection, "{tag}.cam.projection");
        assert_arr3_close(left.light.dir, right.light.dir, &format!("{tag}.light.dir"));
        assert_f32_close(left.light.intensity, right.light.intensity, &format!("{tag}.light.int"));
        assert_f32_close(left.light.ambient, right.light.ambient, &format!("{tag}.light.amb"));
        assert_eq!(left.textures.len(), right.textures.len(), "{tag}.textures.len");
        for (a, b) in left.textures.iter().zip(&right.textures) {
            assert_eq!(a.slot, b.slot);
            assert_eq!(a.path, b.path);
        }
        assert_eq!(left.boxes.len(), right.boxes.len(), "{tag}.boxes.len");
        for (i, (a, b)) in left.boxes.iter().zip(&right.boxes).enumerate() {
            assert_arr3_close(a.pos, b.pos, &format!("{tag}.box[{i}].pos"));
            assert_arr3_close(a.size, b.size, &format!("{tag}.box[{i}].size"));
            assert_arr3_close(a.rot, b.rot, &format!("{tag}.box[{i}].rot"));
            assert_arr4_close(a.color, b.color, &format!("{tag}.box[{i}].color"));
            assert_eq!(a.tex_top, b.tex_top);
            assert_eq!(a.tex_side, b.tex_side);
            assert_eq!(a.tex_bottom, b.tex_bottom);
            assert_eq!(a.face_mask, b.face_mask);
        }
        assert_eq!(left.mesh_uploads.len(), right.mesh_uploads.len(), "{tag}.mesh_uploads.len");
        for (m, (ua, ub)) in left.mesh_uploads.iter().zip(&right.mesh_uploads).enumerate() {
            assert_eq!(ua.id, ub.id, "{tag}.mesh_uploads[{m}].id");
            assert_eq!(ua.rev, ub.rev, "{tag}.mesh_uploads[{m}].rev");
            assert_eq!(ua.boxes.len(), ub.boxes.len(), "{tag}.mesh_uploads[{m}].boxes.len");
            for (i, (a, b)) in ua.boxes.iter().zip(&ub.boxes).enumerate() {
                assert_arr3_close(a.pos, b.pos, &format!("{tag}.mesh[{m}].box[{i}].pos"));
                assert_arr3_close(a.size, b.size, &format!("{tag}.mesh[{m}].box[{i}].size"));
                assert_arr3_close(a.rot, b.rot, &format!("{tag}.mesh[{m}].box[{i}].rot"));
                assert_arr4_close(a.color, b.color, &format!("{tag}.mesh[{m}].box[{i}].color"));
                assert_eq!(a.tex_top, b.tex_top);
                assert_eq!(a.tex_side, b.tex_side);
                assert_eq!(a.tex_bottom, b.tex_bottom);
                assert_eq!(a.face_mask, b.face_mask);
            }
        }
        assert_eq!(left.draw_meshes, right.draw_meshes, "{tag}.draw_meshes");
        assert_eq!(left.wireframes.len(), right.wireframes.len(), "{tag}.wireframes.len");
        assert_eq!(left.rects_2d.len(), right.rects_2d.len(), "{tag}.rects_2d.len");
        assert_eq!(left.texts_2d.len(), right.texts_2d.len(), "{tag}.texts_2d.len");
        assert_eq!(left.environment_texture, right.environment_texture, "{tag}.environment_texture");
        assert_eq!(left.draw_2d.len(), right.draw_2d.len(), "{tag}.draw_2d.len");
        for (i, (a, b)) in left.draw_2d.iter().zip(&right.draw_2d).enumerate() {
            match (a, b) {
                (Draw2DCmd::Rect(ra), Draw2DCmd::Rect(rb))
                | (Draw2DCmd::Glyph(ra), Draw2DCmd::Glyph(rb)) => {
                    assert_f32_close(ra.x, rb.x, &format!("{tag}.rect[{i}].x"));
                    assert_f32_close(ra.y, rb.y, &format!("{tag}.rect[{i}].y"));
                    assert_f32_close(ra.w, rb.w, &format!("{tag}.rect[{i}].w"));
                    assert_f32_close(ra.h, rb.h, &format!("{tag}.rect[{i}].h"));
                    assert_arr4_close(ra.color, rb.color, &format!("{tag}.rect[{i}].color"));
                    assert_eq!(ra.tex, rb.tex);
                    assert_arr4_close(ra.uv, rb.uv, &format!("{tag}.rect[{i}].uv"));
                }
                (Draw2DCmd::Text(ta), Draw2DCmd::Text(tb)) => {
                    assert_f32_close(ta.x, tb.x, &format!("{tag}.text[{i}].x"));
                    assert_f32_close(ta.y, tb.y, &format!("{tag}.text[{i}].y"));
                    assert_eq!(ta.text, tb.text);
                    assert_arr4_close(ta.color, tb.color, &format!("{tag}.text[{i}].color"));
                    assert_f32_close(ta.scale, tb.scale, &format!("{tag}.text[{i}].scale"));
                }
                _ => panic!("{tag}.draw_2d[{i}] 类型不一致"),
            }
        }
        assert_eq!(
            left.post_shader.as_ref().map(|p| (&p.name, &p.wgsl)),
            right.post_shader.as_ref().map(|p| (&p.name, &p.wgsl)),
            "{tag}.post_shader"
        );
        assert_eq!(
            left.cursor_locked, right.cursor_locked,
            "{tag}.cursor_locked"
        );
    }

    #[test]
    fn chunk_array_crosses_all_backends_and_skips_resident_revisions() {
        let mut files = base_api_entries();
        files.push(SourceEntry {
            path: "tiles.fx".into(),
            is_mod: false,
            text: r#"
module tiles : view
use std.game.*
use wgpu.gfx.*
system draw in render {
    if not mesh_cached(11, 4) {
        var faces: [i32] = [0, 257, 100]
        faces.push(1)
        faces.push(257)
        faces.push(255)
        upload_chunk(11, 4, 0, 0, -2, faces)
    }
    draw_mesh(11)
}
"#
            .into(),
        });
        let mut first = None;
        for engine in [
            EngineBackend::Interp,
            EngineBackend::Vm,
            EngineBackend::Native,
        ] {
            let mut host =
                SessionHost::start_with_backend(files.clone(), None, engine, None).unwrap();
            for i in 0..2 {
                let outcome = host.step_host_inputs(&[]);
                assert!(
                    matches!(outcome, StepOutcome::Advanced { .. }),
                    "{outcome:?}"
                );
                let frame = host.collect_frame();
                assert_eq!(frame.draw_meshes, [11]);
                assert_eq!(frame.chunks.len(), 1 - i);
                if i == 0 {
                    assert_eq!(
                        first.get_or_insert_with(|| frame.chunks.clone()),
                        &frame.chunks
                    );
                }
            }
        }
    }

    #[test]
    fn surface_commands_match_across_backends_and_stay_resident() {
        let mut files = base_api_entries();
        files.push(SourceEntry {
            path: "surfaces.fx".into(),
            is_mod: false,
            text: r#"
module surfaces : view
use std.game.*
use wgpu.gfx.*
fn corner(x: i32, z: i32, tail: i32) -> [i32] {
    var words: [i32] = [x, z + 65536 * 70, 128 + 256 * 255 + 65536 * 128, 255]
    if tail > 0 {
        words.push(1 + 256 * 2)
        words.push(100 + 256 * 155)
    }
    if tail > 1 { words.push(65535 + 65536 * 32767) }
    move words
}
fn triangle(tail: i32) -> [i32] {
    var words: [i32] = []
    for word in corner(0, 0, tail) { words.push(word) }
    for word in corner(256, 0, tail) { words.push(word) }
    for word in corner(0, 256, tail) { words.push(word) }
    move words
}
system draw in render {
    if not mesh_cached(1, 1) {
        upload_surface(1, 1, 0.0, 1.0, 0.0, 2.0, triangle(0), [0, 1, 2])
        upload_skinned_uv(2, 1, 0.0, 0.0, 0.0, 1.0, triangle(2), [0, 2, 1], 9)
        upload_scatter(3, 1, 1, [-256, 0, 512, 64 + 256 * 64])
        load_mesh(4, "a.fxm")
        set_look("plain", "fn look_sky() {}")
    }
    if not mesh_cached(2, 1) or not mesh_cached(3, 1) or not mesh_cached(4, 0) { print("miss") }
    look_param(3, 1.0, 2.0)
    look_param(16, 1.0, 2.0)
    mirror(-0.5)
    camera_roll(0.25)
    layer(2)
    draw_mesh(3)
    outline(1.5, Color.rgb(1.0, 0.5, 0.25))
    draw_surface(1, 1.0, 2.0, 3.0, 0.5, 0.0, 0.0, 2.0, Color.rgba(1.0, 1.0, 1.0, 0.5), 0.75)
    layer(1)
    var pose: [f32] = []
    for i in 0..36 { pose.push(f32(i)) }
    draw_skinned(2, 0.0, 0.0, 0.0, 0.25, 1.0, pose, Color.rgb(1.0, 1.0, 1.0))
    draw_skinned(2, 0.0, 0.0, 0.0, 0.25, 1.0, [1.0], Color.rgb(1.0, 1.0, 1.0))
    draw_strip([0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0], 64)
    draw_sparks([0.0, 1.0, 2.0, 0.5, 1.0, 0.5, 0.25, 3.5])
    draw_round_2d(0.0, 0.0, 10.0, 6.0, 20.0, Color.rgb(1.0, 1.0, 1.0))
    draw_label_2d(1.0, 2.0, "月 1", 12.0, Color.rgb(1.0, 1.0, 1.0), font: 1, align: 2)
    draw_label_3d(1.0, 2.0, 3.0, "7", 12.0, Color.rgb(1.0, 1.0, 1.0))
}
"#
            .into(),
        });
        let shown = |f: &FrameCommands| {
            format!(
                "{:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?}",
                f.surfaces, f.scatters, f.surface_draws, f.poses, f.mesh_states, f.outlines, f.strips, f.sparks,
                (f.roll, f.mirror), f.look, f.look_params, f.draw_2d
            )
        };
        let mut first: Option<String> = None;
        for engine in [EngineBackend::Interp, EngineBackend::Vm, EngineBackend::Native] {
            let mut host = SessionHost::start_with_backend(files.clone(), None, engine, None).unwrap();
            for i in 0..2 {
                let StepOutcome::Advanced { new_output, view_errors, .. } = host.step_host_inputs(&[]) else {
                    panic!("{engine} 没有推进")
                };
                assert!(view_errors.is_empty(), "{view_errors:?}");
                assert_eq!(new_output.len(), 1 - i, "{engine} 第二帧应全部命中缓存：{new_output:?}");
                let frame = host.collect_frame();
                assert_eq!((frame.surfaces.len(), frame.scatters.len(), frame.mesh_files.len()), (2 - 2 * i, 1 - i, 1 - i));
                assert_eq!((frame.surface_draws.len(), frame.poses.len()), (2, 36));
                assert_eq!(frame.look_params, [(3, [1., 2., 0., 0.])]);
                if i == 0 {
                    assert_eq!(first.get_or_insert_with(|| shown(&frame)), &shown(&frame), "{engine}");
                }
            }
            host.restart().unwrap();
            assert!(matches!(host.step_host_inputs(&[]), StepOutcome::Advanced { .. }));
            assert_eq!(host.collect_frame().surfaces.len(), 2, "{engine} 重开后应重新上传");
        }
    }

    #[test]
    fn landscape_emits_only_new_rings_and_revised_tiles() {
        let mut files = base_api_entries();
        for (path, text) in [
            ("world.fx", include_str!("../examples/voxel/world.fx")),
            ("view.fx", include_str!("../examples/voxel/view.fx")),
        ] {
            files.push(SourceEntry {
                path: path.into(),
                text: text.into(),
                is_mod: false,
            });
        }
        let mut host = SessionHost::start_with_backend(
            files,
            Some("voxel.world.setup".into()),
            EngineBackend::Vm,
            None,
        )
        .unwrap();
        let mut draw = |inputs: &[HostInput]| {
            assert!(matches!(
                host.step_host_inputs(inputs),
                StepOutcome::Advanced { .. }
            ));
            host.collect_frame()
        };
        let first = draw(&[]);
        assert_eq!(first.chunks.len(), 25);
        assert_eq!(first.mesh_uploads.len(), 1);
        let idle = draw(&[]);
        assert!(idle.chunks.is_empty() && idle.mesh_uploads.is_empty());
        assert_eq!(idle.draw_meshes, first.draw_meshes);
        let edit = draw(&[HostInput::Key("KeyR".into(), true)]);
        assert_eq!(edit.chunks.len(), 1);
        assert_eq!((edit.chunks[0].id, edit.chunks[0].rev), (312, 1));
        let ring = draw(&[HostInput::Tick(0.15)]);
        assert_eq!(ring.chunks.len(), 49 - 25);
        assert!(
            ring.chunks
                .iter()
                .all(|tile| !first.draw_meshes.contains(&tile.id))
        );
    }

    #[test]
    fn orthographic_camera_matches_across_interp_vm_and_native() {
        let mut sources = base_api_entries();
        sources.push(SourceEntry {
            path: "game/camera.fx".into(),
            is_mod: false,
            text: r#"
module demo.scene : view
use std.game.*
use wgpu.gfx.*

system scene in render {
    camera(0.0, 0.0, 0.0, 0.0, 0.0)
    camera_orthographic(4.0, 5.0, 6.0, 0.75, -0.5, 8.0)
}
"#.into(),
        });
        let cache = unique_aot_cache("ortho");
        for backend in [EngineBackend::Interp, EngineBackend::Vm, EngineBackend::Native] {
            let mut host = SessionHost::start_with_backend(
                sources.clone(), None, backend, Some(cache.clone()),
            ).expect("start camera test");
            assert!(matches!(host.step_host_inputs(&[]), StepOutcome::Advanced { .. }));
            let cam = host.collect_frame().camera;
            assert_eq!(cam.eye, [4.0, 5.0, 6.0]);
            assert_eq!((cam.yaw, cam.pitch), (0.75, -0.5));
            assert_eq!(cam.projection, Projection::Orthographic { height: 8.0 });
        }
        let _ = std::fs::remove_dir_all(cache);
    }

    #[test]
    fn voxel_example_frame_commands_match_across_interp_vm_and_native() {
        let mut base_sources = base_api_entries();
        base_sources.push(SourceEntry {
            path: "examples/voxel/world.fx".into(),
            text: include_str!("../examples/voxel/world.fx").into(),
            is_mod: false,
        });
        base_sources.push(SourceEntry {
            path: "examples/voxel/view.fx".into(),
            text: include_str!("../examples/voxel/view.fx").into(),
            is_mod: false,
        });

        let mut modded_sources = base_sources.clone();
        modded_sources.push(SourceEntry {
            path: "examples/voxel/mods/sunset_retro.fx".into(),
            text: include_str!("../examples/voxel/mods/sunset_retro.fx").into(),
            is_mod: true,
        });

        let cache_dir = unique_aot_cache("voxel");

        for (label, sources) in [("base", base_sources), ("modded", modded_sources)] {
            let mut h_interp = SessionHost::start_with_backend(
                sources.clone(),
                Some("voxel.world.setup".into()),
                EngineBackend::Interp,
                None,
            )
            .expect("start interp");
            let mut h_vm = SessionHost::start_with_backend(
                sources.clone(),
                Some("voxel.world.setup".into()),
                EngineBackend::Vm,
                None,
            )
            .expect("start vm");
            let mut h_native = SessionHost::start_with_backend(
                sources,
                Some("voxel.world.setup".into()),
                EngineBackend::Native,
                Some(cache_dir.clone()),
            )
            .expect("start native");

            let script = [
                vec![
                    HostInput::Resize(960, 600),
                    HostInput::Key("KeyW".into(), true),
                    HostInput::Tick(0.05),
                ],
                vec![
                    HostInput::PointerDelta(0.15, -0.05),
                    HostInput::Wheel(1),
                    HostInput::Tick(0.05),
                ],
                vec![
                    HostInput::Key("KeyW".into(), false),
                    HostInput::Key("Space".into(), true),
                    HostInput::Tick(0.05),
                ],
            ];

            for (idx, inputs) in script.iter().enumerate() {
                assert!(matches!(h_interp.step_host_inputs(inputs), StepOutcome::Advanced { .. }));
                assert!(matches!(h_vm.step_host_inputs(inputs), StepOutcome::Advanced { .. }));
                assert!(matches!(h_native.step_host_inputs(inputs), StepOutcome::Advanced { .. }));

                let f_interp = h_interp.collect_frame();
                let f_vm = h_vm.collect_frame();
                let f_native = h_native.collect_frame();

                assert!(!f_interp.boxes.is_empty(), "{label} 应生成 3D 盒体");
                assert_frame_commands_eq(&f_interp, &f_vm, &format!("{label}.f{idx}.interp_vs_vm"));
                assert_frame_commands_eq(
                    &f_interp,
                    &f_native,
                    &format!("{label}.f{idx}.interp_vs_native"),
                );
            }
        }

        let _ = std::fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn encode_tier2_input_all_variants_and_json_parser() {
        let sim = r#"
module demo.t2_input : sim; use std.game.*
use wgpu.input.*

struct StateState {
    px: fix
    py: fix
    text: Text
    touch_id: i32
    touch_phase: i32
    tx: fix
    ty: fix
    wheel: i32
    keys: i32
    buttons: i32
    dx: fix
    dy: fix
    dt: fix
    vw: i32
    vh: i32
    service: Text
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
                if btn == 2 and down { state.buttons += 1 }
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
    print("k=" + format(state.keys) + ",b=" + format(state.buttons) + ",w=" + format(state.wheel))
    print("vp=" + format(state.vw) + "x" + format(state.vh))
    print("pos=" + format(state.px, 2) + "," + format(state.py, 2))
    print("delta=" + format(state.dx, 2) + "," + format(state.dy, 2))
    print("touch=" + format(state.touch_id) + ":" + format(state.touch_phase) + ":" + format(state.tx, 2) + "," + format(state.ty, 3))
    print("dt=" + format(state.dt, 2))
    print("text=" + state.text)
    print("service=" + state.service)
}
"#;
        let mut sources = base_api_entries();
        sources.push(SourceEntry {
            path: "game/t2_input.fx".into(),
            text: sim.into(),
            is_mod: false,
        });

        let tier2_check = Tier2Session::build(
            &sources,
            &[],
            None,
            EngineBackend::Vm,
            None,
            Arc::new(Mutex::new(RenderCacheState::default())),
            None,
        )
        .expect("build vm session");
        assert!(encode_tier2_input(tier2_check.meta(), &HostInput::PointerPos(f64::NAN, 1.0)).is_err());
        assert!(encode_tier2_input(tier2_check.meta(), &HostInput::Touch(1, 0, f64::INFINITY, 2.0)).is_err());
        assert!(encode_tier2_input(tier2_check.meta(), &HostInput::Tick(f64::NEG_INFINITY)).is_err());

        // 验证 CLI JSON 解析覆盖 10 种变体
        assert_eq!(parse_host_input_json(r#"{"Service":["slot","信箱",7]}"#).unwrap(), HostInput::Service("slot".into(), "信箱".into(), 7));
        assert_eq!(parse_host_input_json(r#"{"Key":["KeyA",true]}"#).unwrap(), HostInput::Key("KeyA".into(), true));
        assert_eq!(parse_host_input_json(r#"{"PointerDelta":[-0.25,0.5]}"#).unwrap(), HostInput::PointerDelta(-0.25, 0.5));
        assert_eq!(parse_host_input_json(r#"{"PointerPos":[123.5,456.25]}"#).unwrap(), HostInput::PointerPos(123.5, 456.25));
        assert_eq!(parse_host_input_json(r#"{"MouseButton":[2,true]}"#).unwrap(), HostInput::MouseButton(2, true));
        assert_eq!(parse_host_input_json(r#"{"Wheel":[-1]}"#).unwrap(), HostInput::Wheel(-1));
        assert_eq!(parse_host_input_json(r#"{"Text":["/save"]}"#).unwrap(), HostInput::Text("/save".into()));
        assert_eq!(parse_host_input_json(r#"{"Touch":[7,2,320.75,180.125]}"#).unwrap(), HostInput::Touch(7, 2, 320.75, 180.125));
        assert_eq!(parse_host_input_json(r#"{"Tick":[0.05]}"#).unwrap(), HostInput::Tick(0.05));
        assert_eq!(parse_host_input_json(r#"{"Resize":[1280,720]}"#).unwrap(), HostInput::Resize(1280, 720));

        let tricky_text = "你好\"\\世界";
        let inputs = vec![
            HostInput::Key("KeyA".into(), true),
            HostInput::PointerDelta(-0.25, 0.5),
            HostInput::PointerPos(123.5, 456.25),
            HostInput::MouseButton(2, true),
            HostInput::Wheel(-1),
            HostInput::Text(tricky_text.into()),
            HostInput::Touch(7, 2, 320.75, 180.125),
            HostInput::Tick(0.05),
            HostInput::Resize(1280, 720),
            HostInput::Service("slot".into(), "信箱".into(), 7),
        ];

        let cache_dir = unique_aot_cache("inputs");
        let expected_lines = vec![
            "k=1,b=1,w=-1".to_string(),
            "vp=1280x720".to_string(),
            "pos=123.50,456.25".to_string(),
            "delta=-0.25,0.50".to_string(),
            "touch=7:2:320.75,180.125".to_string(),
            "dt=0.05".to_string(),
            format!("text={tricky_text}"),
            "service=slot/信箱/7".to_string(),
        ];
        for backend in [EngineBackend::Interp, EngineBackend::Vm, EngineBackend::Native] {
            let mut host = SessionHost::start_with_backend(
                sources.clone(),
                None,
                backend,
                Some(cache_dir.clone()),
            )
            .unwrap_or_else(|e| panic!("start {backend} failed: {e}"));
            let StepOutcome::Advanced { new_output, .. } = host.step_host_inputs(&inputs) else {
                panic!("{backend} step failed");
            };
            assert_eq!(new_output, expected_lines, "{backend} 输出与期望不一致");
        }
        let _ = std::fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn unicode_resource_and_component_queries_share_one_frame() {
        let mut sources = base_api_entries();
        sources.push(SourceEntry {
            path: "test/query_text.fx".into(),
            is_mod: false,
            text: r#"
module check.letters : sim
use std.game.*
struct Label { text: Text }
impl Component for Label {}
struct Log { entries:[Text] }
var log:Log=default
phase update
fn setup() { spawn(Label { text: "海🌊猫" }) }
fn count() -> i32 {
    var n=0
    for (_, other) in query1::<Label>() { n+=text_len(other.text) }
    n
}
system scan in update {
    for (_, l) in query1::<Label>() {
        let word = l.text
        log.entries.push(text_take(word,2)+"/"+text_drop(word,2)+"/"+format(count()))
        print(log.entries[0])
        print(text_take(word,-3)+"["+text_drop(word,-3)+"]"+text_drop(word,100))
        print(format(text_contains(word,"🌊猫"))+"/"+format(text_contains(word,""))+"/"+format(text_contains(word,"海猫")))
    }
}
"#.into()
        });
        let dir = unique_aot_cache("unicode-query");
        for backend in [EngineBackend::Interp, EngineBackend::Vm, EngineBackend::Native] {
            let mut host = SessionHost::start_with_backend(sources.clone(), Some("check.letters.setup".into()), backend, Some(dir.clone())).unwrap();
            let StepOutcome::Advanced { new_output, .. } = host.step_host_inputs(&[]) else {
                panic!("{backend} step failed")
            };
            assert_eq!(new_output, ["海🌊/猫/3", "[海🌊猫]", "true/true/false"], "{backend}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tier2_mod_fault_retry_and_disable_restart() {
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
        let mut sources = base_api_entries();
        sources.push(SourceEntry {
            path: "game/base.fx".into(),
            text: base_sim.into(),
            is_mod: false,
        });
        sources.push(SourceEntry {
            path: "mods/bad_mod.fx".into(),
            text: bad_mod.into(),
            is_mod: true,
        });

        let cache_dir = unique_aot_cache("fault");
        for backend in [EngineBackend::Vm, EngineBackend::Native] {
            let mut host = SessionHost::start_with_backend(
                sources.clone(),
                None,
                backend,
                Some(cache_dir.clone()),
            )
            .unwrap_or_else(|e| panic!("start {backend} failed: {e}"));

            // 二档已支持磁盘存档；未配置 save_dir 时应返回清晰中文提示且不崩溃
            assert!(host.supports_disk_save());
            assert!(host.save_slot("quicksave").unwrap_err().contains("未配置磁盘存档目录"));
            assert!(host.load_save("quicksave").is_err());

            // 第 0 帧：正常推进
            assert!(matches!(host.step_host_inputs(&[]), StepOutcome::Advanced { .. }));
            assert_eq!(host.frame(), 1);
            assert!(!host.is_faulted());

            // 第 1 帧：bad_mod 触发除零，停在第 1 帧帧首
            let banner = match host.step_host_inputs(&[]) {
                StepOutcome::Faulted(b) => b,
                other => panic!("{backend}: expected Faulted, got {other:?}"),
            };
            assert_eq!(banner.frame, 1);
            assert_eq!(banner.kind, "DivideZero");
            assert!(banner.is_mod);
            assert_eq!(banner.module, "demo.bad_mod");
            assert_eq!(banner.disableable_mod_path.as_deref(), Some("mods/bad_mod.fx"));
            assert_eq!(host.frame(), 1);
            assert!(host.is_faulted());

            // 原样重试应仍停在同一处
            let retried = match host.retry() {
                RetryOutcome::StillFaulted(b) => b,
                other => panic!("{backend}: expected StillFaulted, got {other:?}"),
            };
            assert_eq!(retried.retry_count, 1);

            // 停用故障模组并重开，顺利推进 3 帧
            let disabled = host
                .disable_faulting_mod_and_restart()
                .expect("disable mod and restart");
            assert_eq!(disabled, "mods/bad_mod.fx");
            assert!(!host.is_faulted());
            assert_eq!(host.frame(), 0);
            for expected_frame in 1..=3 {
                assert!(matches!(host.step_host_inputs(&[]), StepOutcome::Advanced { .. }));
                assert_eq!(host.frame(), expected_frame);
            }
        }
        let _ = std::fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn static_mesh_and_texture_cache_work_across_interp_vm_and_native() {
        let sim = r#"
module demo.mesh_cache_sim : sim; use std.game.*
use wgpu.input.*

struct StateState { mesh_rev: i32, ticks: i32 }; var state: StateState = default

phase input

fn setup() {
    state.mesh_rev = 1
}

system handle in input {
    for ev in inputs::<InputEvent>() {
        match ev {
            InputEvent.Key(k, down) => {
                if k == "KeyR" and down {
                    state.mesh_rev += 1
                }
            }
            InputEvent.Tick(_dt) => {
                state.ticks += 1
            }
            _ => {}
        }
    }
}
"#;
        let view = r#"
module demo.mesh_cache_view : view; use std.game.*
use demo.mesh_cache_sim.*
use wgpu.gfx.*

system draw_scene in render {
    clear(Color.rgb(0.2, 0.3, 0.4))
    if not texture_cached(1) {
        load_texture(1, "grass.png")
    }
    let rev = state.mesh_rev
    if not mesh_cached(0, rev) {
        begin_mesh(0, rev)
        draw_box(0.0, 0.0, 0.0, 1.0, 1.0, 1.0, Color.rgb(0.4, 0.8, 0.4), 1, 1, 1)
        draw_box_rotated(
            2.0, 0.5, -1.0,
            1.0, 2.0, 1.0,
            0.0, 0.5, 0.0,
            Color.rgba(0.2, 0.5, 0.95, 0.6),
            face_mask: 5,
        )
        end_mesh()
    }
    draw_mesh(0)
    draw_box(f32(state.ticks), 2.0, 0.0, 0.5, 0.5, 0.5, Color.rgb(1.0, 0.9, 0.2))
}
"#;
        let mut sources = base_api_entries();
        sources.push(SourceEntry {
            path: "game/mesh_cache_sim.fx".into(),
            text: sim.into(),
            is_mod: false,
        });
        sources.push(SourceEntry {
            path: "game/mesh_cache_view.fx".into(),
            text: view.into(),
            is_mod: false,
        });

        let cache_dir = unique_aot_cache("mesh_cache");
        let mut frames_by_backend: Vec<(EngineBackend, Vec<FrameCommands>)> = Vec::new();

        for backend in [EngineBackend::Interp, EngineBackend::Vm, EngineBackend::Native] {
            let mut host = SessionHost::start_with_backend(
                sources.clone(),
                Some("demo.mesh_cache_sim.setup".into()),
                backend,
                Some(cache_dir.clone()),
            )
            .unwrap_or_else(|e| panic!("start {backend} failed: {e}"));

            // 独立第二会话，验证绝不跨会话污染缓存
            let mut isolated = SessionHost::start_with_backend(
                sources.clone(),
                Some("demo.mesh_cache_sim.setup".into()),
                backend,
                Some(cache_dir.clone()),
            )
            .unwrap_or_else(|e| panic!("start isolated {backend} failed: {e}"));

            let mut recorded = Vec::new();

            // 第 0 帧：首次未命中 -> 上传贴图 1 + 烘焙 mesh(0, rev=1) + draw_mesh(0) + 1 个动态盒
            assert!(matches!(host.step_host_inputs(&[HostInput::Tick(0.05)]), StepOutcome::Advanced { .. }));
            let f0 = host.collect_frame();
            assert_eq!(f0.textures.len(), 1, "{backend} f0 应提交贴图");
            assert_eq!(f0.mesh_uploads.len(), 1, "{backend} f0 应烘焙静态网格");
            assert_eq!((f0.mesh_uploads[0].id, f0.mesh_uploads[0].rev), (0, 1));
            assert_eq!(f0.mesh_uploads[0].boxes.len(), 2);
            assert_eq!(f0.draw_meshes, vec![0]);
            assert_eq!(f0.boxes.len(), 1);
            recorded.push(f0);

            // 独立会话首帧不应受 host 缓存影响
            assert!(matches!(isolated.step_host_inputs(&[HostInput::Tick(0.05)]), StepOutcome::Advanced { .. }));
            let iso_f0 = isolated.collect_frame();
            assert_eq!(iso_f0.textures.len(), 1, "{backend} isolated 会话不应跨会话命中贴图缓存");
            assert_eq!(iso_f0.mesh_uploads.len(), 1, "{backend} isolated 会话不应跨会话命中网格缓存");

            // 第 1 帧：rev 不变 -> 命中贴图与网格缓存，不再产出 textures / mesh_uploads，仅 draw_mesh(0)
            assert!(matches!(host.step_host_inputs(&[HostInput::Tick(0.05)]), StepOutcome::Advanced { .. }));
            let f1 = host.collect_frame();
            assert!(f1.textures.is_empty(), "{backend} f1 贴图应命中缓存");
            assert!(f1.mesh_uploads.is_empty(), "{backend} f1 静态网格应命中缓存");
            assert_eq!(f1.draw_meshes, vec![0]);
            assert_eq!(f1.boxes.len(), 1);
            recorded.push(f1);

            // 第 2 帧：按 KeyR 使 rev 变为 2 -> 贴图仍命中缓存，网格版本失效重建 rev=2
            assert!(matches!(
                host.step_host_inputs(&[HostInput::Key("KeyR".into(), true), HostInput::Tick(0.05)]),
                StepOutcome::Advanced { .. }
            ));
            let f2 = host.collect_frame();
            assert!(f2.textures.is_empty(), "{backend} f2 贴图仍应命中缓存");
            assert_eq!(f2.mesh_uploads.len(), 1, "{backend} f2 rev 递增后应重建静态网格");
            assert_eq!((f2.mesh_uploads[0].id, f2.mesh_uploads[0].rev), (0, 2));
            assert_eq!(f2.draw_meshes, vec![0]);
            recorded.push(f2);

            // 第 3 帧：rev=2 再次命中缓存
            assert!(matches!(host.step_host_inputs(&[HostInput::Tick(0.05)]), StepOutcome::Advanced { .. }));
            let f3 = host.collect_frame();
            assert!(f3.textures.is_empty(), "{backend} f3 贴图应命中缓存");
            assert!(f3.mesh_uploads.is_empty(), "{backend} f3 rev=2 静态网格应命中缓存");
            assert_eq!(f3.draw_meshes, vec![0]);
            recorded.push(f3);

            // restart() 后缓存必须清空，下一帧恢复重新加载贴图与烘焙 rev=1
            host.restart().expect("restart host");
            assert!(matches!(host.step_host_inputs(&[HostInput::Tick(0.05)]), StepOutcome::Advanced { .. }));
            let f4 = host.collect_frame();
            assert_eq!(f4.textures.len(), 1, "{backend} restart 后贴图缓存应清空");
            assert_eq!(f4.mesh_uploads.len(), 1, "{backend} restart 后网格缓存应清空");
            assert_eq!((f4.mesh_uploads[0].id, f4.mesh_uploads[0].rev), (0, 1));
            assert_eq!(f4.draw_meshes, vec![0]);
            recorded.push(f4);

            frames_by_backend.push((backend, recorded));
        }

        // 三档后端每一帧生成的 FrameCommands 必须完全一致
        let (_, ref interp_frames) = frames_by_backend[0];
        for (backend, frames) in &frames_by_backend[1..] {
            assert_eq!(interp_frames.len(), frames.len());
            for (idx, (a, b)) in interp_frames.iter().zip(frames).enumerate() {
                assert_frame_commands_eq(a, b, &format!("mesh_cache.f{idx}.interp_vs_{backend}"));
            }
        }

        let _ = std::fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn interp_and_native_disk_save_interoperability() {
        let sim = r#"
module demo.save_interop : sim; use std.game.*
use std.shell
use std.shell.{SaveSlot, snapshot}
use wgpu.input.*

enum Mood { Calm, Alert, Excited }
struct Hero { hp: i32, name: Text, mood: Mood }; impl Component for Hero {}
struct StateState { score: i32, rev: i32 }; var state: StateState = default

phase update

fn setup() {
    let _hero = spawn(Hero { hp: 100, name: "Mio", mood: Mood.Calm })
    state.score = 10
    state.rev = 1
}

system advance in update {
    state.score += 5
    var do_save = false
    for ev in inputs::<InputEvent>() {
        match ev {
            InputEvent.Key(k, down) => {
                if k == "F6" and down {
                    do_save = true
                }
            }
            _ => {}
        }
    }
    var last_hp = 0
    for (_, h) in query1::<&Hero>() {
        h.hp -= 2
        if h.hp <= 94 {
            h.mood = Mood.Excited
        } else if h.hp <= 96 {
            h.mood = Mood.Alert
        }
        last_hp = h.hp
    }
    print("s=" + format(state.score) + ",hp=" + format(last_hp))
    if do_save {
        let slot = SaveSlot.custom("via_shell")
        with ticket = shell.save_ticket(slot) {
            shell.write_save(move ticket, slot, snapshot())
        }
    }
}
"#;
        let view = r#"
module demo.save_interop_view : view; use std.game.*
use demo.save_interop.*
use wgpu.gfx.*

system render_it in render {
    clear(Color.rgb(0.1, 0.2, 0.3))
    let rev = state.rev
    if not mesh_cached(0, rev) {
        begin_mesh(0, rev)
        draw_box(0.0, 0.0, 0.0, 1.0, 1.0, 1.0, Color.rgb(0.3, 0.7, 0.4))
        end_mesh()
    }
    draw_mesh(0)
    for (_, h) in query1::<Hero>() {
        draw_box(
            f32(state.score),
            f32(h.hp),
            0.0,
            1.0,
            1.0,
            1.0,
            Color.rgb(0.9, 0.5, 0.2),
        )
    }
}
"#;
        let mut sources = base_api_entries();
        sources.push(SourceEntry {
            path: "game/save_interop.fx".into(),
            text: sim.into(),
            is_mod: false,
        });
        sources.push(SourceEntry {
            path: "game/save_interop_view.fx".into(),
            text: view.into(),
            is_mod: false,
        });

        let cache_dir = unique_aot_cache("save_interop_aot");
        let save_dir = unique_aot_cache("save_interop_saves");

        // 1. 一档 Interp 推进 2 帧并保存槽位 from_interp
        let mut h_interp = SessionHost::start_with_backend(
            sources.clone(),
            Some("demo.save_interop.setup".into()),
            EngineBackend::Interp,
            None,
        )
        .expect("start interp");
        assert!(h_interp.supports_disk_save());
        h_interp.set_save_dir(Some(save_dir.clone()));

        assert!(matches!(
            h_interp.step_host_inputs(&[HostInput::Tick(0.05)]),
            StepOutcome::Advanced { .. }
        ));
        assert!(matches!(
            h_interp.step_host_inputs(&[HostInput::Tick(0.05)]),
            StepOutcome::Advanced { .. }
        ));
        let interp_frame_before_save = h_interp.collect_frame();
        assert_eq!(h_interp.frame(), 2);
        let interp_save_path = h_interp.save_slot("from_interp").expect("interp save_slot");
        assert!(interp_save_path.is_file());

        // 2. Native 与 Vm 分别读取 Interp 写出的存档，校验帧号、立即可见的 FrameCommands 与后续步进输出完全一致
        let StepOutcome::Advanced {
            new_output: expected_next_output,
            ..
        } = h_interp.step_host_inputs(&[HostInput::Tick(0.05)])
        else {
            panic!("interp next step failed");
        };
        let expected_next_frame = h_interp.collect_frame();

        for backend in [EngineBackend::Native, EngineBackend::Vm] {
            let mut h_t2 = SessionHost::start_with_backend(
                sources.clone(),
                Some("demo.save_interop.setup".into()),
                backend,
                Some(cache_dir.clone()),
            )
            .expect("start tier2");
            assert!(h_t2.supports_disk_save());
            h_t2.set_save_dir(Some(save_dir.clone()));
            // 先推进 1 帧让渲染缓存热起来，再读档验证读档后缓存清空并立刻刷新 present
            assert!(matches!(
                h_t2.step_host_inputs(&[HostInput::Tick(0.05)]),
                StepOutcome::Advanced { .. }
            ));
            let _ = h_t2.collect_frame();

            let report = h_t2.load_save("from_interp").expect("tier2 load from_interp");
            assert_eq!(report.frame, 2);
            assert!(report.warnings.is_empty(), "{backend} warnings={:?}", report.warnings);
            assert_eq!(h_t2.frame(), 2);

            let restored_frame = h_t2.collect_frame();
            assert_eq!(
                restored_frame.mesh_uploads.len(),
                1,
                "{backend} 读档后应清空网格缓存并立刻重录静态网格"
            );
            assert_eq!(
                restored_frame.boxes.len(),
                interp_frame_before_save.boxes.len(),
                "{backend} 读档后应立即可见实体 3D 盒体"
            );
            assert_arr3_close(
                restored_frame.boxes[0].pos,
                interp_frame_before_save.boxes[0].pos,
                &format!("{backend}.restored.box0.pos"),
            );

            // 继续推进 1 帧，输出和画面与一档完全一致
            let StepOutcome::Advanced { new_output, .. } =
                h_t2.step_host_inputs(&[HostInput::Tick(0.05)])
            else {
                panic!("{backend} step after load failed");
            };
            assert_eq!(new_output, expected_next_output, "{backend} 读档后继续推进输出应与一档一致");
            let next_frame = h_t2.collect_frame();
            assert_frame_commands_eq(
                &expected_next_frame,
                &next_frame,
                &format!("{backend}.after_load_next_frame"),
            );
        }

        // 3. Native 推进（含 write_save 落盘与 save_slot 落盘）-> 一档 Interp 读取并继续推进验证完全一致
        let mut h_native = SessionHost::start_with_backend(
            sources.clone(),
            Some("demo.save_interop.setup".into()),
            EngineBackend::Native,
            Some(cache_dir.clone()),
        )
        .expect("start native writer");
        h_native.set_save_dir(Some(save_dir.clone()));

        assert!(matches!(
            h_native.step_host_inputs(&[HostInput::Tick(0.05)]),
            StepOutcome::Advanced { .. }
        ));
        match h_native.step_host_inputs(&[HostInput::Key("F6".into(), true), HostInput::Tick(0.05)])
        {
            StepOutcome::Advanced { new_log, .. } => {
                assert_eq!(new_log.len(), 1);
                assert!(
                    new_log[0].contains("已存档到「via_shell」"),
                    "native write_save log={new_log:?}"
                );
            }
            other => panic!("native write_save step failed: {other:?}"),
        }
        assert!(save_dir.join("via_shell.fauxsave.json").is_file());
        let native_save_path = h_native.save_slot("from_native").expect("native save_slot");
        assert!(native_save_path.is_file());
        assert_eq!(h_native.frame(), 2);

        let StepOutcome::Advanced {
            new_output: native_next_out,
            ..
        } = h_native.step_host_inputs(&[HostInput::Tick(0.05)])
        else {
            panic!("native next step failed");
        };
        let native_next_frame = h_native.collect_frame();

        let mut h_interp_load = SessionHost::start_with_backend(
            sources,
            Some("demo.save_interop.setup".into()),
            EngineBackend::Interp,
            None,
        )
        .expect("start interp reader");
        h_interp_load.set_save_dir(Some(save_dir.clone()));
        let report_from_native = h_interp_load
            .load_save("from_native")
            .expect("interp load from_native");
        assert_eq!(report_from_native.frame, 2);
        assert!(
            report_from_native.warnings.is_empty(),
            "warnings={:?}",
            report_from_native.warnings
        );
        let StepOutcome::Advanced {
            new_output: interp_after_native_out,
            ..
        } = h_interp_load.step_host_inputs(&[HostInput::Tick(0.05)])
        else {
            panic!("interp step after loading native save failed");
        };
        assert_eq!(interp_after_native_out, native_next_out);
        let interp_after_native_frame = h_interp_load.collect_frame();
        assert_eq!(interp_after_native_frame.boxes.len(), native_next_frame.boxes.len());
        assert_arr3_close(
            interp_after_native_frame.boxes[0].pos,
            native_next_frame.boxes[0].pos,
            "interp_after_native.box0.pos",
        );

        let _ = std::fs::remove_dir_all(&cache_dir);
        let _ = std::fs::remove_dir_all(&save_dir);
    }

    #[test]
    fn aot_bundle_export_and_zero_source_load_match_direct_native() {
        let mut base_sources = base_api_entries();
        base_sources.push(SourceEntry {
            path: "examples/voxel/world.fx".into(),
            text: include_str!("../examples/voxel/world.fx").into(),
            is_mod: false,
        });
        base_sources.push(SourceEntry {
            path: "examples/voxel/view.fx".into(),
            text: include_str!("../examples/voxel/view.fx").into(),
            is_mod: false,
        });

        let mut modded_sources = base_sources.clone();
        modded_sources.push(SourceEntry {
            path: "examples/voxel/mods/sunset_retro.fx".into(),
            text: include_str!("../examples/voxel/mods/sunset_retro.fx").into(),
            is_mod: true,
        });

        let cache_dir = unique_aot_cache("bundle_aot_cache");
        let bundle_root = unique_aot_cache("bundle_out");

        let script = [
            vec![
                HostInput::Resize(960, 600),
                HostInput::Key("KeyW".into(), true),
                HostInput::Tick(0.05),
            ],
            vec![
                HostInput::PointerDelta(0.15, -0.05),
                HostInput::Wheel(1),
                HostInput::Tick(0.05),
            ],
            vec![
                HostInput::Key("KeyW".into(), false),
                HostInput::Key("Space".into(), true),
                HostInput::Tick(0.05),
            ],
        ];

        for (label, sources) in [("base", base_sources), ("modded", modded_sources)] {
            let bundle_dir = bundle_root.join(label);
            let manifest_path = export_aot_bundle(
                &sources,
                Some("voxel.world.setup"),
                &cache_dir,
                &bundle_dir,
            )
            .unwrap_or_else(|e| panic!("export_aot_bundle {label} failed: {e}"));
            assert!(manifest_path.is_file(), "bundle.json should exist");
            assert!(
                bundle_dir
                    .join(format!("program.{}", std::env::consts::DLL_EXTENSION))
                    .is_file(),
                "compiled dylib should exist in bundle dir"
            );

            let mut h_direct = SessionHost::start_with_backend(
                sources,
                Some("voxel.world.setup".into()),
                EngineBackend::Native,
                Some(cache_dir.clone()),
            )
            .unwrap_or_else(|e| panic!("direct native {label} failed: {e}"));

            let mut h_bundle = SessionHost::start_from_bundle(bundle_dir, None, None)
                .unwrap_or_else(|e| panic!("start_from_bundle {label} failed: {e}"));
            assert_eq!(h_bundle.backend(), EngineBackend::Native);
            assert!(h_bundle.supports_disk_save());

            let mut first_frame_bundle = None;
            for (idx, inputs) in script.iter().enumerate() {
                assert!(matches!(
                    h_direct.step_host_inputs(inputs),
                    StepOutcome::Advanced { .. }
                ));
                assert!(matches!(
                    h_bundle.step_host_inputs(inputs),
                    StepOutcome::Advanced { .. }
                ));
                let f_direct = h_direct.collect_frame();
                let f_bundle = h_bundle.collect_frame();
                assert!(!f_bundle.boxes.is_empty(), "{label} bundle 应生成 3D 盒体");
                assert_frame_commands_eq(
                    &f_direct,
                    &f_bundle,
                    &format!("bundle_{label}.f{idx}.direct_vs_bundle"),
                );
                if idx == 0 {
                    first_frame_bundle = Some(f_bundle);
                }
            }

            // 验证 restart() 直接从同一 bundle_dir 重建会话并完全复现首帧
            h_bundle.restart().expect("restart bundle session");
            assert_eq!(h_bundle.frame(), 0);
            assert!(matches!(
                h_bundle.step_host_inputs(&script[0]),
                StepOutcome::Advanced { .. }
            ));
            let restarted_f0 = h_bundle.collect_frame();
            assert_frame_commands_eq(
                first_frame_bundle.as_ref().unwrap(),
                &restarted_f0,
                &format!("bundle_{label}.restarted_f0"),
            );
        }

        let _ = std::fs::remove_dir_all(&cache_dir);
        let _ = std::fs::remove_dir_all(&bundle_root);
    }
}
