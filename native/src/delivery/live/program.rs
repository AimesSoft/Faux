//! std.program 只能读取本工作绑定的定义。回调把意图写入当前事务，绝不借用活实例。
use super::{Error, ExternHandler, Instance, Migration, Release};
use faux_pipeline::release::Change;
use faux_runtime::Value::{self, Record, Text, Word};
use serde_json::{Value as Json, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: u64,
    change: String,
    migration: Option<String>,
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Mail {
    last: u64,
    pending: Vec<Request>,
    deferred: Vec<Request>,
    forget: Vec<u64>,
    results: BTreeMap<u64, Json>,
    #[serde(skip)]
    pub(super) monitor: super::observe::Monitor,
}

pub(super) type Inbox = Arc<Mutex<Mail>>;

impl Mail {
    pub(super) fn checkpoint(&self) -> Self {
        Self {
            last: self.last,
            results: self.results.clone(),
            ..Self::default()
        }
    }

    pub(super) fn check_quiescent(&self) -> Result<(), Error> {
        if !self.pending.is_empty() || !self.deferred.is_empty() || !self.forget.is_empty() {
            return Err(Error::Blocked(vec!["仍有未结算的变更请求".into()]));
        }
        if self.results.keys().any(|id| *id == 0 || *id > self.last) {
            return Err(Error::Failed("变更请求序号与检查点不符".into()));
        }
        Ok(())
    }
}

fn decode<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, String> {
    serde_json::from_str(text).map_err(|e| e.to_string())
}

fn report(result: Result<Json, String>) -> Value {
    Text(result.unwrap_or_else(|e| json!({"error":e})).to_string())
}

fn build(program: &Release, edits: Json) -> Result<Json, String> {
    serde_json::to_value(program.change(&edits)?).map_err(|e| e.to_string())
}

pub(super) fn bind(
    program: &Release,
    mailbox: &Inbox,
    host: Option<ExternHandler>,
) -> Option<ExternHandler> {
    if !program.modules().iter().any(|m| m.pkg == "std.program") {
        return host;
    }
    let program = program.clone();
    let mailbox = mailbox.clone();
    Some(Arc::new(move |name, args| {
        let op = match name.strip_prefix("std.program::") {
            Some(op) => op,
            None => return host.as_ref().and_then(|f| f(name, args)),
        };
        let value = match (op, args) {
            ("current_program", []) => Text(program.version().into()),
            ("inspect_definition", [Text(id)]) => report(
                program
                    .inspect(id)
                    .map(|value| mailbox.lock().unwrap().monitor.annotate(id, value)),
            ),
            ("inspect_frames", [Text(region)]) => report(program.inline_map(region)),
            ("observe_field", [Text(id), Word(limit)]) => report(
                mailbox
                    .lock()
                    .unwrap()
                    .monitor
                    .request(&program, id, *limit as usize),
            ),
            ("read_property", [Text(document), Text(pointer)]) => {
                let value = decode::<Json>(document).and_then(|j| {
                    j.pointer(pointer)
                        .cloned()
                        .ok_or_else(|| format!("无此位置 {pointer}"))
                });
                match value {
                    Ok(Json::String(s)) => Text(s),
                    other => report(other),
                }
            }
            ("build_change", [Text(edits)]) => {
                report(decode(edits).and_then(|e| build(&program, e)))
            }
            ("revise_definition", [Text(id), Text(body)]) => {
                report(decode::<Json>(body).and_then(|body| {
                    if !body.is_object() {
                        return Err("修订需要可编辑的结构化块".into());
                    }
                    build(&program, json!([{"revise":id,"body":body}]))
                }))
            }
            ("patch_integer", [Text(id), Text(target), Text(key), Text(operation), Word(n)]) => {
                report(build(
                    &program,
                    json!([{"patch":id,"target":target,"key":key,"op":operation,"value":*n as i32}]),
                ))
            }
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
                });
                Word(id)
            }
            ("adoption_result", [Word(id)]) => {
                let mail = mailbox.lock().unwrap();
                let status = if mail
                    .pending
                    .iter()
                    .chain(&mail.deferred)
                    .any(|request| request.id == *id)
                {
                    "Pending"
                } else {
                    "Unknown"
                };
                report(Ok(mail
                    .results
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| json!({"status":status}))))
            }
            ("forget_result", [Word(id)]) => {
                mailbox.lock().unwrap().forget.push(*id);
                Record(BTreeMap::new())
            }
            _ => return host.as_ref().and_then(|f| f(name, args)),
        };
        Some(Ok(value))
    }))
}

impl Instance {
    fn request(&mut self, base: u64, request: Request) -> Result<(), Error> {
        if self.generation != base {
            return Err(Error::Stale);
        }
        let change = decode::<Change>(&request.change).map_err(Error::Conflict)?;
        if change.base() != self.current_release().version() {
            return Err(Error::Stale);
        }
        let next = self
            .current_release()
            .derive(&change)
            .map_err(Error::Conflict)?;
        let migration = request
            .migration
            .as_deref()
            .map(decode::<Migration>)
            .transpose()
            .map_err(Error::Conflict)?
            .unwrap_or_default();
        let plan = self.prepare(next, migration)?;
        self.adopt(plan)
    }

    /// 发生故障时不发出任何请求。同一批中后来的请求也必须匹配原代次。
    pub(super) fn settle(
        &mut self,
        committed: bool,
        suspended: bool,
        drained: bool,
        root: Option<(&str, &[Json])>,
    ) {
        let (requests, forget) = {
            let mut mail = self.mail.lock().unwrap();
            mail.monitor.finish(self, committed, suspended, root);
            let mut pending = std::mem::take(&mut mail.pending);
            let forget = std::mem::take(&mut mail.forget);
            if !committed {
                return;
            }
            // 让出只结束事务段。工作完成前保留请求，此时绝不调用 adopt。
            if suspended {
                mail.deferred.append(&mut pending);
            }
            if drained {
                let mut earlier = std::mem::take(&mut mail.deferred);
                earlier.append(&mut pending);
                pending = earlier;
            }
            (pending, forget)
        };
        let base = self.generation;
        for request in requests {
            let id = request.id;
            let result = self.request(base, request);
            let status = match &result {
                Ok(()) => "Adopted",
                Err(Error::Stale) => "Stale",
                Err(Error::Conflict(_)) => "Conflict",
                Err(Error::Invalid) => "Invalid",
                Err(Error::Blocked(_)) => "Blocked",
                Err(Error::Unavailable(_)) => "Unavailable",
                Err(_) => "Failed",
            };
            let value = json!({"id":id,"status":status,"generation":self.generation,
                "version":self.current_release().version(),"error":result.err().map(|e|e.to_string())});
            self.mail.lock().unwrap().results.insert(id, value);
        }
        if !forget.is_empty() {
            let mut mail = self.mail.lock().unwrap();
            for id in forget {
                mail.results.remove(&id);
            }
        }
    }
}
