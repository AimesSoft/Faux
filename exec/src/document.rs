//! 共享世界存档和检查点的 JSON 边界。两种执行器的值类型和版本核对仍然独立。
use serde::de::DeserializeOwned;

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

// 记录每层含 Record、内容、fields 和字段对，另有世界、实体及组件的外层包装。
pub fn save_depth(bytes: &[u8], kind: &str) -> Result<usize, String> {
    const LIMIT: usize = 4 * 256 + 16;
    let depth = json_depth(bytes);
    if depth > LIMIT {
        return Err(format!("{kind}嵌套超过 {LIMIT} 层"));
    }
    Ok(depth)
}

/// 只有已核对嵌套上限的深层数据才使用额外栈空间。始终校验尾随字节。
pub fn decode_save<T: DeserializeOwned + Send>(bytes: &[u8], kind: &str) -> Result<T, String> {
    let depth = save_depth(bytes, kind)?;
    if depth < 128 {
        return serde_json::from_slice(bytes).map_err(|e| e.to_string());
    }
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("faux-save".into())
            .stack_size(depth * 16 * 1024)
            .spawn_scoped(scope, || {
                let mut decoder = serde_json::Deserializer::from_slice(bytes);
                decoder.disable_recursion_limit();
                let data = T::deserialize(&mut decoder)?;
                decoder.end()?;
                Ok::<_, serde_json::Error>(data)
            })
            .map_err(|e| e.to_string())?
            .join()
            .map_err(|_| format!("{kind}解码异常退出"))?
            .map_err(|e| e.to_string())
    })
}
