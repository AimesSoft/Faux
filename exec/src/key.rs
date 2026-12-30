//! 表键的规范编码：全系统唯一一份定义，表的次序、遍历和各后端的存储键都由它派生。
//!
//! 编码按布局逐层写出字节，字节的字典序就是语言规定的键序：
//! - 定宽的叶（整数、定点、浮点、布尔、实体、注册表编号）各占 8 个大端字节。有符号数翻转
//!   符号位，浮点按 IEEE 全序折成无符号数，注册表编号取条目在注册表里的位置；
//! - 文本是 UTF-8 字节，`0` 写成 `0 FF`，以 `0 0` 收尾；
//! - 记录和定长数组依次写各成员；和型先写分支的声明次序，再写载荷；
//! - 数组每个元素前写一个 `1`，以 `0` 收尾；表按键序依次写键和值，标记同数组。
//!
//! 每一部分都自带边界，所以编码可逆，也不会一个是另一个的前缀。

use crate::{abi::*, ir::Config, number::Number};
use serde_json::{Value, json};

/// 会话里解读键所需的布局和分支次序。
#[derive(Clone, Copy)]
pub struct Keys<'a> {
    layouts: &'a Names<Layout>,
    order: &'a Names<Vec<Id>>,
}

impl Config {
    pub fn keys(&self) -> Keys<'_> {
        Keys { layouts: &self.layouts, order: &self.order }
    }
}

/// 键在 JSON 对象里的名字：文本和注册表编号就是它本身，其余是紧凑的 JSON 文本。
pub fn name(key: &Value) -> Id {
    key.as_str().map_or_else(|| key.to_string(), Into::into)
}

pub(crate) fn parse(layouts: &Names<Layout>, ty: &str, name: &str) -> Option<Value> {
    let value = match layouts.get(ty)? {
        Layout::Text | Layout::RegistryId(_) => json!(name),
        _ => serde_json::from_str(name).ok()?,
    };
    (crate::check::fits(&value, ty, layouts) && self::name(&value) == name).then_some(value)
}

const SIGN: u64 = 1 << 63;

impl<'a> Keys<'a> {
    pub fn new(layouts: &'a Names<Layout>, order: &'a Names<Vec<Id>>) -> Self {
        Self { layouts, order }
    }

    pub fn layout(&self, ty: &str) -> &'a Layout {
        &self.layouts[ty]
    }

    /// 能不能作键。票据和世界快照没有值的次序，函数值的目标随会话变，都不行。
    pub fn sortable(&self, ty: &str) -> bool {
        let mut seen = std::collections::BTreeSet::new();
        let mut pending = vec![ty];
        while let Some(ty) = pending.pop() {
            if !seen.insert(ty) { continue; }
            if ty.starts_with("$fn:") { return false; }
            match self.layouts.get(ty) {
                None | Some(Layout::SaveTicket | Layout::Snapshot) => return false,
                Some(shape @ (Layout::Record(_) | Layout::Sum(_))) => pending.extend(shape.member_types().into_iter().map(String::as_str)),
                Some(Layout::Array(item) | Layout::FixedArray(item, _)) => pending.push(item),
                Some(Layout::Map(key, item)) => pending.extend([key.as_str(), item.as_str()]),
                Some(_) => {}
            }
        }
        true
    }

    /// [`name`] 的反函数；名字不是这种键的规范写法时没有。
    pub fn parse(&self, ty: &str, name: &str) -> Option<Value> {
        parse(self.layouts, ty, name)
    }

    pub fn encode(&self, ty: &str, value: &Value) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(ty, value, &mut out);
        out
    }

    fn write(&self, ty: &str, value: &Value, out: &mut Vec<u8>) {
        let layout = &self.layouts[ty];
        match layout {
            Layout::Text => {
                for &byte in value.as_str().unwrap().as_bytes() {
                    out.push(byte);
                    if byte == 0 { out.push(0xff); }
                }
                out.extend([0, 0]);
            }
            Layout::Record(fields) => for (field, ty) in fields { self.write(ty, &value[field], out) },
            Layout::Sum(arms) => {
                let (tag, data) = value.as_object().unwrap().iter().next().unwrap();
                out.extend((self.rank(ty, arms, tag) as u64).to_be_bytes());
                self.write(&arms[tag], data, out);
            }
            Layout::FixedArray(item, _) => for value in value.as_array().unwrap() { self.write(item, value, out) },
            Layout::Array(item) => {
                for value in value.as_array().unwrap() {
                    out.push(1);
                    self.write(item, value, out);
                }
                out.push(0);
            }
            Layout::Map(key, item) => {
                let mut rows: Vec<_> = value.as_object().unwrap().iter()
                    .map(|(name, value)| (self.encode(key, &self.parse(key, name).unwrap()), value)).collect();
                rows.sort_by(|left, right| left.0.cmp(&right.0));
                for (key, value) in rows {
                    out.push(1);
                    out.extend(key);
                    self.write(item, value, out);
                }
                out.push(0);
            }
            layout => out.extend(self.word(layout, value).to_be_bytes()),
        }
    }

    fn word(&self, layout: &Layout, value: &Value) -> u64 {
        match layout {
            Layout::Bool => value.as_bool().unwrap().into(),
            Layout::RegistryId(entries) => {
                let name = value.as_str().unwrap();
                entries.iter().position(|entry| entry == name).unwrap() as u64
            }
            layout => fold(layout, value.as_i64().map_or_else(|| value.as_u64().unwrap(), |value| value as u64)),
        }
    }

    /// 分支按声明次序排的位次。没有单独登记次序的和型，名字序就是声明次序。
    fn rank(&self, ty: &str, arms: &Names<Id>, tag: &str) -> usize {
        match self.order.get(ty) {
            Some(order) => order.iter().position(|name| name == tag),
            None => arms.keys().position(|name| name == tag),
        }.unwrap()
    }

    /// 还原 [`Self::encode`] 的编码；字节不是这种键的编码时没有。
    pub fn decode(&self, ty: &str, bytes: &[u8]) -> Option<Value> {
        let mut rest = bytes;
        let value = self.read(ty, &mut rest)?;
        rest.is_empty().then_some(value)
    }

    fn read(&self, ty: &str, rest: &mut &[u8]) -> Option<Value> {
        let byte = |rest: &mut &[u8]| { let (byte, tail) = rest.split_first()?; *rest = tail; Some(*byte) };
        let word = |rest: &mut &[u8]| { let (word, tail) = rest.split_first_chunk()?; *rest = tail; Some(u64::from_be_bytes(*word)) };
        Some(match self.layouts.get(ty)? {
            Layout::Text => {
                let mut text = vec![];
                loop {
                    match byte(rest)? {
                        0 => match byte(rest)? { 0 => break, 0xff => text.push(0), _ => return None },
                        byte => text.push(byte),
                    }
                }
                json!(String::from_utf8(text).ok()?)
            }
            Layout::Record(fields) => {
                let record = Value::Object(fields.iter()
                    .map(|(field, ty)| Some((field.clone(), self.read(ty, rest)?))).collect::<Option<_>>()?);
                if let Some(tags) = fields.variants() {
                    tags.get(usize::try_from(record["$tag"].as_u64()?).ok()?)?;
                }
                record
            }
            Layout::Sum(arms) => {
                let rank = usize::try_from(word(rest)?).ok()?;
                let tag = match self.order.get(ty) { Some(order) => order.get(rank)?, None => arms.keys().nth(rank)? };
                json!({tag: self.read(arms.get(tag)?, rest)?})
            }
            Layout::FixedArray(item, size) => Value::Array((0..*size).map(|_| self.read(item, rest)).collect::<Option<_>>()?),
            Layout::Array(item) => {
                let mut items = vec![];
                loop {
                    match byte(rest)? { 0 => break, 1 => items.push(self.read(item, rest)?), _ => return None }
                }
                Value::Array(items)
            }
            Layout::Map(key, item) => {
                let mut rows = serde_json::Map::new();
                loop {
                    match byte(rest)? {
                        0 => break,
                        1 => { rows.insert(name(&self.read(key, rest)?), self.read(item, rest)?); }
                        _ => return None,
                    }
                }
                Value::Object(rows)
            }
            Layout::Bool => match word(rest)? { 0 => json!(false), 1 => json!(true), _ => return None },
            Layout::RegistryId(entries) => json!(entries.get(usize::try_from(word(rest)?).ok()?)?),
            layout => {
                let bits = unfold(layout, word(rest)?);
                if signed(layout) { json!(bits as i64) } else { json!(bits) }
            }
        })
    }

    /// 表里的键，按键序。
    pub fn sorted(&self, ty: &str, rows: &serde_json::Map<String, Value>) -> Vec<Value> {
        let mut keys: Vec<_> = rows.keys().map(|name| {
            let key = self.parse(ty, name).unwrap();
            (self.encode(ty, &key), key)
        }).collect();
        keys.sort_by(|left, right| left.0.cmp(&right.0));
        keys.into_iter().map(|(_, key)| key).collect()
    }
}

fn signed(layout: &Layout) -> bool {
    matches!(layout, Layout::I32 | Layout::I64 | Layout::Number(Number::Fix | Number::Integer { signed: true, .. }))
}

/// 把一个定宽叶的字换成按无符号数排序的字。`word` 是值的位：有符号数符号扩展到 64 位。
pub fn fold(layout: &Layout, word: u64) -> u64 {
    match layout {
        Layout::Number(Number::F32) => { let word = word as u32; u64::from(if word >> 31 != 0 { !word } else { word | 1 << 31 }) }
        Layout::Number(Number::F64) => if word & SIGN != 0 { !word } else { word | SIGN },
        layout if signed(layout) => word ^ SIGN,
        _ => word,
    }
}

/// [`fold`] 的反函数。
pub fn unfold(layout: &Layout, word: u64) -> u64 {
    match layout {
        Layout::Number(Number::F32) => { let word = word as u32; u64::from(if word >> 31 != 0 { word ^ 1 << 31 } else { !word }) }
        Layout::Number(Number::F64) => if word & SIGN != 0 { word ^ SIGN } else { !word },
        layout if signed(layout) => word ^ SIGN,
        _ => word,
    }
}
