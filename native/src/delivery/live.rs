//! 一个活实例独占发布边界。版本可以共享，队列、活动引用与状态归实例所有。
mod checkpoint;
mod data;
mod preparation;
pub use preparation::Preparation;
mod program;
mod registration;
mod saves;
mod trial;
mod work;
use super::{Executable, ExternHandler, Loaded, Release, Report};
use crate::aot::AotSession;
pub use checkpoint::Checkpoint;
pub use data::Handle;
use faux_exec::external::{TypedHandler, by_name};
use faux_exec::reference::{ExecutionFault, FrameMeter};
use faux_pipeline::evolution::{Activity, Closures, Error, Hold, Lease, Migration};
use faux_runtime::host::io_service::Service;
use faux_vm::{Failure, MixedSnapshot, extern_json::JsonExtern};
use serde_json::Value;
use std::{rc::Rc, sync::Arc};
pub use trial::{Pin, Trial, Watch};
pub use work::{Continuation, Work};

/// 两字段不可拆开或替换。先析构会话，再释放其代码。对外只给出与 self 同寿命的借用。
struct Bound {
    session: AotSession<'static>,
    suspending: std::collections::BTreeSet<String>,
    uses_io: bool,
    executable: Rc<Executable>,
}

impl Bound {
    fn new(executable: Rc<Executable>, handler: Option<ExternHandler>) -> Result<Self, Error> {
        // SAFETY: Rc 的不可变分配地址稳定。会话仅借用其中的 Code，整个寿命内下方
        // executable 都持有该分配。Bound 私有，没有取出会话或修改代码的接口。
        let code = unsafe { &*Rc::as_ptr(&executable) };
        let mut session = code.session(handler).map_err(Error::Failed)?;
        session.deferred_saves = Some(Vec::new());
        Ok(Self {
            session,
            suspending: faux_exec::live::suspending(&executable.loaded().program),
            uses_io: executable
                .release()
                .modules()
                .iter()
                .any(|m| m.pkg == "std.io"),
            executable,
        })
    }
}

/// 准备时不复制世界。仅显式预演依赖当时的状态修订。
pub struct Plan {
    owner: Arc<()>,
    generation: u64,
    base: String,
    base_project: Option<String>,
    observed: Option<u64>,
    candidate: Rc<Executable>,
    migration: Migration,
    blockers: Vec<String>,
}

impl Plan {
    pub fn blockers(&self) -> &[String] {
        &self.blockers
    }
    pub fn report(&self) -> &Report {
        self.candidate.report()
    }
}

pub struct Instance {
    owner: Arc<()>,
    generation: u64,
    revision: u64,
    bound: Bound,
    activity: Arc<Activity>,
    closures: Closures,
    draining: bool,
    handles: data::Handles,
    handler: Option<TypedHandler<faux_runtime::Value>>,
    mail: program::Inbox,
    tasks: faux_pipeline::evolution::Tasks<Arc<Loaded>>,
    io: Option<Arc<Service<Lease>>>,
    // 尚未交付的原生参数按产生它们的布局解码。只留有请求的代次，不保留旧机器码。
    request_layouts: Vec<(usize, JsonExtern)>,
    // 已提交的闭包实参须在结算本工作申请的更新前登记。普通请求仍延迟解码。
    request_closures:
        std::collections::BTreeMap<usize, (faux_exec::reference::HostRequest, Vec<u64>)>,
    saves: Vec<faux_pipeline::evolution::SaveRequest>,
    pins: Vec<std::rc::Weak<Pin>>,
}

fn fault(f: Failure) -> Error {
    Error::Fault(ExecutionFault {
        kind: f.kind,
        frame: f.frame,
        segment: f.segment,
        site: f.site,
    })
}

impl Instance {
    pub fn new(executable: Executable) -> Result<Self, Error> {
        Self::shared(Rc::new(executable))
    }

    pub fn shared(executable: Rc<Executable>) -> Result<Self, Error> {
        Self::shared_at(executable, 0)
    }

    fn shared_at(executable: Rc<Executable>, last_id: i64) -> Result<Self, Error> {
        let mail = program::Inbox::default();
        let activity = Arc::new(Activity::default());
        let leases = activity.clone();
        let io = Some(Arc::new(Service::new(last_id, move |name| {
            leases.hold(Hold::Resource, name)
        })));
        let mut instance = Self {
            io,
            mail,
            tasks: Default::default(),
            request_layouts: vec![],
            request_closures: Default::default(),
            saves: vec![],
            pins: vec![],
            owner: Arc::new(()),
            generation: 0,
            revision: 0,
            closures: Closures::new(executable.loaded(), activity.clone()),
            bound: Bound::new(executable, None)?,
            activity,
            draining: false,
            handles: data::Handles::default(),
            handler: None,
        };
        instance.set_extern_handler(None);
        Ok(instance)
    }

    pub fn executable(&self) -> &Rc<Executable> {
        &self.bound.executable
    }
    pub fn current_release(&self) -> &Release {
        self.executable().release()
    }
    pub fn loaded(&self) -> &Loaded {
        self.executable().loaded()
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn closures(&self) -> &Closures {
        &self.closures
    }
    pub fn snapshot(&self) -> MixedSnapshot {
        self.bound.session.snapshot()
    }
    pub fn runtime_ids(&self) -> &faux_runtime::RuntimeIds {
        self.bound.session.runtime_ids()
    }
    fn bind_host(
        &self,
        target: &Bound,
        host: Option<TypedHandler<faux_runtime::Value>>,
    ) -> Option<TypedHandler<faux_runtime::Value>> {
        let exe = &target.executable;
        let release = exe.release();
        let report = exe.report.clone();
        let loaded = exe.loaded.clone();
        let baseline = exe.base.release.clone();
        let frame_report = report.clone();
        let frame_loaded = loaded.clone();
        let program = faux_pipeline::program::bind_with_queries(
            release,
            &self.mail,
            move |program, region| frame_report.frames(&baseline, program, &frame_loaded, region),
            move |info| report.annotate_layouts(&loaded, info),
        );
        let tasks = self.tasks.bind(exe.loaded.clone());
        let io = self.io.clone().filter(|_| target.uses_io).and_then(|service| {
            let methods = faux_pipeline::program::io_methods(exe.loaded());
            (!methods.is_empty()).then_some((service, methods))
        });
        if program.is_none() && io.is_none() && tasks.is_none() {
            return host;
        }
        let codec = Arc::new(JsonExtern::new(
            &exe.loaded().program,
            target.session.runtime_ids(),
        ));
        let dispatch = codec.typed_handler(Arc::new(move |site, args| {
            let name = site.name;
            program
                .as_ref()
                .and_then(|service| service(name, args))
                .or_else(|| tasks.as_ref().and_then(|service| service(name, args)))
                .or_else(|| {
                    io.as_ref()
                        .filter(|(_, methods)| methods.contains(name))
                        .and_then(|(service, _)| service.invoke_in_segment(name, args))
                })
        }));
        Some(Arc::new(move |site, args| {
            let name = site.name;
            if (name.starts_with("std.io::")
                || name.starts_with("std.program::")
                || name.starts_with("std.tasks::"))
                && let Some(result) = dispatch(site, args)
            {
                return Some(result);
            }
            host.as_ref().and_then(|f| f(site, args))
        }))
    }

    pub fn set_extern_handler(&mut self, handler: Option<ExternHandler>) {
        self.set_typed_handler(handler.map(by_name));
    }

    pub fn set_typed_handler(&mut self, handler: Option<TypedHandler<faux_runtime::Value>>) {
        let bound = self.bind_host(&self.bound, handler.clone());
        self.bound.session.set_typed_handler(bound);
        self.handler = handler;
    }

    fn finish_io(&self, committed: bool) {
        if self.bound.uses_io
            && let Some(io) = &self.io
        {
            io.finish_segment(committed);
        }
    }

    /// 领取底层值。需要自行保存发出请求时的运行时编号。跨代次领取请用 take_json_requests。
    pub fn take_host_requests(&mut self) -> Vec<faux_vm::HostRequest> {
        for (_, (_, ids)) in std::mem::take(&mut self.request_closures) {
            for id in ids {
                let _ = self.closures.release(id);
            }
        }
        self.request_layouts.clear();
        self.bound.session.take_host_requests()
    }

    fn bind_requests(&mut self, start: usize) -> Result<(), Error> {
        let mut codec = None;
        for (offset, item) in self.bound.session.host_requests[start..].iter().enumerate() {
            if !self.closures.external(&item.call) {
                continue;
            }
            let codec = codec
                .get_or_insert_with(|| JsonExtern::new(&self.loaded().program, self.runtime_ids()));
            let mut value = codec.request(item).map_err(Error::Failed)?;
            let ids = self.closures.queued(&mut value)?;
            if !ids.is_empty() {
                self.request_closures.insert(start + offset, (value, ids));
            }
        }
        Ok(())
    }

    /// 未领取的请求不随排空或换版消失。全部解码成功才从出箱中取走。
    pub fn take_json_requests(&mut self) -> Result<Vec<faux_exec::reference::HostRequest>, Error> {
        let requests = &self.bound.session.host_requests;
        let mut output = Vec::with_capacity(requests.len());
        let mut start = 0;
        for (end, codec) in &self.request_layouts {
            for item in &requests[start..*end] {
                output.push(codec.request(item).map_err(Error::Failed)?);
            }
            start = *end;
        }
        if start < requests.len() {
            let codec = JsonExtern::new(&self.loaded().program, self.runtime_ids());
            for item in &requests[start..] {
                output.push(codec.request(item).map_err(Error::Failed)?);
            }
        }
        for (index, (value, _)) in std::mem::take(&mut self.request_closures) {
            output[index] = value;
        }
        self.take_host_requests();
        Ok(output)
    }

    pub fn take_output(&mut self) -> Vec<String> {
        std::mem::take(&mut self.bound.session.output)
    }

    pub fn hold(&self, kind: Hold, origin: impl Into<String>) -> Lease {
        self.activity.hold(kind, origin)
    }

    pub fn blockers(&self) -> Vec<String> {
        let mut result = self.bound.session.scheduler.blockers();
        result.extend(self.activity.blockers());
        result
    }

    /// 只查会阻塞此次迁移的已存闭包，避免读取快照时另登记宿主引用。
    pub fn stored_blockers(&self, migration: &Migration) -> Vec<String> {
        if !self.closures.storage_can_hold_closures(self.loaded()) {
            return Vec::new();
        }
        let state = self.snapshot();
        migration.stored_blockers(self.loaded(), &state.resources, &state.entities)
    }

    pub(super) fn preparation_blockers(
        &self,
        migration: &Migration,
    ) -> (Vec<String>, MixedSnapshot) {
        let mut blockers = self.blockers();
        if !self.closures.storage_can_hold_closures(self.loaded()) {
            return (blockers, MixedSnapshot {
                resources: Default::default(),
                entities: Default::default(),
                events: self.bound.session.scheduler.session().committed_events(),
            });
        }
        let mut state = self.snapshot();
        if !migration.requires_storage_layouts() {
            blockers.extend(migration.stored_blockers(
                self.loaded(),
                &state.resources,
                &state.entities,
            ));
            state.resources.clear();
            state.entities.clear();
        }
        (blockers, state)
    }

    /// 按提交者读取时的 (程序版本, 工程修订) 复核整批工程编辑。
    pub fn prepare_project(
        &self,
        base: &Release,
        next: &Release,
        migration: Migration,
    ) -> Result<Plan, Error> {
        self.current_release().check_project_target(base, next)?;
        self.prepare_release(next.clone(), migration)
    }

    fn check_derivation(&self, next: &Release) -> Result<(), Error> {
        let current = self.current_release();
        if current.project_revision().is_some() || next.project_revision().is_some() {
            next.check_project_base(current).map_err(Error::Conflict)?;
        }
        Ok(())
    }

    /// 采用当前工程的直接派生。选择独立归档或恢复历史版本请用 prepare_release。
    pub fn prepare(&self, next: Release, migration: Migration) -> Result<Plan, Error> {
        self.check_derivation(&next)?;
        self.prepare_release(next, migration)
    }

    /// 宿主显式选择已核验的完整归档，允许跨版或回退。仍固定当前实例、发布记录及代次。
    pub fn prepare_release(&self, next: Release, migration: Migration) -> Result<Plan, Error> {
        let migration = migration.bind_origins(self.current_release(), &next)?;
        let candidate = self
            .executable()
            .prepare(next)
            .map_err(Error::Unavailable)?;
        let (mut blockers, state) = self.preparation_blockers(&migration);
        if !state.resources.is_empty() || !state.entities.is_empty() {
            blockers.extend(migration.stored_blockers_for(
                self.loaded(), Some(candidate.loaded()), &state.resources, &state.entities,
            ));
        }
        blockers.extend(migration.event_blockers(
            self.loaded(),
            candidate.loaded(),
            Some((self.current_release(), candidate.release())),
            &state.events,
        ));
        Ok(Plan {
            owner: self.owner.clone(),
            generation: self.generation,
            base: self.current_release().version().to_owned(),
            base_project: self.current_release().project_revision().map(str::to_owned),
            observed: None,
            candidate: Rc::new(candidate),
            migration,
            blockers,
        })
    }

    /// 只复核实例、代次、基础版本和预演依赖。宿主可据此释放过期计划。
    /// 通过后仍需在实际采用时复查当前阻塞者和迁移结果。
    pub fn check_plan(&self, plan: &Plan) -> Result<(), Error> {
        if !Arc::ptr_eq(&plan.owner, &self.owner) {
            return Err(Error::Invalid);
        }
        if self.generation != plan.generation
            || plan.base != self.current_release().version()
            || plan.base_project.as_deref() != self.current_release().project_revision()
            || plan.observed.is_some_and(|r| r != self.revision)
        {
            return Err(Error::Stale);
        }
        Ok(())
    }

    fn stage(&self, plan: &Plan) -> Result<Bound, Error> {
        self.stage_cancellable(plan, &|| false)
    }

    fn stage_cancellable(&self, plan: &Plan, cancelled: &dyn Fn() -> bool) -> Result<Bound, Error> {
        self.check_plan(plan)?;
        let blockers = self.blockers();
        if !blockers.is_empty() {
            return Err(Error::Blocked(blockers));
        }
        let old = self.loaded();
        let next = plan.candidate.loaded();
        let migration = &plan.migration;
        let state = self.snapshot();
        let mut blockers = migration.event_blockers(
            old,
            next,
            Some((self.current_release(), plan.candidate.release())),
            &state.events,
        );
        if self.closures.storage_can_hold_closures(old) {
            blockers.extend(migration.stored_blockers_for(old, Some(next), &state.resources, &state.entities));
        }
        if !blockers.is_empty() {
            return Err(Error::Blocked(blockers));
        }
        // 同一批只装载一次候选。迁移函数已经过纯度检查，每次调用独立计量，
        // 会话不接管宿主、旧状态或邮箱，也不携带到最终发布的实例中。
        let mut isolated = None;
        let migrated = migration.migrate_state_cancellable(
            old,
            next,
            &state.resources,
            &state.entities,
            cancelled,
            |entry, value| {
                let session = match &mut isolated {
                    Some(session) => session,
                    None => isolated.insert(plan.candidate.session(None).map_err(Error::Failed)?),
                };
                session
                    .invoke(entry, std::slice::from_ref(value), self.meter())
                    .map_err(Error::Failed)?
                    .map_err(|fault| {
                        Error::Failed(format!(
                            "迁移 {entry} 在 {} 故障：{:?}",
                            fault.site, fault.kind
                        ))
                    })?
                    .ok_or_else(|| Error::Failed(format!("迁移 {entry} 挂起")))
            },
        )?;
        drop(isolated);
        let mut bound = Bound::new(plan.candidate.clone(), None)?;
        let mut error = None;
        bound
            .session
            .scheduler
            .inherit(
                &self.bound.session.scheduler,
                &migrated,
                |from, to, value, path| {
                    migration
                        .transfer(old, next, from, to, value, path)
                        .map_err(|e| {
                            let why = e.to_string();
                            error = Some(e);
                            why
                        })
                },
            )
            .map_err(|reason| error.unwrap_or_else(|| Error::Blocked(vec![reason])))?;
        let handler = self.bind_host(&bound, self.handler.clone());
        bound.session.set_typed_handler(handler);
        Ok(bound)
    }

    /// 预演不发布也不保留试验写入。再次采用将核对依赖并重做纯迁移。
    pub fn preview(&self, plan: &mut Plan) -> Result<MixedSnapshot, Error> {
        let result = self.stage(plan)?.session.snapshot();
        plan.observed = Some(self.revision);
        Ok(result)
    }

    /// 只读预演没有可供宿主调用的闭包，函数位置由候选布局标识。
    pub fn json_preview(&self, plan: &mut Plan) -> Result<Value, Error> {
        let state = self.preview(plan)?;
        Closures::preview_snapshot(plan.candidate.loaded(), state.resources, state.entities)
    }

    pub fn adopt(&mut self, plan: impl std::borrow::Borrow<Plan>) -> Result<(), Error> {
        self.adopt_cancellable(plan.borrow(), || false)
    }

    /// 每个根和实体之前，以及重绑句柄并切换版本之前，允许宿主放弃本次采用。
    pub fn adopt_cancellable(
        &mut self,
        plan: &Plan,
        cancelled: impl Fn() -> bool,
    ) -> Result<(), Error> {
        let mut candidate = self.stage_cancellable(plan, &cancelled)?;
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| Error::Failed("发布代次耗尽".into()))?;
        let closures = Closures::new(candidate.executable.loaded(), self.activity.clone());
        let publication = self.activity.publication()?;
        self.handles
            .rebind(&self.bound, &candidate, &plan.migration);
        // 已提交的外部输出归原工作，换版不会重发或清除。
        candidate.session.output = std::mem::take(&mut self.bound.session.output);
        candidate.session.log = std::mem::take(&mut self.bound.session.log);
        let requests = self.bound.session.take_host_requests();
        if requests.len() > self.request_layouts.last().map_or(0, |(end, _)| *end) {
            let codec = JsonExtern::new(&self.loaded().program, self.runtime_ids());
            self.request_layouts.push((requests.len(), codec));
        }
        candidate.session.host_requests = requests;
        self.bound = candidate;
        self.closures = closures;
        self.generation = generation;
        drop(publication);
        self.mail.reset_observation();
        Ok(())
    }

    fn meter(&self) -> FrameMeter {
        let s = &self.executable().base.limits;
        FrameMeter {
            budget: s.budget,
            fuel: s.fuel,
        }
    }

    pub fn work(&mut self, name: &str, args: &[Value]) -> Result<Option<Value>, Error> {
        self.admit()?;
        self.execute(name, args, None, true, None)
    }

    fn execute(
        &mut self,
        name: &str,
        args: &[Value],
        work: Option<Work>,
        allow_task: bool,
        child: Option<i64>,
    ) -> Result<Option<Value>, Error> {
        if self.loaded().value_entry(name, allow_task).is_none() {
            return Err(Error::Failed(format!("无效的根入口 {name}")));
        }
        let next = self
            .revision
            .checked_add(1)
            .ok_or_else(|| Error::Failed("状态修订耗尽".into()))?;
        let decoded = self.closures.arguments(self.loaded(), name, args)?;
        if let Some(scope) = &work {
            self.tasks.enter(scope);
        }
        // 取消点包括每次外部进入和事务提交。已发出的外部操作仍需宿主对账。
        let restore = work.as_ref().map(|work| {
            let previous = self.bind_host(&self.bound, self.handler.clone());
            let callback = previous.clone();
            let scope = work.clone();
            self.bound
                .session
                .set_typed_handler(Some(Arc::new(move |site, args| {
                    if scope.cancelled() {
                        Some(Err(Error::Cancelled.to_string()))
                    } else {
                        callback.as_ref().and_then(|f| f(site, args))
                    }
                })));
            previous
        });
        let cancelled = || work.as_ref().is_some_and(Work::cancelled);
        let queued = self.bound.session.task_count() != 0;
        let prior = self.bound.session.host_requests.len();
        let mut result = self
            .bound
            .session
            .invoke_guarded(name, &decoded, self.meter(), child, cancelled)
            .map_err(|reason| {
                if cancelled() {
                    Error::Cancelled
                } else {
                    Error::Failed(reason)
                }
            })
            .and_then(|r| r.map_err(fault));
        if let Some(handler) = restore {
            self.bound.session.set_typed_handler(handler);
        }
        self.finish_io(result.is_ok());
        if let Ok(Some(value)) = &mut result {
            self.closures.returned(self.loaded(), name, value)?;
        }
        if result.is_ok() {
            self.bind_requests(prior)?;
        }
        let suspended = matches!(result, Ok(None));
        let queue = (suspended && child.is_none()).then(|| self.bound.session.task_count() - 1);
        let children = self.tasks.commit(result.is_ok(), queue, || {
            work.clone().unwrap_or_else(|| self.task_root(name))
        });
        // 结算自更新意图前先释放已消费的回调，仍有父任务时租约会继续阻塞。
        drop(work);
        if result.is_ok() {
            self.revision = next;
            self.bind_saves(queued);
        }
        faux_pipeline::program::settle(
            self,
            result.is_ok(),
            faux_pipeline::program::Progress::Root {
                entry: name,
                args,
                suspended,
                children,
            },
        );
        result
    }

    /// 同步宿主入口。挂起任务用 work 接纳，以 drain_once 恢复。
    pub fn invoke(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        self.admit().map_err(|e| e.to_string())?;
        if self.bound.suspending.contains(name) {
            self.loaded().check_synchronous(name)?;
        }
        self.execute(name, args, None, false, None)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "工作挂起".into())
    }

    pub fn drain_once(&mut self) -> Result<u64, String> {
        self.advance().map_err(|error| error.to_string())
    }

    fn task_root(&self, name: &str) -> Work {
        Work::bind(
            self.owner.clone(),
            self.generation,
            self.executable().loaded.clone(),
            self.activity.clone(),
            name,
        )
    }

    pub fn advance(&mut self) -> Result<u64, Error> {
        let queued = self.bound.session.scheduler.has_queued_work();
        if self.tasks.clone().advance(queued, |id, work, entry, args| {
            let result = work
                .check(&self.owner, self.generation)
                .and_then(|()| self.execute(entry, args, Some(work), true, Some(id)));
            if result.is_err() {
                self.bound.session.scheduler.cancel_child(id);
            }
            result
        }) {
            faux_pipeline::program::finish_deferred(self);
            return Ok(1);
        }
        // 空闲轮询仍结算已释放的旧工作，但不创建新帧或状态修订。
        if !queued && !self.bound.session.scheduler.session().has_committed_events() {
            faux_pipeline::program::finish_deferred(self);
            return Ok(0);
        }
        let next = self
            .revision
            .checked_add(1)
            .ok_or_else(|| Error::Failed("状态修订耗尽".into()))?;
        // 框架的 step 会清空上一帧的请求。活实例保留宿主尚未领取的所有提交。
        let pending = self.bound.session.task_count() != 0;
        let mut prior = self.bound.session.take_host_requests();
        let mut segments = faux_pipeline::program::Segments::default();
        let count = self
            .bound
            .session
            .step_with_progress(&[], vec![], self.meter(), |old, next| {
                segments.finish(&self.mail, self.tasks.segment_children(old, next));
            })
            .map_err(Error::Failed)
            .and_then(|r| r.map_err(fault));
        let start = prior.len();
        prior.append(&mut self.bound.session.host_requests);
        self.bound.session.host_requests = prior;
        self.finish_io(count.is_ok());
        if count.is_ok() {
            self.bind_requests(start)?;
            self.revision = next;
        }
        self.tasks
            .commit_step(count.is_ok(), || self.task_root("queue"));
        if count.is_ok() {
            self.bind_saves(pending);
        }
        let suspended = self.bound.session.task_count() > 0;
        faux_pipeline::program::settle(
            self,
            count.is_ok(),
            faux_pipeline::program::Progress::Step { suspended },
        );
        count
    }
}
