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
