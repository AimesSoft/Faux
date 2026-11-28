use super::*;
use serde::{Deserializer, Serializer, de::Error};
#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Key {
    Int(i32),
    Bytes(Rc<[u8]>),
}
impl From<i32> for Key {
    fn from(value: i32) -> Self {
        Self::Int(value)
    }
}
impl Key {
    /// 把当前会话的注册表条目编号编码成映射键。条目域按规范身份排序，
    /// 翻转符号位使完整 `u32` 范围的排序在 `Int` 键中保持不变。
    /// 此编码只用于注册表键布局；存档时须还原规范身份。
    pub fn registry(id: Id) -> Self {
        Self::Int((id ^ (1 << 31)) as i32)
    }
    /// 在已知键布局为注册表编号时还原会话内编号。普通整数键不带类型标签，
    /// 调用者须按布局区分；随后用对应会话的条目域还原规范身份。
    pub fn registry_id(&self) -> Option<Id> {
        match self {
            Self::Int(value) => Some((*value as u32) ^ (1 << 31)),
            Self::Bytes(_) => None,
        }
    }
    pub fn text(text: &str) -> Self {
        Self::Bytes(Rc::from(text.as_bytes()))
    }
    pub fn unsigned(word: u64) -> Self {
        Self::Bytes(Rc::from(word.to_be_bytes()))
    }
    pub fn signed(word: i64) -> Self {
        Self::unsigned((word as u64) ^ (1 << 63))
    }
    pub fn float(word: f64) -> Self {
        let bits = word.to_bits();
        Self::unsigned(if bits >> 63 != 0 {
            !bits
        } else {
            bits ^ (1 << 63)
        })
    }
    pub fn tuple(parts: &[Self]) -> Self {
        let mut bytes = Vec::new();
        for part in parts {
            let signed;
            let data = match part {
                Self::Int(value) => {
                    signed = ((*value as u32) ^ (1 << 31)).to_be_bytes();
                    &signed[..]
                }
                Self::Bytes(data) => data,
            };
            for &byte in data {
                bytes.extend_from_slice(&[1, byte])
            }
            bytes.push(0)
        }
        Self::Bytes(bytes.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_keys_preserve_unsigned_order() {
        let ids = [0, 1, i32::MAX as u32, 1 << 31, u32::MAX];
        let keys = ids.map(Key::registry);
        assert!(keys.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(keys.map(|key| key.registry_id().unwrap()), ids);
        assert_eq!(Key::text("base:item").registry_id(), None);
    }
}
impl Serialize for Key {
    fn serialize<T: Serializer>(&self, serializer: T) -> std::result::Result<T::Ok, T::Error> {
        match self {
            Self::Int(value) => serializer.serialize_i32(*value),
            Self::Bytes(bytes) => {
                use std::fmt::Write;
                let mut text = String::from("@");
                for byte in bytes.iter() {
                    write!(text, "{byte:02x}").unwrap()
                }
                serializer.serialize_str(&text)
            }
        }
    }
}
impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Int(i32),
            Text(String),
        }
        match Wire::deserialize(decoder)? {
            Wire::Int(value) => Ok(value.into()),
            Wire::Text(text) => {
                if let Ok(value) = text.parse::<i32>() {
                    return Ok(value.into());
                }
                let hex = text
                    .strip_prefix('@')
                    .ok_or_else(|| D::Error::custom("键缺类型前缀"))?;
                if !hex.is_ascii() || hex.len() % 2 != 0 {
                    return Err(D::Error::custom("键编码错误"));
                }
                let bytes = (0..hex.len())
                    .step_by(2)
                    .map(|start| {
                        u8::from_str_radix(&hex[start..start + 2], 16)
                            .map_err(|_| D::Error::custom("键编码错误"))
                    })
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                Ok(Self::Bytes(bytes.into()))
            }
        }
    }
}
