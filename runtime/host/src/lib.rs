//! 参考执行的版本化宿主边界。所有请求都使用已发布程序的执行布局。
use faux_exec::{
    abi::{Layout, Ty},
    operation::Operation,
    reference::ExternHandler,
};
use faux_pipeline::{
    evolution::{Continuation, Error, Instance, Revision},
    release::{Change, Release},
};
use faux_runtime::host::{Reply, Request};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::mpsc::{self, Receiver, TryRecvError},
};

mod ffi;
pub use ffi::{Api, Buffer, Span, faux_host_api};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Status,
    Inspect { name: String },
    Invoke { entry: String, args: Vec<Value> },
    Begin { entry: String },
    Complete { id: u64, args: Vec<Value> },
    Cancel { id: u64 },
    Submit { entry: String, request: Request },
    Poll { id: u64 },
    Drain,
    Adopt(Change),
    Export,
}

struct Pending {
    op: Operation<Continuation>,
    io: Option<Receiver<(Continuation, Reply)>>,
}

pub struct Host {
    release: Release,
    instance: Instance<'static>,
    operations: BTreeMap<u64, Pending>,
}

impl Host {
    pub fn open(release: Release) -> Result<Self, Error> {
        let revision = Revision::from_modules(release.modules().to_vec(), release.hosts())?;
        let instance = Instance::new(&revision)?;
        Ok(Self {
            release,
            instance,
            operations: BTreeMap::new(),
        })
    }

    fn submit(&mut self, entry: String, request: Option<Request>) -> Result<Value, Error> {
        let work = self.instance.begin(&entry)?;
        let op = work.submit(&entry)?;
        let id = op.id();
        let io = if let Some(request) = request {
            let program = &work.revision().loaded().program;
            let callback = &program.regions[&entry].header.signature;
            let layouts = &program.config.layouts;
            if !matches!(&callback.params[..], [(_,Ty::Value(bytes)),(_,Ty::Value(error))]
                if matches!(&layouts[bytes],Layout::Array(element) if layouts[element]==Layout::I32)
                  && layouts[error]==Layout::Text)
            {
                return Err(Error::Failed(format!("{entry} 需要 ([i32], Text) 回调")));
            }
            let (sender, receiver) = mpsc::channel();
            let worker = op.clone();
            request
                .submit(id, move |id, reply| {
                    if let Some(continuation) = worker.complete(id) {
                        let _ = sender.send((continuation, reply));
                    }
                })
                .map_err(|e| Error::Unavailable(e.to_string()))?;
            Some(receiver)
        } else {
            None
        };
        self.operations.insert(id, Pending { op, io });
        Ok(json!(id))
    }

    fn status(&self) -> Value {
        json!({"version":self.release.version(),"generation":self.instance.generation(),
               "blockers":self.instance.blockers(),"operations":self.operations.keys().collect::<Vec<_>>()})
    }

    pub fn dispatch(
        &mut self,
        command: Command,
        callback: Option<ExternHandler>,
    ) -> Result<Value, Error> {
        self.instance.set_extern_handler(callback);
        let result = self.execute(command);
        self.instance.set_extern_handler(None);
        result
    }

    fn execute(&mut self, command: Command) -> Result<Value, Error> {
        match command {
            Command::Status => Ok(self.status()),
            Command::Inspect { name } => self.release.inspect(&name).map_err(Error::Failed),
            Command::Invoke { entry, args } => self.instance.invoke(&entry, &args),
            Command::Begin { entry } => self.submit(entry, None),
            Command::Complete { id, args } => {
                let item = self.operations.get(&id).ok_or(Error::Stale)?;
                if item.io.is_some() {
                    return Err(Error::Invalid);
                }
                let callback = item.op.complete(id).ok_or(Error::Stale)?;
                self.operations.remove(&id);
                callback.resume(&mut self.instance, &args)
            }
            Command::Cancel { id } => {
                let item = self.operations.get(&id).ok_or(Error::Stale)?;
                let unknown = item.op.cancel(id).ok_or(Error::Stale)?;
                self.operations.remove(&id);
                Ok(json!({"id":unknown.id,"outcome":"unknown"}))
            }
            Command::Submit { entry, request } => self.submit(entry, Some(request)),
            Command::Poll { id } => {
                let item = self.operations.get(&id).ok_or(Error::Stale)?;
                let receiver = item.io.as_ref().ok_or(Error::Invalid)?;
                let completion = receiver.try_recv();
                if matches!(completion, Err(TryRecvError::Empty)) {
                    return Ok(json!({"ready":false}));
                }
                self.operations.remove(&id);
                let (callback, reply) =
                    completion.map_err(|_| Error::Failed("宿主完成事件丢失".into()))?;
                let result = callback
                    .resume(&mut self.instance, &[json!(reply.data), json!(reply.error)])?;
                Ok(json!({"ready":true,"result":result}))
            }
            Command::Drain => {
                self.instance.drain_once()?;
                Ok(self.status())
            }
            Command::Adopt(change) => {
                let next = self.release.derive(&change).map_err(Error::Conflict)?;
                let revision = Revision::from_modules(next.modules().to_vec(), next.hosts())?;
                let plan = if next.modules().len() < self.release.modules().len() {
                    self.instance
                        .prepare_rollback(&revision, Default::default())?
                } else {
                    self.instance.prepare(&revision)?
                };
                self.instance.adopt(&plan)?;
                self.release = next;
                Ok(self.status())
            }
            Command::Export => {
                let blockers = self.instance.blockers();
                if !blockers.is_empty() {
                    return Err(Error::Blocked(blockers));
                }
                serde_json::from_str(&self.release.encode().map_err(Error::Failed)?)
                    .map_err(|e| Error::Failed(e.to_string()))
            }
        }
    }
}
