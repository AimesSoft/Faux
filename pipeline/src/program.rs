//! std.program 只能读取本工作绑定的定义。回调把意图写入当前事务，绝不借用活实例。
mod observe;
mod services;
pub use services::io_methods;
pub(crate) use services::task_methods;
use crate::{
    evolution::{Children, Error, Migration},
    release::{Change, Release},
};
use faux_exec::{abi::Names, ir::Config, reference::ExternHandler};
pub use observe::{inspect, observe_field};
use serde_json::{
    Value as Json,
    Value::{Number, String as Text},
    json,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

/// 两种执行器只提供活实例的事实和采用入口。查询、构造、请求队列和结算在此共用。
pub trait LiveProgram {
    fn program(&self) -> Option<&Release>;
    fn inbox(&self) -> &Inbox;
    fn generation(&self) -> u64;
    fn state_revision(&self) -> u64;
    fn config(&self) -> &Config;
    fn roots(&self) -> (Names<Json>, BTreeMap<u64, Names<Json>>);
    fn execution(&self) -> (String, Json);
    fn backend(&self, entry: &str) -> &'static str;
    fn publish(
        &mut self,
        change: &Change,
        next: Release,
        migration: Migration,
    ) -> Result<(), Error>;
}

/// 名称和布局只描述本次查询的版本。不读取根值，不签发句柄、借用或闭包号。
pub fn root_index(instance: &impl LiveProgram, entities: BTreeMap<u64, Names<String>>) -> Json {
    let resources: BTreeMap<_, _> = instance
        .config()
        .resources
        .iter()
        .map(|(name, (ty, _))| (name, ty))
        .collect();
    let mut result = json!({"version":instance.program().map(Release::version),"generation":instance.generation(),
           "resources":resources,"entities":entities});
    if let Some(release) = instance.program() {
        release.stamp(&mut result);
    }
    result
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: u64,
    change: String,
    migration: Option<String>,
    #[serde(skip)]
    waiting: Children,
    #[serde(skip)]
    generation: u64,
    #[serde(skip)]
    discard_result: bool,
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mail {
    last: u64,
    pending: Vec<Request>,
    deferred: Vec<Request>,
    forget: Vec<u64>,
    results: BTreeMap<u64, Json>,
    #[serde(skip)]
    monitor: observe::Monitor,
}

/// 由实例独占，回调只共享内部队列。检查点不能写入未结算的请求或观察窗口。
#[derive(Default)]
pub struct Inbox(Arc<Mutex<Mail>>);

impl Inbox {
    fn mail(&self) -> std::sync::MutexGuard<'_, Mail> {
        self.0.lock().unwrap()
    }

    pub fn reset_observation(&mut self) {
        self.mail().monitor = Default::default();
    }

    pub fn checkpoint(&self) -> Result<Mail, Error> {
        let mail = self.mail();
        mail.check_quiescent()?;
        Ok(Mail {
            last: mail.last,
            results: mail.results.clone(),
            ..Mail::default()
        })
    }

    pub fn restore(&mut self, saved: Mail) -> Result<(), Error> {
        saved.check_quiescent()?;
        *self.mail() = saved;
        Ok(())
    }
}

impl Mail {
    fn check_quiescent(&self) -> Result<(), Error> {
        if !self.pending.is_empty() || !self.deferred.is_empty() || !self.forget.is_empty() {
            return Err(Error::Blocked(vec!["仍有未结算的变更请求".into()]));
        }
        if self.last > i64::MAX as u64 || self.results.keys().any(|id| *id == 0 || *id > self.last)
        {
            return Err(Error::Failed("变更请求序号与检查点不符".into()));
        }
        Ok(())
    }
}

fn decode<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, String> {
    crate::release::decode_document(text.as_bytes())
}

fn report(result: Result<Json, String>) -> Json {
    Text(result.unwrap_or_else(|e| json!({"error":e})).to_string())
}

fn build(program: &Release, edits: Json) -> Result<Json, String> {
    match program.preview_with_conflicts(&edits) {
        Ok((change, _)) => serde_json::to_value(change).map_err(|e| e.to_string()),
        Err(conflict) => Ok(conflict),
    }
}

pub fn bind(program: &Release, mailbox: &Inbox) -> Option<ExternHandler> {
    bind_with_frames(program, mailbox, Release::inline_map)
}

pub(crate) fn reference_frames(
    program: &Release,
    loaded: &crate::Loaded,
    region: &str,
) -> Result<Json, String> {
    program.selected_frames(
        loaded,
        region,
        "reference",
        &loaded.program.config.session,
        None,
    )
}

pub fn bind_reference(
    program: &Release,
    mailbox: &Inbox,
    loaded: Arc<crate::Loaded>,
) -> Option<ExternHandler> {
    bind_with_frames(program, mailbox, move |program, region| {
        reference_frames(program, &loaded, region)
    })
}

pub fn bind_with_frames(
    program: &Release,
    mailbox: &Inbox,
    frames: impl Fn(&Release, &str) -> Result<Json, String> + Send + Sync + 'static,
) -> Option<ExternHandler> {
    bind_with_queries(program, mailbox, frames, std::convert::identity)
}

pub fn bind_with_queries(
    program: &Release,
    mailbox: &Inbox,
    frames: impl Fn(&Release, &str) -> Result<Json, String> + Send + Sync + 'static,
    annotate: impl Fn(Json) -> Json + Send + Sync + 'static,
) -> Option<ExternHandler> {
    let module = program.modules().iter().find(|m| m.pkg == "std.program")?;
    let methods = module
        .decls
        .iter()
        .filter(|d| services::result_type(d).is_some())
        .map(|d| d.id.name.clone())
        .collect::<std::collections::BTreeSet<_>>();
    if methods.is_empty() {
        return None;
    }
    let program = program.clone();
    let mailbox = mailbox.0.clone();
    Some(Arc::new(move |name, args| {
        let op = name.strip_prefix("std.program::")?;
        if !methods.contains(op) {
            return None;
        }
        let value = match (op, args) {
            ("current_program", []) => Text(program.version().into()),
            ("direct_calls", [Text(owner), Text(target)]) => json!(program.direct_calls(owner, target)),
            ("inspect_definition", [Text(id)]) => report(
                program
                    .inspect(id)
                    .map(|value| mailbox.lock().unwrap().monitor.annotate(id, value))
                    .map(&annotate),
            ),
            ("inspect_frames", [Text(region)]) => report(frames(&program, region)),
            ("observe_field", [Text(id), Number(limit)]) => report(
                mailbox.lock().unwrap().monitor.request(
                    &program,
                    id,
                    limit
                        .as_u64()
                        .and_then(|n| usize::try_from(n).ok())
                        .unwrap_or(usize::MAX),
                ),
            ),
            ("quote_text", [value @ Text(_)]) => Text(value.to_string()),
            ("replace_property", [Text(document), Text(pointer), Text(value)]) => {
                report(crate::release::replace_property(document, pointer, value))
            }
            ("read_property", [Text(document), Text(pointer)]) => {
                match crate::release::read_property(document, pointer) {
                    Ok(Json::String(s)) => Text(s),
                    other => report(other),
                }
            }
            ("preview_edits", [Text(edits), Text(name)]) => report(decode(edits).map(|edits| {
                program.preview_report(&edits, name).unwrap_or_else(|data| data)
            })),
            ("build_change", [Text(edits)]) => {
                report(decode(edits).and_then(|e| build(&program, e)))
            }
            ("compose_changes", [Json::Array(documents)]) => report((|| {
                let changes = documents
                    .iter()
                    .map(|item| decode::<Change>(item.as_str().ok_or("需要变更文本")?))
                    .collect::<Result<Vec<_>, String>>()?;
                let (change, _) = program.preview_batch(&changes)?;
                serde_json::to_value(change).map_err(|e| e.to_string())
            })()),
            ("revise_definition", [Text(id), Text(body)]) => {
                report(decode::<Json>(body).and_then(|body| {
                    if !body.is_object() {
                        return Err("修订需要可编辑的结构化块".into());
                    }
                    build(&program, json!([{"revise":id,"body":body}]))
                }))
            }
            (
                "patch_integer",
                [
                    Text(id),
                    Text(target),
                    Text(key),
                    Text(operation),
                    Number(n),
                ],
            ) => report(build(
                &program,
                json!([{"patch":id,"target":target,"key":key,"op":operation,"value":n}]),
            )),
            ("analyze_change", [Text(text)]) => report(
                decode::<Change>(text)
                    .and_then(|change| program.derive(&change))
                    .map(|next| program.impact(&next)),
            ),
            ("request_adoption", [Text(text)]) | ("request_migration", [Text(text), Text(_)]) => {
                let migration = match args.get(1) {
                    Some(Text(steps)) => Some(steps.clone()),
                    _ => None,
                };
                let mut mail = mailbox.lock().unwrap();
                let Some(id) = mail.last.checked_add(1).filter(|n| *n <= i64::MAX as u64) else {
                    return Some(Err("请求编号耗尽".into()));
                };
                mail.last = id;
                mail.pending.push(Request {
                    id,
                    change: text.clone(),
                    migration,
                    ..Default::default()
                });
                json!(id)
            }
            ("adoption_result", [Number(n)]) => {
                let id = n.as_u64().unwrap_or(0);
                let mail = mailbox.lock().unwrap();
                let status = if mail
                    .pending
                    .iter()
                    .chain(&mail.deferred)
                    .any(|request| request.id == id && !request.discard_result)
                {
                    "Pending"
                } else {
                    "Unknown"
                };
                report(Ok(mail
                    .results
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| json!({"status":status}))))
            }
            ("forget_result", [Number(n)]) => {
                let mut mail = mailbox.lock().unwrap();
                if let Some(id) = n.as_u64().filter(|&id| id > 0 && id <= mail.last) {
                    mail.forget.push(id);
                }
                json!({})
            }
            _ => return None,
        };
        Some(Ok(value))
    }))
}

fn request(instance: &mut impl LiveProgram, request: Request) -> Result<(), Error> {
    if instance.generation() != request.generation {
        return Err(Error::Stale);
    }
    let change = decode::<Change>(&request.change).map_err(Error::Conflict)?;
    let current = instance
        .program()
        .ok_or_else(|| Error::Unavailable("没有完整发布物".into()))?;
    if change.base() != current.version() || change.project_revision() != current.project_revision()
    {
        return Err(Error::Stale);
    }
    let next = current.derive(&change).map_err(Error::Conflict)?;
    let migration = request
        .migration
        .as_deref()
        .map(decode::<Migration>)
        .transpose()
        .map_err(Error::Conflict)?
        .unwrap_or_default();
    instance.publish(&change, next, migration)
}

/// 一步中不同排队工作发出的变更分别等待自己的子树与恢复栈。
#[derive(Default)]
pub struct Segments {
    recorded: usize,
}

impl Segments {
    pub fn finish(&mut self, inbox: &Inbox, children: Children) {
        let mut mail = inbox.mail();
        for item in &mut mail.pending[self.recorded..] {
            item.waiting = children.clone();
        }
        self.recorded = mail.pending.len();
    }
}

pub enum Progress<'a> {
    Root {
        entry: &'a str,
        args: &'a [Json],
        suspended: bool,
        children: Children,
    },
    Step {
        suspended: bool,
    },
}

/// 发生故障时不发出任何请求。同一批中后来的请求也必须匹配原代次。
pub fn settle(instance: &mut impl LiveProgram, committed: bool, progress: Progress<'_>) {
    if instance.program().is_none() {
        return;
    }
    let requests = {
        let mut mail = instance.inbox().mail();
        let (root, suspended) = match &progress {
            Progress::Root {
                entry,
                args,
                suspended,
                ..
            } => (Some((*entry, *args)), *suspended),
            Progress::Step { suspended, .. } => (None, *suspended),
        };
        mail.monitor.finish(instance, committed, suspended, root);
        let mut pending = std::mem::take(&mut mail.pending);
        let forget = std::mem::take(&mut mail.forget);
        if !committed {
            return;
        }
        if let Progress::Root { children, .. } = progress {
            for item in &mut pending {
                item.waiting = children.clone();
            }
        }
        for item in &mut pending {
            item.generation = instance.generation();
        }
        mail.deferred.append(&mut pending);
        if !forget.is_empty() {
            let ids: std::collections::BTreeSet<_> = forget.into_iter().collect();
            for id in &ids {
                mail.results.remove(id);
            }
            // 释放结果不取消采用。仍在等子树的申请自己记住处置方式，结算后无需保留编号。
            for item in &mut mail.deferred {
                item.discard_result |= ids.contains(&item.id);
            }
        }
        mail.take_ready()
    };
    respond(instance, requests);
}

impl Mail {
    fn take_ready(&mut self) -> Vec<Request> {
        // 只等发起者自己的子树。其他工作的子树交由 adopt 检查，Blocked 不重试。
        let mut ready = Vec::new();
        let mut waiting = Vec::new();
        for item in std::mem::take(&mut self.deferred) {
            if item.waiting.pending() {
                waiting.push(item);
            } else {
                ready.push(item);
            }
        }
        self.deferred = waiting;
        ready
    }
}

/// 子任务退出后再次检查其根工作的完成条件。这里没有再次执行或提交业务工作。
pub fn finish_deferred(instance: &mut impl LiveProgram) {
    let requests = {
        let mut mail = instance.inbox().mail();
        if mail.deferred.is_empty() {
            return;
        }
        mail.take_ready()
    };
    respond(instance, requests);
}

fn respond(instance: &mut impl LiveProgram, requests: Vec<Request>) {
    for item in requests {
        let id = item.id;
        let discard = item.discard_result;
        let result = request(instance, item);
        if discard {
            continue;
        }
        let mut value = match result {
            Ok(()) => json!({"status":"Adopted","error":null}),
            Err(error) => {
                let mut value = error.diagnostic();
                // 采用协议把执行故障和取消都归入 Failed，保留具体故障位置。
                if matches!(error, Error::Fault(_) | Error::Cancelled) {
                    value["status"] = json!("Failed");
                }
                value
            }
        };
        value["id"] = json!(id);
        value["generation"] = json!(instance.generation());
        value["version"] = json!(instance.program().map(Release::version));
        if let Some(release) = instance.program() {
            release.stamp(&mut value);
        }
        instance.inbox().mail().results.insert(id, value);
    }
}
