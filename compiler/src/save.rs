//! 磁盘存档：世界状态与值的无损版本化序列化、安全沙盒路径解析与跨平台原子写盘。
//!
//! 遵循 `spec/05-标准运行器.md` 的 R-2（实体出生键稳定不复用）、R-5（完整状态提交）、
//! R-6（原子读档与卸载扩展字段容错）与 R-9（外壳履行与失败不回滚）。
//! 遵循 `spec/10-未定与未展开.md`，不直接持久化物理字节码调用栈 `tasks`。

pub mod protocol;
mod closure;
pub use closure::{closure_origin, layout as closure_layout};
pub(crate) use closure::source_origin;

use crate::code::{Float, FunctionTypes, Program, Tag, Value};
use crate::number::bounds;
use crate::resolve::SymId;
use crate::types::Ty;
use crate::vm::{State, Timer, World};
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

pub(crate) fn require_drained(tasks: usize) -> Result<(), String> {
    if tasks != 0 {
        return Err(format!("存档不含任务栈，请先排空 {tasks} 个排队或挂起的任务"));
    }
    Ok(())
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 版本化磁盘存档数据。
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
        serde_json::to_string(self).unwrap().cmp(&serde_json::to_string(other).unwrap())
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

/// 读档成功后的报告与兼容告警。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoadReport {
    pub frame: u64,
    pub saved_mods: Vec<String>,
    pub dropped_tasks: usize,
    pub warnings: Vec<String>,
}

/// 所有可持久化 Faux 运行时值的无损编码表示。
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
        target: crate::core::Id,
        types: Vec<(String, crate::core::Ty)>,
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

// ---- 符号名双向查找 ----

fn record_name(code: &Program, id: SymId) -> Result<String, String> {
    if let Some(qualified) = code.qualified_names.get(&id) {
        return Ok(qualified.clone());
    }
    code.records
        .get(&id)
        .map(|info| info.name.clone())
        .ok_or_else(|| format!("未知的记录符号 {:?}", id))
}

fn enum_name(code: &Program, id: SymId) -> Result<String, String> {
    if let Some(qualified) = code.qualified_names.get(&id) {
        return Ok(qualified.clone());
    }
    code.enums
        .get(&id)
        .map(|(name, _)| name.clone())
        .ok_or_else(|| format!("未知的枚举符号 {:?}", id))
}

fn registry_name(code: &Program, id: SymId) -> Result<String, String> {
    if let Some(qualified) = code.qualified_names.get(&id) {
        return Ok(qualified.clone());
    }
    code.registries
        .iter()
        .find(|(sym, _)| *sym == id)
        .map(|(_, name)| name.clone())
        .ok_or_else(|| format!("未知的注册表符号 {:?}", id))
}

fn resource_name(code: &Program, id: SymId) -> String {
    code.qualified_names
        .get(&id)
        .cloned()
        .or_else(|| code.resources.iter().find(|(sym, _, _)| *sym == id).map(|(_, name, _)| name.clone()))
        .unwrap_or_else(|| format!("{id:?}"))
}

pub(crate) fn find_record(code: &Program, name: &str) -> Result<Option<SymId>, String> {
    let mut qualified_hits = code
        .records
        .keys()
        .copied()
        .filter(|id| code.qualified_names.get(id).is_some_and(|q| q == name));
    if let Some(id) = qualified_hits.next() {
        if qualified_hits.next().is_some() {
            return Err(format!("记录 `{name}` 存在重名歧义"));
        }
        return Ok(Some(id));
    }
    if name.contains('.') {
        return Ok(None);
    }
    let mut short_hits = code
        .records
        .iter()
        .filter(|(_, info)| info.name == name)
        .map(|(id, _)| *id);
    if let Some(id) = short_hits.next() {
        if short_hits.next().is_some() {
            return Err(format!("记录短名 `{name}` 存在歧义"));
        }
        return Ok(Some(id));
    }
    Ok(None)
}

fn find_enum(code: &Program, name: &str) -> Result<Option<SymId>, String> {
    let mut qualified_hits = code
        .enums
        .keys()
        .copied()
        .filter(|id| code.qualified_names.get(id).is_some_and(|q| q == name));
    if let Some(id) = qualified_hits.next() {
        if qualified_hits.next().is_some() {
            return Err(format!("枚举 `{name}` 存在重名歧义"));
        }
        return Ok(Some(id));
    }
    if name.contains('.') {
        return Ok(None);
    }
    let mut short_hits = code
        .enums
        .iter()
        .filter(|(_, (short, _))| short == name)
        .map(|(id, _)| *id);
    if let Some(id) = short_hits.next() {
        if short_hits.next().is_some() {
            return Err(format!("枚举短名 `{name}` 存在歧义"));
        }
        return Ok(Some(id));
    }
    Ok(None)
}

fn find_registry(code: &Program, name: &str) -> Result<Option<SymId>, String> {
    let mut qualified_hits = code
        .registries
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| code.qualified_names.get(id).is_some_and(|q| q == name));
    if let Some(id) = qualified_hits.next() {
        if qualified_hits.next().is_some() {
            return Err(format!("注册表 `{name}` 存在重名歧义"));
        }
        return Ok(Some(id));
    }
    if name.contains('.') {
        return Ok(None);
    }
    let mut short_hits = code
        .registries
        .iter()
        .filter(|(_, short)| short == name)
        .map(|(id, _)| *id);
    if let Some(id) = short_hits.next() {
        if short_hits.next().is_some() {
            return Err(format!("注册表短名 `{name}` 存在歧义"));
        }
        return Ok(Some(id));
    }
    Ok(None)
}

pub(crate) fn find_resource(code: &Program, name: &str) -> Result<Option<SymId>, String> {
    let mut qualified_hits = code
        .resources
        .iter()
        .map(|(id, _, _)| *id)
        .filter(|id| code.qualified_names.get(id).is_some_and(|q| q == name));
    if let Some(id) = qualified_hits.next() {
        if qualified_hits.next().is_some() {
            return Err(format!("资源 `{name}` 存在重名歧义"));
        }
        return Ok(Some(id));
    }
    // 泛型状态的短名本身可能含有点分类型参数，只按完整短名匹配。
    let mut short_hits = code
        .resources
        .iter()
        .filter(|(_, short, _)| short == name)
        .map(|(id, _, _)| *id);
    if let Some(id) = short_hits.next() {
        if short_hits.next().is_some() {
            return Err(format!("资源短名 `{name}` 存在歧义"));
        }
        return Ok(Some(id));
    }
    Ok(None)
}

// ---- 值编解码 ----

/// 将运行时 `Value` 无损编码为 `EncodedValue`。
pub fn encode_value(
    code: &Program,
    registries: &HashMap<SymId, Vec<(String, Value)>>,
    value: &Value,
) -> Result<EncodedValue, String> {
    Ok(match value {
        Value::Unit => EncodedValue::Unit,
        Value::Bool(b) => EncodedValue::Bool(*b),
        Value::Int(i) => EncodedValue::Int(i.to_string()),
        Value::Fix(raw) => EncodedValue::Fix(*raw),
        Value::Float(Float(f)) => EncodedValue::Float {
            bits: f.to_bits(),
            approx: f.is_finite().then_some(*f),
        },
        Value::Text(text) => EncodedValue::Text(text.clone()),
        Value::Entity(id) => EncodedValue::Entity(*id),
        Value::Id(registry, index) => {
            let reg_name = registry_name(code, *registry)?;
            let entry = registries
                .get(registry)
                .and_then(|entries| entries.get(*index as usize))
                .map(|(name, _)| name.clone())
                .ok_or_else(|| format!("注册表 `{reg_name}` 中不存在索引 {index}"))?;
            EncodedValue::Id { registry: reg_name, entry }
        }
        Value::Array(tag, items) => {
            let mut out = Vec::with_capacity(items.len());
            for (elem_tag, item) in items {
                out.push((elem_tag.0, encode_value(code, registries, item)?));
            }
            EncodedValue::Array { r#gen: tag.0, items: out }
        }
        Value::Tuple(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(encode_value(code, registries, item)?);
            }
            EncodedValue::Tuple(out)
        }
        Value::Optional(_, inner) => match inner {
            Some(v) => EncodedValue::Optional(Some(Box::new(encode_value(code, registries, v)?))),
            None => EncodedValue::Optional(None),
        },
        Value::Range(start, end) => EncodedValue::Range {
            start: Box::new(EncodedValue::Int(start.to_string())),
            end: Box::new(EncodedValue::Int(end.to_string())),
            inclusive: false,
        },
        Value::Map(tag, map) => {
            let mut entries = Vec::with_capacity(map.len());
            for (k, (_, v)) in map {
                entries.push((
                    encode_value(code, registries, k)?,
                    encode_value(code, registries, v)?,
                ));
            }
            EncodedValue::Map { r#gen: tag.0, entries }
        }
        Value::Set(set) => {
            let mut items = Vec::with_capacity(set.len());
            for item in set {
                items.push(encode_value(code, registries, item)?);
            }
            EncodedValue::Set { r#gen: 0, items }
        }
        Value::Record(sym, fields) => {
            let info = code
                .records
                .get(sym)
                .ok_or_else(|| format!("未知的记录类型 {:?}", sym))?;
            if info.fields.len() != fields.len() {
                return Err(format!(
                    "记录 `{}` 字段数量不一致：定义 {} 项，实际 {} 项",
                    info.name,
                    info.fields.len(),
                    fields.len()
                ));
            }
            let name = record_name(code, *sym)?;
            let mut encoded_fields = Vec::with_capacity(fields.len());
            for (field_name, field_value) in info.fields.iter().zip(fields) {
                encoded_fields.push((
                    field_name.clone(),
                    encode_value(code, registries, field_value)?,
                ));
            }
            EncodedValue::Record { name, fields: encoded_fields }
        }
        Value::Variant(sym, index, args) => {
            let (short, variants) = code
                .enums
                .get(sym)
                .ok_or_else(|| format!("未知的枚举类型 {:?}", sym))?;
            let variant = variants
                .get(*index as usize)
                .ok_or_else(|| format!("枚举 `{short}` 不存在变体下标 {index}"))?
                .clone();
            let name = enum_name(code, *sym)?;
            let mut encoded_args = Vec::with_capacity(args.len());
            for arg in args {
                encoded_args.push(encode_value(code, registries, arg)?);
            }
            EncodedValue::Variant { origin: None, enum_name: name, variant, args: encoded_args }
        }
        Value::Function { target, types, captures } => {
            let mut encoded_captures = Vec::with_capacity(captures.len());
            for capture in captures {
                encoded_captures.push(encode_value(code, registries, capture)?);
            }
            EncodedValue::Function {
                origin: code.closure_origin.clone(),
                target: target.clone(),
                types: types.0.clone(),
                captures: encoded_captures,
            }
        }
        Value::Place(_) => return Err("无法持久化运行时位置引用 (Place)".into()),
        Value::Iter(_) => return Err("无法持久化运行时迭代器 (Iter)".into()),
        Value::Snapshot(_) => return Err("无法在存档中嵌套持久化世界快照 (Snapshot)".into()),
        Value::Wide(_) | Value::Exact(_) => return Err("无法持久化中间数值状态".into()),
    })
}

/// 将 `EncodedValue` 解码为当前 `Program` 下的运行时 `Value`。
pub fn decode_value(
    code: &Program,
    registries: &HashMap<SymId, Vec<(String, Value)>>,
    encoded: &EncodedValue,
) -> Result<Value, String> {
    let mut warnings = Vec::new();
    let mut max_tag = 0;
    decode_value_inner(code, registries, encoded, &mut warnings, &mut max_tag)
}

/// 将 `EncodedValue` 解码为运行时 `Value`，并收集模组卸载等兼容性告警。
pub fn decode_value_with_warnings(
    code: &Program,
    registries: &HashMap<SymId, Vec<(String, Value)>>,
    encoded: &EncodedValue,
    warnings: &mut Vec<String>,
) -> Result<Value, String> {
    let mut max_tag = 0;
    decode_value_inner(code, registries, encoded, warnings, &mut max_tag)
}

fn decode_value_inner(
    code: &Program,
    registries: &HashMap<SymId, Vec<(String, Value)>>,
    encoded: &EncodedValue,
    warnings: &mut Vec<String>,
    max_tag: &mut u64,
) -> Result<Value, String> {
    Ok(match encoded {
        EncodedValue::Unit => Value::Unit,
        EncodedValue::Bool(b) => Value::Bool(*b),
        EncodedValue::Int(text) => {
            let parsed = text
                .parse::<i128>()
                .map_err(|_| format!("无法解析 128 位整数 `{text}`"))?;
            Value::Int(parsed)
        }
        EncodedValue::Fix(raw) => Value::Fix(*raw),
        EncodedValue::Float { bits, .. } => Value::Float(Float(f64::from_bits(*bits))),
        EncodedValue::Text(text) => Value::Text(text.clone()),
        EncodedValue::Entity(id) => Value::Entity(*id),
        EncodedValue::Id { registry, entry } => {
            let sym = find_registry(code, registry)?
                .ok_or_else(|| format!("当前程序中不存在注册表 `{registry}`"))?;
            let entries = registries
                .get(&sym)
                .ok_or_else(|| format!("注册表 `{registry}` 尚未初始化"))?;
            let index = entries
                .iter()
                .position(|(name, _)| name == entry)
                .ok_or_else(|| format!("注册表 `{registry}` 中找不到条目 `{entry}`"))?;
            Value::Id(sym, index as u32)
        }
        EncodedValue::Array { r#gen, items } => {
            *max_tag = (*max_tag).max(*r#gen);
            let mut decoded = Vec::with_capacity(items.len());
            for (elem_tag, item) in items {
                *max_tag = (*max_tag).max(*elem_tag);
                decoded.push((
                    Tag(*elem_tag),
                    decode_value_inner(code, registries, item, warnings, max_tag)?,
                ));
            }
            Value::Array(Tag(*r#gen), decoded)
        }
        EncodedValue::Tuple(items) => {
            let mut decoded = Vec::with_capacity(items.len());
            for item in items {
                decoded.push(decode_value_inner(code, registries, item, warnings, max_tag)?);
            }
            Value::Tuple(decoded)
        }
        EncodedValue::Optional(inner) => match inner {
            Some(v) => Value::Optional(
                Tag::default(),
                Some(Box::new(decode_value_inner(
                    code, registries, v, warnings, max_tag,
                )?)),
            ),
            None => Value::Optional(Tag::default(), None),
        },
        EncodedValue::Range { start, end, inclusive } => {
            let Value::Int(s) = decode_value_inner(code, registries, start, warnings, max_tag)? else {
                return Err("Range 起点必须是整数".into());
            };
            let Value::Int(e) = decode_value_inner(code, registries, end, warnings, max_tag)? else {
                return Err("Range 终点必须是整数".into());
            };
            let end_exclusive = if *inclusive {
                e.checked_add(1).ok_or_else(|| "闭区间 Range 终点溢出 i128".to_string())?
            } else {
                e
            };
            Value::Range(s, end_exclusive)
        }
        EncodedValue::Map { r#gen, entries } => {
            *max_tag = (*max_tag).max(*r#gen);
            let mut map = BTreeMap::new();
            for (k, v) in entries {
                let key = decode_value_inner(code, registries, k, warnings, max_tag)?;
                let val = decode_value_inner(code, registries, v, warnings, max_tag)?;
                if map.insert(key, (Tag::default(), val)).is_some() {
                    return Err("Map 存档中存在重复键".into());
                }
            }
            Value::Map(Tag(*r#gen), map)
        }
        EncodedValue::Set { r#gen, items } => {
            *max_tag = (*max_tag).max(*r#gen);
            let mut set = BTreeSet::new();
            for item in items {
                let val = decode_value_inner(code, registries, item, warnings, max_tag)?;
                set.insert(val);
            }
            Value::Set(set)
        }
        EncodedValue::Record { name, fields } => {
            let sym = find_record(code, name)?
                .ok_or_else(|| format!("当前程序中不存在记录类型 `{name}`"))?;
            let info = &code.records[&sym];
            let mut by_name: HashMap<&str, &EncodedValue> = HashMap::with_capacity(fields.len());
            for (field_name, field_value) in fields {
                if by_name.insert(field_name.as_str(), field_value).is_some() {
                    return Err(format!("记录 `{name}` 存在重复字段 `{field_name}`"));
                }
                if !info.fields.iter().any(|known| known == field_name) {
                    warnings.push(format!(
                        "记录 `{}` 中的扩展字段 `{field_name}` 在当前程序中未定义，已跳过",
                        info.name
                    ));
                }
            }
            let field_types = code.field_types.get(&sym);
            let mut decoded_fields = Vec::with_capacity(info.fields.len());
            for (index, field_name) in info.fields.iter().enumerate() {
                let raw = by_name
                    .get(field_name.as_str())
                    .ok_or_else(|| format!("记录 `{}` 缺少必需字段 `{field_name}`", info.name))?;
                let val = decode_value_inner(code, registries, raw, warnings, max_tag)?;
                if let Some(ty) = field_types.and_then(|tys| tys.get(index)) {
                    validate_value_type(code, &val, ty, &format!("{}.{field_name}", info.name))?;
                }
                decoded_fields.push(val);
            }
            Value::Record(sym, decoded_fields)
        }
        EncodedValue::Variant { origin, enum_name: name, variant, args } if name.starts_with("$fn:") => {
            return closure::execution(code, registries, origin, name, variant, args, warnings, max_tag);
        }
        EncodedValue::Variant { enum_name: name, variant, args, .. } => {
            let sym = find_enum(code, name)?
                .ok_or_else(|| format!("当前程序中不存在枚举类型 `{name}`"))?;
            let (short, variants) = &code.enums[&sym];
            let index = variants
                .iter()
                .position(|known| known == variant)
                .ok_or_else(|| format!("枚举 `{short}` 中不存在变体 `{variant}`"))?;
            // 执行形把多参数和单个元组参数存为同一种展开布局。只在声明
            // 恰好是单个元组时按元素校验，之后还原为源码调用所需的一项。
            let declared = code.payload_types.get(&sym).and_then(|all| all.get(index));
            let (payload_tys, pack_tuple) = match declared.map(Vec::as_slice) {
                Some([Ty::Tuple(items)]) if args.len() > 1 && args.len() == items.len() =>
                    (Some(items.as_slice()), true),
                types => (types, false),
            };
            if let Some(tys) = payload_tys
                && tys.len() != args.len()
            {
                return Err(format!(
                    "枚举变体 `{short}.{variant}` 参数数量不匹配：需要 {} 项，实际 {} 项",
                    tys.len(),
                    args.len()
                ));
            }
            let mut decoded_args = Vec::with_capacity(args.len());
            for (i, arg) in args.iter().enumerate() {
                let val = decode_value_inner(code, registries, arg, warnings, max_tag)?;
                if let Some(ty) = payload_tys.and_then(|tys| tys.get(i)) {
                    validate_value_type(code, &val, ty, &format!("{short}.{variant}[{i}]"))?;
                }
                decoded_args.push(val);
            }
            if pack_tuple {
                decoded_args = vec![Value::Tuple(decoded_args)];
            }
            Value::Variant(sym, index as u32, decoded_args)
        }
        EncodedValue::Function { origin, target, types, captures } => {
            // 旧源码 v1 仅含目标、实参和捕获；执行形从未写过缺来源的 Function。
            if origin.is_some() && origin != &code.closure_origin {
                return Err(format!("函数值 `{}::{}` 的程序版本不匹配", target.pkg, target.key_name()));
            }
            let signature = closure::signature(code, target, types, None)?;
            if captures.len() != signature.captures.len() {
                return Err(format!("函数值 `{}::{}` 的捕获数量不符", target.pkg, target.key_name()));
            }
            let mut decoded_captures = Vec::with_capacity(captures.len());
            for (index, (capture, ty)) in captures.iter().zip(&signature.captures).enumerate() {
                let value = decode_value_inner(code, registries, capture, warnings, max_tag)?;
                validate_value_type(code, &value, ty, &format!("{}.capture{index}", target.key_name()))?;
                decoded_captures.push(value);
            }
            Value::Function {
                target: target.clone(),
                types: FunctionTypes(types.clone()),
                captures: decoded_captures,
            }
        }
    })
}

pub(crate) fn validate_value_type(code: &Program, value: &Value, ty: &Ty, context: &str) -> Result<(), String> {
    match ty {
        Ty::Int { bits, signed } => match value {
            Value::Int(v) => {
                let (low, high) = bounds(*bits, *signed);
                if (*v) < low || (*v) > high {
                    return Err(format!("`{context}` 的整数值 {v} 超出 `{ty}` 范围"));
                }
            }
            _ => return Err(format!("`{context}` 期望类型 `{ty}`")),
        },
        Ty::Wrap(inner) | Ty::Sat(inner) => validate_value_type(code, value, inner, context)?,
        Ty::Fix => {
            if !matches!(value, Value::Fix(_)) {
                return Err(format!("`{context}` 期望定点数 `fix`"));
            }
        }
        Ty::F32 | Ty::F64 => {
            if !matches!(value, Value::Float(_)) {
                return Err(format!("`{context}` 期望浮点数 `{ty}`"));
            }
        }
        Ty::Bool => {
            if !matches!(value, Value::Bool(_)) {
                return Err(format!("`{context}` 期望布尔值 `bool`"));
            }
        }
        Ty::Text => {
            if !matches!(value, Value::Text(_)) {
                return Err(format!("`{context}` 期望文本 `Text`"));
            }
        }
        Ty::Unit => {
            if !matches!(value, Value::Unit) {
                return Err(format!("`{context}` 期望单位值 `()`"));
            }
        }
        Ty::Entity => {
            if !matches!(value, Value::Entity(_)) {
                return Err(format!("`{context}` 期望实体 `Entity`"));
            }
        }
        Ty::Id(reg) => match value {
            Value::Id(actual, _) if actual == reg => {}
            _ => return Err(format!("`{context}` 期望匹配的注册表编号")),
        },
        Ty::Record(id) => match value {
            Value::Record(actual, fields) if actual == id && fields.len() == code.field_types[id].len() => {
                for (field, ty) in fields.iter().zip(&code.field_types[id]) {
                    validate_value_type(code, field, ty, context)?;
                }
            }
            // 空字段外部结构（如 Color、SaveSlot）允许承载外壳不透明值。
            _ if code.records[id].opaque => {}
            _ => return Err(format!("`{context}` 期望记录 `{}`", code.records[id].name)),
        },
        Ty::Enum(id) => match value {
            Value::Variant(actual, tag, args) if actual == id => {
                let types = code.payload_types[id].get(*tag as usize)
                    .filter(|types| types.len() == args.len())
                    .ok_or_else(|| format!("`{context}` 的枚举分支或参数数量错误"))?;
                for (arg, ty) in args.iter().zip(types) {
                    validate_value_type(code, arg, ty, context)?;
                }
            }
            _ => return Err(format!("`{context}` 期望枚举 `{}`", code.enums[id].0)),
        },
        Ty::Array(inner) => match value {
            Value::Array(_, items) => {
                for (_, item) in items {
                    validate_value_type(code, item, inner, context)?;
                }
            }
            _ => return Err(format!("`{context}` 期望数组")),
        },
        Ty::FixedArray(inner, len) => match value {
            Value::Array(_, items) => {
                if let Ty::Length(expected) = &**len
                    && items.len() as u64 != *expected
                {
                    return Err(format!(
                        "`{context}` 期望定长数组长度 {expected}，实际 {}",
                        items.len()
                    ));
                }
                for (_, item) in items {
                    validate_value_type(code, item, inner, context)?;
                }
            }
            _ => return Err(format!("`{context}` 期望定长数组")),
        },
        Ty::Tuple(tys) => match value {
            Value::Tuple(items) if items.len() == tys.len() => {
                for (item, item_ty) in items.iter().zip(tys) {
                    validate_value_type(code, item, item_ty, context)?;
                }
            }
            _ => return Err(format!("`{context}` 期望长度为 {} 的元组", tys.len())),
        },
        Ty::Optional(inner) => match value {
            Value::Optional(_, None) => {}
            Value::Optional(_, Some(v)) => validate_value_type(code, v, inner, context)?,
            _ => return Err(format!("`{context}` 期望可选值")),
        },
        Ty::Map(k_ty, v_ty) | Ty::OrderedMap(k_ty, v_ty) => match value {
            Value::Map(_, map) => {
                for (k, (_, v)) in map {
                    validate_value_type(code, k, k_ty, context)?;
                    validate_value_type(code, v, v_ty, context)?;
                }
            }
            _ => return Err(format!("`{context}` 期望映射")),
        },
        Ty::Set(elem_ty) => match value {
            Value::Set(set) => {
                for item in set {
                    validate_value_type(code, item, elem_ty, context)?;
                }
            }
            _ => return Err(format!("`{context}` 期望集合")),
        },
        Ty::Range(_) => {
            if !matches!(value, Value::Range(_, _)) {
                return Err(format!("`{context}` 期望区间 `Range`"));
            }
        }
        Ty::Function { .. } => {
            let Value::Function { target, types, .. } = value else {
                return Err(format!("`{context}` 期望函数值"));
            };
            closure::signature(code, target, &types.0, Some(ty))?;
        }
        Ty::Length(_)
        | Ty::NumericConst(..)
        | Ty::Param(_)
        | Ty::Associated(..)
        | Ty::Var(_)
        | Ty::Never
        | Ty::Error => {}
    }
    Ok(())
}

// ---- 状态快照与恢复 ----

/// 与执行形的专化入口共用声明顺序和实参表示。形参改名不改变入口。
fn specialized_name(name: &str, types: &[(String, crate::core::Ty)]) -> String {
    if types.is_empty() {
        return name.to_owned();
    }
    let args: Vec<_> = types.iter().map(|(_, ty)| ty).collect();
    format!("{name}#{}", serde_json::json!(args))
}

/// 捕获当前运行状态为版本化 `SaveData`。
pub fn capture_snapshot(
    code: &Program,
    registries: &HashMap<SymId, Vec<(String, Value)>>,
    state: &State,
) -> Result<SaveData, String> {
    let mut resources = Vec::with_capacity(code.resources.len());
    for (id, _, _) in &code.resources {
        if code.transient.contains(id) { continue; }
        let val = state
            .world
            .resources
            .get(id)
            .ok_or_else(|| format!("缺少运行时资源 `{}`", resource_name(code, *id)))?;
        resources.push(SavedResource {
            name: resource_name(code, *id),
            value: encode_value(code, registries, val)?,
        });
    }

    // BTreeMap 保证按稳定实体 id 升序排列。
    let mut entities = Vec::with_capacity(state.world.entities.len());
    for (&entity_id, comps) in &state.world.entities {
        let mut saved_components = Vec::with_capacity(comps.len());
        for (&comp_sym, (install, value)) in comps {
            saved_components.push(SavedComponent {
                name: record_name(code, comp_sym)?,
                install: *install,
                value: encode_value(code, registries, value)?,
            });
        }
        saved_components.sort_by(|a, b| a.name.cmp(&b.name));
        entities.push(SavedEntity { id: entity_id, components: saved_components });
    }

    let mut timers = Vec::with_capacity(state.timers.len());
    for timer in &state.timers {
        let func = code
            .funcs
            .get(timer.func)
            .ok_or_else(|| format!("定时器引用了未知函数索引 {}", timer.func))?;
        let mut encoded_args = Vec::with_capacity(timer.args.len());
        for arg in &timer.args {
            encoded_args.push(encode_value(code, registries, arg)?);
        }
        timers.push(SavedTimer {
            due_frame: timer.due,
            func: specialized_name(&func.name, &timer.types),
            args: encoded_args,
            metered: timer.metered,
        });
    }

    Ok(SaveData {
        version: SAVE_FORMAT_VERSION,
        frame: state.frame,
        mods: code.mods.clone(),
        born: state.world.born,
        installs: state.world.installs,
        tags: state.world.tags,
        resources,
        entities,
        timers,
        dropped_tasks: state.tasks.len(),
    })
}

/// 将 `SaveData` 完整解码并校验为新的 `State`（纯函数，失败时不产生副作用）。
pub fn restore_state(
    code: &Program,
    registries: &HashMap<SymId, Vec<(String, Value)>>,
    save: &SaveData,
) -> Result<(State, LoadReport), String> {
    restore_with_defaults(code, registries, save, &BTreeMap::new())
}

pub(crate) fn restore_with_defaults(
    code: &Program,
    registries: &HashMap<SymId, Vec<(String, Value)>>,
    save: &SaveData,
    defaults: &BTreeMap<SymId, Value>,
) -> Result<(State, LoadReport), String> {
    if save.version != SAVE_FORMAT_VERSION {
        return Err(format!(
            "不支持的存档版本：{}（当前仅支持版本 {}）",
            save.version, SAVE_FORMAT_VERSION
        ));
    }

    let mut warnings = Vec::new();
    let mut max_tag = save.tags;

    if save.dropped_tasks > 0 {
        warnings.push(format!(
            "存档拍摄时有 {} 个挂起任务未持久化，读档后已丢弃",
            save.dropped_tasks
        ));
    }

    // 1. 恢复并校验全局资源。
    let mut restored_resources: BTreeMap<SymId, Value> = BTreeMap::new();
    for saved_res in &save.resources {
        let Some(sym) = find_resource(code, &saved_res.name)? else {
            warnings.push(format!(
                "存档中的资源 `{}` 在当前程序中不存在，已跳过",
                saved_res.name
            ));
            continue;
        };
        if code.transient.contains(&sym) {
            warnings.push(format!("忽略旧存档中的临时状态 `{}`", saved_res.name));
            continue;
        }
        if restored_resources.contains_key(&sym) {
            return Err(format!("存档中存在重复的资源 `{}`", saved_res.name));
        }
        let val = decode_value_inner(code, registries, &saved_res.value, &mut warnings, &mut max_tag)?;
        validate_value_type(code, &val, &code.state_types[&sym], &saved_res.name)?;
        restored_resources.insert(sym, val);
    }
    for (req_sym, _, _) in &code.resources {
        if code.transient.contains(req_sym) {
            let initial = defaults.get(req_sym).ok_or_else(|| format!("请用已初始化的会话恢复临时状态 `{}`", resource_name(code, *req_sym)))?;
            restored_resources.insert(*req_sym, initial.clone());
        }
        if !restored_resources.contains_key(req_sym) {
            return Err(format!(
                "存档缺少当前程序所需的资源 `{}`",
                resource_name(code, *req_sym)
            ));
        }
    }

    // 2. 恢复并校验实体与组件（严格保证 BirthKey 与 install 单调不复用）。
    let mut restored_entities: BTreeMap<u64, BTreeMap<SymId, (u64, Value)>> = BTreeMap::new();
    for saved_ent in &save.entities {
        if saved_ent.id == 0 || saved_ent.id > save.born {
            return Err(format!(
                "实体编号 {} 超出合法范围 1..={}",
                saved_ent.id, save.born
            ));
        }
        if restored_entities.contains_key(&saved_ent.id) {
            return Err(format!("存档中存在重复实体编号 {}", saved_ent.id));
        }
        let mut comps: BTreeMap<SymId, (u64, Value)> = BTreeMap::new();
        for saved_comp in &saved_ent.components {
            if saved_comp.install == 0 || saved_comp.install > save.installs {
                return Err(format!(
                    "实体 {} 的组件 `{}` 安装序号 {} 超出合法范围 1..={}",
                    saved_ent.id, saved_comp.name, saved_comp.install, save.installs
                ));
            }
            let Some(comp_sym) = find_record(code, &saved_comp.name)? else {
                warnings.push(format!(
                    "实体 {} 上的组件 `{}` 在当前程序中未定义，已跳过",
                    saved_ent.id, saved_comp.name
                ));
                continue;
            };
            if !code.records[&comp_sym].component {
                return Err(format!("记录 `{}` 不是组件类型", saved_comp.name));
            }
            if comps.contains_key(&comp_sym) {
                return Err(format!(
                    "实体 {} 上存在重复组件 `{}`",
                    saved_ent.id, saved_comp.name
                ));
            }
            let val =
                decode_value_inner(code, registries, &saved_comp.value, &mut warnings, &mut max_tag)?;
            match &val {
                Value::Record(val_sym, _) if *val_sym == comp_sym => {}
                _ => {
                    return Err(format!(
                        "实体 {} 的组件 `{}` 值类型与声明不匹配",
                        saved_ent.id, saved_comp.name
                    ));
                }
            }
            comps.insert(comp_sym, (saved_comp.install, val));
        }
        restored_entities.insert(saved_ent.id, comps);
    }

    // 3. 恢复定时动作。
    let mut restored_timers = Vec::with_capacity(save.timers.len());
    for saved_timer in &save.timers {
        if saved_timer.func.is_empty() {
            return Err("定时器目标函数名不能为空".into());
        }
        let name = saved_timer.func.split_once('#').map_or(saved_timer.func.as_str(), |(name, _)| name);
        let Some(func_idx) = code.funcs.iter().position(|f| f.name == name) else {
            warnings.push(format!(
                "定时器目标函数 `{}` 在当前程序中不存在，已取消",
                saved_timer.func
            ));
            continue;
        };
        let signatures = code.timer_signatures.get(&func_idx)
            .ok_or_else(|| format!("定时器目标 `{}` 不是可恢复的动作", saved_timer.func))?;
        let mut decoded_args = Vec::with_capacity(saved_timer.args.len());
        for arg in &saved_timer.args {
            decoded_args.push(decode_value_inner(code, registries, arg, &mut warnings, &mut max_tag)?);
        }
        // 早期源码存档仅有声明名。实参必须能唯一确定目标，不能按遍历顺序选。
        let signature = match signatures.as_slice() {
            [only] if saved_timer.func == name => only,
            _ if saved_timer.func == name => {
                let mut matching = signatures.iter().filter(|s| {
                    s.params.len() == decoded_args.len() && s.params.iter().zip(&decoded_args)
                        .all(|(ty, value)| validate_value_type(code, value, ty, name).is_ok())
                });
                match (matching.next(), matching.next()) {
                    (Some(one), None) => one,
                    _ => return Err(format!("无法唯一确定定时器动作 `{name}` 的泛型实参")),
                }
            }
            _ => signatures.iter()
                .find(|s| specialized_name(name, &s.types) == saved_timer.func)
                .ok_or_else(|| format!("无法唯一确定定时器动作 `{}` 的泛型实参", saved_timer.func))?,
        };
        let params = &signature.params;
        // 入队时已求出默认值。读档只检查实参，不调用当前版本的默认表达式。
        if params.len() != saved_timer.args.len() {
            return Err(format!(
                "定时器动作 `{}` 参数数量不匹配：需要 {} 项，实际 {} 项",
                saved_timer.func, params.len(), saved_timer.args.len()
            ));
        }
        for (index, (value, ty)) in decoded_args.iter().zip(params).enumerate() {
            validate_value_type(code, value, ty, &format!("{}[{index}]", saved_timer.func))?;
        }
        restored_timers.push(Timer {
            due: saved_timer.due_frame,
            func: func_idx,
            args: decoded_args,
            metered: saved_timer.metered,
            types: signature.types.clone(),
        });
    }

    let state = State {
        world: World {
            entities: restored_entities,
            born: save.born,
            installs: save.installs,
            tags: max_tag,
            resources: restored_resources,
        },
        tasks: Vec::new(),
        timers: restored_timers,
        frame: save.frame,
    };

    let report = LoadReport {
        frame: save.frame,
        saved_mods: save.mods.clone(),
        dropped_tasks: save.dropped_tasks,
        warnings,
    };

    Ok((state, report))
}

// ---- 安全沙盒路径解析与原子文件读写 ----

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
///
/// - 拒绝空槽名、`.`、`..`、绝对路径、盘符前缀、反斜杠 `\`、控制字符及末段以 `.` 开头；
/// - 规范化 `save_dir`（要求 `save_dir` 已存在且为目录）；
/// - 逐级检查目标路径下所有已存在祖先与目标文件自身，**拒绝任何符号链接**；
/// - 验证最近已存在祖先经 `canonicalize()` 后严格位于 `canonical_save_dir` 内部。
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
                    return Err(format!(
                        "存档路径中存在非目录项 `{}`",
                        current.display()
                    ));
                }
                if index == last_index && meta.is_dir() {
                    return Err(format!(
                        "目标存档路径 `{}` 是一个目录",
                        current.display()
                    ));
                }
                let canonical_cur = std::fs::canonicalize(&current)
                    .map_err(|e| format!("无法校验存档路径 `{}`：{e}", current.display()))?;
                if !canonical_cur.starts_with(&canonical_root) {
                    return Err(format!(
                        "拒绝沙盒外路径 `{}`",
                        current.display()
                    ));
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
pub(crate) fn write_slot_to_dir(
    save_dir: &Path,
    slot: &str,
    save: &SaveData,
) -> Result<PathBuf, String> {
    // 先验证槽名语法，避免非法槽名触发创建目录。
    let segments = parse_slot_segments(slot)?;
    require_drained(save.dropped_tasks)?;

    if !save_dir.exists() {
        std::fs::create_dir_all(save_dir)
            .map_err(|e| format!("无法创建存档目录 `{}`：{e}", save_dir.display()))?;
    }

    let target = resolve_save_path(save_dir, slot)?;
    let canonical_root = std::fs::canonicalize(save_dir)
        .map_err(|e| format!("无法规范化存档目录 `{}`：{e}", save_dir.display()))?;

    // 按需逐级创建相对子目录，并确保每级非符号链接且严格位于沙盒内。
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

    // 写盘前再复核一次目标路径本身不是符号链接。
    if let Ok(meta) = std::fs::symlink_metadata(&target)
        && (meta.file_type().is_symlink() || meta.is_dir())
    {
        return Err(format!("目标存档路径 `{}` 是符号链接或目录，拒绝写入", target.display()));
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

    let bytes = serde_json::to_vec_pretty(save)
        .map_err(|e| format!("序列化存档 JSON 失败：{e}"))?;

    crate::document::save_depth(&bytes, "存档")?;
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
            // Windows 上目标已存在时 rename 可能失败：使用备份回滚式安全替换，确保不丢失旧存档。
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
    let save: SaveData = crate::document::decode_save(text.as_bytes(), "存档")
        .map_err(|e| format!("存档文件 `{}` JSON 格式损坏：{e}", path.display()))?;
    if save.version != SAVE_FORMAT_VERSION {
        return Err(format!(
            "不支持的存档格式版本：{}（当前仅支持版本 {}）",
            save.version, SAVE_FORMAT_VERSION
        ));
    }
    Ok(save)
}
