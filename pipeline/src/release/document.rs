//! 发布物和结构化编辑具有多层语法包装。先按字节检查嵌套，再使用原有 JSON
//! 类型映射。这里不改动数据的编码、字段顺序或版本摘要。
use super::Check;
use serde::de::DeserializeOwned;

const MAX_DEPTH: usize = 256;

fn nesting_error() -> String {
    format!("结构化文档嵌套超过 {MAX_DEPTH} 层")
}

// API 还可以直接收到 JSON 树。转换成强类型语法前，给编辑列表和
// 固定版本变更做同一项检查。depth 计入外层的封装。
pub(super) fn check_value(value: &serde_json::Value, depth: usize) -> Check<()> {
    use serde_json::Value;
    if depth >= MAX_DEPTH && (value.is_array() || value.is_object()) {
        return Err(nesting_error());
    }
    match value {
        Value::Object(fields) => {
            for child in fields.values() {
                check_value(child, depth + 1)?;
            }
        }
        Value::Array(items) => {
            for child in items {
                check_value(child, depth + 1)?;
            }
        }
        _ => (),
    }
    Ok(())
}

pub(super) fn depth(bytes: &[u8]) -> Check<usize> {
    let peak = json_depth(bytes);
    if peak > MAX_DEPTH {
        return Err(nesting_error());
    }
    Ok(peak)
}

/// 只量出 JSON 容器的嵌套，跳过字符串和转义。具体格式仍由各自的解码器校验。
pub fn json_depth(bytes: &[u8]) -> usize {
    let mut level = 0usize;
    let mut peak = 0;
    let mut string = false;
    let mut iter = bytes.iter();
    while let Some(&byte) = iter.next() {
        match byte {
            b'\\' if string => {
                iter.next();
            }
            b'"' => string = !string,
            b'[' | b'{' if !string => {
                level += 1;
                peak = peak.max(level);
            }
            b']' | b'}' if !string => level = level.saturating_sub(1),
            _ => (),
        }
    }
    peak
}

/// 读取发布物、变更或承载结构化编辑的 JSON 消息。超过默认 JSON 深度时
/// 只对此次解码使用预先核算的文档上限。语法、字段和尾随数据仍由 serde 校验。
pub fn decode_document<T: DeserializeOwned>(bytes: &[u8]) -> Check<T> {
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    if depth(bytes)? >= 128 {
        decoder.disable_recursion_limit();
    }
    let value = T::deserialize(&mut decoder).map_err(|e| e.to_string())?;
    decoder.end().map_err(|e| e.to_string())?;
    Ok(value)
}

/// 只修改工作中持有的文档副本。组合后的深度也必须允许下一步读取。
pub(crate) fn replace_property(
    document: &str,
    pointer: &str,
    value: &str,
) -> Check<serde_json::Value> {
    let mut copy = decode_document::<serde_json::Value>(document.as_bytes())?;
    let slot = copy
        .pointer_mut(pointer)
        .ok_or_else(|| format!("无此位置 {pointer}"))?;
    let replacement = decode_document(value.as_bytes())?;
    check_value(&replacement, pointer.bytes().filter(|&b| b == b'/').count())?;
    *slot = replacement;
    Ok(copy)
}

#[cfg(test)]
#[test]
fn replacing_a_document_part_preserves_escapes_types_and_the_depth_limit() {
    let document = r#"{"a/b":{"x~y":[null,true]}}"#;
    assert_eq!(
        replace_property(document, "/a~1b/x~0y/0", r#"{"tag":[1,2]}"#).unwrap(),
        serde_json::json!({"a/b":{"x~y":[{"tag":[1,2]},true]}})
    );
    assert_eq!(replace_property(document, "", "false").unwrap(), false);
    for path in ["/a", "/a~1b/x~0y/2", "/a~1b/x~0y/-"] {
        assert!(replace_property(document, path, "1").is_err());
    }
    assert!(replace_property(document, "", "1 2").is_err());
    let nested = |n| format!("{}null{}", "[".repeat(n), "]".repeat(n));
    assert!(replace_property("[null]", "/0", &nested(MAX_DEPTH - 1)).is_ok());
    assert!(replace_property("[null]", "/0", &nested(MAX_DEPTH)).is_err());
}
