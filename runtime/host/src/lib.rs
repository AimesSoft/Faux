//! 版本化宿主边界。所有请求都使用已发布程序的执行布局。
use faux_exec::{
    abi::{Layout, Ty},
    external::{TypedHandler, by_name},
    model::Projection,
    operation::Operation,
    reference::ExternHandler,
};
use faux_pipeline::{
    evolution::{
        Error, Instance, Lease, Migration, Registration, Replay, ReplayLayouts, Revision, reference_id,
    },
    release::{Change, Release},
};
use faux_runtime::host::{Reply, Request};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
};

mod backend;
use backend::{Backend, Callback, Entry, Handle};
mod ffi;
mod inspection;
mod plans;
mod trial;
use trial::Branch;
mod worker;
#[cfg(feature = "native")]
pub use ffi::linked_identity;
pub use ffi::{Api, Buffer, Span, faux_host_api};

#[cfg(test)]
mod lifetime;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Status,
    Project,
    Roots,
    Snapshot,
    Report,
    Requests,
    TypedRequests,
    Saves,
    Output,
    Checkpoint,
    Inspect {
        #[serde(default)]
        name: String,
    },
    Frames {
        region: String,
    },
    Pin {
        generation: u64,
        origin: String,
    },
    PinReport {
        id: u64,
    },
    PinInspect {
        id: u64,
        #[serde(default)]
        name: String,
    },
    PinFrames {
        id: u64,
        region: String,
    },
    CheckEdits {
        version: String,
        #[serde(rename = "projectRevision")]
        project_revision: Option<String>,
        edits: Value,
        #[serde(default)]
        name: String,
    },
    Track {
        entity: Option<u64>,
        name: String,
        #[serde(default)]
        path: Vec<Projection>,
    },
    Read {
        id: u64,
    },
    HoldResource {
        generation: u64,
        origin: String,
    },
    Borrow {
        id: u64,
        origin: String,
    },
    Release {
        id: u64,
    },
    Invoke {
        entry: String,
        args: Vec<Value>,
    },
    Work {
        entry: String,
        args: Vec<Value>,
    },
    Register {
        entry: String,
        params: Vec<String>,
        result: String,
    },
    Deliver {
        id: u64,
        args: Vec<Value>,
    },
    Begin {
        entry: String,
    },
    Complete {
        id: u64,
        args: Vec<Value>,
    },
    Cancel {
        id: u64,
    },
    Submit {
        entry: String,
        request: Request,
    },
    Poll {
        id: u64,
    },
    Drain,
    Trial {
        generation: u64,
        change: Change,
        #[serde(default)]
        migration: Migration,
        #[serde(default)]
        replay: Replay,
    },
    TrialPlan {
        id: u64,
        #[serde(default)]
        replay: Replay,
    },
    TrialStatus {
        id: u64,
    },
    TrialReport {
        id: u64,
    },
    TrialInspect {
        id: u64,
        #[serde(default)]
        name: String,
    },
    TrialFrames {
        id: u64,
        region: String,
    },
    TrialRoots {
        id: u64,
    },
    TrialSnapshot {
        id: u64,
    },
    TrialWork {
        id: u64,
        entry: String,
        args: Vec<Value>,
    },
    TrialDrain {
        id: u64,
    },
    TrialRelease {
        id: u64,
        closure: u64,
    },
    Promote {
        id: u64,
    },
    Prepare {
        generation: u64,
        change: Change,
        #[serde(default)]
        migration: Migration,
    },
    PrepareProject {
        generation: u64,
        version: String,
        #[serde(rename = "projectRevision")]
        project_revision: Option<String>,
        current: String,
        #[serde(default)]
        migration: Migration,
    },
    PrepareRelease {
        generation: u64,
        version: String,
        #[serde(rename = "projectRevision")]
        project_revision: Option<String>,
        #[serde(rename = "targetVersion")]
        target_version: String,
        #[serde(rename = "targetProjectRevision")]
        target_project_revision: Option<String>,
        current: String,
        #[serde(default)]
        migration: Migration,
    },
    Plan {
        id: u64,
    },
    Preview {
        id: u64,
    },
    AdoptPlan {
        id: u64,
    },
    DrainPlan {
        id: u64,
        timeout_ms: Option<u64>,
    },
    Adopt(Change),
    Migrate {
        generation: u64,
        change: Change,
        migration: Migration,
    },
    Export,
}

struct Pending {
    entry: String,
    generation: u64,
    kind: &'static str,
    op: Operation<Callback>,
    io: Option<Receiver<(Callback, Reply)>>,
}

struct Borrow {
    handle: u64,
    generation: u64,
    lease: Lease,
}

struct RequestBatch {
    version: String,
    project_revision: Option<String>,
    layouts: Arc<ReplayLayouts>,
    generation: u64,
    items: Vec<faux_exec::reference::HostRequest>,
}

fn with_revision(release: &Release, mut info: Value) -> Value {
    if let Some(revision) = release.project_revision() {
        info["projectRevision"] = json!(revision);
    }
    info
}

fn work_result(value: Option<Value>) -> Value {
    match value {
        Some(value) => json!({"status":"Completed","value":value}),
        None => json!({"status":"Suspended"}),
    }
}

pub struct Host {
    release: Release,
    instance: Backend,
    layouts: Arc<ReplayLayouts>,
    entries: BTreeMap<String, Entry>,
    requests: Vec<RequestBatch>,
    output: Vec<String>,
    operations: BTreeMap<u64, Pending>,
    registrations: BTreeMap<u64, Registration>,
    handles: BTreeMap<u64, Handle>,
    borrows: BTreeMap<u64, Borrow>,
    resources: BTreeMap<u64, Lease>,
    trials: BTreeMap<u64, Branch>,
    plans: plans::Plans,
    pins: BTreeMap<u64, inspection::Pin>,
}

impl Drop for Host {
    fn drop(&mut self) {
        // 阻塞中的系统调用仍可完成。它持有的操作副本无需再保留旧程序的续体。
        for (&id, pending) in &self.operations {
            pending.op.cancel(id);
        }
    }
}

impl Host {
    pub fn open(release: Release) -> Result<Self, Error> {
        let revision = Revision::from_release(&release)?;
        let instance = Instance::new(&revision)?;
        Ok(Self::new(release, Backend::reference(instance)))
    }

    fn new(release: Release, instance: Backend) -> Self {
        let entries = instance.entries(&release);
        let layouts = Arc::new(ReplayLayouts::new(instance.loaded(), Some(&release)));
        Self {
            layouts,
            release,
            instance,
            entries,
            requests: Vec::new(),
            output: Vec::new(),
            operations: BTreeMap::new(),
            registrations: BTreeMap::new(),
            handles: BTreeMap::new(),
            borrows: BTreeMap::new(),
            resources: BTreeMap::new(),
            trials: BTreeMap::new(),
            plans: Default::default(),
            pins: BTreeMap::new(),
        }
    }

    fn check_entry(&self, name: &str) -> Result<(), Error> {
        match self.entries.get(name) {
            Some(Entry::Synchronous) => Ok(()),
            Some(Entry::Work) => {
                self.instance
                    .loaded()
                    .check_synchronous(name)
                    .map_err(Error::Failed)?;
                Err(Error::Failed(format!("任务 {name} 需要通过 work 进入")))
            }
            None => Err(Error::Failed(format!("无效的同步值入口 {name}"))),
        }
    }

    fn submit(&mut self, entry: String, request: Option<Request>) -> Result<Value, Error> {
        self.check_entry(&entry)?;
        let op = self.instance.bind(&entry)?;
        let id = op.id();
        let generation = self.instance.generation();
        let kind = match &request {
            None => "begin",
            Some(Request::Read { .. }) => "read",
            Some(Request::Write { .. }) => "write",
            Some(Request::Exchange { .. }) => "exchange",
            Some(Request::Clock) => "clock",
        };
        let io = if let Some(request) = request {
            let program = &self.instance.loaded().program;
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
        self.operations.insert(
            id,
            Pending {
                entry,
                generation,
                kind,
                op,
                io,
            },
        );
        Ok(json!(id))
    }

    fn status(&self) -> Value {
        // 完成线程取得续体后，仍须由宿主 poll 才能解除旧版引用。
        let operations: Vec<_> = self.operations.iter().map(|(id,p)| {
            let state = if p.op.pending() { "pending" } else { "claimed" };
            json!({"id":id,"generation":p.generation,"entry":p.entry,"kind":p.kind,"state":state})
        }).collect();
        let borrows: Vec<_> = self.borrows.iter().map(|(id,b)| {
            json!({"id":id,"generation":b.generation,"handle":b.handle,"origin":b.lease.origin()})
        }).collect();
        // 外部资源持有期间不能换版，所以登记代次始终等于当前代次。
        let resources: Vec<_> = self.resources.iter().map(|(id, lease)| {
            json!({"id":id,"generation":self.instance.generation(),"origin":lease.origin()})
        }).collect();
        with_revision(
            &self.release,
            json!({"version":self.release.version(),"generation":self.instance.generation(),
               "external_resources":resources,
               "blockers":self.instance.blockers(),"operations":self.operations.keys().collect::<Vec<_>>(),
               "stored_blockers": self.instance.stored_blockers(),
               "operation_details":operations, "borrow_details":borrows,
               "registrations":self.registrations.keys().collect::<Vec<_>>(),
               "closures":self.instance.closures().ids(),
               "pins":self.pins.iter().map(|(&id,p)| p.status(id)).collect::<Vec<_>>(),
               "plans":self.plans.ids(), "draining":self.plans.draining(),
               "trials":self.trials.keys().collect::<Vec<_>>(),
               "handles":self.handles.keys().collect::<Vec<_>>(), "borrows":self.borrows.keys().collect::<Vec<_>>()}),
        )
    }

    pub fn dispatch(
        &mut self,
        command: Command,
        callback: Option<ExternHandler>,
    ) -> Result<Value, Error> {
        self.dispatch_typed(command, callback.map(by_name))
    }

    /// 保留具体调用点的签名，即使不同实例化的实参编码相同。
    pub fn dispatch_typed(
        &mut self,
        command: Command,
        callback: Option<TypedHandler<Value>>,
    ) -> Result<Value, Error> {
        self.admit(&command)?;
        let generation = self.instance.generation();
        let installed = callback.is_some();
        if installed {
            self.instance.set_extern_handler(callback);
        }
        let returns_status = matches!(
            command,
            Command::Drain | Command::Adopt(_) | Command::Migrate { .. } | Command::Promote { .. }
                | Command::AdoptPlan { .. } | Command::DrainPlan { .. }
        );
        let result = self.execute(command);
        if installed {
            self.instance.set_extern_handler(None);
        }
        // 工作发出的请求仍按原版布局解码。工作内部也可以申请并采用变更。
        // 从执行会话移出已提交的输出，避免后续工作复制尚未领取的历史。
        self.output.extend(self.instance.take_output());
        let requests = self.collect_requests(generation);
        if generation != self.instance.generation() {
            self.instance.synchronize(&mut self.release);
            self.entries = self.instance.entries(&self.release);
            self.layouts = Arc::new(ReplayLayouts::new(self.instance.loaded(), Some(&self.release)));
        }
        self.plans.refresh(&self.instance);
        requests?;
        if returns_status {
            result.map(|_| self.status())
        } else {
            result
        }
    }

    // 同一项工作可以在结算时换版。同步宿主持有的定义之前，按发送代次保存版本。
    fn collect_requests(&mut self, generation: u64) -> Result<(), Error> {
        let items = self.instance.take_requests()?;
        if items.is_empty() {
            return Ok(());
        }
        if let Some(batch) = self.requests.last_mut()
            && batch.generation == generation
        {
            batch.items.extend(items);
        } else {
            self.requests.push(RequestBatch {
                layouts: self.layouts.clone(),
                version: self.release.version().to_owned(),
                project_revision: self.release.project_revision().map(str::to_owned),
                generation,
                items,
            });
        }
        Ok(())
    }

    fn adopt(&mut self, change: Change, migration: Migration) -> Result<Value, Error> {
        let next = self.release.derive(&change).map_err(Error::Conflict)?;
        self.instance
            .adopt(&self.release, &change, &next, migration)?;
        self.release = next;
        Ok(Value::Null)
    }

    fn keep_trial(&mut self, trial: Branch) -> Result<Value, Error> {
        let id = reference_id()?;
        self.trials.insert(id, trial);
        Ok(json!(id))
    }

    fn execute(&mut self, command: Command) -> Result<Value, Error> {
        match command {
            Command::Status => Ok(self.status()),
            Command::Project => self.release.project_info().map_err(Error::Unavailable),
            Command::Roots => Ok(self.instance.root_index()),
            Command::Snapshot => self.instance.snapshot(),
            Command::Report => Ok(self.instance.report()),
            Command::Requests | Command::TypedRequests => {
                let typed = matches!(command, Command::TypedRequests);
                let mut values = Vec::new();
                for batch in self.requests.drain(..) {
                    for item in batch.items {
                        let mut value = json!({});
                        if typed {
                            value["version"] = json!(batch.version);
                            if let Some(revision) = &batch.project_revision {
                                value["projectRevision"] = json!(revision);
                            }
                            value["generation"] = json!(batch.generation);
                            value["layout"] = batch.layouts.request(&item);
                        }
                        value["call"] = Value::String(item.call);
                        value["args"] = Value::Array(item.args);
                        values.push(value);
                    }
                }
                Ok(Value::Array(values))
            }
            Command::Saves => Ok(json!(self.instance.take_saves())),
            Command::Output => Ok(Value::Array(
                std::mem::take(&mut self.output).into_iter().map(Value::String).collect(),
            )),
            Command::Checkpoint => self.checkpoint(),
            Command::Pin { generation, origin } => {
                if generation != self.instance.generation() {
                    return Err(Error::Stale);
                }
                let id = reference_id()?;
                self.pins.insert(id, inspection::Pin::new(&mut self.instance, origin));
                Ok(json!(id))
            }
            Command::PinReport { id } => Ok(self.pins.get(&id).ok_or(Error::Stale)?.report()),
            Command::PinInspect { id, name } => self.pins.get(&id).ok_or(Error::Stale)?.inspect(&name),
            Command::PinFrames { id, region } => self.pins.get(&id).ok_or(Error::Stale)?.frames(&region),
            Command::Inspect { name } => self.instance.inspect(&name),
            Command::Frames { region } => self.instance.frames(&region),
            Command::CheckEdits {
                version,
                project_revision,
                edits,
                name,
            } => {
                if version != self.release.version()
                    || project_revision.as_deref() != self.release.project_revision()
                {
                    return Err(Error::Stale);
                }
                Ok(self.release.preview_report(&edits, &name).unwrap_or_else(|data| data))
            }
            Command::Track { entity, name, path } => {
                let handle = self.instance.track(entity, &name, &path)?;
                let id = reference_id()?;
                self.handles.insert(id, handle);
                Ok(json!(id))
            }
            Command::Read { id } => self
                .instance
                .read(self.handles.get(&id).ok_or(Error::Stale)?),
            Command::HoldResource { generation, origin } => {
                if generation != self.instance.generation() {
                    return Err(Error::Stale);
                }
                let id = reference_id()?;
                self.resources.insert(id, self.instance.hold_resource(origin));
                Ok(json!(id))
            }
            Command::Borrow { id, origin } => {
                let handle = self.handles.get(&id).ok_or(Error::Stale)?;
                let lease = self.instance.borrow(handle, origin)?;
                let token = reference_id()?;
                let generation = self.instance.generation();
                self.borrows.insert(
                    token,
                    Borrow {
                        handle: id,
                        generation,
                        lease,
                    },
                );
                Ok(json!(token))
            }
            Command::Release { id } => {
                if self.handles.remove(&id).is_none()
                    && self.borrows.remove(&id).is_none()
                    && self.resources.remove(&id).is_none()
                    && self.registrations.remove(&id).is_none()
                    && self.trials.remove(&id).is_none()
                    && self.pins.remove(&id).is_none()
                    && !self.plans.release(id)
                {
                    self.instance.closures().release(id)?;
                }
                Ok(Value::Null)
            }
            Command::Invoke { entry, args } => {
                self.check_entry(&entry)?;
                self.instance
                    .work(&entry, &args)?
                    .ok_or_else(|| Error::Failed("同步根入口挂起".into()))
            }
            Command::Work { entry, args } => {
                if !self.entries.contains_key(&entry) {
                    return Err(Error::Failed(format!("无效的工作入口 {entry}")));
                }
                Ok(work_result(self.instance.work(&entry, &args)?))
            }
            Command::Register {
                entry,
                params,
                result,
            } => {
                self.check_entry(&entry)?;
                let registered = self.instance.register_entry(&entry)?;
                let signature = registered.signature();
                if result != signature.result
                    || signature.params.len() != params.len()
                    || signature
                        .params
                        .iter()
                        .zip(&params)
                        .any(|((_, ty), id)| !matches!(ty, Ty::Value(t) if t == id))
                {
                    return Err(Error::Failed(format!("入口 {entry} 的参数或结果签名不符")));
                }
                let id = reference_id()?;
                self.registrations.insert(id, registered);
                Ok(json!(id))
            }
            Command::Deliver { id, args } => self
                .instance
                .deliver(self.registrations.get(&id).ok_or(Error::Stale)?, &args),
            Command::Begin { entry } => self.submit(entry, None),
            Command::Complete { id, args } => {
                let item = self.operations.get(&id).ok_or(Error::Stale)?;
                if item.io.is_some() {
                    return Err(Error::Invalid);
                }
                let callback = item.op.complete(id).ok_or(Error::Stale)?;
                self.operations.remove(&id);
                self.plans.resumed(callback.resume(&mut self.instance, &args))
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
                let result = self.plans.resumed(
                    completion
                        .map_err(|_| Error::Failed("宿主完成事件丢失".into()))
                        .and_then(|(callback, reply)| {
                            callback.resume(&mut self.instance, &[json!(reply.data), json!(reply.error)])
                        }),
                )?;
                Ok(json!({"ready":true,"result":result}))
            }
            Command::Drain => {
                self.plans.resumed(self.instance.drain_once())?;
                Ok(Value::Null)
            }
            Command::Trial { change, migration, replay, .. } => {
                let plan = plans::Plan::prepare(&self.instance, &self.release, &change, migration)?;
                let trial = Branch::new(&self.instance, &self.release, &plan, replay)?;
                self.keep_trial(trial)
            }
            Command::TrialPlan { id, replay } => {
                let trial = Branch::new(&self.instance, &self.release, self.plans.get(id)?, replay)?;
                self.keep_trial(trial)
            }
            Command::TrialStatus { id } => Ok(self.trials.get(&id).ok_or(Error::Stale)?.status()),
            Command::TrialReport { id } => Ok(self.trials.get(&id).ok_or(Error::Stale)?.report()),
            Command::TrialInspect { id, name } => {
                self.trials.get(&id).ok_or(Error::Stale)?.inspect(&name)
            }
            Command::TrialFrames { id, region } => {
                self.trials.get(&id).ok_or(Error::Stale)?.frames(&region)
            }
            Command::TrialRoots { id } => {
                Ok(self.trials.get(&id).ok_or(Error::Stale)?.root_index())
            }
            Command::TrialSnapshot { id } => self.trials.get(&id).ok_or(Error::Stale)?.snapshot(),
            Command::TrialWork { id, entry, args } => self
                .trials
                .get_mut(&id)
                .ok_or(Error::Stale)?
                .work(&entry, &args),
            Command::TrialDrain { id } => self.trials.get_mut(&id).ok_or(Error::Stale)?.drain(),
            Command::TrialRelease { id, closure } => {
                self.trials
                    .get(&id)
                    .ok_or(Error::Stale)?
                    .closures()
                    .release(closure)?;
                Ok(Value::Null)
            }
            Command::Promote { id } => self
                .trials
                .get(&id)
                .ok_or(Error::Stale)?
                .promote(&mut self.instance),
            Command::Prepare { change, migration, .. } => {
                let plan = plans::Plan::prepare(&self.instance, &self.release, &change, migration)?;
                self.plans.hold(plan)
            }
            Command::PrepareProject { current, migration, .. } => {
                let next = Release::decode(&current).map_err(Error::Conflict)?;
                let plan = plans::Plan::prepare_project(&self.instance, &self.release, next, migration)?;
                self.plans.hold(plan)
            }
            Command::PrepareRelease {
                current, target_version, target_project_revision, migration, ..
            } => {
                let next = Release::decode(&current).map_err(Error::Conflict)?;
                if next.version() != target_version
                    || next.project_revision() != target_project_revision.as_deref()
                {
                    return Err(Error::Stale);
                }
                let plan = plans::Plan::prepare_release(&self.instance, next, migration)?;
                self.plans.hold(plan)
            }
            Command::Plan { id } => self.plans.report(id),
            Command::Preview { id } => self.plans.preview(&self.instance, id),
            Command::AdoptPlan { id } => self.plans.adopt(&mut self.instance, id),
            Command::DrainPlan { id, timeout_ms } => {
                self.plans.drain(&mut self.instance, id, timeout_ms)
            }
            Command::Adopt(change) => self.adopt(change, Migration::default()),
            Command::Migrate { change, migration, .. } => self.adopt(change, migration),
            Command::Export => {
                let blockers = self.instance.blockers();
                if !blockers.is_empty() {
                    return Err(Error::Blocked(blockers));
                }
                let data = self.release.encode().map_err(Error::Failed)?;
                faux_pipeline::release::decode_document(data.as_bytes()).map_err(Error::Failed)
            }
        }
    }
}
