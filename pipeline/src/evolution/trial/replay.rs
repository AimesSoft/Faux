//! 分支只能读取记录。每个已消费的外部结果至多交付一次。
//! 业务结果、宿主故障都按调用顺序记录，不能用同名但实参不同的结果填补缺口。
use super::{Loaded, Release, Value};
use faux::core::Kind;
use faux_exec::{
    abi::Names,
    check::fits,
    external,
    reference::{ExternHandler, HostRequest},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recorded {
    entry: String,
    args: Vec<Value>,
    layout: Option<ReplayLayout>,
    result: Result<Value, String>,
}

/// 名义类型可保留布局名却改变枚举编号、成员来源或嵌套表示。
/// 旧记录或手写模拟可只给布局名。附带 schema 时必须与试验中的调用一致。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplayLayout {
    params: Vec<String>,
    result: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    schema: Option<String>,
}

impl ReplayLayout {
    fn matches(&self, params: &[String], result: &str) -> bool {
        self.params == params && self.result == result
    }
}

/// 每个版本生成一次。表中没有对定义、可执行程序或实例的引用。
pub struct ReplayLayouts(Names<Vec<ReplayLayout>>);

impl ReplayLayouts {
    pub fn new(loaded: &Loaded, release: Option<&Release>) -> Self {
        let layouts = external::overloads(&loaded.program)
            .into_iter()
            .map(|(name, signatures)| {
                let choices = signatures
                    .into_iter()
                    .map(|signature| {
                        let schema = release.and_then(|release| {
                            super::super::registration::external_schema(
                                loaded, release, &name, &signature,
                            )
                        });
                        ReplayLayout {
                            params: signature.params,
                            result: signature.result,
                            schema,
                        }
                    })
                    .collect();
                (name, choices)
            })
            .collect();
        Self(layouts)
    }

    pub fn choices(&self, entry: &str) -> &[ReplayLayout] {
        self.0.get(entry).map(Vec::as_slice).unwrap_or_default()
    }

    pub fn schema(&self, entry: &str, params: &[String], result: &str) -> Option<&str> {
        self.choices(entry)
            .iter()
            .find(|layout| layout.matches(params, result))?
            .schema
            .as_deref()
    }

    pub fn request(&self, item: &HostRequest) -> Value {
        let mut layout = item.layout();
        if let Some(schema) = self.schema(&item.call, &item.params, &item.result) {
            layout["schema"] = Value::String(schema.to_owned());
        }
        layout
    }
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

    /// 旧接口没有调用点信息，不能从记录反推当前执行的签名。
    pub fn handler(
        &self,
        loaded: &Loaded,
        unavailable: Arc<Mutex<Option<String>>>,
    ) -> ExternHandler {
        let signatures = external::signatures(&loaded.program);
        let handler = self.typed_handler(loaded, unavailable.clone());
        Arc::new(move |entry, args| {
            let Some(Some(signature)) = signatures.get(entry) else {
                let reason = format!("分支外调 {entry} 没有唯一的执行布局");
                *unavailable.lock().unwrap() = Some(reason.clone());
                return Some(Err(reason));
            };
            handler(
                external::Call {
                    name: entry,
                    params: &signature.params,
                    result: &signature.result,
                },
                args,
            )
        })
    }

    /// 只有记录严格匹配才前进。分支换版后必须按当前执行布局重新绑定。
    pub fn typed_handler(
        &self,
        loaded: &Loaded,
        unavailable: Arc<Mutex<Option<String>>>,
    ) -> external::TypedHandler<Value> {
        self.typed_handler_for(loaded, None, unavailable)
    }

    pub fn typed_handler_for(
        &self,
        loaded: &Loaded,
        release: Option<&Release>,
        unavailable: Arc<Mutex<Option<String>>>,
    ) -> external::TypedHandler<Value> {
        let records = self.0.clone();
        let signatures = ReplayLayouts::new(loaded, release);
        let mut layouts = loaded.program.config.layouts.clone();
        // fits 按实际值递归查表，包括映射键。空容器中没有要复制的资源。
        // 闭包绑定旧环境，唯一记录的所有权也不能从 JSON 恢复。普通 own 仍可重放。
        layouts.retain(|ty, _| {
            !ty.starts_with("$fn:")
                && !loaded
                    .linked
                    .decls
                    .get(ty)
                    .is_some_and(|d| d.kind == Kind::UniqueRecord)
        });
        Arc::new(move |site, args| {
            let entry = site.name;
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
            let choices = signatures.choices(entry);
            let Some(signature) = choices.iter().find(|s| s.matches(site.params, site.result))
            else {
                return fail(format!("分支外调 {entry} 没有匹配的执行布局"));
            };
            match &record.layout {
                Some(layout) if !layout.matches(site.params, site.result) => {
                    return fail(format!("分支外调 {entry} 与记录的参数或结果布局不符"));
                }
                Some(layout) if layout.schema.is_some() && layout.schema != signature.schema => {
                    return fail(format!("分支外调 {entry} 与记录的类型来源或传递布局不符"));
                }
                None if choices.len() != 1 => {
                    return fail(format!(
                        "分支外调 {entry} 没有唯一的执行布局，需要记录 layout"
                    ));
                }
                _ => {}
            }
            if args.len() != signature.params.len()
                || args
                    .iter()
                    .zip(&signature.params)
                    .any(|(v, t)| !fits(v, t, &layouts))
                || record
                    .result
                    .as_ref()
                    .is_ok_and(|value| !fits(value, &signature.result, &layouts))
            {
                return fail(format!("分支外调 {entry} 需要可复制且符合布局的重放值"));
            }
            Some(records.pop_front().unwrap().result)
        })
    }
}
