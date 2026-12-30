//! 参考执行的工作边界和串行发布。实例采用已检查的程序版本，不迁移活动执行栈。
mod activity;
mod closures;
mod migration;
mod origins;
mod program;
mod registration;
mod saves;
mod tasks;
mod trial;
mod work;
pub use activity::{Activity, Hold, Lease};
pub use closures::{Closures, reference_id};
pub use migration::Migration;
pub use registration::Registration;
pub use saves::{SaveBatch, SaveRequest};
pub use tasks::{Children, TaskSnapshot, Tasks};
pub use trial::{Pin, Replay, ReplayLayouts, Trial, Watch};
pub use work::{Continuation, Work, WorkHost};

use crate::{Loaded, load_program, release::Release};
use faux::{
    SourceFile,
    core::{Artifact, Kind},
};
use faux_exec::{
    model::{Place, Projection, Root, World},
    reference::{Event, EventWindow, ExecutionFault, FrameMeter, Session},
};
use serde_json::{Value, json};
use std::{borrow::Cow, sync::Arc};

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Conflict(String),
    Invalid,
    Stale,
    Blocked(Vec<String>),
    Fault(ExecutionFault),
    Failed(String),
    Unavailable(String),
    Cancelled,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict(why) => write!(f, "变更冲突：{why}"),
            Self::Invalid => f.write_str("操作属于另一个实例"),
            Self::Cancelled => f.write_str("工作已取消"),
            Self::Stale => f.write_str("采用计划已过期"),
            Self::Blocked(reasons) => write!(f, "无法换版：{}", reasons.join("、")),
            Self::Fault(fault) => write!(f, "{:?} at {}", fault.kind, fault.site),
            Self::Failed(why) | Self::Unavailable(why) => f.write_str(why),
        }
    }
}
impl std::error::Error for Error {}

impl Error {
    /// 程序内票据、命令行和宿主共用的诊断。调用者无需解析显示文本。
    pub fn diagnostic(&self) -> Value {
        let status = match self {
            Self::Conflict(_) => "Conflict",
            Self::Invalid => "Invalid",
            Self::Stale => "Stale",
            Self::Blocked(_) => "Blocked",
            Self::Fault(_) => "Fault",
            Self::Failed(_) => "Failed",
            Self::Unavailable(_) => "Unavailable",
            Self::Cancelled => "Cancelled",
        };
        let mut reply = json!({"status":status,"error":self.to_string()});
        match self {
            Self::Blocked(reasons) => reply["blockers"] = json!(reasons),
            Self::Fault(fault) => {
                reply["fault"] = json!({
                    "kind":fault.kind, "site":fault.site,
                    "segment":fault.segment, "frame":fault.frame
                });
            }
            _ => {}
        }
        reply
    }

    /// 用接纳本次工作的版本解释故障。试验分支须传入它自己的发布物。
    pub fn diagnostic_at(&self, release: &Release) -> Value {
        let mut reply = self.diagnostic();
        if let Self::Fault(fault) = self {
            let detail = &mut reply["fault"];
            detail["version"] = json!(release.version());
            if let Some(sources) = release.diagnostic_sources() {
                sources.annotate(detail, &fault.site.node);
            }
        }
        reply
    }
}

// 暂用完整有序制品表示版本身份。包含来源位置，允许保守拒绝。
// 不依赖执行形摘要、符号名或指针判定两个程序是否相同。
#[derive(PartialEq, Eq)]
struct Definition {
    hosts: usize,
    modules: Vec<Artifact>,
}

impl Definition {
    fn compile(sources: &[SourceFile]) -> Result<Self, Error> {
        let hosts = sources.iter().take_while(|s| !s.is_mod).count();
        if hosts == 0 || sources[hosts..].iter().any(|s| !s.is_mod) {
            return Err(Error::Conflict("应先给出基础模块，再依次给出扩展".into()));
        }
        let modules =
            faux::emit_artifacts(sources).map_err(|errors| Error::Conflict(errors.join("\n")))?;
        if modules.len() != sources.len() {
            return Err(Error::Conflict("源模块与制品数不一致".into()));
        }
        Ok(Self { hosts, modules })
    }

    fn extends(&self, base: &Self) -> bool {
        self.hosts == base.hosts
            && self.modules.len() > base.modules.len()
            && self.modules.starts_with(&base.modules)
    }
}

/// 保存预期的完整前缀和一组同时检查的扩展。
pub struct Change {
    base_len: usize,
    definition: Definition,
    additions: Vec<SourceFile>,
}

impl Change {
    /// 输入顺序为完整基础源码、已采用的扩展、新扩展。编译器检查整个组合。
    pub fn compile(sources: &[SourceFile]) -> Result<Self, Error> {
        let definition = Definition::compile(sources)?;
        if definition.modules.len() == definition.hosts {
            return Err(Error::Conflict("缺少待应用的扩展".into()));
        }
        Ok(Self {
            base_len: definition.modules.len() - 1,
            definition,
            additions: sources[sources.len() - 1..].to_vec(),
        })
    }

    /// 将最后 count 个模块作为一次变更，所有互相依赖的编辑一起检查。
    pub fn compose(sources: &[SourceFile], count: usize) -> Result<Self, Error> {
        let mut change = Self::compile(sources)?;
        if count == 0 || count > change.definition.modules.len() - change.definition.hosts {
            return Err(Error::Conflict("变更模块数不符".into()));
        }
        change.base_len = change.definition.modules.len() - count;
        change.additions = sources[change.base_len..].to_vec();
        Ok(change)
    }
}

/// 版本同时保留组合前的定义与检查后的执行程序，不含实例状态。
#[derive(Clone)]
pub struct Revision {
    release: Option<Arc<Release>>,
    definition: Arc<Definition>,
    parent_len: usize,
    loaded: Arc<Loaded>,
    suspending: Arc<std::collections::BTreeSet<String>>,
}

impl AsRef<faux_exec::ir::Program> for Loaded {
    fn as_ref(&self) -> &faux_exec::ir::Program {
        &self.program
    }
}

impl Revision {
    pub fn compile(sources: &[SourceFile]) -> Result<Self, Error> {
        let definition = Definition::compile(sources)?;
        if definition.modules.len() != definition.hosts {
            return Err(Error::Conflict("请通过 derive 添加扩展".into()));
        }
        Self::load(definition, None)
    }

    fn load(definition: Definition, release: Option<Arc<Release>>) -> Result<Self, Error> {
        if definition.hosts == 0 || definition.hosts > definition.modules.len() {
            return Err(Error::Conflict("基础模块数量不合法".into()));
        }
        let mut loaded = load_program(
            definition.modules.clone(),
            definition.hosts,
            Default::default(),
            None,
            &Default::default(),
        )
        .map_err(Error::Conflict)?;
        loaded.diagnostic_sources = release.as_deref().and_then(Release::diagnostic_sources);
        loaded.program.check().map_err(Error::Conflict)?;
        // start 可以排队一个会挂起的任务，发起它的同步函数本身仍可正常返回。
        // 按织入后的实际同步调用和 next 边检查，不能用声明的保守效果代替。
        // 早期追加接口把每个函数都承诺为同步根。完整发布物支持异步进入，
        // 只在实际注册或调用同步入口时对其检查。
        let suspending = faux_exec::live::suspending(&loaded.program);
        for id in &suspending {
            if release.is_none()
                && loaded
                    .linked
                    .decls
                    .get(id)
                    .is_some_and(|decl| matches!(decl.kind, Kind::Function | Kind::Action))
            {
                let path = faux_exec::live::suspension_path(&loaded.program, id).join(" → ");
                return Err(Error::Conflict(format!("同步函数可能挂起：{path}")));
            }
        }
        Ok(Self {
            release,
            suspending: Arc::new(suspending),
            parent_len: definition.modules.len() - 1,
            definition: Arc::new(definition),
            loaded: Arc::new(loaded),
        })
    }

    /// 从已发布的类型化定义装入版本，也可包含已应用的扩展。
    pub fn from_modules(modules: Vec<Artifact>, hosts: usize) -> Result<Self, Error> {
        Self::load(Definition { hosts, modules }, None)
    }

    pub fn loaded(&self) -> &Loaded {
        &self.loaded
    }

    /// 从发布物采用一批追加模块，仍需验证基础定义与当前版本的完整前缀相同。
    pub fn derive_release(&self, release: &Release) -> Result<Self, Error> {
        let mut next = Self::from_release(release)?;
        if !next.extends(self) {
            return Err(Error::Conflict("发布物预期的基础版本不符".into()));
        }
        next.parent_len = self.modules().len();
        Ok(next)
    }

    fn extends(&self, base: &Revision) -> bool {
        match (self.release.as_deref(), base.release.as_deref()) {
            (Some(next), Some(base)) => next.extends(base),
            (None, Some(_)) => false,
            (_, None) => self.definition.extends(&base.definition),
        }
    }

    pub fn derive(&self, change: &Change) -> Result<Self, Error> {
        if change.base_len != self.definition.modules.len()
            || !change.definition.extends(&self.definition)
        {
            return Err(Error::Conflict("变更预期的基础版本不符".into()));
        }
        if let Some(base) = &self.release {
            let appended = base.append(&change.additions).map_err(Error::Conflict)?;
            if appended.modules() != change.definition.modules {
                return Err(Error::Conflict("增量与发布物组合的类型图不符".into()));
            }
            return self.derive_release(&appended);
        }
        let mut next = Self::load(
            Definition {
                hosts: self.definition.hosts,
                modules: change.definition.modules.clone(),
            },
            None,
        )?;
        next.parent_len = change.base_len;
        Ok(next)
    }

    pub fn same_program(&self, other: &Self) -> bool {
        self.definition == other.definition
            && self.release.as_deref().map(Release::version)
                == other.release.as_deref().map(Release::version)
    }

    // 工作选定的是一次发布，程序相同也可能有多个不同的源码快照。
    fn publication(&self) -> Option<(String, Option<String>)> {
        self.release().map(|r| {
            (
                r.version().to_owned(),
                r.project_revision().map(str::to_owned),
            )
        })
    }

    pub fn modules(&self) -> &[Artifact] {
        &self.definition.modules
    }
}

/// 默认在采用时读取最新状态。只有显式预演才固定读到的状态修订。
pub struct Plan<'p> {
    owner: Arc<()>,
    generation: u64,
    base: Option<(String, Option<String>)>,
    next: Cow<'p, Revision>,
    blockers: Vec<String>,
    migration: Migration,
    preview: Option<(u64, Candidate)>,
}

#[derive(Clone)]
struct Candidate {
    world: World,
    events: EventWindow,
}

enum EntryMode {
    Discard,
    Invoke,
    Work,
}

impl Plan<'_> {
    /// 在宿主回合之间保留候选。版本的定义和装载结果继续按引用共享。
    pub fn into_owned(self) -> Plan<'static> {
        Plan {
            owner: self.owner,
            generation: self.generation,
            base: self.base,
            next: Cow::Owned(self.next.into_owned()),
            migration: self.migration,
            blockers: self.blockers,
            preview: self.preview,
        }
    }

    /// 准备时的观察值。采用时再次检查。
    pub fn blockers(&self) -> &[String] {
        &self.blockers
    }
}

/// 受检位置保存实例、根见证及路径见证。句柄可复制，不持有内部地址。
#[derive(Clone)]
pub struct Handle {
    owner: Arc<()>,
    root_stamp: u64,
    place: Place,
}

/// 持有当前版本。没有保留历史的强引用，外界可在发布后释放旧版本。
pub struct Instance<'p> {
    owner: Arc<()>,
    generation: u64,
    revision: Revision,
    session: Session<'p>,
    handler: Option<faux_exec::external::TypedHandler<Value>>,
    finish_segment: Option<Arc<dyn Fn(bool) + Send + Sync>>,
    mail: crate::program::Inbox,
    tasks: Tasks<Revision>,
    activity: Arc<Activity>,
    closures: Closures,
    draining: bool,
    saves: Vec<SaveRequest>,
    state_revision: u64,
    pins: Vec<std::sync::Weak<Pin>>,
}

impl<'p> Instance<'p> {
    pub fn new(revision: &Revision) -> Result<Self, Error> {
        let activity = Arc::new(Activity::default());
        let mut instance = Self {
            handler: None,
            finish_segment: None,
            mail: Default::default(),
            tasks: Tasks::default(),
            owner: Arc::new(()),
            generation: 0,
            revision: revision.clone(),
            session: Session::new_shared(revision.loaded.clone())
                .map_err(Error::Failed)?
                .with_root_timer_snapshots(),
            closures: Closures::new(revision.loaded(), activity.clone()),
            activity,
            draining: false,
            saves: Vec::new(),
            state_revision: 0,
            pins: Vec::new(),
        };
        instance.bind_host();
        Ok(instance)
    }

    pub fn revision(&self) -> &Revision {
        &self.revision
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn closures(&self) -> &Closures {
        &self.closures
    }

    /// 新工作或外部借用通过当前实例注册，最后一个持有者退出后解除阻塞。
    pub fn hold(&self, kind: Hold, origin: impl Into<String>) -> Lease {
        self.activity.hold(kind, origin)
    }

    /// 宿主可在外部函数内登记资源，不必跨线程借用活实例。
    pub fn resource_holder(&self) -> impl Fn(String) -> Lease + Send + Sync + use<> {
        let activity = self.activity.clone();
        move |origin| activity.hold(Hold::Resource, origin)
    }

    pub fn blockers(&self) -> Vec<String> {
        let mut blockers = self.session.migration_blockers();
        blockers.extend(self.activity.blockers());
        blockers
    }

    /// 持久根和组件中的旧闭包取决于迁移处置。查询只读，不为环境另发宿主引用号。
    pub fn stored_blockers(&self, migration: &Migration) -> Vec<String> {
        self.stored_blockers_for(migration, None)
    }

    fn stored_blockers_for(&self, migration: &Migration, next: Option<&Loaded>) -> Vec<String> {
        let loaded = self.revision.loaded();
        if !self.closures.storage_can_hold_closures(loaded) {
            return Vec::new();
        }
        migration.stored_blockers_for(
            loaded,
            next,
            &self.session.world.resource_snapshot(),
            &self.session.world.entity_snapshot(),
        )
    }

    pub fn events(&self) -> &[Event] {
        &self.session.events
    }

    pub fn handle(&mut self, name: &str, path: &[Projection]) -> Result<Handle, Error> {
        self.track(Root::Resource(name.into()), name, path)
    }

    pub fn component_handle(
        &mut self,
        entity: u64,
        name: &str,
        path: &[Projection],
    ) -> Result<Handle, Error> {
        let root = self
            .session
            .world
            .component(entity, name)
            .map_err(|_| Error::Failed(format!("未知组件 {entity}.{name}")))?;
        self.track(root, name, path)
    }

    fn track(&mut self, root: Root, name: &str, path: &[Projection]) -> Result<Handle, Error> {
        let entity = match &root {
            Root::Component(id, ..) => Some(*id),
            _ => None,
        };
        Closures::projected(self.revision.loaded(), entity, name, path)?;
        let mut place = Place {
            root,
            path: Vec::new(),
        };
        let world = &mut self.session.world;
        let root_stamp = world
            .cell(&place)
            .map_err(|_| Error::Failed(format!("未知根 {name}")))?
            .stamp();
        for step in path {
            place = world
                .project(place, step.clone())
                .map_err(|_| Error::Failed(format!("无效的位置 {name}.{step:?}")))?;
        }
        Ok(Handle {
            owner: self.owner.clone(),
            root_stamp,
            place,
        })
    }

    fn bound_place<'a>(&mut self, handle: &'a Handle) -> Result<Cow<'a, Place>, Error> {
        if !Arc::ptr_eq(&self.owner, &handle.owner) {
            return Err(Error::Invalid);
        }
        let world = &mut self.session.world;
        let root = Place {
            root: handle.place.root.clone(),
            path: Vec::new(),
        };
        let same_root = world
            .cell(&root)
            .is_ok_and(|cell| cell.stamp() == handle.root_stamp);
        if same_root && world.cell(&handle.place).is_ok() {
            return Ok(Cow::Borrowed(&handle.place));
        }
        // 名字可以显式迁移。仅同一根见证允许重定位，全部子路径仍需逐步核对。
        let mut place = handle.place.clone();
        if !same_root {
            place.root = world
                .roots()
                .find(|(_, cell)| cell.stamp() == handle.root_stamp)
                .map(|(root, _)| root.clone())
                .ok_or(Error::Stale)?;
        }
        world.follow_fields(&mut place).map_err(|_| Error::Stale)?;
        Ok(Cow::Owned(place))
    }

    pub fn resolve(&mut self, handle: &Handle) -> Result<Value, Error> {
        let place = self.bound_place(handle)?;
        let value = self.session.world.read(&place).map_err(|_| Error::Stale)?;
        let (entity, name) = match &place.root {
            Root::Component(id, name, _) => (Some(*id), name),
            Root::Resource(name) => (None, name),
            Root::Local(..) => return Err(Error::Invalid),
        };
        self.closures.copy_at(
            self.revision.loaded(),
            entity,
            name,
            place.path.iter().map(|(step, _)| step),
            value,
        )
    }

    /// 借用前复核完整位置，不复制内容。借用只阻止换版，后续读取仍需 resolve。
    pub fn borrow_handle(
        &mut self,
        handle: &Handle,
        origin: impl Into<String>,
    ) -> Result<Lease, Error> {
        let place = self.bound_place(handle)?;
        self.session.world.cell(&place).map_err(|_| Error::Stale)?;
        let (entity, name) = match &place.root {
            Root::Component(id, name, _) => (Some(*id), name),
            Root::Resource(name) => (None, name),
            Root::Local(..) => return Err(Error::Invalid),
        };
        Ok(self.activity.borrow(
            origin,
            entity,
            name,
            place.path.iter().map(|(step, _)| step),
        ))
    }

    pub fn prepare<'r>(&self, next: &'r Revision) -> Result<Plan<'r>, Error> {
        self.prepare_with(next, Migration::default())
    }

    pub fn prepare_with<'r>(
        &self,
        next: &'r Revision,
        migration: Migration,
    ) -> Result<Plan<'r>, Error> {
        if next.parent_len != self.revision.modules().len() || !next.extends(&self.revision) {
            return Err(Error::Conflict("目标必须从当前版本直接派生".into()));
        }
        if let Some(target) = next.release()
            && (target.project_revision().is_some()
                || self.current_release().and_then(Release::project_revision).is_some())
        {
            let base = self
                .current_release()
                .ok_or_else(|| Error::Conflict("实例没有源码工程".into()))?;
            target.check_project_base(base).map_err(Error::Conflict)?;
        }
        Ok(self.plan(next, migration))
    }

    /// 显式撤销后缀变更。仍按当前数据准备迁移，成功后代次继续推进。
    pub fn prepare_rollback<'r>(
        &self,
        next: &'r Revision,
        migration: Migration,
    ) -> Result<Plan<'r>, Error> {
        if (self.current_release().is_some() && next.release.is_none())
            || !self.revision.extends(next)
        {
            return Err(Error::Conflict("撤销目标不是当前制品的精确前缀".into()));
        }
        Ok(self.plan(next, migration))
    }

    fn plan<'r>(&self, next: &'r Revision, migration: Migration) -> Plan<'r> {
        let mut blockers = self.blockers();
        blockers.extend(migration.event_blockers(
            &self.revision.loaded,
            &next.loaded,
            self.current_release().zip(next.release.as_deref()),
            &self.session.events,
        ));
        blockers.extend(self.stored_blockers_for(&migration, Some(next.loaded())));
        Plan {
            owner: self.owner.clone(),
            generation: self.generation,
            base: self.revision.publication(),
            next: Cow::Borrowed(next),
            blockers,
            migration,
            preview: None,
        }
    }

    pub fn check_plan(&self, plan: &Plan<'_>) -> Result<(), Error> {
        if !Arc::ptr_eq(&self.owner, &plan.owner) {
            return Err(Error::Invalid);
        }
        if self.generation != plan.generation
            || self.revision.publication() != plan.base
            || plan
                .preview
                .as_ref()
                .is_some_and(|(state, _)| self.state_revision != *state)
        {
            return Err(Error::Stale);
        }
        Ok(())
    }

    fn candidate(&self, plan: &Plan<'_>) -> Result<Candidate, Error> {
        self.candidate_cancellable(plan, &|| false)
    }

    fn candidate_cancellable(
        &self,
        plan: &Plan<'_>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Candidate, Error> {
        self.check_plan(plan)?;
        let blockers = self.blockers();
        if !blockers.is_empty() {
            return Err(Error::Blocked(blockers));
        }
        if let Some((_, world)) = &plan.preview {
            return Ok(world.clone());
        }
        let world = &self.session.world;
        let old = &self.revision.loaded;
        let next = &plan.next.loaded;
        let migration = &plan.migration;
        let resources = world.resource_snapshot();
        let components = world.entity_snapshot();
        let mut blockers = migration.event_blockers(
            old,
            next,
            self.current_release().zip(plan.next.release.as_deref()),
            &self.session.events,
        );
        if self.closures.storage_can_hold_closures(old) {
            blockers.extend(migration.stored_blockers_for(old, Some(next), &resources, &components));
        }
        if !blockers.is_empty() {
            return Err(Error::Blocked(blockers));
        }
        let events = self.session.map_events(|event| {
            let ty = &event.layout;
            migration.transfer(old, next, ty, ty, &event.value, &format!("已提交事件 {ty}"))
        })?;
        let state = migration.migrate_state(old, next, &resources, &components, cancelled)?;
        let world = world
            .migrated_with_fields(
                &old.program.config,
                &next.program.config,
                &state,
                &migration.field_sources(),
            )
            .map_err(Error::Failed)?;
        Ok(Candidate { world, events })
    }

    /// 显式预演读取完整托管图。其后发生的工作会使预演失效。
    pub fn preview(&self, plan: &mut Plan<'_>) -> Result<(), Error> {
        let world = self.candidate(plan)?;
        plan.preview = Some((self.state_revision, world));
        Ok(())
    }

    /// 和交付端使用相同的根视图。候选中的闭包不签发为活实例的引用。
    pub fn json_preview(&self, plan: &mut Plan<'_>) -> Result<Value, Error> {
        let state = self.candidate(plan)?;
        let snapshot = Closures::preview_snapshot(
            plan.next.loaded(),
            state.world.resource_snapshot(),
            state.world.entity_snapshot(),
        )?;
        plan.preview = Some((self.state_revision, state));
        Ok(snapshot)
    }

    /// 一次尝试。阻塞可在排空旧工作后重试，过期计划必须重新准备。
    pub fn adopt(&mut self, plan: &Plan<'_>) -> Result<(), Error> {
        self.adopt_cancellable(plan, || false)
    }

    /// 在每个根、实体及最终发布前轮询取消。预演命中时仍检查最终取消点。
    pub fn adopt_cancellable(
        &mut self,
        plan: &Plan<'_>,
        cancelled: impl Fn() -> bool,
    ) -> Result<(), Error> {
        let Candidate { world, events } = self.candidate_cancellable(plan, &cancelled)?;
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let next_generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| Error::Failed("发布代次耗尽".into()))?;
        let closures = Closures::new(plan.next.loaded(), self.activity.clone());
        let publication = self.activity.publication()?;
        self.session
            .publish_migrated_with_events(plan.next.loaded.clone(), world, events)
            .map_err(Error::Failed)?;
        self.revision = plan.next.as_ref().clone();
        self.closures = closures;
        self.generation = next_generation;
        drop(publication);
        self.mail.reset_observation();
        self.bind_host();
        self.pins.retain(|item| item.strong_count() != 0);
        Ok(())
    }

    fn meter(&self) -> FrameMeter {
        let config = &self.revision.loaded.program.config;
        FrameMeter {
            budget: config.budget,
            fuel: config.fuel,
        }
    }

    /// 同步调用无参数普通函数并丢弃返回值。若需取得返回值，请用 invoke。
    pub fn call(&mut self, entry: &str) -> Result<(), Error> {
        self.admit()?;
        self.run_work(entry, &[], None, EntryMode::Discard, None)?
            .ok_or_else(|| Error::Failed("同步根工作挂起".into()))
            .map(drop)
    }

    /// 普通根工作只允许按值传入参数。执行入口和结果均使用执行布局。
    pub fn invoke(&mut self, entry: &str, args: &[Value]) -> Result<Value, Error> {
        self.admit()?;
        self.execute(entry, args, None)
    }

    fn execute(&mut self, entry: &str, args: &[Value], work: Option<Work>) -> Result<Value, Error> {
        self.run_work(entry, args, work, EntryMode::Invoke, None)?
            .ok_or_else(|| Error::Failed("同步根工作挂起".into()))
    }

    /// 异步根也在接纳时选版。挂起后返回 None，旧版恢复栈由 drain_once 推进。
    pub fn work(&mut self, entry: &str, args: &[Value]) -> Result<Option<Value>, Error> {
        self.admit()?;
        self.run_work(entry, args, None, EntryMode::Work, None)
    }

    fn run_work(
        &mut self,
        entry: &str,
        args: &[Value],
        work: Option<Work>,
        mode: EntryMode,
        child: Option<i64>,
    ) -> Result<Option<Value>, Error> {
        let allow_task = matches!(mode, EntryMode::Work);
        if !allow_task && self.revision.suspending.contains(entry) {
            self.revision
                .loaded
                .check_synchronous(entry)
                .map_err(Error::Failed)?;
        }
        if self
            .revision
            .loaded
            .value_entry(entry, allow_task)
            .is_none()
        {
            return Err(Error::Failed(format!("无效的根入口 {entry}")));
        }
        let state = self.next_state()?;
        let decoded = self
            .closures
            .arguments(self.revision.loaded(), entry, args)?;
        if let Some(scope) = &work {
            self.tasks.enter(scope);
        }
        let observed = std::cell::Cell::new(false);
        let queued = self.session.task_count() != 0;
        let prior = self.session.host_requests.len();
        let cancelled = || {
            observed.set(work.as_ref().is_some_and(Work::cancelled));
            observed.get()
        };
        let mut result = match child {
            Some(id) => self
                .session
                .child_segment(id, entry, &decoded, self.meter(), &cancelled),
            None => {
                self.session
                    .root_cancellable(entry, &decoded, 0, false, self.meter(), &cancelled)
            }
        }
        .map_err(Error::Failed)
        .and_then(|r| {
            r.map_err(|fault| {
                if observed.get() {
                    Error::Cancelled
                } else {
                    Error::Fault(fault)
                }
            })
        });
        if let Some(finish) = &self.finish_segment {
            finish(result.is_ok());
        }
        if let Ok(Some(value)) = &mut result {
            // 只有实际交给宿主的闭包才登记租约。结算本工作申请的变更前就丢弃其余值。
            if matches!(mode, EntryMode::Discard) {
                *value = Value::Null;
            } else {
                self.closures
                    .returned(self.revision.loaded(), entry, value)?;
            }
        }
        if result.is_ok() {
            self.bind_requests(prior)?;
        }
        let suspended = matches!(result, Ok(None));
        let queue = (suspended && child.is_none()).then(|| self.session.task_count() - 1);
        let children = self.tasks.commit(result.is_ok(), queue, || {
            work.clone().unwrap_or_else(|| self.task_root(entry))
        });
        // 先释放已消费的回调。还有父任务或其他引用时采用仍会被阻塞。
        drop(work);
        if result.is_ok() {
            self.state_revision = state;
            self.bind_saves(queued);
        }
        crate::program::settle(
            self,
            result.is_ok(),
            crate::program::Progress::Root {
                entry,
                args,
                suspended,
                children,
            },
        );
        result
    }

    fn next_state(&self) -> Result<u64, Error> {
        self.state_revision
            .checked_add(1)
            .ok_or_else(|| Error::Failed("工作修订耗尽".into()))
    }

    fn task_root(&self, name: &str) -> Work {
        Work::bind(
            self.owner.clone(),
            self.generation,
            self.revision.clone(),
            self.activity.clone(),
            name,
        )
    }

    /// 只推进当前版本的一次子任务或延迟工作，不启动框架系统。
    pub fn drain_once(&mut self) -> Result<(), Error> {
        let queued = self.session.task_count() != 0 || !self.session.timers().is_empty();
        if self.tasks.clone().advance(queued, |id, work, entry, args| {
            let result = work
                .check(&self.owner, self.generation)
                .and_then(|()| self.run_work(entry, args, Some(work), EntryMode::Work, Some(id)));
            if result.is_err() {
                self.session.cancel_child(id);
            }
            result
        }) {
            crate::program::finish_deferred(self);
            return Ok(());
        }
        // 没有工作或待过期事件时，轮询不提交空帧，也不使已有迁移预演过期。
        if !queued && self.events().is_empty() {
            crate::program::finish_deferred(self);
            return Ok(());
        }
        let state = self.next_state()?;
        // 框架的 step 会清空上一帧的请求。活实例保留宿主尚未领取的所有提交。
        let pending = self.session.task_count() != 0;
        let mut prior = self.session.take_host_requests();
        let mut segments = crate::program::Segments::default();
        let result = self
            .session
            .step_with_progress(&[], Vec::new(), self.meter(), |old, next| {
                segments.finish(&self.mail, self.tasks.segment_children(old, next));
            })
            .map_err(Error::Failed)
            .and_then(|r| r.map_err(Error::Fault));
        let start = prior.len();
        prior.append(&mut self.session.host_requests);
        self.session.host_requests = prior;
        if let Some(finish) = &self.finish_segment {
            finish(result.is_ok());
        }
        if result.is_ok() {
            self.bind_requests(start)?;
            self.state_revision = state;
        }
        self.tasks
            .commit_step(result.is_ok(), || self.task_root("queue"));
        if result.is_ok() {
            self.bind_saves(pending);
        }
        let suspended = self.session.task_count() > 0;
        crate::program::settle(
            self,
            result.is_ok(),
            crate::program::Progress::Step { suspended },
        );
        result.map(drop)
    }

    pub fn set_extern_handler(&mut self, handler: Option<faux_exec::reference::ExternHandler>) {
        self.set_typed_handler(handler.map(faux_exec::external::by_name));
    }

    pub fn set_typed_handler(&mut self, handler: Option<faux_exec::external::TypedHandler<Value>>) {
        self.handler = handler;
        self.bind_host();
    }

    /// 通知宿主结算本地领取等托管操作。同步工作、子任务和队列步均按实际提交结果
    /// 通知一次，先于本段发起的换版。已发出的外调不在回滚范围内。
    pub fn set_segment_handler(&mut self, finish: impl Fn(bool) + Send + Sync + 'static) {
        self.finish_segment = Some(Arc::new(finish));
    }

    fn bind_requests(&mut self, start: usize) -> Result<(), Error> {
        for request in &mut self.session.host_requests[start..] {
            self.closures.queued(request)?;
        }
        Ok(())
    }

    /// 按提交顺序领取尚未交付的 print 输出。读取不改变业务数据修订。
    pub fn take_output(&mut self) -> Vec<String> {
        std::mem::take(&mut self.session.output)
    }

    pub fn take_host_requests(&mut self) -> Vec<faux_exec::reference::HostRequest> {
        self.session.take_host_requests()
    }

    pub fn value(&self, name: &str) -> Option<Value> {
        self.session.world.resource_snapshot().remove(name)
    }
}
