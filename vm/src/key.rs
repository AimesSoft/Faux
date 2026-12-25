//! 语言的键值与运行时存储键的互换，字节码、原生运行时和存档共用这一份。
//!
//! 整数和注册表编号直接用整数键，其余布局用 [`faux_exec::key`] 的规范编码。

use faux_exec::{abi::Layout, key::Keys};
use faux_runtime as rt;
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub fn store(keys: Keys, ids: &rt::RuntimeIds, ty: &str, key: &Value) -> rt::Key {
    match keys.layout(ty) {
        Layout::I32 => rt::Key::Int(key.as_i64().unwrap() as i32),
        Layout::RegistryId(_) => rt::Key::registry(ids.entries.resolve(key.as_str().unwrap()).unwrap()),
        _ => rt::Key::Bytes(keys.encode(ty, key).into()),
    }
}

/// [`store`] 的反函数；存储键不属于这种布局时没有。
pub fn load(keys: Keys, ids: &rt::RuntimeIds, ty: &str, key: &rt::Key) -> Option<Value> {
    match (keys.layout(ty), key) {
        (Layout::I32, rt::Key::Int(key)) => Some(json!(key)),
        (Layout::RegistryId(entries), key @ rt::Key::Int(_)) => {
            let name = ids.entries.identity(key.registry_id()?)?;
            entries.iter().any(|entry| entry == name).then(|| json!(name))
        }
        (Layout::I32 | Layout::RegistryId(_), _) | (_, rt::Key::Int(_)) => None,
        (_, rt::Key::Bytes(bytes)) => keys.decode(ty, bytes),
    }
}

/// 表里的存储键换成语言的键，按键序。
pub fn sorted(keys: Keys, ids: &rt::RuntimeIds, ty: &str, mut stored: Vec<rt::Key>) -> Value {
    if let Layout::RegistryId(entries) = keys.layout(ty) {
        // 会话内编号的次序不是条目在注册表里的次序。
        let present: BTreeSet<_> = stored.iter().filter_map(rt::Key::registry_id).collect();
        let held = |name: &&String| ids.entries.resolve(name).is_some_and(|id| present.contains(&id));
        return entries.iter().filter(held).map(|name| json!(name)).collect();
    }
    stored.sort_unstable();
    stored.iter().map(|key| load(keys, ids, ty, key).unwrap()).collect()
}
