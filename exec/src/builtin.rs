//! 逐位运算和文本码点转换的取值规则。各执行方式共用这一份。

use crate::ir::Builtin;
use serde_json::{Value, json};

/// 两个同类型整数逐位求与、或、异或。整数按无限长的二进制补码看待，结果总在原类型的范围里。
pub fn bitwise(builtin: Builtin, left: &Value, right: &Value) -> Value {
    if let (Some(left), Some(right)) = (left.as_i64(), right.as_i64()) {
        return json!(bitwise_words(builtin, left as u64, right as u64) as i64);
    }
    // 只有 `u64` 会超出 `i64`，这时两边都不是负数。
    json!(bitwise_words(builtin, left.as_u64().unwrap(), right.as_u64().unwrap()))
}

/// 规范字上的同一种运算：两边都是符号扩展或都是零扩展，结果也是。
pub fn bitwise_words(builtin: Builtin, left: u64, right: u64) -> u64 {
    match builtin {
        Builtin::BitAnd => left & right,
        Builtin::BitOr => left | right,
        Builtin::BitXor => left ^ right,
        _ => unreachable!("不是逐位运算"),
    }
}

/// 文本的 Unicode 码点，按先后排列。
pub fn codes(text: &Value) -> Value {
    json!(text.as_str().unwrap().chars().map(|code| code as i32).collect::<Vec<_>>())
}

/// 由码点拼成文本。不是合法码点的数换成 U+FFFD。
pub fn from_codes(codes: &Value) -> Value {
    json!(codes.as_array().unwrap().iter().map(|code| {
        code.as_u64().and_then(|code| u32::try_from(code).ok()).and_then(char::from_u32)
            .unwrap_or(char::REPLACEMENT_CHARACTER)
    }).collect::<String>())
}
