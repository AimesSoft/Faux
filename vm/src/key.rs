//! 语言的键值与运行时存储键的互换，字节码、原生运行时和存档共用这一份。
//!
//! 整数和注册表编号直接用整数键，其余布局用 [`faux_exec::key`] 的规范编码。

use faux_exec::{abi::Layout, ir::Config};
use faux_runtime as rt;
use serde_json::{Value, json};

pub fn store(cfg: &Config, ids: &rt::RuntimeIds, ty: &str, key: &Value) -> rt::Key {
    match &cfg.layouts[ty] {
        Layout::I32 => rt::Key::Int(key.as_i64().unwrap() as i32),
        Layout::RegistryId(_) => rt::Key::registry(ids.entries.resolve(key.as_str().unwrap()).unwrap()),
        _ => rt::Key::Bytes(cfg.keys().encode(ty, key).into()),
    }
}

/// [`store`] 的反函数；存储键不属于这种布局时没有。
pub fn load(cfg: &Config, ids: &rt::RuntimeIds, ty: &str, key: &rt::Key) -> Option<Value> {
    match (cfg.layouts.get(ty)?, key) {
        (Layout::I32, rt::Key::Int(key)) => Some(json!(key)),
        (Layout::RegistryId(entries), key @ rt::Key::Int(_)) => {
            let name = ids.entries.identity(key.registry_id()?)?;
            entries.iter().any(|entry| entry == name).then(|| json!(name))
        }
        (Layout::I32 | Layout::RegistryId(_), _) | (_, rt::Key::Int(_)) => None,
        (_, rt::Key::Bytes(bytes)) => cfg.keys().decode(ty, bytes),
    }
}
