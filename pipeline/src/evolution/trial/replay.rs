//! 分支只能读取记录。每个已消费的外部结果至多交付一次。
//! 业务结果、宿主故障都按调用顺序记录，不能用同名但实参不同的结果填补缺口。
use super::{Loaded, Value};
use faux_exec::{check::fits, external, reference::ExternHandler};
use serde::Deserialize;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recorded {
    entry: String,
    args: Vec<Value>,
    result: Result<Value, String>,
}

/// 原始 JSON 为有序的外部调用数组。副本共享同一消费位置。
#[derive(Clone, Default, Deserialize)]
#[serde(from = "VecDeque<Recorded>")]
pub struct Replay(Arc<Mutex<VecDeque<Recorded>>>);

impl From<VecDeque<Recorded>> for Replay {
    fn from(events: VecDeque<Recorded>) -> Self {
        Self(Arc::new(Mutex::new(events)))
    }
}

impl Replay {
    pub fn remaining(&self) -> usize {
        self.0.lock().unwrap().len()
    }

    /// 只有记录严格匹配才前进。分支换版后必须按当前执行布局重新绑定。
    pub fn handler(
        &self,
        loaded: &Loaded,
        unavailable: Arc<Mutex<Option<String>>>,
    ) -> ExternHandler {
        let records = self.0.clone();
        let signatures = external::signatures(&loaded.program);
        let layouts = loaded.program.config.layouts.clone();
        Arc::new(move |entry, args| {
            let fail = |reason: String| {
                *unavailable.lock().unwrap() = Some(reason.clone());
                Some(Err(reason))
            };
            let mut records = records.lock().unwrap();
            let Some(record) = records.front() else {
                return fail(format!("分支缺少 {entry} 的重放记录"));
            };
            if record.entry != entry || record.args != args {
                return fail(format!(
                    "分支调用 {entry} 与下一条记录 {} 的入口或实参不符",
                    record.entry
                ));
            }
            let Some(Some(signature)) = signatures.get(entry) else {
                return fail(format!("分支外调 {entry} 没有唯一的执行布局"));
            };
            // 内部函数值携带创建版本。即使布局完全相同也不能从记录重建旧环境。
            if args
                .iter()
                .zip(&signature.params)
                .any(|(v, t)| contains_function(&layouts, t, v))
                || record.result.as_ref().is_ok_and(|value| {
                    !fits(value, &signature.result, &layouts)
                        || contains_function(&layouts, &signature.result, value)
                })
            {
                return fail(format!("分支外调 {entry} 需要可复制且符合布局的重放值"));
            }
            Some(records.pop_front().unwrap().result)
        })
    }
}

fn contains_function(
    layouts: &faux_exec::abi::Names<faux_exec::abi::Layout>,
    ty: &str,
    value: &Value,
) -> bool {
    use faux_exec::abi::Layout;
    if ty.starts_with("$fn:") {
        return true;
    }
    match (&layouts[ty], value) {
        (Layout::Array(t) | Layout::FixedArray(t, _), Value::Array(values)) => {
            values.iter().any(|v| contains_function(layouts, t, v))
        }
        (Layout::Map(_, t), Value::Object(values)) => {
            values.values().any(|v| contains_function(layouts, t, v))
        }
        (Layout::Record(fields), Value::Object(values)) => fields
            .iter()
            .any(|(k, t)| contains_function(layouts, t, &values[k])),
        (Layout::Sum(tags), Value::Object(values)) => values
            .iter()
            .any(|(k, v)| contains_function(layouts, &tags[k], v)),
        _ => false,
    }
}
