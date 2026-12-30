//! 二档磁盘存档：与 `compiler/src/save.rs` 的 `.fauxsave.json` v1 逐字节互通的世界快照编解码、
//! 安全沙盒路径校验与跨平台原子写盘。
//!
//! 遵循 R-2（实体出生键稳定不复用）、R-5（完整状态提交）、R-6（原子读档与卸载扩展字段容错）
//! 与 R-9（外壳履行与失败不回滚）。

use crate::code::Code;
use crate::runtime::World;
use faux_exec::{
    abi::{Layout, Ty},
    ir::Config,
    number::Number,
};
use faux_runtime as rt;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

/// 当前磁盘存档格式版本号。
pub const SAVE_FORMAT_VERSION: u32 = 1;
/// 存档文件统一后缀。
pub const SAVE_FILE_EXTENSION: &str = ".fauxsave.json";

/// v1 只保存世界和已编码的定时动作。挂起栈另有显式的规范续体导出接口。
pub fn require_drained(tasks: usize) -> Result<(), String> {
    if tasks != 0 {
        return Err(format!("存档不含任务栈，请先排空 {tasks} 个排队或挂起的任务"));
    }
    Ok(())
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 存档辅助元数据：模组列表与纯无参枚举（`$tag` 枚举）的变体名顺序表。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveMeta {
    #[serde(default)]
    pub mods: Vec<String>,
    #[serde(default)]
    pub unit_enums: BTreeMap<String, Vec<String>>,
}

/// 版本化磁盘存档数据（与 `compiler/src/save.rs` 的 JSON 格式逐字一致）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveData {
    pub version: u32,
    pub frame: u64,
    pub mods: Vec<String>,
    pub born: u64,
    pub installs: u64,
    pub tags: u64,
    pub resources: Vec<SavedResource>,
    pub entities: Vec<SavedEntity>,
    pub timers: Vec<SavedTimer>,
    #[serde(default)]
    pub dropped_tasks: usize,
}

impl PartialOrd for SaveData {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SaveData {
    fn cmp(&self, other: &Self) -> Ordering {
        if self == other {
            return Ordering::Equal;
        }
        serde_json::to_string(self)
            .unwrap()
            .cmp(&serde_json::to_string(other).unwrap())
    }
}

/// 单个全局资源的持久化条目。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedResource {
    pub name: String,
    pub value: EncodedValue,
}

/// 单个实体的持久化条目（按稳定出生序号 `id` 升序排列）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedEntity {
    pub id: u64,
    pub components: Vec<SavedComponent>,
}

/// 实体上的单个组件条目（保留防 ABA 安装序号 `install`）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedComponent {
    pub name: String,
    pub install: u64,
    pub value: EncodedValue,
}

/// 定时动作的持久化条目。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTimer {
    pub due_frame: u64,
    pub func: String,
    pub args: Vec<EncodedValue>,
    pub metered: bool,
}

/// 读档时函数名仍可解析，签名却可能已经改变。先按本版检查全部参数和返回值，
/// 避免空集合绕过单项解码或让延时动作返回临时快照。
pub(crate) fn check_timer_handles(
    func: &crate::code::Function,
    local: &BTreeSet<String>,
) -> Result<(), String> {
    if !local.is_empty() && func.signature().has_local_handles(local) {
        return Err(format!("定时器函数 `{}` 不能传递快照或存档票据", func.name));
    }
    Ok(())
}

/// 读档成功后的报告与兼容告警。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoadReport {
    pub frame: u64,
    pub saved_mods: Vec<String>,
    pub dropped_tasks: usize,
    pub warnings: Vec<String>,
}

/// 所有可持久化 Faux 运行时值的无损编码表示（字段名和变体名与一档完全一致）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum EncodedValue {
    Unit,
    Bool(bool),
    Int(String),
    Fix(i64),
    Float {
        bits: u64,
        approx: Option<f64>,
    },
    Text(String),
    Entity(u64),
    Id {
        registry: String,
        entry: String,
    },
    Array {
        #[serde(rename = "gen")]
        r#gen: u64,
        items: Vec<(u64, EncodedValue)>,
    },
    Tuple(Vec<EncodedValue>),
    Optional(Option<Box<EncodedValue>>),
    Range {
        start: Box<EncodedValue>,
        end: Box<EncodedValue>,
        inclusive: bool,
    },
    Map {
        #[serde(rename = "gen")]
        r#gen: u64,
        entries: Vec<(EncodedValue, EncodedValue)>,
    },
    Set {
        #[serde(default, rename = "gen")]
        r#gen: u64,
        items: Vec<EncodedValue>,
    },
    Record {
        name: String,
        fields: Vec<(String, EncodedValue)>,
    },
    Variant {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<String>,
        enum_name: String,
        variant: String,
        args: Vec<EncodedValue>,
    },
    Function {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<String>,
        target: serde_json::Value,
        types: Vec<(String, serde_json::Value)>,
        captures: Vec<EncodedValue>,
    },
}

impl PartialEq for EncodedValue {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Unit, Self::Unit) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Int(a), Self::Int(b)) => a == b,
            (Self::Fix(a), Self::Fix(b)) => a == b,
            (Self::Float { bits: a, approx: aa }, Self::Float { bits: b, approx: bb }) => {
                a == b && aa.map(f64::to_bits) == bb.map(f64::to_bits)
            }
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::Entity(a), Self::Entity(b)) => a == b,
            (Self::Id { registry: ra, entry: ea }, Self::Id { registry: rb, entry: eb }) => {
                ra == rb && ea == eb
            }
            (Self::Array { r#gen: ga, items: ia }, Self::Array { r#gen: gb, items: ib }) => {
                ga == gb && ia == ib
            }
            (Self::Tuple(a), Self::Tuple(b)) => a == b,
            (Self::Optional(a), Self::Optional(b)) => a == b,
            (
                Self::Range { start: sa, end: ea, inclusive: ia },
                Self::Range { start: sb, end: eb, inclusive: ib },
            ) => sa == sb && ea == eb && ia == ib,
            (Self::Map { r#gen: ga, entries: ea }, Self::Map { r#gen: gb, entries: eb }) => {
                ga == gb && ea == eb
            }
            (Self::Set { r#gen: ga, items: ia }, Self::Set { r#gen: gb, items: ib }) => {
                ga == gb && ia == ib
            }
            (Self::Record { name: na, fields: fa }, Self::Record { name: nb, fields: fb }) => {
                na == nb && fa == fb
            }
            (
                Self::Variant { origin: oa, enum_name: ea, variant: va, args: aa },
                Self::Variant { origin: ob, enum_name: eb, variant: vb, args: ab },
            ) => oa == ob && ea == eb && va == vb && aa == ab,
            (
                Self::Function { origin: oa, target: ta, types: tya, captures: ca },
                Self::Function { origin: ob, target: tb, types: tyb, captures: cb },
            ) => oa == ob && ta == tb && tya == tyb && ca == cb,
            _ => false,
        }
    }
}

impl Eq for EncodedValue {}

/// 解码校验通过后的单个定时任务。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedTimer {
    pub due_frame: u64,
    pub target: usize,
    pub func: String,
    pub args: Vec<rt::Value>,
    pub arg_layouts: Vec<String>,
    pub metered: bool,
}

/// 完整校验并通过解码的世界恢复载荷（纯值，不持有世界借用，可安全原子提交）。
#[derive(Clone, Debug)]
pub struct DecodedRestore {
    pub frame: u64,
    pub born: u64,
    pub installs: u64,
    pub tags: u64,
    pub resources: Vec<(rt::Id, rt::Value)>,
    pub entities: Vec<(u64, Vec<(rt::Id, rt::Serial, rt::Value)>)>,
    pub timers: Vec<DecodedTimer>,
    pub valid_timers: Vec<SavedTimer>,
    pub report: LoadReport,
}

// ---- 限定名转换与双向匹配 ----

/// 泛型根的 `<类型>` 和专化入口的 `#实参` 可能包含其他限定名。
/// 分隔或还原模块名时须逐字保留这些后缀。
fn qualified(name: &str) -> Option<(&str, &str)> {
    let head = &name[..name.find(['<', '#', '{']).unwrap_or(name.len())];
    let (at, width) = match head.rfind("::") {
        Some(at) => (at, 2),
        None => (head.rfind('.')?, 1),
    };
    Some((&name[..at], &name[at + width..]))
}

/// 将二档限定名（`pkg.sub::Item`）转为一档点号格式（`pkg.sub.Item`）。
pub fn to_dot_name(name: &str) -> String {
    match qualified(name) {
        Some((pkg, item)) => format!("{pkg}.{item}"),
        _ => name.to_owned(),
    }
}

/// 将点号限定名（`pkg.sub.Item`）转为二档格式（`pkg.sub::Item`）。
pub fn to_colon_name(name: &str) -> String {
    match qualified(name) {
        Some((pkg, item)) => format!("{pkg}::{item}"),
        _ => name.to_owned(),
    }
}

fn short_name(name: &str) -> &str {
    qualified(name).map_or(name, |(_, item)| item)
}

fn names_compatible(expected: &str, actual: &str) -> bool {
    match (qualified(expected), qualified(actual)) {
        (Some(left), Some(right)) => left == right,
        (Some((_, item)), None) => item == actual,
        (None, Some((_, item))) => item == expected,
        (None, None) => expected == actual,
    }
}

fn resolve_named<'a, I>(
    saved_name: &str,
    candidates: I,
    kind_label: &str,
) -> Result<Option<&'a str>, String>
where
    I: IntoIterator<Item = &'a str> + Clone,
{
    // 1. 精确匹配
    for cand in candidates.clone() {
        if cand == saved_name {
            return Ok(Some(cand));
        }
    }
    // 2. 跨后端限定名互通。带限定符的名字不能退回同名的另一模块。
    if let Some(qualified_name) = qualified(saved_name) {
        return Ok(candidates.into_iter().find(|cand| qualified(cand) == Some(qualified_name)));
    }
    // 3. 旧存档中的短名仍需唯一，实参也是短名的一部分。
    let mut matches = candidates.into_iter().filter(|cand| short_name(cand) == saved_name);
    let first = matches.next();
    if matches.next().is_some() {
        return Err(format!("{kind_label}短名 `{saved_name}` 存在歧义"));
    }
    Ok(first)
}

fn find_unit_enum<'a>(meta: &'a SaveMeta, layout_name: &str) -> Option<&'a [String]> {
    if let Some(variants) = meta.unit_enums.get(layout_name) {
        return Some(variants.as_slice());
    }
    let dot = to_dot_name(layout_name);
    if let Some(variants) = meta.unit_enums.get(&dot) {
        return Some(variants.as_slice());
    }
    let colon = to_colon_name(layout_name);
    if let Some(variants) = meta.unit_enums.get(&colon) {
        return Some(variants.as_slice());
    }
    None
}

fn registry_name_from_layout(layout_name: &str) -> String {
    let inner = layout_name
        .strip_prefix("Id<")
        .and_then(|rest| rest.strip_suffix('>'))
        .unwrap_or(layout_name);
    to_dot_name(inner)
}

fn is_empty_record_layout(cfg: &Config, layout_name: &str) -> bool {
    matches!(cfg.layouts.get(layout_name), Some(Layout::Record(fields)) if fields.is_empty())
}

fn is_optional_layout(layout_name: &str, cases: &BTreeMap<String, String>) -> bool {
    layout_name.starts_with("optional<")
        && layout_name.ends_with('>')
        && cases.len() == 2
        && cases.contains_key("some")
        && cases.contains_key("none")
}

fn is_set_layout(layout_name: &str, item_ty: &str, cfg: &Config) -> bool {
    layout_name.starts_with("set<")
        && layout_name.ends_with('>')
        && (item_ty == "unit" || is_empty_record_layout(cfg, item_ty))
}

fn is_tuple_layout(layout_name: &str) -> bool {
    layout_name.starts_with("tuple<") && layout_name.ends_with('>')
}

fn v1_layout<'a>(cfg: &'a Config, layout: &'a str) -> &'a str {
    cfg.closure_targets.as_ref().and_then(|table| table.v1_layouts.get(layout))
        .map_or(layout, String::as_str)
}

fn int_bounds(bits: u8, signed: bool) -> (i128, i128) {
    if signed {
        let half = 1i128 << (bits - 1);
        (-half, half - 1)
    } else if bits == 64 {
        (0, u64::MAX as i128)
    } else {
        (0, (1i128 << bits) - 1)
    }
}

fn decode_int_string(text: &str, bits: u8, signed: bool, context: &str) -> Result<u64, String> {
    let parsed = text
        .parse::<i128>()
        .map_err(|_| format!("`{context}` 无法解析整数 `{text}`"))?;
    let (low, high) = int_bounds(bits, signed);
    if parsed < low || parsed > high {
        let prefix = if signed { 'i' } else { 'u' };
        return Err(format!("`{context}` 的整数值 {parsed} 超出 `{prefix}{bits}` 范围"));
    }
    if signed {
        Ok((parsed as i64) as u64)
    } else {
        Ok(parsed as u64)
    }
}

// ---- 运行时值编解码 ----

/// 将 `faux_runtime::Value` 按二档布局名无损编码为 `.fauxsave.json` v1 的 `EncodedValue`。
pub fn encode_rt_value(
    cfg: &Config,
    runtime_ids: &rt::RuntimeIds,
    layout_name: &str,
    value: &rt::Value,
    meta: &SaveMeta,
) -> Result<EncodedValue, String> {
    let layout = cfg
        .layouts
        .get(layout_name)
        .ok_or_else(|| format!("未知的布局类型 `{layout_name}`"))?;
    match layout {
        Layout::I32 => {
            let rt::Value::Word(bits) = value else {
                return Err(format!("布局 `{layout_name}` 期望 i32 字槽值"));
            };
            Ok(EncodedValue::Int((*bits as i32).to_string()))
        }
        Layout::I64 => {
            let rt::Value::Word(bits) = value else {
                return Err(format!("布局 `{layout_name}` 期望 i64 字槽值"));
            };
            Ok(EncodedValue::Int((*bits as i64).to_string()))
        }
        Layout::Entity => {
            let rt::Value::Word(id) = value else {
                return Err(format!("布局 `{layout_name}` 期望实体编号"));
            };
            Ok(EncodedValue::Entity(*id))
        }
        Layout::Bool => {
            let rt::Value::Word(bits) = value else {
                return Err(format!("布局 `{layout_name}` 期望布尔值"));
            };
            Ok(EncodedValue::Bool(*bits != 0))
        }
        Layout::Text => {
            let rt::Value::Text(text) = value else {
                return Err(format!("布局 `{layout_name}` 期望文本值"));
            };
            Ok(EncodedValue::Text(text.clone()))
        }
        Layout::SaveTicket => Err("无法持久化一次性存档票据 (SaveTicket)".into()),
        Layout::Snapshot => Err("无法在存档中嵌套持久化世界快照 (Snapshot)".into()),
        Layout::Number(number) => {
            let rt::Value::Word(bits) = value else {
                return Err(format!("布局 `{layout_name}` 期望数值字槽"));
            };
            match number {
                Number::Fix => Ok(EncodedValue::Fix(*bits as i64)),
                Number::F32 => {
                    let f = f32::from_bits(*bits as u32) as f64;
                    Ok(EncodedValue::Float {
                        bits: f.to_bits(),
                        approx: f.is_finite().then_some(f),
                    })
                }
                Number::F64 => {
                    let f = f64::from_bits(*bits);
                    Ok(EncodedValue::Float {
                        bits: *bits,
                        approx: f.is_finite().then_some(f),
                    })
                }
                Number::Integer { bits: width, signed: true, .. } => {
                    let shift = 64 - width;
                    let signed = ((*bits << shift) as i64) >> shift;
                    Ok(EncodedValue::Int(signed.to_string()))
                }
                Number::Integer { bits: width, signed: false, .. } => {
                    let mask = if *width == 64 {
                        u64::MAX
                    } else {
                        (1u64 << width) - 1
                    };
                    Ok(EncodedValue::Int((*bits & mask).to_string()))
                }
            }
        }
        Layout::RegistryId(entries) => {
            let rt::Value::Word(bits) = value else {
                return Err(format!("布局 `{layout_name}` 期望注册表编号"));
            };
            let id = u32::try_from(*bits)
                .map_err(|_| format!("注册表 `{layout_name}` 编号 {bits} 越界"))?;
            let entry = runtime_ids
                .entries
                .identity(id)
                .ok_or_else(|| format!("注册表 `{layout_name}` 中不存在条目编号 {id}"))?;
            if !entries.iter().any(|known| known == entry) {
                return Err(format!("注册表 `{layout_name}` 不包含条目 `{entry}`"));
            }
            Ok(EncodedValue::Id {
                registry: registry_name_from_layout(layout_name),
                entry: entry.to_owned(),
            })
        }
        Layout::Array(item_ty) | Layout::FixedArray(item_ty, _) => {
            let rt::Value::Array(items) = value else {
                return Err(format!("布局 `{layout_name}` 期望数组值"));
            };
            if let Layout::FixedArray(_, expected) = layout
                && items.len() != *expected
            {
                return Err(format!(
                    "定长数组 `{layout_name}` 长度不匹配：期望 {expected}，实际 {}",
                    items.len()
                ));
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push((0, encode_rt_value(cfg, runtime_ids, item_ty, item, meta)?));
            }
            Ok(EncodedValue::Array { r#gen: 0, items: out })
        }
        Layout::Map(key_ty, item_ty) => {
            let rt::Value::Map(entries) = value else {
                return Err(format!("布局 `{layout_name}` 期望映射值"));
            };
            let key = |key: &rt::Key| {
                let value = crate::key::load(cfg.keys(), runtime_ids, key_ty, key)
                    .ok_or_else(|| format!("`{layout_name}` 的键与布局 `{key_ty}` 不符"))?;
                encode_rt_value(cfg, runtime_ids, key_ty, &crate::runtime::pack(runtime_ids, &value, cfg, key_ty), meta)
            };
            if is_set_layout(layout_name, item_ty, cfg) {
                return Ok(EncodedValue::Set { r#gen: 0, items: entries.keys().map(key).collect::<Result<_, _>>()? });
            }
            Ok(EncodedValue::Map {
                r#gen: 0,
                entries: entries
                    .iter()
                    .map(|(name, value)| Ok((key(name)?, encode_rt_value(cfg, runtime_ids, item_ty, value, meta)?)))
                    .collect::<Result<_, String>>()?,
            })
        }
        Layout::Record(fields) => {
            // 1. unit
            if layout_name == "unit" && fields.is_empty() {
                return match value {
                    rt::Value::Unit => Ok(EncodedValue::Unit),
                    rt::Value::Record(map) if map.is_empty() => Ok(EncodedValue::Unit),
                    _ => Err("布局 `unit` 期望空记录或单位值".into()),
                };
            }
            // 2. tuple<...>
            if is_tuple_layout(layout_name) {
                if fields.is_empty() {
                    return match value {
                        rt::Value::Unit => Ok(EncodedValue::Tuple(vec![])),
                        rt::Value::Record(map) if map.is_empty() => Ok(EncodedValue::Tuple(vec![])),
                        _ => Err(format!("布局 `{layout_name}` 期望空元组")),
                    };
                }
                let rt::Value::Record(map) = value else {
                    return Err(format!("布局 `{layout_name}` 期望元组记录值"));
                };
                let mut items = Vec::with_capacity(fields.len());
                for idx in 0..fields.len() {
                    let key = idx.to_string();
                    let field_ty = fields
                        .get(&key)
                        .ok_or_else(|| format!("元组 `{layout_name}` 缺少元素字段 `{key}`"))?;
                    let field_id = runtime_ids
                        .fields
                        .resolve(&key)
                        .ok_or_else(|| format!("运行时缺少元组字段编号 `{key}`"))?;
                    let field_val = map
                        .get(&field_id)
                        .ok_or_else(|| format!("元组 `{layout_name}` 缺少运行时字段 `{key}`"))?;
                    items.push(encode_rt_value(cfg, runtime_ids, field_ty, field_val, meta)?);
                }
                return Ok(EncodedValue::Tuple(items));
            }
            // 3. 无负载枚举。早期布局只保存 i32，需另查变体名表。
            if fields.len() == 1
                && fields.get("$tag").map(String::as_str) == Some("i32")
                && let Some(variants) = fields.variants().or_else(|| find_unit_enum(meta, layout_name))
            {
                let rt::Value::Record(map) = value else {
                    return Err(format!("枚举 `{layout_name}` 期望 `$tag` 记录值"));
                };
                let tag_id = runtime_ids
                    .fields
                    .resolve("$tag")
                    .ok_or_else(|| format!("运行时缺少枚举 `$tag` 字段编号"))?;
                let Some(rt::Value::Word(bits)) = map.get(&tag_id) else {
                    return Err(format!("枚举 `{layout_name}` 缺少 `$tag` 字槽"));
                };
                let idx = usize::try_from(*bits as i32)
                    .map_err(|_| format!("枚举 `{layout_name}` 的变体索引 {} 非法", *bits as i32))?;
                let variant = variants
                    .get(idx)
                    .ok_or_else(|| format!("枚举 `{layout_name}` 不存在变体索引 {idx}"))?;
                return Ok(EncodedValue::Variant {
                    origin: None,
                    enum_name: to_dot_name(layout_name),
                    variant: variant.clone(),
                    args: vec![],
                });
            }
            // 4. 普通命名记录（含空字段组件/记录）
            if fields.is_empty() {
                return match value {
                    rt::Value::Unit => Ok(EncodedValue::Record {
                        name: to_dot_name(layout_name),
                        fields: vec![],
                    }),
                    rt::Value::Record(map) if map.is_empty() => Ok(EncodedValue::Record {
                        name: to_dot_name(layout_name),
                        fields: vec![],
                    }),
                    _ => Err(format!("空记录 `{layout_name}` 的运行时值不匹配")),
                };
            }
            let rt::Value::Record(map) = value else {
                return Err(format!("布局 `{layout_name}` 期望记录值"));
            };
            let mut encoded_fields = Vec::with_capacity(fields.len());
            for (field_name, field_ty) in fields {
                let field_id = runtime_ids
                    .fields
                    .resolve(field_name)
                    .ok_or_else(|| format!("运行时缺少字段 `{field_name}` 编号"))?;
                let field_val = map
                    .get(&field_id)
                    .ok_or_else(|| format!("记录 `{layout_name}` 缺少运行时字段 `{field_name}`"))?;
                encoded_fields.push((
                    field_name.clone(),
                    encode_rt_value(cfg, runtime_ids, field_ty, field_val, meta)?,
                ));
            }
            Ok(EncodedValue::Record {
                name: to_dot_name(layout_name),
                fields: encoded_fields,
            })
        }
        Layout::Sum(cases) => {
            let rt::Value::Case(tag, payload) = value else {
                return Err(format!("布局 `{layout_name}` 期望枚举变体值"));
            };
            let variant = runtime_ids
                .variants
                .identity(*tag)
                .ok_or_else(|| format!("枚举 `{layout_name}` 变体编号 {tag} 未定义"))?;
            let payload_ty = cases
                .get(variant)
                .ok_or_else(|| format!("枚举 `{layout_name}` 不包含变体 `{variant}`"))?;

            if is_optional_layout(layout_name, cases) {
                return match variant {
                    "some" => Ok(EncodedValue::Optional(Some(Box::new(encode_rt_value(
                        cfg,
                        runtime_ids,
                        payload_ty,
                        payload,
                        meta,
                    )?)))),
                    "none" => Ok(EncodedValue::Optional(None)),
                    _ => Err(format!("可选类型 `{layout_name}` 遇到非法变体 `{variant}`")),
                };
            }

            // 闭包的空环境不占参数，显式传入的空记录仍是有名的一项。
            let args = if payload_ty == "unit"
                || (layout_name.starts_with("$fn:") && is_empty_record_layout(cfg, payload_ty))
            {
                vec![]
            } else if is_tuple_layout(payload_ty) {
                match encode_rt_value(cfg, runtime_ids, payload_ty, payload, meta)? {
                    EncodedValue::Tuple(items) => items,
                    other => vec![other],
                }
            } else {
                vec![encode_rt_value(cfg, runtime_ids, payload_ty, payload, meta)?]
            };

            Ok(EncodedValue::Variant {
                origin: cfg.closure_targets.as_ref().filter(|_| layout_name.starts_with("$fn:")).map(|t| t.origin.clone()),
                enum_name: to_dot_name(v1_layout(cfg, layout_name)),
                variant: variant.to_owned(),
                args,
            })
        }
    }
}

/// 将 `EncodedValue` 按目标二档布局解码并严格校验为 `faux_runtime::Value`。
fn store_key(cfg: &Config, ids: &rt::RuntimeIds, ty: &str, key: &rt::Value) -> rt::Key {
    crate::key::store(cfg.keys(), ids, ty, &crate::runtime::unpack(ids, key, cfg, ty))
}

pub fn decode_rt_value(
    cfg: &Config,
    runtime_ids: &rt::RuntimeIds,
    layout_name: &str,
    encoded: &EncodedValue,
    meta: &SaveMeta,
    warnings: &mut Vec<String>,
    max_tag: &mut u64,
) -> Result<rt::Value, String> {
    let layout = cfg
        .layouts
        .get(layout_name)
        .ok_or_else(|| format!("当前程序中不存在布局 `{layout_name}`"))?;
    match layout {
        Layout::I32 => match encoded {
            EncodedValue::Int(text) => Ok(rt::Value::Word(decode_int_string(
                text,
                32,
                true,
                layout_name,
            )?)),
            _ => Err(format!("`{layout_name}` 期望整数值")),
        },
        Layout::I64 => match encoded {
            EncodedValue::Int(text) => Ok(rt::Value::Word(decode_int_string(
                text,
                64,
                true,
                layout_name,
            )?)),
            _ => Err(format!("`{layout_name}` 期望 64 位整数值")),
        },
        Layout::Entity => match encoded {
            EncodedValue::Entity(id) => Ok(rt::Value::Word(*id)),
            _ => Err(format!("`{layout_name}` 期望实体编号")),
        },
        Layout::Bool => match encoded {
            EncodedValue::Bool(b) => Ok(rt::Value::Word(u64::from(*b))),
            _ => Err(format!("`{layout_name}` 期望布尔值")),
        },
        Layout::Text => match encoded {
            EncodedValue::Text(text) => Ok(rt::Value::Text(text.clone())),
            _ => Err(format!("`{layout_name}` 期望文本值")),
        },
        Layout::SaveTicket => Err("存档中不能包含一次性存档票据 (SaveTicket)".into()),
        Layout::Snapshot => Err("存档中不能包含世界快照 (Snapshot)".into()),
        Layout::Number(number) => match (number, encoded) {
            (Number::Fix, EncodedValue::Fix(raw)) => Ok(rt::Value::Word(*raw as u64)),
            (Number::F32, EncodedValue::Float { bits, .. }) => {
                let f = f64::from_bits(*bits) as f32;
                Ok(rt::Value::Word(u64::from(f.to_bits())))
            }
            (Number::F64, EncodedValue::Float { bits, .. }) => Ok(rt::Value::Word(*bits)),
            (Number::Integer { bits, signed, .. }, EncodedValue::Int(text)) => {
                Ok(rt::Value::Word(decode_int_string(
                    text,
                    *bits,
                    *signed,
                    layout_name,
                )?))
            }
            (Number::Fix, _) => Err(format!("`{layout_name}` 期望定点数 `fix`")),
            (Number::F32 | Number::F64, _) => Err(format!("`{layout_name}` 期望浮点数")),
            (Number::Integer { .. }, _) => Err(format!("`{layout_name}` 期望整数值")),
        },
        Layout::RegistryId(entries) => match encoded {
            EncodedValue::Id { registry, entry } => {
                let expected = registry_name_from_layout(layout_name);
                if !names_compatible(&expected, registry) {
                    return Err(format!(
                        "`{layout_name}` 期望注册表 `{expected}`，实际为 `{registry}`"
                    ));
                }
                if !entries.iter().any(|known| known == entry) {
                    return Err(format!(
                        "注册表 `{expected}` 中找不到条目 `{entry}`"
                    ));
                }
                let id = runtime_ids
                    .entries
                    .resolve(entry)
                    .ok_or_else(|| format!("运行时编号表中找不到注册表条目 `{entry}`"))?;
                Ok(rt::Value::Word(u64::from(id)))
            }
            _ => Err(format!("`{layout_name}` 期望注册表条目编号")),
        },
        Layout::Array(item_ty) | Layout::FixedArray(item_ty, _) => match encoded {
            EncodedValue::Array { r#gen, items } => {
                *max_tag = (*max_tag).max(*r#gen);
                if items.len() != 1 && faux_exec::abi::closure_environment(&cfg.layouts, layout_name).is_some() {
                    return Err(format!("闭包环境 `{layout_name}` 应当只有一份捕获记录"));
                }
                if let Layout::FixedArray(_, expected) = layout
                    && items.len() != *expected
                {
                    return Err(format!(
                        "`{layout_name}` 期望定长数组长度 {expected}，实际 {}",
                        items.len()
                    ));
                }
                let mut decoded = Vec::with_capacity(items.len());
                for (elem_tag, item) in items {
                    *max_tag = (*max_tag).max(*elem_tag);
                    decoded.push(decode_rt_value(
                        cfg,
                        runtime_ids,
                        item_ty,
                        item,
                        meta,
                        warnings,
                        max_tag,
                    )?);
                }
                Ok(rt::Value::Array(decoded))
            }
            _ => Err(format!("`{layout_name}` 期望数组")),
        },
        Layout::Map(key_ty, item_ty) => match (is_set_layout(layout_name, item_ty, cfg), encoded) {
            (false, EncodedValue::Map { r#gen, entries }) => {
                *max_tag = (*max_tag).max(*r#gen);
                let mut map = BTreeMap::new();
                for (k, v) in entries {
                    let key = decode_rt_value(
                        cfg,
                        runtime_ids,
                        key_ty,
                        k,
                        meta,
                        warnings,
                        max_tag,
                    )?;
                    let key = store_key(cfg, runtime_ids, key_ty, &key);
                    let val = decode_rt_value(
                        cfg,
                        runtime_ids,
                        item_ty,
                        v,
                        meta,
                        warnings,
                        max_tag,
                    )?;
                    if map.insert(key, val).is_some() {
                        return Err(format!("Map `{layout_name}` 存档中存在重复键"));
                    }
                }
                Ok(rt::Value::Map(map))
            }
            (true, EncodedValue::Set { r#gen, items }) => {
                *max_tag = (*max_tag).max(*r#gen);
                let mut map = BTreeMap::new();
                for item in items {
                    let key = decode_rt_value(
                        cfg,
                        runtime_ids,
                        key_ty,
                        item,
                        meta,
                        warnings,
                        max_tag,
                    )?;
                    map.insert(
                        store_key(cfg, runtime_ids, key_ty, &key),
                        rt::Value::Record(BTreeMap::new()),
                    );
                }
                Ok(rt::Value::Map(map))
            }
            (true, _) => Err(format!("`{layout_name}` 期望集合")),
            (false, _) => Err(format!("`{layout_name}` 期望映射")),
        },
        Layout::Record(fields) => {
            // 1. unit
            if layout_name == "unit" && fields.is_empty() {
                return match encoded {
                    EncodedValue::Unit => Ok(rt::Value::Record(BTreeMap::new())),
                    EncodedValue::Record { fields: saved, .. } if saved.is_empty() => {
                        Ok(rt::Value::Record(BTreeMap::new()))
                    }
                    _ => Err("期望单位值 `()`".into()),
                };
            }
            // 2. tuple<...>
            if is_tuple_layout(layout_name) {
                let EncodedValue::Tuple(items) = encoded else {
                    return Err(format!("`{layout_name}` 期望元组"));
                };
                if items.len() != fields.len() {
                    return Err(format!(
                        "`{layout_name}` 期望长度为 {} 的元组，实际 {}",
                        fields.len(),
                        items.len()
                    ));
                }
                let mut out = BTreeMap::new();
                for (idx, item) in items.iter().enumerate() {
                    let key = idx.to_string();
                    let field_ty = fields
                        .get(&key)
                        .ok_or_else(|| format!("元组 `{layout_name}` 缺少元素字段 `{key}`"))?;
                    let field_id = runtime_ids
                        .fields
                        .resolve(&key)
                        .ok_or_else(|| format!("运行时缺少元组字段编号 `{key}`"))?;
                    let decoded = decode_rt_value(
                        cfg,
                        runtime_ids,
                        field_ty,
                        item,
                        meta,
                        warnings,
                        max_tag,
                    )?;
                    out.insert(field_id, decoded);
                }
                return Ok(rt::Value::Record(out));
            }
            // 3. 无负载枚举。按名字恢复，不把旧编号直接解释为新变体。
            if fields.len() == 1
                && fields.get("$tag").map(String::as_str) == Some("i32")
                && let Some(variants) = fields.variants().or_else(|| find_unit_enum(meta, layout_name))
            {
                let (enum_name, variant) = match encoded {
                    EncodedValue::Variant { enum_name, variant, args, .. } => {
                        if !args.is_empty() {
                            return Err(format!(
                                "无参枚举 `{}.{variant}` 不接受载荷参数",
                                to_dot_name(layout_name)
                            ));
                        }
                        (enum_name, variant)
                    }
                    // 早期检查点可能只有序号。宿主必须提供旧版本的分支顺序。
                    EncodedValue::Record { name, fields } => {
                        let variant = match fields.as_slice() {
                            [(key, EncodedValue::Int(text))] if key == "$tag" => text
                                .parse::<usize>()
                                .ok()
                                .and_then(|index| find_unit_enum(meta, layout_name)?.get(index)),
                            _ => None,
                        }.ok_or_else(|| format!("无法确定枚举 `{layout_name}` 的旧变体名"))?;
                        (name, variant)
                    }
                    _ => return Err(format!("枚举 `{layout_name}` 需要变体名")),
                };
                if !names_compatible(layout_name, enum_name) {
                    return Err(format!(
                        "`{layout_name}` 期望枚举 `{}`，实际为 `{enum_name}`",
                        to_dot_name(layout_name)
                    ));
                }
                let idx = variants.iter().position(|v| v == variant).ok_or_else(|| {
                    format!(
                        "枚举 `{}` 中不存在变体 `{variant}`",
                        to_dot_name(layout_name)
                    )
                })?;
                let tag_id = runtime_ids
                    .fields
                    .resolve("$tag")
                    .ok_or_else(|| "运行时缺少 `$tag` 字段编号".to_string())?;
                let mut out = BTreeMap::new();
                out.insert(tag_id, rt::Value::Word((idx as i32) as i64 as u64));
                return Ok(rt::Value::Record(out));
            }
            // 4. 普通命名记录
            let EncodedValue::Record { name, fields: saved_fields } = encoded else {
                return Err(format!(
                    "`{layout_name}` 期望记录 `{}`",
                    to_dot_name(layout_name)
                ));
            };
            if layout_name.starts_with("$captures:")
                && (name != &to_dot_name(layout_name) || saved_fields.len() != fields.len())
            {
                return Err(format!("闭包环境 `{layout_name}` 的捕获记录不符"));
            }
            if !names_compatible(layout_name, name) {
                return Err(format!(
                    "`{layout_name}` 期望记录 `{}`，实际为 `{name}`",
                    to_dot_name(layout_name)
                ));
            }
            let mut by_name: HashMap<&str, &EncodedValue> =
                HashMap::with_capacity(saved_fields.len());
            for (field_name, field_value) in saved_fields {
                if by_name.insert(field_name.as_str(), field_value).is_some() {
                    return Err(format!("记录 `{name}` 存在重复字段 `{field_name}`"));
                }
                if !fields.contains_key(field_name) {
                    warnings.push(format!(
                        "记录 `{}` 中的扩展字段 `{field_name}` 在当前程序中未定义，已跳过",
                        short_name(layout_name)
                    ));
                }
            }
            let mut out = BTreeMap::new();
            for (field_name, field_ty) in fields {
                let raw = by_name.get(field_name.as_str()).ok_or_else(|| {
                    format!(
                        "记录 `{}` 缺少必需字段 `{field_name}`",
                        short_name(layout_name)
                    )
                })?;
                let field_id = runtime_ids
                    .fields
                    .resolve(field_name)
                    .ok_or_else(|| format!("运行时缺少字段 `{field_name}` 编号"))?;
                let decoded = decode_rt_value(
                    cfg,
                    runtime_ids,
                    field_ty,
                    raw,
                    meta,
                    warnings,
                    max_tag,
                )?;
                out.insert(field_id, decoded);
            }
            Ok(rt::Value::Record(out))
        }
        Layout::Sum(cases) => {
            if layout_name.starts_with("$fn:")
                && let EncodedValue::Function { origin, target, types, captures } = encoded
            {
                let table = cfg.closure_targets.as_ref().ok_or("执行形没有函数值存档身份")?;
                if origin.as_ref() != Some(&table.origin) {
                    return Err("函数值缺少来源或程序版本不匹配".into());
                }
                // 只在当前具体签名的分支表中按完整目标与具名实参匹配。
                let mut matching = cases.iter().filter(|(name, _)| {
                    table.targets.get(*name).is_some_and(|(id, args)| id == target && args == types)
                });
                let (variant, payload_ty) = matching.next().ok_or("没有匹配的函数值目标和签名")?;
                if matching.next().is_some() { return Err("函数值目标不唯一".into()); }
                let tag = runtime_ids.variants.resolve(variant)
                    .ok_or_else(|| format!("运行时缺少函数值 `{variant}` 编号"))?;
                let (fields, indirect) = match cfg.layouts.get(payload_ty) {
                    Some(Layout::Record(fields)) if payload_ty.strip_prefix("$captures:") == Some(variant) =>
                        (fields, false),
                    _ if payload_ty.strip_prefix("$environment:") == Some(variant) => {
                        let fields = faux_exec::abi::closure_environment(&cfg.layouts, payload_ty)
                            .ok_or("函数值间接捕获布局不符")?;
                        (fields, true)
                    }
                    _ => return Err(format!("函数值 `{variant}` 的捕获布局不符")),
                };
                if fields.len() != captures.len() {
                    return Err(format!("函数值 `{variant}` 的捕获数量不符"));
                }
                let mut values = BTreeMap::new();
                for (index, capture) in captures.iter().enumerate() {
                    let field = format!("capture{index}");
                    let ty = fields.get(&field).ok_or_else(|| format!("缺少捕获布局 `{field}`"))?;
                    let id = runtime_ids.fields.resolve(&field)
                        .ok_or_else(|| format!("缺少捕获编号 `{field}`"))?;
                    values.insert(id, decode_rt_value(cfg, runtime_ids, ty, capture, meta, warnings, max_tag)?);
                }
                let record = rt::Value::Record(values);
                let payload = if indirect { rt::Value::Array(vec![record]) } else { record };
                return Ok(rt::Value::Case(tag, Box::new(payload)));
            }
            if is_optional_layout(layout_name, cases) {
                let EncodedValue::Optional(inner) = encoded else {
                    return Err(format!("`{layout_name}` 期望可选值"));
                };
                return match inner {
                    Some(v) => {
                        let tag = runtime_ids
                            .variants
                            .resolve("some")
                            .ok_or_else(|| "运行时缺少可选变体 `some` 编号".to_string())?;
                        let payload = decode_rt_value(
                            cfg,
                            runtime_ids,
                            &cases["some"],
                            v,
                            meta,
                            warnings,
                            max_tag,
                        )?;
                        Ok(rt::Value::Case(tag, Box::new(payload)))
                    }
                    None => {
                        let tag = runtime_ids
                            .variants
                            .resolve("none")
                            .ok_or_else(|| "运行时缺少可选变体 `none` 编号".to_string())?;
                        let payload = decode_rt_value(
                            cfg,
                            runtime_ids,
                            &cases["none"],
                            &EncodedValue::Unit,
                            meta,
                            warnings,
                            max_tag,
                        )?;
                        Ok(rt::Value::Case(tag, Box::new(payload)))
                    }
                };
            }

            let EncodedValue::Variant { origin, enum_name, variant, args } = encoded else {
                return Err(format!(
                    "`{layout_name}` 期望枚举 `{}`",
                    to_dot_name(layout_name)
                ));
            };
            if layout_name.starts_with("$fn:") {
                // 旧枚举名只作线格式核对。下方仍在当前精确签名的 cases 中找目标。
                if v1_layout(cfg, layout_name) != enum_name {
                    return Err(format!("函数值 `{variant}` 的签名不符"));
                }
                // 无来源的 Variant 只用于本端旧 v1；新版必须核对完整制品。
                if origin.is_some() && origin.as_ref() != cfg.closure_targets.as_ref().map(|t| &t.origin) {
                    return Err(format!("函数值 `{variant}` 的程序版本不匹配"));
                }
            } else if !names_compatible(layout_name, enum_name) {
                return Err(format!(
                    "`{layout_name}` 期望枚举 `{}`，实际为 `{enum_name}`",
                    to_dot_name(layout_name)
                ));
            }
            let payload_ty = cases.get(variant).ok_or_else(|| {
                format!(
                    "枚举 `{}` 中不存在变体 `{variant}`",
                    short_name(layout_name)
                )
            })?;
            let tag = runtime_ids
                .variants
                .resolve(variant)
                .ok_or_else(|| format!("运行时缺少枚举变体 `{variant}` 编号"))?;

            // 旧版 v1 也用零项表示有名空记录。新存档有实参时仍须核对记录名。
            let payload = if payload_ty == "unit"
                || (args.is_empty() && is_empty_record_layout(cfg, payload_ty))
            {
                if !args.is_empty() {
                    return Err(format!(
                        "枚举变体 `{}.{variant}` 参数数量不匹配：需要 0 项，实际 {} 项",
                        short_name(layout_name),
                        args.len()
                    ));
                }
                rt::Value::Record(BTreeMap::new())
            } else if is_tuple_layout(payload_ty) {
                let tuple_len = match cfg.layouts.get(payload_ty) {
                    Some(Layout::Record(fields)) => fields.len(),
                    _ => return Err(format!("枚举变体 `{variant}` 的元组布局 `{payload_ty}` 无效")),
                };
                if args.len() == 1
                    && let EncodedValue::Tuple(ref inner) = args[0]
                    && inner.len() == tuple_len
                {
                    decode_rt_value(
                        cfg,
                        runtime_ids,
                        payload_ty,
                        &args[0],
                        meta,
                        warnings,
                        max_tag,
                    )?
                } else {
                    if args.len() != tuple_len {
                        return Err(format!(
                            "枚举变体 `{}.{variant}` 参数数量不匹配：需要 {tuple_len} 项，实际 {} 项",
                            short_name(layout_name),
                            args.len()
                        ));
                    }
                    decode_rt_value(
                        cfg,
                        runtime_ids,
                        payload_ty,
                        &EncodedValue::Tuple(args.clone()),
                        meta,
                        warnings,
                        max_tag,
                    )?
                }
            } else {
                if args.len() != 1 {
                    return Err(format!(
                        "枚举变体 `{}.{variant}` 参数数量不匹配：需要 1 项，实际 {} 项",
                        short_name(layout_name),
                        args.len()
                    ));
                }
                decode_rt_value(
                    cfg,
                    runtime_ids,
                    payload_ty,
                    &args[0],
                    meta,
                    warnings,
                    max_tag,
                )?
            };
            Ok(rt::Value::Case(tag, Box::new(payload)))
        }
    }
}

/// 将 `cfg.resources` 中的 `$literal:` 常量池初始 JSON 值打包为 `rt::Value`。
fn pack_json_literal(
    cfg: &Config,
    runtime_ids: &rt::RuntimeIds,
    ty: &str,
    value: &serde_json::Value,
) -> Result<rt::Value, String> {
    let layout = cfg
        .layouts
        .get(ty)
        .ok_or_else(|| format!("未知常量布局 `{ty}`"))?;
    Ok(match layout {
        Layout::I32
        | Layout::I64
        | Layout::Number(Number::Fix | Number::Integer { signed: true, .. }) => rt::Value::Word(
            value
                .as_i64()
                .ok_or_else(|| format!("常量 `{ty}` 期望有符号整数"))? as u64,
        ),
        Layout::Entity | Layout::Snapshot | Layout::Number(_) => rt::Value::Word(
            value
                .as_u64()
                .ok_or_else(|| format!("常量 `{ty}` 期望无符号字槽"))?,
        ),
        Layout::Text => rt::Value::Text(
            value
                .as_str()
                .ok_or_else(|| format!("常量 `{ty}` 期望文本"))?
                .to_owned(),
        ),
        Layout::RegistryId(_) => {
            let entry = value
                .as_str()
                .ok_or_else(|| format!("常量 `{ty}` 期望注册表条目文本"))?;
            let id = runtime_ids
                .entries
                .resolve(entry)
                .ok_or_else(|| format!("常量 `{ty}` 找不到条目 `{entry}`"))?;
            rt::Value::Word(u64::from(id))
        }
        Layout::SaveTicket => rt::Value::Text(value.to_string()),
        Layout::Bool => rt::Value::Word(u64::from(
            value
                .as_bool()
                .ok_or_else(|| format!("常量 `{ty}` 期望布尔值"))?,
        )),
        Layout::Array(item) | Layout::FixedArray(item, _) => {
            let arr = value
                .as_array()
                .ok_or_else(|| format!("常量 `{ty}` 期望数组"))?;
            let mut out = Vec::with_capacity(arr.len());
            for elem in arr {
                out.push(pack_json_literal(cfg, runtime_ids, item, elem)?);
            }
            rt::Value::Array(out)
        }
        Layout::Map(key_ty, item) => {
            let obj = value
                .as_object()
                .ok_or_else(|| format!("常量 `{ty}` 期望映射对象"))?;
            let mut out = BTreeMap::new();
            for (k, v) in obj {
                let key = cfg
                    .keys()
                    .parse(key_ty, k)
                    .ok_or_else(|| format!("常量映射 `{ty}` 的键 `{k}` 不合布局 `{key_ty}`"))?;
                let key = crate::key::store(cfg.keys(), runtime_ids, key_ty, &key);
                out.insert(key, pack_json_literal(cfg, runtime_ids, item, v)?);
            }
            rt::Value::Map(out)
        }
        Layout::Record(fields) => {
            let obj = value
                .as_object()
                .ok_or_else(|| format!("常量 `{ty}` 期望记录对象"))?;
            let mut out = BTreeMap::new();
            for (field_name, field_ty) in fields {
                let field_id = runtime_ids
                    .fields
                    .resolve(field_name)
                    .ok_or_else(|| format!("常量记录 `{ty}` 缺少字段 `{field_name}` 编号"))?;
                let field_val = obj
                    .get(field_name)
                    .ok_or_else(|| format!("常量记录 `{ty}` 缺少字段 `{field_name}`"))?;
                out.insert(
                    field_id,
                    pack_json_literal(cfg, runtime_ids, field_ty, field_val)?,
                );
            }
            rt::Value::Record(out)
        }
        Layout::Sum(cases) => {
            let obj = value
                .as_object()
                .ok_or_else(|| format!("常量 `{ty}` 期望枚举对象"))?;
            let (variant, payload) = obj
                .iter()
                .next()
                .ok_or_else(|| format!("常量枚举 `{ty}` 为空对象"))?;
            let payload_ty = cases
                .get(variant)
                .ok_or_else(|| format!("常量枚举 `{ty}` 不存在变体 `{variant}`"))?;
            let tag = runtime_ids
                .variants
                .resolve(variant)
                .ok_or_else(|| format!("常量枚举 `{ty}` 缺少变体 `{variant}` 编号"))?;
            rt::Value::Case(
                tag,
                Box::new(pack_json_literal(cfg, runtime_ids, payload_ty, payload)?),
            )
        }
    })
}

// ---- 核心世界桥接函数 ----

/// 捕获当前世界状态为版本化 `.fauxsave.json` v1 `SaveData`。
pub fn capture_world(
    code: &Code,
    world: &World,
    frame: u64,
    timers: &[SavedTimer],
    meta: &SaveMeta,
) -> Result<SaveData, String> {
    capture_world_with_dropped(code, world, frame, timers, 0, meta)
}

/// 捕获当前世界状态为版本化 `SaveData`，并记录快照拍摄时被丢弃的挂起任务数。
pub fn capture_world_with_dropped(
    code: &Code,
    world: &World,
    frame: u64,
    timers: &[SavedTimer],
    dropped_tasks: usize,
    meta: &SaveMeta,
) -> Result<SaveData, String> {
    let cfg = &code.cfg;
    let runtime_ids = world.runtime_ids();
    let fast = world.native_read();
    let (_, data_born, data_installs, data_witness) = fast.counters();

    // 1. 导出所有真实全局资源（跳过 `$literal:` 常量池伪资源）。
    let mut resources = Vec::new();
    for (res_name, (res_ty, _)) in &cfg.resources {
        if res_name.starts_with("$literal:") || cfg.transient.contains(res_name) {
            continue;
        }
        let res_id = runtime_ids
            .resources
            .resolve(res_name)
            .ok_or_else(|| format!("运行时缺少资源 `{res_name}` 编号"))?;
        let raw = fast
            .read_resource(res_id)
            .map_err(|f| format!("读取资源 `{res_name}` 失败：{f:?}"))?;
        let value = encode_rt_value(cfg, runtime_ids, res_ty, &raw, meta)?;
        resources.push(SavedResource {
            name: to_dot_name(res_name),
            value,
        });
    }

    // 2. 导出全部存活实体及其组件（按稳定实体出生序号升序、组件名升序）。
    let mut entity_pairs = world.live_entity_pairs();
    let tracked_data_ids: BTreeSet<u64> = entity_pairs.iter().map(|(_, data_id)| *data_id).collect();
    for data_id in fast.live_entities() {
        if !tracked_data_ids.contains(&data_id) {
            entity_pairs.push((data_id, data_id));
        }
    }
    entity_pairs.sort_unstable_by_key(|(logical, _)| *logical);

    let mut max_entity_id = 0u64;
    let mut max_install = data_installs;
    let mut entities = Vec::with_capacity(entity_pairs.len());
    for (logical_id, data_id) in entity_pairs {
        let Ok(raw_comps) = fast.entity_components(data_id) else {
            continue;
        };
        max_entity_id = max_entity_id.max(logical_id);
        let mut saved_components = Vec::with_capacity(raw_comps.len());
        for (comp_id, install, raw_val) in raw_comps {
            max_install = max_install.max(install);
            let comp_name = runtime_ids
                .components
                .identity(comp_id)
                .ok_or_else(|| format!("未知组件编号 {comp_id}"))?;
            let comp_ty = cfg
                .components
                .get(comp_name)
                .ok_or_else(|| format!("配置中缺少组件 `{comp_name}` 布局"))?;
            let value = encode_rt_value(cfg, runtime_ids, comp_ty, &raw_val, meta)?;
            saved_components.push(SavedComponent {
                name: to_dot_name(comp_name),
                install,
                value,
            });
        }
        saved_components.sort_by(|a, b| a.name.cmp(&b.name));
        entities.push(SavedEntity {
            id: logical_id,
            components: saved_components,
        });
    }

    let born = world.born_counter().max(data_born).max(max_entity_id);

    // 3. 规范化定时器函数名为点号格式，便于一档互通。
    let normalized_timers = timers
        .iter()
        .map(|timer| SavedTimer {
            due_frame: timer.due_frame,
            func: to_dot_name(&timer.func),
            args: timer.args.clone(),
            metered: timer.metered,
        })
        .collect();

    Ok(SaveData {
        version: SAVE_FORMAT_VERSION,
        frame,
        mods: meta.mods.clone(),
        born,
        installs: max_install,
        tags: data_witness,
        resources,
        entities,
        timers: normalized_timers,
        dropped_tasks,
    })
}

/// 纯函数完整解码并校验 `SaveData`，任一错误返回 `Err`，绝不半途破坏原世界。
pub fn decode_world_for_restore(
    code: &Code,
    runtime_ids: &rt::RuntimeIds,
    save: &SaveData,
    meta: &SaveMeta,
) -> Result<DecodedRestore, String> {
    if save.version != SAVE_FORMAT_VERSION {
        return Err(format!(
            "不支持的存档版本：{}（当前仅支持版本 {}）",
            save.version, SAVE_FORMAT_VERSION
        ));
    }

    let cfg = &code.cfg;
    let mut warnings = Vec::new();
    let mut max_tag = save.tags;

    if save.dropped_tasks > 0 {
        warnings.push(format!(
            "存档拍摄时有 {} 个挂起任务未持久化，读档后已丢弃",
            save.dropped_tasks
        ));
    }

    // 1. 解码并校验全局资源。
    let user_resource_names: Vec<&str> = cfg
        .resources
        .keys()
        .map(String::as_str)
        .filter(|name| !name.starts_with("$literal:"))
        .collect();
    let mut restored_resources: BTreeMap<rt::Id, rt::Value> = BTreeMap::new();
    let mut restored_resource_keys: BTreeSet<&str> = BTreeSet::new();

    for saved_res in &save.resources {
        if saved_res.name.starts_with("$literal:") {
            continue;
        }
        let Some(res_key) =
            resolve_named(&saved_res.name, user_resource_names.iter().copied(), "资源")?
        else {
            warnings.push(format!(
                "存档中的资源 `{}` 在当前程序中不存在，已跳过",
                saved_res.name
            ));
            continue;
        };
        if cfg.transient.contains(res_key) {
            warnings.push(format!("忽略旧存档中的临时状态 `{}`", saved_res.name));
            continue;
        }
        if !restored_resource_keys.insert(res_key) {
            return Err(format!("存档中存在重复的资源 `{}`", saved_res.name));
        }
        let res_id = runtime_ids
            .resources
            .resolve(res_key)
            .ok_or_else(|| format!("运行时缺少资源 `{res_key}` 编号"))?;
        let (res_ty, _) = &cfg.resources[res_key];
        let val = decode_rt_value(
            cfg,
            runtime_ids,
            res_ty,
            &saved_res.value,
            meta,
            &mut warnings,
            &mut max_tag,
        )?;
        restored_resources.insert(res_id, val);
    }

    for &req_name in &user_resource_names {
        if !cfg.transient.contains(req_name) && !restored_resource_keys.contains(req_name) {
            return Err(format!(
                "存档缺少当前程序所需的资源 `{}`",
                to_dot_name(req_name)
            ));
        }
    }

    // 从链接时的初值重建临时状态和常量池，不使用读档前的当前值。
    for (res_name, (res_ty, initial)) in &cfg.resources {
        if !res_name.starts_with("$literal:") && !cfg.transient.contains(res_name) {
            continue;
        }
        let res_id = runtime_ids
            .resources
            .resolve(res_name)
            .ok_or_else(|| format!("运行时缺少常量资源 `{res_name}` 编号"))?;
        let val = pack_json_literal(cfg, runtime_ids, res_ty, initial)?;
        restored_resources.insert(res_id, val);
    }

    // 2. 解码并校验全部实体与组件（严格保证 BirthKey 与 install 单调不复用）。
    let component_names: Vec<&str> = cfg.components.keys().map(String::as_str).collect();
    let mut seen_entities: BTreeSet<u64> = BTreeSet::new();
    let mut restored_entities: Vec<(u64, Vec<(rt::Id, rt::Serial, rt::Value)>)> =
        Vec::with_capacity(save.entities.len());

    for saved_ent in &save.entities {
        if saved_ent.id == 0 || saved_ent.id > save.born {
            return Err(format!(
                "实体编号 {} 超出合法范围 1..={}",
                saved_ent.id, save.born
            ));
        }
        if !seen_entities.insert(saved_ent.id) {
            return Err(format!("存档中存在重复实体编号 {}", saved_ent.id));
        }
        let mut seen_comps: BTreeSet<rt::Id> = BTreeSet::new();
        let mut comps = Vec::with_capacity(saved_ent.components.len());
        for saved_comp in &saved_ent.components {
            if saved_comp.install == 0 || saved_comp.install > save.installs {
                return Err(format!(
                    "实体 {} 的组件 `{}` 安装序号 {} 超出合法范围 1..={}",
                    saved_ent.id, saved_comp.name, saved_comp.install, save.installs
                ));
            }
            let Some(comp_key) =
                resolve_named(&saved_comp.name, component_names.iter().copied(), "组件")?
            else {
                warnings.push(format!(
                    "实体 {} 上的组件 `{}` 在当前程序中未定义，已跳过",
                    saved_ent.id, saved_comp.name
                ));
                continue;
            };
            let comp_id = runtime_ids
                .components
                .resolve(comp_key)
                .ok_or_else(|| format!("运行时缺少组件 `{comp_key}` 编号"))?;
            if !seen_comps.insert(comp_id) {
                return Err(format!(
                    "实体 {} 上存在重复组件 `{}`",
                    saved_ent.id, saved_comp.name
                ));
            }
            let comp_ty = &cfg.components[comp_key];
            let val = decode_rt_value(
                cfg,
                runtime_ids,
                comp_ty,
                &saved_comp.value,
                meta,
                &mut warnings,
                &mut max_tag,
            )?;
            comps.push((comp_id, saved_comp.install, val));
        }
        comps.sort_unstable_by_key(|(comp_id, _, _)| *comp_id);
        restored_entities.push((saved_ent.id, comps));
    }
    restored_entities.sort_unstable_by_key(|(id, _)| *id);

    // 3. 解码并校验全部定时动作。
    let func_names: Vec<&str> = code.funcs.iter().map(|f| f.name.as_str()).collect();
    let mut restored_timers = Vec::with_capacity(save.timers.len());
    let mut valid_timers = Vec::with_capacity(save.timers.len());

    let local = if save.timers.is_empty() { BTreeSet::new() } else { cfg.work_local_layouts() };
    for saved_timer in &save.timers {
        if saved_timer.func.is_empty() {
            return Err("定时器目标函数名不能为空".into());
        }
        let decode = |target: usize| -> Result<_, String> {
            let mut notes = vec![];
            let mut tags = max_tag;
            let func = &code.funcs[target];
            check_timer_handles(func, &local)?;
            if saved_timer.args.len() != func.params {
                return Err(format!(
                    "定时器函数 `{}` 参数数量不匹配：需要 {} 项，实际 {} 项",
                    func.name,
                    func.params,
                    saved_timer.args.len()
                ));
            }
            let mut decoded_args = Vec::with_capacity(func.params);
            let mut arg_layouts = Vec::with_capacity(func.params);
            for (idx, encoded_arg) in saved_timer.args.iter().enumerate() {
                let Ty::Value(layout_name) = &func.types[idx] else {
                    return Err(format!(
                        "定时器函数 `{}` 的第 {idx} 个参数不是值类型",
                        func.name
                    ));
                };
                let decoded = decode_rt_value(
                    cfg,
                    runtime_ids,
                    layout_name,
                    encoded_arg,
                    meta,
                    &mut notes,
                    &mut tags,
                )?;
                decoded_args.push(decoded);
                arg_layouts.push(layout_name.clone());
            }
            let timer = DecodedTimer {
                due_frame: saved_timer.due_frame,
                target,
                func: func.name.clone(),
                args: decoded_args,
                arg_layouts,
                metered: saved_timer.metered,
            };
            Ok((timer, notes, tags))
        };
        let matched = resolve_named(&saved_timer.func, func_names.iter().copied(), "定时器函数")?;
        let (timer, notes, tags) = if let Some(name) = matched {
            let target = func_names.iter().position(|&candidate| candidate == name).unwrap();
            decode(target)?
        } else {
            // 旧源码存档没有 #实参。只考虑同一模块中参数完整匹配的专化。
            // 尝试其他候选时产生的警告和内部编号不能进入恢复后的世界。
            let base = saved_timer.func.split('#').next().unwrap();
            let mut candidates = func_names
                .iter()
                .enumerate()
                .filter_map(|(target, name)| {
                    let (decl, suffix) = name.split_once("#[")?;
                    (suffix.ends_with(']') && qualified(decl)? == qualified(base)?).then_some(target)
                })
                .peekable();
            if candidates.peek().is_none() {
                warnings.push(format!(
                    "定时器目标函数 `{}` 在当前程序中不存在，已取消",
                    saved_timer.func
                ));
                continue;
            }
            let mut matching = candidates.filter_map(|target| decode(target).ok());
            match (matching.next(), matching.next()) {
                (Some(one), None) if base == saved_timer.func => one,
                _ => return Err(format!("无法唯一确定定时器动作 `{}` 的泛型实参", saved_timer.func)),
            }
        };
        warnings.extend(notes);
        max_tag = tags;
        valid_timers.push(SavedTimer {
            due_frame: saved_timer.due_frame,
            func: timer.func.clone(),
            args: saved_timer.args.clone(),
            metered: saved_timer.metered,
        });
        restored_timers.push(timer);
    }

    let report = LoadReport {
        frame: save.frame,
        saved_mods: save.mods.clone(),
        dropped_tasks: save.dropped_tasks,
        warnings,
    };

    Ok(DecodedRestore {
        frame: save.frame,
        born: save.born,
        installs: save.installs,
        tags: max_tag,
        resources: restored_resources.into_iter().collect(),
        entities: restored_entities,
        timers: restored_timers,
        valid_timers,
        report,
    })
}

// ---- 安全沙盒路径解析与跨平台原子文件读写 ----

fn parse_slot_segments(slot: &str) -> Result<Vec<String>, String> {
    if slot.is_empty() {
        return Err("存档槽名不能为空".into());
    }
    if slot.starts_with('/') || slot.ends_with('/') {
        return Err(format!("非法存档槽名 `{slot}`：不允许绝对路径或末尾斜杠"));
    }
    if slot.contains('\\') {
        return Err(format!("非法存档槽名 `{slot}`：不允许包含反斜杠"));
    }
    if slot.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(format!("非法存档槽名 `{slot}`：不允许包含控制字符"));
    }
    if slot.contains(':') {
        return Err(format!("非法存档槽名 `{slot}`：不允许包含冒号或盘符前缀"));
    }

    let mut segments = Vec::new();
    for seg in slot.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(format!("非法存档槽名 `{slot}`：包含空段或相对跳转段"));
        }
        let mut comps = Path::new(seg).components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(_)), None) => {}
            _ => return Err(format!("非法存档槽名 `{slot}`：路径段 `{seg}` 非法")),
        }
        segments.push(seg.to_owned());
    }
    let Some(last) = segments.last() else {
        return Err("存档槽名不能为空".into());
    };
    if last.starts_with('.') {
        return Err(format!("非法存档槽名 `{slot}`：末段不能以 `.` 开头"));
    }
    Ok(segments)
}

/// 在沙盒目录 `save_dir` 下解析并安全校验存档槽路径，统一追加 `.fauxsave.json` 后缀。
pub fn resolve_save_path(save_dir: &Path, slot: &str) -> Result<PathBuf, String> {
    let mut segments = parse_slot_segments(slot)?;
    if let Some(last) = segments.last_mut() {
        last.push_str(SAVE_FILE_EXTENSION);
    }

    let canonical_root = std::fs::canonicalize(save_dir)
        .map_err(|e| format!("无法规范化存档目录 `{}`：{e}", save_dir.display()))?;
    if !canonical_root.is_dir() {
        return Err(format!("存档目录 `{}` 不是一个目录", save_dir.display()));
    }

    let mut current = canonical_root.clone();
    let mut nearest_existing = canonical_root.clone();
    let mut missing_reached = false;
    let last_index = segments.len() - 1;

    for (index, seg) in segments.iter().enumerate() {
        current.push(seg);
        if missing_reached {
            continue;
        }
        match std::fs::symlink_metadata(&current) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(format!("拒绝访问符号链接路径 `{}`", current.display()));
                }
                if index < last_index && !meta.is_dir() {
                    return Err(format!("存档路径中存在非目录项 `{}`", current.display()));
                }
                if index == last_index && meta.is_dir() {
                    return Err(format!("目标存档路径 `{}` 是一个目录", current.display()));
                }
                let canonical_cur = std::fs::canonicalize(&current)
                    .map_err(|e| format!("无法校验存档路径 `{}`：{e}", current.display()))?;
                if !canonical_cur.starts_with(&canonical_root) {
                    return Err(format!("拒绝沙盒外路径 `{}`", current.display()));
                }
                nearest_existing = canonical_cur;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                missing_reached = true;
            }
            Err(err) => {
                return Err(format!("无法访问路径 `{}`：{err}", current.display()));
            }
        }
    }

    let canonical_nearest = std::fs::canonicalize(&nearest_existing)
        .map_err(|e| format!("无法校验存档祖先目录 `{}`：{e}", nearest_existing.display()))?;
    if !canonical_nearest.starts_with(&canonical_root) {
        return Err(format!("存档路径 `{}` 逃逸出了沙盒目录", current.display()));
    }

    Ok(current)
}

/// 沙盒落盘：校验槽名、必要时创建 `save_dir` 与相对子目录（逐级防符号链接）、并原子写入。
pub fn write_slot_to_dir(
    save_dir: &Path,
    slot: &str,
    save: &SaveData,
) -> Result<PathBuf, String> {
    let segments = parse_slot_segments(slot)?;
    require_drained(save.dropped_tasks)?;

    if !save_dir.exists() {
        std::fs::create_dir_all(save_dir)
            .map_err(|e| format!("无法创建存档目录 `{}`：{e}", save_dir.display()))?;
    }

    let target = resolve_save_path(save_dir, slot)?;
    let canonical_root = std::fs::canonicalize(save_dir)
        .map_err(|e| format!("无法规范化存档目录 `{}`：{e}", save_dir.display()))?;

    if segments.len() > 1 {
        let mut cur = canonical_root.clone();
        for dir_seg in &segments[..segments.len() - 1] {
            cur.push(dir_seg);
            match std::fs::symlink_metadata(&cur) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() || !meta.is_dir() {
                        return Err(format!("拒绝在非法或符号链接目录 `{}` 中写入", cur.display()));
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    std::fs::create_dir(&cur)
                        .map_err(|e| format!("无法创建存档子目录 `{}`：{e}", cur.display()))?;
                    let meta = std::fs::symlink_metadata(&cur)
                        .map_err(|e| format!("无法校验子目录 `{}`：{e}", cur.display()))?;
                    if meta.file_type().is_symlink() || !meta.is_dir() {
                        return Err(format!("拒绝在符号链接目录 `{}` 中写入", cur.display()));
                    }
                }
                Err(err) => {
                    return Err(format!("无法访问子目录 `{}`：{err}", cur.display()));
                }
            }
            let canonical_cur = std::fs::canonicalize(&cur)
                .map_err(|e| format!("无法校验子目录 `{}`：{e}", cur.display()))?;
            if !canonical_cur.starts_with(&canonical_root) {
                return Err(format!("子目录 `{}` 逃逸出了沙盒目录", cur.display()));
            }
        }
    }

    if let Ok(meta) = std::fs::symlink_metadata(&target)
        && (meta.file_type().is_symlink() || meta.is_dir())
    {
        return Err(format!(
            "目标存档路径 `{}` 是符号链接或目录，拒绝写入",
            target.display()
        ));
    }

    write_save_file(&target, save)?;
    Ok(target)
}

/// 将 `SaveData` 以同目录临时文件 + `sync_all` + 跨平台原子替换写入目标路径。
pub fn write_save_file(path: &Path, save: &SaveData) -> Result<(), String> {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(format!("拒绝覆盖符号链接 `{}`", path.display()));
        }
        if meta.is_dir() {
            return Err(format!("目标路径 `{}` 是一个目录", path.display()));
        }
    }

    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("无法创建目录 `{}`：{e}", parent.display()))?;
    }

    let bytes =
        serde_json::to_vec_pretty(save).map_err(|e| format!("序列化存档 JSON 失败：{e}"))?;

    faux_exec::document::save_depth(&bytes, "存档")?;
    let base_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("save");
    let pid = std::process::id();

    let (tmp_path, mut tmp_file) = loop {
        let seq = TEMP_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        let candidate = parent.join(format!(".{base_name}.tmp.{pid}.{seq}"));
        match OpenOptions::new().write(true).create_new(true).open(&candidate) {
            Ok(file) => break (candidate, file),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(format!(
                    "无法创建临时存档文件 `{}`：{err}",
                    candidate.display()
                ));
            }
        }
    };

    let write_result = (|| -> std::io::Result<()> {
        tmp_file.write_all(&bytes)?;
        tmp_file.sync_all()?;
        Ok(())
    })();
    drop(tmp_file);

    if let Err(err) = write_result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("写入临时存档文件失败：{err}"));
    }

    match std::fs::rename(&tmp_path, path) {
        Ok(()) => Ok(()),
        Err(rename_err) => {
            if path.exists() {
                let seq = TEMP_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
                let backup_path = parent.join(format!(".{base_name}.bak.{pid}.{seq}"));
                if let Err(bak_err) = std::fs::rename(path, &backup_path) {
                    let _ = std::fs::remove_file(&tmp_path);
                    return Err(format!(
                        "替换已有存档 `{}` 失败（重命名：{rename_err}；备份：{bak_err}）",
                        path.display()
                    ));
                }
                match std::fs::rename(&tmp_path, path) {
                    Ok(()) => {
                        let _ = std::fs::remove_file(&backup_path);
                        Ok(())
                    }
                    Err(swap_err) => {
                        let _ = std::fs::rename(&backup_path, path);
                        let _ = std::fs::remove_file(&tmp_path);
                        Err(format!(
                            "原子替换存档 `{}` 失败并已恢复旧存档：{swap_err}",
                            path.display()
                        ))
                    }
                }
            } else {
                let _ = std::fs::remove_file(&tmp_path);
                Err(format!(
                    "原子移动存档到 `{}` 失败：{rename_err}",
                    path.display()
                ))
            }
        }
    }
}

/// 从磁盘读取并校验 `SaveData`。
pub fn read_save_file(path: &Path) -> Result<SaveData, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("无法读取存档文件 `{}`：{e}", path.display()))?;
    let save: SaveData = faux_exec::document::decode_save(text.as_bytes(), "存档")
        .map_err(|e| format!("存档文件 `{}` JSON 格式损坏：{e}", path.display()))?;
    if save.version != SAVE_FORMAT_VERSION {
        return Err(format!(
            "不支持的存档格式版本：{}（当前仅支持版本 {}）",
            save.version, SAVE_FORMAT_VERSION
        ));
    }
    Ok(save)
}
