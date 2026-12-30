use crate::external::{Call as ExternalCall, TypedHandler, by_name};
use crate::{abi::*, check::data, ir::*, model::*, snapshot::*};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{borrow::Cow, collections::BTreeMap, sync::{Arc, OnceLock}};

mod observe;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Operand {
    Data(Value),
    Place(Place),
    Cursor {
        candidates: Vec<Root>,
        index: usize,
    },
    EntityCursor {
        candidates: Vec<(u64, Vec<Root>)>,
        index: usize,
    },
    QueryCursor {
        candidates: Vec<(u64, Vec<Root>)>,
        first: usize,
        second: usize,
    },
    InputCursor {
        items: Vec<Value>,
        index: usize,
    },
    ArrayCursor {
        place: Place,
        index: usize,
    },
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub activation: u64,
    pub region: Id,
    pub point: Site,
    pub result: Option<Id>,
    pub layer: bool,
    pub window: Names<Operand>,
    pub slots: Names<Operand>,
    pub owner: Option<Id>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub session: Id,
    pub schema: Id,
    pub segments: Vec<Segment>,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Done(Value),
    Suspended,
    Failed(Fault),
}
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub world: World,
    pub task: Task,
    pub frame: u64,
    /// 激活号计数：新的段取它加一。
    pub serial: u64,
}
pub type Addresses<'a> = Names<OnceLock<BTreeMap<Cow<'a, Site>, usize>>>;

pub fn addresses<'a>(program: &Program) -> Addresses<'a> {
    program.regions.keys().map(|id| (id.clone(), OnceLock::new())).collect()
}

/// 宿主同步外部函数指针类型（接收按声明顺序排列的实参值，返回目标布局值）。
pub type ExternFn = fn(&[Value]) -> Result<Value, String>;

/// 通用宿主外部函数回调（按全限定外部函数名分发，返回 `None` 表示未拦截）。
pub type ExternHandler =
    Arc<dyn Fn(&str, &[Value]) -> Option<Result<Value, String>> + Send + Sync>;

/// 激活号和实体出生序号属于不同的名字空间。保留通常的起点，
/// 但不能让高位实体编号在第一段执行前耗尽整个激活号空间。
/// 出生序号仍由世界原样保存，Spawn 在扣费之后检查溢出。
pub fn activation_seed(born: u64) -> u64 {
    born.clamp(1, i64::MAX as u64)
}

pub fn initial_serial(config: &Config) -> u64 {
    activation_seed(config.installed.iter().map(|(born, _, _)| *born).max().unwrap_or(1))
}

/// 无返回值或返回空记录的外调未注册同步回调时，由执行器收集的通用宿主请求。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostRequest {
    pub call: String,
    pub args: Vec<Value>,
    /// 宿主领取前按本次调用布局登记闭包。对外 JSON 仍只有调用名和实参。
    #[serde(skip)]
    pub params: Arc<[String]>,
    /// 只看参数不能区分返回不同空记录的泛型外调。
    #[serde(skip)]
    pub result: String,
}

impl HostRequest {
    /// 旧的请求 JSON 只有 call 和 args。需要签名的宿主可一并取走调用点布局。
    pub fn layout(&self) -> Value {
        json!({"params":self.params.as_ref(),"result":self.result})
    }
}

struct Driver<'a, 'p> {
    program: &'a Program,
    addresses: &'a Addresses<'p>,
    trace: Option<&'a mut Vec<String>>,
    observed: Option<&'a mut Vec<ObservedWrite>>,
    budget: u64,
    fuel: u64,
    segment: u64,
    visible: &'a [Event],
    inputs: &'a [Event],
    /// 会话里尚未到期（或本帧稍后才到期）的定时动作，快照要带上它们。
    timers: &'a [(u64, Launch)],
    /// 本帧的快照表。帧内跨段共享，帧提交时清空（同快速 VM 的 `driver.snapshots`）。
    snapshots: Snapshots,
    externs: Option<&'a BTreeMap<String, ExternFn>>,
    extern_handler: Option<&'a TypedHandler<Value>>,
    outbox: Outbox,
}

/// 已提交根工作中实际执行的值写入。位置带见证号，可以区分同路径的不同对象。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ObservedWrite {
    pub region: Id,
    pub site: Site,
    pub place: Place,
    /// 这一步实际替换、加入或移除的记录字段和变体。只在显式观察时计算。
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub members: std::collections::BTreeSet<(Id, Id)>,
    /// 作为表键或集合元素加入和撤下的成员。键中的字段没有可写位置。
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty", rename = "insertedKeys")]
    pub inserted_keys: std::collections::BTreeSet<(Id, Id)>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty", rename = "removedKeys")]
    pub removed_keys: std::collections::BTreeSet<(Id, Id)>,
    /// 无法还原完整键时保留已确认的观察，不把未解码当作没有成员。
    #[serde(default, skip_serializing_if = "std::ops::Not::not", rename = "unknownKeys")]
    pub unknown_keys: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub layout: Id,
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    pub target: Id,
    pub args: Names<Operand>,
    pub owner: Option<Id>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Outbox {
    pub events: Vec<Event>,
    pub started: Vec<Launch>,
    pub timers: Vec<(u64, Launch)>,
    pub output: Vec<String>,
    pub saves: Vec<StoredSave>,
    pub overlay: Vec<Value>,
    pub host_requests: Vec<HostRequest>,
}

/// 独立任务推进一帧时的出箱与快照表，供执行器逐帧对照。
#[derive(Debug, PartialEq)]
pub struct FrameEffects {
    pub outbox: Outbox,
    pub snapshots: Snapshots,
}

/// 一次 `WriteSave` 的留痕：票据、槽名和解析到的世界快照。
///
/// 与快速 VM 的 `Effect::Save` 一样，句柄在本帧内有效；跨帧的旧句柄解析不到内容，
/// 记 `None`（VM 此时退化成帧末存档）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredSave {
    pub issued: String,
    pub slot: String,
    pub snapshot: Option<WorldSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutionFault {
    pub kind: Fault,
    pub frame: u64,
    pub segment: u64,
    pub site: Site,
}

pub struct FrameMeter {
    pub budget: u64,
    pub fuel: u64,
}

/// 引用构建期执行形，或持有可独立回收的发布版本。
#[derive(Clone)]
enum ProgramRef<'a> {
    Borrowed(&'a Program),
    Shared(Arc<dyn AsRef<Program> + Send + Sync>),
}

impl std::ops::Deref for ProgramRef<'_> {
    type Target = Program;
    fn deref(&self) -> &Program {
        match self {
            Self::Borrowed(program) => program,
            Self::Shared(program) => program.as_ref().as_ref(),
        }
    }
}

/// 帧内按段发布的事件保留段号。根调用随后产生的事件只对视图可见。
#[derive(Clone, Default)]
pub struct EventWindow {
    events: Vec<Event>,
    segments: Vec<u64>,
}

#[derive(Clone)]
pub struct Session<'a> {
    program: ProgramRef<'a>,
    addresses: Arc<Addresses<'a>>,
    local_handles: Arc<std::collections::BTreeSet<Id>>,
    pub world: World,
    pub frame: u64,
    pub events: Vec<Event>,
    pub output: Vec<String>,
    pub log: Vec<String>,
    pub overlay: Vec<Value>,
    pub host_requests: Vec<HostRequest>,
    /// 本帧已发出的存档请求，带解析到的世界快照；帧提交后由外壳处理。
    pub saves: Vec<StoredSave>,
    externs: Arc<BTreeMap<String, ExternFn>>,
    extern_handler: Option<TypedHandler<Value>>,
    queue: Vec<Task>,
    // 结构化任务由父任务按编号驱动。普通 step 不能唤醒它们或消费它们的返回值。
    children: Arc<BTreeMap<i64, Arc<Task>>>,
    timers: Vec<(u64, Launch)>,
    snapshot_root_timers: bool,
    snapshots: Snapshots,
    published: Vec<(u64, Event)>,
    serial: u64,
    // 已提交输入仅供本帧的表现入口重读。普通工作没有帧输入。
    view_inputs: Option<Arc<[Event]>>,
}

impl<'a> Session<'a> {
    pub fn new(program: &'a Program) -> Result<Self, String> {
        Self::create(ProgramRef::Borrowed(program))
    }

    pub fn new_shared(program: Arc<dyn AsRef<Program> + Send + Sync>) -> Result<Self, String> {
        Self::create(ProgramRef::Shared(program))
    }

    /// 持续接单的根工作能拍到此前已提交的定时动作。只有 step 才结算到期项。
    pub fn with_root_timer_snapshots(mut self) -> Self {
        self.snapshot_root_timers = true;
        self
    }

    fn create(program: ProgramRef<'a>) -> Result<Self, String> {
        program.check()?;
        Ok(Self {
            addresses: Arc::new(addresses(&program)),
            local_handles: Arc::new(program.config.work_local_layouts()),
            world: World::new(&program.config),
            frame: 0,
            events: vec![],
            output: vec![],
            log: vec![],
            overlay: vec![],
            host_requests: vec![],
            saves: vec![],
            externs: Arc::new(BTreeMap::new()),
            extern_handler: None,
            queue: vec![],
            children: Arc::default(),
            timers: vec![],
            snapshot_root_timers: false,
            snapshots: Snapshots::default(),
            published: vec![],
            serial: initial_serial(&program.config),
            program,
            view_inputs: None,
        })
    }

    /// 列出仍能让后续执行观察到旧版工作上下文的项。到期但尚未执行的定时器也须排空。
    pub fn rebind_blockers(&self) -> Vec<String> {
        let mut blockers = self.migration_blockers();
        if !self.events.is_empty() || !self.published.is_empty() {
            blockers.push("旧版事件仍可见".into());
        }
        blockers
    }

    fn task_path(task: &Task) -> String {
        task.segments.iter()
            .map(|s| format!("{}#{}@{}", s.region, s.activation, s.point))
            .collect::<Vec<_>>().join(" → ")
    }

    fn child_blockers(&self) -> impl Iterator<Item = String> + '_ {
        self.children.iter().map(|(id, task)| format!("挂起的子任务 {id}：{}", Self::task_path(task)))
    }

    fn check_child_export(&self) -> Result<(), String> {
        if self.children.is_empty() { return Ok(()); }
        Err(format!("普通续体格式不包含父子关系，请先排空或取消：{}", self.child_blockers().collect::<Vec<_>>().join("、")))
    }

    /// 完整迁移允许连同事件窗口一起换版。没有事件映射的低层重绑仍须等待事件过期。
    pub fn migration_blockers(&self) -> Vec<String> {
        let mut blockers = Vec::new();
        for task in &self.queue {
            blockers.push(format!("待启动或挂起的任务 {}", Self::task_path(task)));
        }
        blockers.extend(self.child_blockers());
        for (due, launch) in &self.timers {
            blockers.push(format!("未结算的定时器 {}@{due}", launch.target));
        }
        // 当前表现入口仍能读取这批输入，不能按新布局解码。
        if self.view_inputs.is_some() {
            blockers.push("旧版输入仍可见".into());
        }
        if !self.snapshots.is_empty() {
            blockers.push("仍有帧内快照".into());
        }
        blockers
    }

    /// 在已提交的静止边界仅替换执行形与地址表，保留世界、计数器和已提交的输出。
    /// 实验性底层接口，只校验执行配置和会话内部的阻塞项。调用方须另行检查
    /// 版本来源、状态契约、外借续体及持久值中的代码引用。
    pub fn rebind_quiescent(&mut self, program: &'a Program) -> Result<(), String> {
        let blockers = self.rebind_blockers();
        if !blockers.is_empty() {
            return Err(blockers.join("、"));
        }
        program.check()?;
        let mut config = program.config.clone();
        config.session.clone_from(&self.program.config.session);
        if config != self.program.config {
            return Err("静止换版要求除会话标识外的执行配置完全一致".into());
        }
        let next_addresses = Arc::new(addresses(program));
        self.program = ProgramRef::Borrowed(program);
        self.addresses = next_addresses;
        Ok(())
    }

    /// 检查迁移后的完整根，最后一次性替换执行形、寻址表和状态。
    /// 只在已核对版本、实例、资源和外部引用的发布区间内调用。
    pub fn publish_migrated(
        &mut self,
        program: Arc<dyn AsRef<Program> + Send + Sync>,
        world: World,
    ) -> Result<(), String> {
        let blockers = self.rebind_blockers();
        if !blockers.is_empty() { return Err(blockers.join("、")); }
        self.publish_migrated_with_events(program, world, EventWindow::default())
    }

    pub fn map_events<E>(&self, mut convert: impl FnMut(&Event) -> Result<Value, E>) -> Result<EventWindow, E> {
        let events = self.events.iter().map(|event| {
            Ok(Event { layout: event.layout.clone(), value: convert(event)? })
        }).collect::<Result<Vec<_>, E>>()?;
        let segments = self.published.iter().map(|(position, _)| *position).collect();
        Ok(EventWindow { events, segments })
    }

    pub fn publish_migrated_with_events(
        &mut self,
        program: Arc<dyn AsRef<Program> + Send + Sync>,
        world: World,
        window: EventWindow,
    ) -> Result<(), String> {
        let blockers = self.migration_blockers();
        if !blockers.is_empty() { return Err(blockers.join("、")); }
        let program = ProgramRef::Shared(program);
        program.check()?;
        let cfg = &program.config;
        let values = world.resource_snapshot();
        if !values.keys().eq(cfg.resources.keys()) || values.iter().any(|(name,value)| {
            !crate::check::fits(value, &cfg.resources[name].0, &cfg.layouts)
        }) || world.entity_snapshot().values().any(|parts| parts.iter().any(|(name,value)| {
            !cfg.components.get(name).is_some_and(|ty| crate::check::fits(value, ty, &cfg.layouts))
        })) || world.roots().any(|(root,_)| matches!(root, Root::Local(..))) {
            return Err("迁移结果和目标执行布局不符".into());
        }
        if window.segments.len() > window.events.len() || window.events.iter().any(|event| {
            !cfg.layouts.contains_key(&event.layout)
                || !crate::check::fits(&event.value, &event.layout, &cfg.layouts)
        }) {
            return Err("迁移后的事件与目标布局不符".into());
        }
        let next_addresses = Arc::new(addresses(&program));
        let published = window.segments.into_iter().zip(window.events.iter().cloned()).collect();
        self.published = published;
        self.events = window.events;
        self.program = program;
        self.addresses = next_addresses;
        self.world = world;
        Ok(())
    }

    pub fn register_extern(&mut self, name: impl Into<String>, handler: ExternFn) {
        Arc::make_mut(&mut self.externs).insert(name.into(), handler);
    }

    /// 本帧快照表里的条目数。帧提交后归零，用于核对句柄只在一帧内有效。
    pub fn snapshot_count(&self) -> usize {
        self.snapshots.len()
    }

    pub fn register_externs(
        &mut self,
        handlers: impl IntoIterator<Item = (impl Into<String>, ExternFn)>,
    ) {
        let map = Arc::make_mut(&mut self.externs);
        for (name, handler) in handlers {
            map.insert(name.into(), handler);
        }
    }

    pub fn set_extern_handler(&mut self, handler: Option<ExternHandler>) {
        self.set_typed_handler(handler.map(by_name));
    }

    pub fn set_typed_handler(&mut self, handler: Option<TypedHandler<Value>>) {
        self.extern_handler = handler;
    }

    pub fn take_host_requests(&mut self) -> Vec<HostRequest> {
        std::mem::take(&mut self.host_requests)
    }

    pub fn task_count(&self) -> usize {
        self.queue.len()
    }

    pub fn tasks(&self) -> &[Task] {
        &self.queue
    }

    pub fn timers(&self) -> &[(u64, Launch)] {
        &self.timers
    }

    pub fn published(&self) -> &[(u64, Event)] {
        &self.published
    }

    pub fn save_suspended<T>(
        &mut self,
        mut encode: impl FnMut(&Task) -> Result<T, String>,
    ) -> Result<Vec<T>, String> {
        self.check_child_export()?;
        let saved = self.queue.iter().map(&mut encode).collect::<Result<_, _>>()?;
        self.queue.clear();
        Ok(saved)
    }

    pub fn restore_suspended(&mut self, queue: Vec<Task>) -> Result<(), String> {
        self.check_child_export()?;
        if !self.queue.is_empty() {
            return Err("恢复续体前任务队列必须为空".into());
        }
        self.replace_suspended(queue)
    }

    pub fn map_suspended(
        &mut self,
        mut restore: impl FnMut(&Task) -> Result<Task, String>,
    ) -> Result<(), String> {
        self.check_child_export()?;
        let queue = self.queue.iter().map(&mut restore).collect::<Result<Vec<_>, _>>()?;
        self.replace_suspended(queue)
    }

    fn replace_suspended(&mut self, queue: Vec<Task>) -> Result<(), String> {
        if queue.iter().any(|task| task.session != self.program.config.session || task.schema != "exec.1") {
            return Err("续体的会话或格式不符".into());
        }
        if let Some(activation) = queue
            .iter()
            .flat_map(|task| &task.segments)
            .map(|segment| segment.activation)
            .max()
        {
            self.serial = self.serial.max(activation);
        }
        self.queue = queue;
        Ok(())
    }

    /// 提交本帧的存档请求：核对票据与槽名，留痕到 `saves`，并写一行日志。
    ///
    /// 与快速 VM 的 `commit_effects` 一致：票据不符拒写；票符合就记下请求。
    /// exec 不写文件系统（裁判只定义语义），写盘由外壳做。
    fn commit_saves(&mut self, saves: Vec<StoredSave>) {
        commit_saves(self.frame, &mut self.log, &mut self.saves, saves);
    }

    fn launch(&mut self, program: &Program, launch: Launch) -> Task {
        self.serial += 1;
        Task {
            session: program.config.session.clone(),
            schema: "exec.1".into(),
            segments: vec![program.segment(
                &launch.target,
                self.serial,
                launch.args,
                launch.owner,
                None,
                false,
            )],
        }
    }

    fn run_segment(
        &mut self,
        program: &Program,
        task: Task,
        position: u64,
        meter: &mut FrameMeter,
        visible: &[Event],
        inputs: &[Event],
        cancelled: &dyn Fn() -> bool,
        observed: Option<&mut Vec<ObservedWrite>>,
    ) -> Result<(Option<Task>, Outbox, Option<Value>), ExecutionFault> {
        let mut state = State {
            world: std::mem::take(&mut self.world),
            task,
            frame: self.frame + 1,
            serial: self.serial,
        };
        let mut driver = Driver {
            program,
            addresses: &self.addresses,
            trace: None,
            observed,
            budget: meter.budget,
            fuel: meter.fuel,
            segment: position,
            visible,
            inputs,
            timers: &self.timers,
            snapshots: std::mem::take(&mut self.snapshots),
            externs: Some(&self.externs),
            extern_handler: self.extern_handler.as_ref(),
            outbox: Outbox::default(),
        };
        let status = driver.execute_while(&mut state, cancelled);
        self.world = state.world;
        self.serial = state.serial;
        self.snapshots = driver.snapshots;
        *meter = FrameMeter {
            budget: driver.budget,
            fuel: driver.fuel,
        };
        status.map(|status| {
            (
                (status == Status::Suspended).then_some(state.task),
                driver.outbox,
                match status {
                    Status::Done(value) => Some(value),
                    _ => None,
                },
            )
        })
    }

    pub fn root(
        &mut self,
        target: &str,
        position: u64,
        view: bool,
        meter: FrameMeter,
    ) -> Result<Result<(), ExecutionFault>, String> {
        self.root_values(target, &[], position, view, meter)
            .map(|result| result.map(|_| ()))
    }

    /// 根工作只从宿主复制布局验证过的值，不能从另一个工作传入位置。
    /// 正常返回 Some，挂起返回 None。故障时不发布本次写入或排队动作。
    pub fn root_values(
        &mut self,
        target: &str,
        values: &[Value],
        position: u64,
        view: bool,
        meter: FrameMeter,
    ) -> Result<Result<Option<Value>, ExecutionFault>, String> {
        self.root_cancellable(target, values, position, view, meter, &|| false)
    }

    /// 每步之前以及本段结算前检查取消。该段的状态、启动动作和出箱只在正常结束时提交。
    pub fn root_cancellable(
        &mut self,
        target: &str,
        values: &[Value],
        position: u64,
        view: bool,
        meter: FrameMeter,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Result<Option<Value>, ExecutionFault>, String> {
        self.execute_root(target, values, position, view, meter, cancelled, None, None)
    }

    /// 首次调用复制实参，随后在同一编号的原调用栈上恢复。段内故障和取消
    /// 不发布本段的状态，之前已提交的挂起点可供重试或由 cancel_child 释放。
    pub fn child_segment(
        &mut self,
        id: i64,
        target: &str,
        values: &[Value],
        meter: FrameMeter,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Result<Option<Value>, ExecutionFault>, String> {
        self.execute_root(target, values, 0, false, meter, cancelled, None, Some(id))
    }

    /// 丢弃挂起任务的整个调用栈。进入下层通知时复用激活号，只回收一次。
    pub fn cancel_child(&mut self, id: i64) {
        if let Some(task) = Arc::make_mut(&mut self.children).remove(&id) {
            for segment in task.segments.iter().rev().filter(|s| !s.layer) {
                self.world.leave(segment.activation);
            }
        }
    }

    /// 选择性记录值写入。故障丢弃试算中的观察，调用者只收到故障本身。
    pub fn root_observed(
        &mut self,
        target: &str,
        values: &[Value],
        position: u64,
        view: bool,
        meter: FrameMeter,
    ) -> Result<Result<(Option<Value>, Vec<ObservedWrite>), ExecutionFault>, String> {
        let mut observed = vec![];
        self.execute_root(target, values, position, view, meter, &|| false, Some(&mut observed), None)
            .map(|outcome| outcome.map(|value| (value, observed)))
    }

    fn execute_root(
        &mut self,
        target: &str,
        values: &[Value],
        position: u64,
        view: bool,
        mut meter: FrameMeter,
        cancelled: &dyn Fn() -> bool,
        observed: Option<&mut Vec<ObservedWrite>>,
        child: Option<i64>,
    ) -> Result<Result<Option<Value>, ExecutionFault>, String> {
        let program = &*self.program;
        let (mut pending, task) = if let Some((id, task)) = child.and_then(|id| self.children.get(&id).map(|t| (id, t))) {
            if task.segments[0].region != target {
                return Err(format!("子任务 {id} 已绑定到 {}，不能恢复到 {target}", task.segments[0].region));
            }
            (self.clone(), (**task).clone())
        } else {
            let region = program.regions.get(target).ok_or("根入口不存在")?;
            if region.header.signature.has_local_handles(&self.local_handles) {
                return Err(format!("根入口 {target} 不能传递世界快照或存档票据"));
            }
            let params = &region.header.signature.params;
            if params.len() != values.len() {
                return Err("根入口参数个数不符".into());
            }
            let mut args = Names::new();
            for ((name, ty), value) in params.iter().zip(values) {
                if !matches!(ty, Ty::Value(id) if crate::check::fits(value, id, &program.config.layouts)) {
                    return Err(format!("根入口参数 {name} 需要匹配布局的值"));
                }
                args.insert(name.clone(), Operand::Data(value.clone()));
            }
            let mut pending = self.clone();
            let task = pending.launch(program, Launch { target: target.into(), args, owner: None });
            (pending, task)
        };
        let visible = if view { pending.events.clone() } else { vec![] };
        let inputs = if view { self.view_inputs.as_deref().unwrap_or_default() } else { &[] };
        // 帧驱动的 Simulation::root 没有 active_timers。持续接单的工作沿用实例队列。
        let waiting = (!self.snapshot_root_timers).then(|| std::mem::take(&mut pending.timers));
        match pending.run_segment(program, task, position, &mut meter, &visible, inputs, cancelled, observed) {
            Ok((sleeping, outbox, result)) => {
                pending.events.extend(outbox.events);
                pending.output.extend(outbox.output);
                if view {
                    pending.overlay.extend(outbox.overlay);
                }
                pending.host_requests.extend(outbox.host_requests);
                pending.commit_saves(outbox.saves);
                if let Some(waiting) = waiting {
                    pending.timers = waiting;
                }
                pending.timers.extend(outbox.timers);
                for launch in outbox.started {
                    let task = pending.launch(program, launch);
                    pending.queue.push(task);
                }
                // 帧已提交：句柄只在本帧内有效。
                pending.snapshots.clear();
                *self = pending;
                // 丢掉段前快照后才更新子任务表。没有分支时不必复制其他挂起任务。
                match (child, sleeping) {
                    (Some(id), Some(task)) => { Arc::make_mut(&mut self.children).insert(id, Arc::new(task)); }
                    (Some(id), None) => { Arc::make_mut(&mut self.children).remove(&id); }
                    (None, task) => self.queue.extend(task),
                }
                Ok(Ok(result))
            }
            Err(fault) => Ok(Err(fault)),
        }
    }

    pub fn step(
        &mut self,
        systems: &[Id],
        inputs: Vec<Event>,
        meter: FrameMeter,
    ) -> Result<Result<u64, ExecutionFault>, String> {
        self.step_with_progress(systems, inputs, meter, |_, _| {})
    }

    /// 每段报告旧队列中的位置与下一次恢复的位置。新入队的任务没有旧位置，
    /// 已结束的段没有恢复位置。只有整步提交后，调用方才能采用这些对应关系。
    pub fn step_with_progress(
        &mut self,
        systems: &[Id],
        inputs: Vec<Event>,
        mut meter: FrameMeter,
        mut progress: impl FnMut(Option<usize>, Option<usize>),
    ) -> Result<Result<u64, ExecutionFault>, String> {
        let program = &*self.program;
        if !systems.iter().all(|id| {
            program
                .regions
                .get(id)
                .is_some_and(|region| region.header.signature.params.is_empty())
        }) {
            return Err("系统入口不存在或需要参数".into());
        }
        if !inputs.iter().all(|input| {
            program.config.layouts.contains_key(&input.layout)
                && crate::check::fits(&input.value, &input.layout, &program.config.layouts)
        }) {
            return Err("外壳输入不合布局".into());
        }
        let mut pending = self.clone();
        pending.host_requests.clear();
        let (due, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut pending.timers)
            .into_iter()
            .partition(|(due, _)| *due <= pending.frame);
        pending.timers = waiting;
        let mut roots = std::collections::VecDeque::new();
        roots.extend(due.into_iter().map(|(_, launch)| launch));
        roots.extend(systems.iter().map(|target| Launch {
            target: target.clone(),
            args: Names::new(),
            owner: None,
        }));
        let entering = roots.len();
        let mut queue = std::collections::VecDeque::from(std::mem::take(&mut pending.queue));
        let mut published = Vec::new();
        let mut position = 0;
        while let Some(task) = roots
            .pop_front()
            .map(|launch| pending.launch(program, launch))
            .or_else(|| queue.pop_front())
        {
            let visible = self
                .published
                .iter()
                .filter(|(index, _)| *index >= position)
                .chain(&published)
                .map(|(_, event): &(u64, Event)| event.clone())
                .collect::<Vec<_>>();
            let (sleeping, outbox, _) =
                match pending.run_segment(program, task, position, &mut meter, &visible, &inputs, &||false, None) {
                    Ok(result) => result,
                    Err(failure) => return Ok(Err(failure)),
                };
            let old = (position as usize).checked_sub(entering).filter(|&n| n < self.queue.len());
            progress(old, sleeping.as_ref().map(|_| pending.queue.len()));
            pending.queue.extend(sleeping);
            pending.timers.extend(outbox.timers);
            pending.output.extend(outbox.output);
            pending.host_requests.extend(outbox.host_requests);
            pending.commit_saves(outbox.saves);
            published.extend(outbox.events.into_iter().map(|event| (position, event)));
            for launch in outbox.started {
                queue.push_back(pending.launch(program, launch));
            }
            position += 1;
        }
        pending.events = published.iter().map(|(_, event)| event.clone()).collect();
        pending.overlay.clear();
        pending.view_inputs = (!inputs.is_empty()).then(|| inputs.into());
        pending.published = published;
        pending.frame += 1;
        // 帧已提交：跨帧的旧句柄不再解析得到内容，与快速 VM 的 `commit_effects` 一致。
        pending.snapshots.clear();
        *self = pending;
        Ok(Ok(position))
    }
}

impl Program {
    fn segment(
        &self,
        id: &str,
        activation: u64,
        window: Names<Operand>,
        owner: Option<Id>,
        result: Option<Id>,
        layer: bool,
    ) -> Segment {
        let region = &self.regions[id];
        Segment {
            activation,
            region: id.into(),
            point: region.steps[0].site.clone(),
            result,
            layer,
            slots: window.clone(),
            window,
            owner: region.header.owner.clone().or(owner),
        }
    }
    pub fn start(&self) -> Result<State, String> {
        self.check()?;
        let serial = initial_serial(&self.config) + 1;
        Ok(State {
            world: World::new(&self.config),
            task: Task {
                session: self.config.session.clone(),
                schema: "exec.1".into(),
                segments: vec![self.segment(
                    &self.config.entry,
                    serial,
                    Names::new(),
                    None,
                    None,
                    false,
                )],
            },
            frame: 0,
            serial,
        })
    }
    pub fn run(&self) -> Result<(Vec<String>, Status), String> {
        let mut state = self.start()?;
        let mut trace = vec![];
        loop {
            let status = state.advance(self, &mut trace)?;
            if status != Status::Suspended {
                return Ok((trace, status));
            }
        }
    }
}

impl State {
    pub fn advance(
        &mut self,
        program: &Program,
        trace: &mut Vec<String>,
    ) -> Result<Status, String> {
        let mut meter = FrameMeter {
            budget: program.config.budget,
            fuel: program.config.fuel,
        };
        Ok(self
            .advance_metered(program, trace, &mut meter, 0)?
            .unwrap_or_else(|fault| Status::Failed(fault.kind)))
    }

    pub fn advance_metered(
        &mut self,
        program: &Program,
        trace: &mut Vec<String>,
        meter: &mut FrameMeter,
        segment: u64,
    ) -> Result<Result<Status, ExecutionFault>, String> {
        self.advance_observed(program, trace, meter, segment)
            .map(|result| result.map(|(status, _)| status))
    }

    /// 同 `advance_metered`，并返回成功帧的出箱和快照表。
    pub fn advance_observed(
        &mut self,
        program: &Program,
        trace: &mut Vec<String>,
        meter: &mut FrameMeter,
        segment: u64,
    ) -> Result<Result<(Status, FrameEffects), ExecutionFault>, String> {
        if self.task.session != program.config.session || self.task.schema != "exec.1" {
            return Err("续体的会话或格式不符".into());
        }
        if self.task.segments.is_empty() {
            return Err("任务已结束".into());
        }
        let checkpoint = self.clone();
        self.frame += 1;
        let addresses = addresses(program);
        let mut driver = Driver {
            program,
            addresses: &addresses,
            trace: Some(trace),
            observed: None,
            budget: meter.budget,
            fuel: meter.fuel,
            segment,
            visible: &[],
            inputs: &[],
            timers: &[],
            snapshots: Snapshots::default(),
            externs: None,
            extern_handler: None,
            outbox: Outbox::default(),
        };
        let status = (|| -> Result<Status, ExecutionFault> {
            if self.frame > 1
                && let Some(id) = &program.config.before_resume
            {
                let pending = std::mem::take(&mut self.task.segments);
                self.serial += 1;
                self.task.segments.push(program.segment(
                    id,
                    self.serial,
                    Names::new(),
                    None,
                    None,
                    false,
                ));
                let status = driver.execute(self)?;
                assert!(matches!(status, Status::Done(_)), "帧首系统不得让出");
                self.task.segments = pending;
                driver.segment += 1;
            }
            driver.execute(self)
        })();
        match status {
            Ok(status) => {
                if status == Status::Suspended {
                    let bytes = serde_json::to_vec(&self.task).unwrap();
                    self.task = serde_json::from_slice(&bytes).unwrap();
                }
                driver.trace.unwrap().push(format!("commit {}", self.frame));
                meter.budget = driver.budget;
                meter.fuel = driver.fuel;
                Ok(Ok((status, FrameEffects {
                    outbox: driver.outbox,
                    snapshots: driver.snapshots,
                })))
            }
            Err(fault) => {
                driver
                    .trace
                    .unwrap()
                    .push(format!("rollback {}", self.frame));
                *self = checkpoint;
                Ok(Err(fault))
            }
        }
    }
}
/// 计一次费：先看预算，再按 `metered` 看燃料。
fn spend(budget: &mut u64, fuel: &mut u64, metered: bool) -> Outcome<()> {
    if *budget == 0 {
        return Err(Fault::Abandoned);
    }
    *budget -= 1;
    if metered {
        if *fuel == 0 {
            return Err(Fault::FuelExhausted);
        }
        *fuel -= 1;
    }
    Ok(())
}
impl Driver<'_, '_> {
    fn charge(&mut self, metered: bool) -> Outcome<()> {
        spend(&mut self.budget, &mut self.fuel, metered)
    }
}

impl Outbox {
    fn schedule(&mut self, frame: u64, delay: i32, launch: Launch) -> Outcome<()> {
        let due = frame
            .checked_add(delay.max(1) as u64)
            .ok_or(Fault::Overflow)?;
        self.timers.push((due, launch));
        Ok(())
    }

    /// 捕获这个世界的一份快照。
    ///
    /// 对应快速 VM 的 `Driver::capture_snapshot`：读整个世界（资源值与全部存活实体的
    /// 组件），加上尚未到期的定时动作出箱（会话里挂着的，加本段刚排队、还没交给外箱的）。
    /// 帧号取 `frame - 1`（当前正在执行的帧）。预算/燃料/事务缓冲不是世界状态，不入快照。
    fn capture(
        &self,
        world: &World,
        frame: u64,
        pending: &[(u64, Launch)],
    ) -> Outcome<WorldSnapshot> {
        let mut timers = Vec::with_capacity(pending.len() + self.timers.len());
        for (due, launch) in pending.iter().chain(&self.timers) {
            let mut args = Names::new();
            for (param, operand) in &launch.args {
                // 检查器只允许值参数排队，所以这里只可能是数据操作数。
                let Operand::Data(value) = operand else {
                    return Err(Fault::HostError);
                };
                args.insert(param.clone(), value.clone());
            }
            timers.push(TimerDump {
                due: *due,
                target: launch.target.clone(),
                args,
                metered: launch.owner.is_some(),
            });
        }
        Ok(WorldSnapshot {
            world: WorldDump {
                frame,
                born: world.born(),
                resources: world.resource_snapshot(),
                entities: world.entity_snapshot(),
            },
            timers,
        })
    }
}

impl Driver<'_, '_> {
    fn execute(&mut self, state: &mut State) -> Result<Status, ExecutionFault> {
        self.execute_while(state, &|| false)
    }

    fn execute_while(&mut self, state: &mut State, cancelled: &dyn Fn() -> bool) -> Result<Status, ExecutionFault> {
        loop {
            if cancelled() {
                return Err(ExecutionFault {
                    kind: Fault::Abandoned,
                    frame: state.frame - 1,
                    segment: self.segment,
                    site: state.task.segments.last().unwrap().point.clone(),
                });
            }
            if let Stepped::Stop(status) = self.step(state, cancelled)? {
                return Ok(status);
            }
        }
    }
    /// 执行最上面一段当前位点的那一步。
    fn step(&mut self, state: &mut State, cancelled: &dyn Fn() -> bool) -> Result<Stepped, ExecutionFault> {
        use Op::*;
        {
            let frame = state.task.segments.last_mut().unwrap();
            let region = &self.program.regions[&frame.region];
            let pc = self.addresses[&frame.region].get_or_init(|| {
                region
                    .steps
                    .iter()
                    .enumerate()
                    .map(|(index, step)| (Cow::Owned(step.site.clone()), index))
                    .collect()
            })[&frame.point];
            let step = &region.steps[pc];
            // 特性开关下按（区域、操作、位置形状）计数；只读操作数，不改语义；
            // 计数未打开时仅读一次线程局部布尔。
            #[cfg(feature = "count")]
            if crate::count::active() {
                crate::count::record(&frame.region, pc, &step.op, &frame.slots);
            }
            let ty = |id: &Id| {
                region
                    .header
                    .slots
                    .get(id)
                    .or_else(|| {
                        region
                            .header
                            .signature
                            .params
                            .iter()
                            .find(|(param, _)| param == id)
                            .map(|(_, ty)| ty)
                    })
                    .unwrap()
            };
            let cfg = &self.program.config;
            let mut sites =
                step.site.ordinal..=step.site.ordinal + (step.op.phases().len() - 1) as u32;
            let mut ordinal = sites.next().unwrap();
            let segment = self.segment;
            let prefix =
                |ordinal| format!("{}.{} {}:{}", state.frame, segment, step.site.node, ordinal);
            let emit = |trace: &mut Option<&mut Vec<String>>, ordinal, event: &str| {
                if let Some(trace) = trace {
                    trace.push(format!("{} {event}", prefix(ordinal)));
                }
            };
            let fall = region.steps.get(pc + 1).map(|s| s.site.clone());
            let mut next = None;
            let mut write = None;
            let mut child = None;
            let mut done = None;
            let mut suspend = false;
            let mut label = if self.trace.is_some() {
                match serde_json::to_value(&step.op).unwrap() {
                    Value::Object(map) => map.into_iter().next().unwrap().0,
                    Value::String(name) => name,
                    _ => unreachable!(),
                }
            } else {
                String::new()
            };
            let owner = frame.owner.as_deref();
            let result = (|| -> Outcome<()> {
                let slots = &frame.slots;
                let val = |id: &Id| match &slots[id] {
                    Operand::Data(v) => v.clone(),
                    _ => unreachable!(),
                };
                let int = |id: &Id| val(id).as_i64().unwrap() as i32;
                let array_index = |id: &Id| {
                    val(id)
                        .as_i64()
                        .and_then(|index| i32::try_from(index).ok())
                        .ok_or(Fault::OutOfBounds)
                };
                let key_name = |id: &Id| crate::key::name(&val(id));
                let place = |id: &Id| match &slots[id] {
                    Operand::Place(p) => p.clone(),
                    _ => unreachable!(),
                };
                let observe = |log: &mut Option<&mut Vec<ObservedWrite>>, world: &mut World, dst: &Id, removed: Option<&Value>| {
                    if let Some(writes) = log {
                        let mut changed = ObservedWrite::at(&frame.region, &step.site, place(dst));
                        changed.collect(world, cfg, data(ty(dst)), slots, &step.op, removed);
                        writes.push(changed);
                    }
                };
                let components = |log: &mut Option<&mut Vec<ObservedWrite>>, world: &mut World, entity, kind: Option<&Id>, installed| {
                    if let Some(writes) = log {
                        observe::components(writes, &frame.region, &step.site, world, cfg, entity, kind, installed);
                    }
                };
                // 整段故障时观察与写入一起丢弃。空表删除和空数组 pop 只在下方实际取出值时记。
                if self.observed.is_some() {
                    let destination = match &step.op {
                        Write(dst, _) | Put(dst, ..) | Insert(dst, ..) | Erase(dst, _)
                        | Sort(dst) | Clear(dst) => Some(dst),
                        Builtin(_, crate::ir::Builtin::ArrayPush | crate::ir::Builtin::ArrayClear, args, _) => args.first(),
                        _ => None,
                    };
                    if let Some(dst) = destination {
                        observe(&mut self.observed, &mut state.world, dst, None);
                    }
                }
                let queued = |target: &Id, args: &Names<Id>| Launch {
                    target: target.clone(),
                    args: args
                        .iter()
                        .map(|(param, src)| (param.clone(), slots[src].clone()))
                        .collect(),
                    owner: frame.owner.clone(),
                };
                match &step.op {
                    PackRecord(dst, fields) => {
                        write = Some((
                            dst,
                            Operand::Data(Value::Object(
                                fields
                                    .iter()
                                    .map(|(key, src)| (key.clone(), val(src)))
                                    .collect(),
                            )),
                        ))
                    }
                    IsCase(dst, src, tag) => {
                        write = Some((dst, Operand::Data(json!(val(src).get(tag).is_some()))));
                    }
                    PackSum(dst, tag, src) => {
                        write = Some((dst, Operand::Data(json!({tag: val(src)}))))
                    }
                    Int(dst, n) => write = Some((dst, Operand::Data(json!(n)))),
                    Const(dst, constant) => write = Some((dst, Operand::Data(constant.clone()))),
                    Mark => (),
                    Charge(_) => self.charge(true)?,
                    Snapshot(dst) => {
                        let snapshot = self.outbox.capture(&state.world, state.frame - 1, self.timers)?;
                        write = Some((dst, Operand::Data(json!(self.snapshots.capture(snapshot)))))
                    }
                    ChargeNext | GuardInout(_, _) => {
                        if let GuardInout(slots, _) = &step.op {
                            let mut exclusive = Vec::with_capacity(slots.len());
                            label = "Disjoint".into();
                            for slot in slots {
                                let location = place(slot);
                                if exclusive.iter().any(|other| location.overlaps(other)) {
                                    return Err(Fault::OverlappingInout);
                                }
                                exclusive.push(location);
                            }
                        }
                        emit(&mut self.trace, ordinal, "Disjoint");
                        if !matches!(step.op, GuardInout(_, false)) {
                            ordinal = sites.next().unwrap();
                            self.charge(true)?;
                            emit(&mut self.trace, ordinal, "Charge");
                            ordinal = sites.next().unwrap();
                        }
                    }
                    Numeric(dst, op, left, right) => {
                        let number =
                            crate::number::Number::of(&cfg.layouts[data(ty(left))]).unwrap();
                        write = Some((
                            dst,
                            Operand::Data(number.binary(*op, &val(left), &val(right))?),
                        ));
                    }
                    Convert(dst, src) => {
                        let from = crate::number::Number::of(&cfg.layouts[data(ty(src))]).unwrap();
                        let to = crate::number::Number::of(&cfg.layouts[data(ty(dst))]).unwrap();
                        write = Some((dst, Operand::Data(from.convert(&val(src), to)?)));
                    }
                    Builtin(dst, builtin, args, charge) => {
                        use crate::ir::Builtin::*;
                        if *charge {
                            emit(&mut self.trace, ordinal, "Disjoint");
                            ordinal = sites.next().unwrap();
                            self.charge(owner.is_some())?;
                            emit(&mut self.trace, ordinal, "Charge");
                            ordinal = sites.next().unwrap();
                        }
                        let optional = |value| match value {
                            Some(value) => json!({"some":value}),
                            None => json!({"none":{}}),
                        };
                        let result = match (builtin, args.as_slice()) {
                            (ColorRgb, [red, green, blue]) => {
                                let narrow = crate::number::Number::F32;
                                let wide = crate::number::Number::F64;
                                json!({"0":wide.float(narrow.read_float(&val(red))),"1":wide.float(narrow.read_float(&val(green))),"2":wide.float(narrow.read_float(&val(blue)))})
                            }
                            (ColorMix, [first, second, ratio]) => {
                                let (first, second) = (val(first), val(second));
                                let ratio = crate::number::Number::F32.read_float(&val(ratio));
                                let lane = |field: &str| {
                                    let wide = crate::number::Number::F64;
                                    let start = wide.read_float(&first[field]);
                                    let end = wide.read_float(&second[field]);
                                    wide.float(start + (end - start) * ratio)
                                };
                                json!({"0":lane("0"),"1":lane("1"),"2":lane("2")})
                            }
                            (FillCell, [layer, index, color]) => {
                                let color = val(color);
                                let fields = ["0", "1", "2"]
                                    .map(|field| crate::number::Number::F64.to_dump(&color[field]));
                                self.outbox.overlay.push(json!({"call":crate::ir::OVERLAY_FILL_CELL,"args":[val(layer),val(index),json!(fields)]}));
                                json!({})
                            }
                            (PanelText, [panel, text]) => {
                                self.outbox.overlay.push(json!({"call":crate::ir::OVERLAY_PANEL_TEXT,"args":[val(panel),val(text)]}));
                                json!({})
                            }
                            (Abs, [src]) => crate::number::Number::of(&cfg.layouts[data(ty(src))])
                                .unwrap()
                                .abs(&val(src))?,
                            (Floor, [src]) => json!(val(src).as_i64().unwrap() & !0xffff_ffff),
                            (SinTurns | CosTurns, [src]) => {
                                let turns = val(src).as_i64().unwrap();
                                let turns = if *builtin == CosTurns {
                                    turns.wrapping_add(1 << 30)
                                } else {
                                    turns
                                };
                                json!(crate::number::Number::sin_turns(turns))
                            }
                            (Min | Max, [left, right]) | (Clamp, [left, right, _]) => {
                                let number =
                                    crate::number::Number::of(&cfg.layouts[data(ty(left))])
                                        .unwrap();
                                let (left, right) = (val(left), val(right));
                                match builtin {
                                    Min => {
                                        if number.order(&left, &right).is_gt() {
                                            right
                                        } else {
                                            left
                                        }
                                    }
                                    Max => {
                                        if number.order(&left, &right).is_gt() {
                                            left
                                        } else {
                                            right
                                        }
                                    }
                                    Clamp => {
                                        let high = val(&args[2]);
                                        let lower = if number.order(&left, &right).is_gt() {
                                            left
                                        } else {
                                            right
                                        };
                                        if number.order(&lower, &high).is_gt() {
                                            high
                                        } else {
                                            lower
                                        }
                                    }
                                    _ => unreachable!(),
                                }
                            }
                            (Format, [src, digits]) => {
                                let raw = val(src);
                                let layout = &cfg.layouts[data(ty(src))];
                                if let Some(number) = crate::number::Number::of(layout) {
                                    let digits = if matches!(
                                        number,
                                        crate::number::Number::Integer { .. }
                                    ) {
                                        0
                                    } else {
                                        let digits = usize::try_from(int(digits))
                                            .map_err(|_| Fault::Overflow)?;
                                        if digits as u64 > self.budget {
                                            return Err(Fault::Abandoned);
                                        }
                                        digits
                                    };
                                    json!(number.format(&raw, digits))
                                } else if *layout == Layout::Text {
                                    raw
                                } else {
                                    json!(raw.as_bool().unwrap().to_string())
                                }
                            }
                            (TextLength, [src]) => json!(val(src).as_str().unwrap().chars().count() as i32),
                            (TextTake, [src, count]) => {
                                let n = val(count).as_i64().unwrap().max(0) as usize;
                                json!(val(src).as_str().unwrap().chars().take(n).collect::<String>())
                            }
                            (TextDrop, [src, count]) => {
                                let n = val(count).as_i64().unwrap().max(0) as usize;
                                json!(val(src).as_str().unwrap().chars().skip(n).collect::<String>())
                            }
                            (TextContains, [src, part]) => {
                                json!(val(src).as_str().unwrap().contains(val(part).as_str().unwrap()))
                            }
                            (TextConcat, [left, right]) => {
                                let (left, right) = (val(left), val(right));
                                json!(left.as_str().unwrap().to_owned() + right.as_str().unwrap())
                            }
                            (EntryName, [src]) => val(src),
                            (BitAnd | BitOr | BitXor, [left, right]) => {
                                crate::builtin::bitwise(*builtin, &val(left), &val(right))
                            }
                            (FixBits | FixFromBits, [src]) => val(src),
                            (TextCodes, [src]) => crate::builtin::codes(&val(src)),
                            (TextFromCodes, [src]) => crate::builtin::from_codes(&val(src)),
                            (ArrayLength | ArrayFirst | ArrayContains, [array, ..]) => {
                                let items = state.world.read(&place(array))?;
                                let items = items.as_array().unwrap();
                                match builtin {
                                    ArrayLength => json!(
                                        i32::try_from(items.len()).map_err(|_| Fault::Overflow)?
                                    ),
                                    ArrayFirst => optional(items.first().cloned()),
                                    ArrayContains => json!(items.contains(&val(&args[1]))),
                                    _ => unreachable!(),
                                }
                            }
                            (ArrayClear, [array]) => {
                                state.world.reorder(&place(array), true)?;
                                json!({})
                            }
                            (ArrayPush, [array, src]) => {
                                state
                                    .world
                                    .push(&place(array), data(ty(src)), &val(src), cfg)?;
                                json!({})
                            }
                            (ArrayPop, [array]) => {
                                let removed = state.world.pop(&place(array))?;
                                if removed.is_some() { observe(&mut self.observed, &mut state.world, array, removed.as_ref()); }
                                optional(removed)
                            }
                            (MapRemove, [map, key]) => {
                                let removed = state.world.take_key(&place(map), &key_name(key))?;
                                if removed.is_some() { observe(&mut self.observed, &mut state.world, map, removed.as_ref()); }
                                optional(removed)
                            }
                            (MapKeys, [map]) => {
                                let Layout::Map(key, _) = &cfg.layouts[data(ty(map))] else { unreachable!() };
                                let rows = state.world.read(&place(map))?;
                                Value::Array(cfg.keys().sorted(key, rows.as_object().unwrap()))
                            }
                            (MapLength, [map]) => {
                                let entries = state.world.read(&place(map))?;
                                let entries = entries.as_object().unwrap();
                                json!(i32::try_from(entries.len()).map_err(|_| Fault::Overflow)?)
                            }
                            (Print, [src]) => {
                                self.outbox
                                    .output
                                    .push(val(src).as_str().unwrap().to_owned());
                                json!({})
                            }
                            (SaveSlot | IssueTicket, [src]) => val(src),
                            (WriteSave, [ticket, slot, state_id]) => {
                                let issued = val(ticket).as_str().unwrap().to_owned();
                                let slot = val(slot).as_str().unwrap().to_owned();
                                // 句柄在帧内同步解析；解析不到（跨帧的旧句柄）记 None，
                                // 与快速 VM 的 `Effect::Save(.., None)` 一致。
                                let snapshot = val(state_id)
                                    .as_u64()
                                    .and_then(|handle| self.snapshots.get(handle))
                                    .cloned();
                                frame.slots.remove(ticket);
                                self.outbox.saves.push(StoredSave {
                                    issued,
                                    slot,
                                    snapshot,
                                });
                                json!({})
                            }
                            _ => unreachable!(),
                        };
                        write = Some((dst, Operand::Data(result)));
                    }
                    ExternCall(dst, name, args, charge) => {
                        if *charge {
                            emit(&mut self.trace, ordinal, "Disjoint");
                            ordinal = sites.next().unwrap();
                            self.charge(owner.is_some())?;
                            emit(&mut self.trace, ordinal, "Charge");
                            ordinal = sites.next().unwrap();
                        }
                        let arg_values: Vec<Value> = args.iter().map(val).collect();
                        let params: Arc<[String]> = args.iter().map(|arg| data(ty(arg)).to_owned()).collect();
                        let dst_layout = data(ty(dst));
                        let site = ExternalCall { name, params: &params, result: dst_layout };
                        let handled = self
                            .externs
                            .and_then(|map| map.get(name).copied())
                            .map(|func| func(&arg_values))
                            .or_else(|| {
                                self.extern_handler
                                    .and_then(|handler| handler(site, &arg_values))
                            });
                        let result = match handled {
                            Some(Ok(value)) => {
                                if !crate::check::fits(&value, dst_layout, &cfg.layouts) {
                                    if self.trace.is_some() {
                                        label += &format!(" {name}: 返回值不合布局 {dst_layout}");
                                    }
                                    return Err(Fault::HostError);
                                }
                                value
                            }
                            Some(Err(err)) => {
                                if self.trace.is_some() {
                                    label += &format!(" {name}: {err}");
                                }
                                return Err(Fault::HostError);
                            }
                            None => {
                                if matches!(
                                    cfg.layouts.get(dst_layout),
                                    Some(Layout::Record(fields)) if fields.is_empty()
                                ) {
                                    self.outbox.host_requests.push(HostRequest {
                                        call: name.clone(),
                                        args: arg_values.clone(),
                                        params,
                                        result: dst_layout.to_owned(),
                                    });
                                    self.outbox.overlay.push(json!({
                                        "call": name,
                                        "args": arg_values,
                                    }));
                                    json!({})
                                } else {
                                    if self.trace.is_some() {
                                        label += &format!(" {name}: 运行时没有提供该外部函数");
                                    }
                                    return Err(Fault::HostError);
                                }
                            }
                        };
                        write = Some((dst, Operand::Data(result)));
                    }
                    Spawn(dst) => {
                        self.charge(owner.is_some())?;
                        emit(&mut self.trace, ordinal, "Charge");
                        ordinal = sites.next().unwrap();
                        state.serial += 1;
                        write = Some((dst, Operand::Data(json!(state.world.spawn()?))));
                    }
                    Destroy(entity) => {
                        let born = val(entity).as_u64().unwrap();
                        components(&mut self.observed, &mut state.world, born, None, false);
                        state.world.destroy(born);
                    }
                    Attach(entity, key, src) => {
                        let born = val(entity).as_u64().unwrap();
                        components(&mut self.observed, &mut state.world, born, Some(key), false);
                        state.world.attach(born, key, &val(src), cfg)?;
                        components(&mut self.observed, &mut state.world, born, Some(key), true);
                    }
                    DetachEntity(entity, key) => {
                        let born = val(entity).as_u64().unwrap();
                        components(&mut self.observed, &mut state.world, born, Some(key), false);
                        state.world.detach_entity(born, key)?;
                    }
                    EntityComponent(dst, entity, key, _) => {
                        write = Some((
                            dst,
                            Operand::Place(Place {
                                root: state.world.component(val(entity).as_u64().unwrap(), key)?,
                                path: vec![],
                            }),
                        ))
                    }
                    ProbeComponent(dst, entity, key) => {
                        let value = match state.world.component(val(entity).as_u64().unwrap(), key)
                        {
                            Ok(root) => Some(state.world.read(&Place { root, path: vec![] })?),
                            Err(Fault::InvalidLocation) => None,
                            Err(error) => return Err(error),
                        };
                        write = Some((
                            dst,
                            Operand::Data(match value {
                                Some(value) => json!({"some":value}),
                                None => json!({"none":{}}),
                            }),
                        ));
                    }
                    ProbeComponentPlace(dst, entity, key, _, end) => {
                        match state.world.component(val(entity).as_u64().unwrap(), key) {
                            Ok(root) => {
                                write = Some((dst, Operand::Place(Place { root, path: vec![] })))
                            }
                            Err(Fault::InvalidLocation) => next = Some(end.parse().unwrap()),
                            Err(error) => return Err(error),
                        }
                    }
                    ProbePlace(dst, base, projection, end) => {
                        let base_place = place(base);
                        let result = match projection {
                            PlaceProjection::Identity => state.world.check_place(&base_place).map(|()| base_place),
                            other => {
                                let step = match other {
                                    PlaceProjection::Field(name) => Ok(Projection::Field(name.clone())),
                                    PlaceProjection::Case(name) => Ok(Projection::Case(name.clone())),
                                    PlaceProjection::Index(index) => array_index(index).map(Projection::Index),
                                    PlaceProjection::Key(key) => Ok(Projection::Key(key_name(key))),
                                    PlaceProjection::Identity => unreachable!(),
                                };
                                step.and_then(|step| state.world.project(base_place, step))
                            }
                        };
                        match result {
                            Ok(position) => write = Some((dst, Operand::Place(position))),
                            Err(Fault::InvalidLocation | Fault::OutOfBounds | Fault::MissingKey) => next = Some(end.parse().unwrap()),
                            Err(fault) => return Err(fault),
                        }
                    }
                    OpenEntities(dst, keys) => {
                        write = Some((
                            dst,
                            Operand::EntityCursor {
                                candidates: state.world.entity_candidates(keys),
                                index: 0,
                            },
                        ))
                    }
                    OpenQuery(dst, terms, _) => {
                        let keys = terms
                            .iter()
                            .filter(|(_, access)| {
                                matches!(access, QueryAccess::Read | QueryAccess::Write)
                            })
                            .map(|(key, _)| key.clone())
                            .collect::<Vec<_>>();
                        let mut candidates = state.world.entity_candidates(&keys);
                        candidates.retain(|(entity, _)| state.world.query_matches(*entity, terms));
                        write = Some((
                            dst,
                            Operand::QueryCursor {
                                candidates,
                                first: 0,
                                second: 1,
                            },
                        ));
                    }
                    OpenInputs(dst, layout) => {
                        let items = self
                            .inputs
                            .iter()
                            .filter(|input| &input.layout == layout)
                            .map(|input| input.value.clone())
                            .collect();
                        write = Some((dst, Operand::InputCursor { items, index: 0 }));
                    }
                    OpenFrozen(dst, _, items) => {
                        write = Some((
                            dst,
                            Operand::InputCursor {
                                items: items.clone(),
                                index: 0,
                            },
                        ));
                    }
                    OpenArray(dst, src, _) => {
                        let place = place(src);
                        state.world.array_size(&place)?;
                        write = Some((dst, Operand::ArrayCursor { place, index: 0 }));
                    }
                    AdvanceArray(cursor, dst, end) => {
                        let Operand::ArrayCursor { place, index } =
                            frame.slots.get_mut(cursor).unwrap()
                        else {
                            unreachable!()
                        };
                        if *index < state.world.array_size(place)? {
                            let item = state.world.project(
                                place.clone(),
                                Projection::Index(
                                    i32::try_from(*index).map_err(|_| Fault::Overflow)?,
                                ),
                            )?;
                            *index += 1;
                            write = Some((dst, Operand::Place(item)));
                        } else {
                            next = Some(end.parse().unwrap());
                        }
                    }
                    BorrowRead(dst, src) | IntegerRepr(dst, src) => {
                        write = Some((dst, Operand::Place(place(src))))
                    }
                    RegistryLookup(dst, key, rows) => {
                        write = Some((dst, Operand::Data(rows[&key_name(key)].clone())));
                    }
                    AdvanceInput(cursor, dst, end) | AdvanceFrozen(cursor, dst, end) => {
                        let Operand::InputCursor { items, index } =
                            frame.slots.get_mut(cursor).unwrap()
                        else {
                            unreachable!()
                        };
                        if let Some(item) = items.get(*index) {
                            *index += 1;
                            if let Some(dst) = dst {
                                write = Some((dst, Operand::Data(item.clone())));
                            }
                        } else {
                            next = Some(end.parse().unwrap());
                        }
                    }
                    AdvanceQuery(cursor, bindings, end) => {
                        let Ty::QueryCursor(terms, pairs) = ty(cursor) else {
                            unreachable!()
                        };
                        let Operand::QueryCursor {
                            candidates,
                            first,
                            second,
                        } = frame.slots.get_mut(cursor).unwrap()
                        else {
                            unreachable!()
                        };
                        let mut row = |(entity, roots): &(u64, Vec<Root>)| {
                            if !state.world.current_candidate(*entity, roots)
                                || !state.world.query_matches(*entity, terms)
                            {
                                return None;
                            }
                            let mut values = vec![Operand::Data(json!(entity))];
                            let mut roots = roots.iter();
                            for (key, access) in terms {
                                values.push(match access {
                                    QueryAccess::Read | QueryAccess::Write => Operand::Place(Place { root: roots.next().unwrap().clone(), path: vec![] }),
                                    QueryAccess::Optional => Operand::Data(match state.world.component(*entity, key) {
                                        Ok(root) => json!({"some":state.world.read(&Place { root, path: vec![] }).unwrap()}),
                                        Err(Fault::InvalidLocation) => json!({"none":{}}),
                                        Err(_) => unreachable!(),
                                    }),
                                    QueryAccess::Without => continue,
                                });
                            }
                            Some(values)
                        };
                        let values = loop {
                            if *pairs && *second >= candidates.len() {
                                *first += 1;
                                *second = *first + 1;
                            }
                            let Some(left) = candidates.get(*first) else {
                                break None;
                            };
                            if *pairs {
                                let Some(right) = candidates.get(*second) else {
                                    break None;
                                };
                                *second += 1;
                                if let (Some(mut left), Some(right)) = (row(left), row(right)) {
                                    left.extend(right);
                                    break Some(left);
                                }
                            } else {
                                *first += 1;
                                if let Some(row) = row(left) {
                                    break Some(row);
                                }
                            }
                        };
                        if let Some(values) = values {
                            for (binding, value) in bindings.iter().zip(values) {
                                if let Some(binding) = binding {
                                    frame.slots.insert(binding.clone(), value);
                                }
                            }
                        } else {
                            next = Some(end.parse().unwrap());
                        }
                    }
                    AdvanceEntity(dst, cursor) => {
                        let Operand::EntityCursor {
                            candidates,
                            mut index,
                        } = slots[cursor].clone()
                        else {
                            unreachable!()
                        };
                        let mut value = json!({"none":{}});
                        while let Some((entity, roots)) = candidates.get(index) {
                            index += 1;
                            if state.world.current_candidate(*entity, roots) {
                                value = json!({"some":entity});
                                break;
                            }
                        }
                        frame
                            .slots
                            .insert(cursor.clone(), Operand::EntityCursor { candidates, index });
                        write = Some((dst, Operand::Data(value)));
                    }
                    ProbeIndex(dst, base, index) => {
                        let projection = match cfg.layouts[data(ty(base))] {
                            Layout::Array(_) | Layout::FixedArray(..) => {
                                array_index(index).map(Projection::Index)
                            }
                            Layout::Map(..) => Ok(Projection::Key(key_name(index))),
                            _ => unreachable!(),
                        };
                        let value = match projection
                            .and_then(|projection| state.world.project(place(base), projection))
                            .and_then(|position| state.world.read(&position))
                        {
                            Ok(value) => json!({"some":value}),
                            Err(Fault::InvalidLocation | Fault::OutOfBounds | Fault::MissingKey) => json!({"none":{}}),
                            Err(fault) => return Err(fault),
                        };
                        write = Some((dst, Operand::Data(value)));
                    }
                    Start(target, args) => {
                        self.charge(owner.is_some())?;
                        emit(&mut self.trace, ordinal, "Charge");
                        ordinal = sites.next().unwrap();
                        self.outbox.started.push(queued(target, args));
                    }
                    Schedule(target, args, delay) => {
                        self.outbox.schedule(state.frame - 1, int(delay), queued(target, args))?;
                    }
                    Emit(layout, src) => self.outbox.events.push(Event {
                        layout: layout.clone(),
                        value: val(src),
                    }),
                    Events(dst, layout) => {
                        write = Some((
                            dst,
                            Operand::Data(Value::Array(
                                self.visible
                                    .iter()
                                    .filter(|event| event.layout == *layout)
                                    .map(|event| event.value.clone())
                                    .collect(),
                            )),
                        ))
                    }
                    Arithmetic32(dst, operation, left, right) => {
                        let (left, right) = (int(left), int(right));
                        if right == 0
                            && matches!(operation, IntArithmetic::Div | IntArithmetic::Rem)
                        {
                            return Err(Fault::DivideZero);
                        }
                        let number = match operation {
                            IntArithmetic::Sub => left.checked_sub(right),
                            IntArithmetic::Mul => left.checked_mul(right),
                            IntArithmetic::Div => {
                                i32::try_from(i64::from(left) / i64::from(right)).ok()
                            }
                            IntArithmetic::Rem => Some(left.wrapping_rem(right)),
                        }
                        .ok_or(Fault::Overflow)?;
                        write = Some((dst, Operand::Data(json!(number))));
                    }
                    Equal(dst, left, right, negate) => {
                        write = Some((
                            dst,
                            Operand::Data(json!((val(left) == val(right)) != *negate)),
                        ))
                    }
                    Add64(dst, left, right) => {
                        let sum = val(left)
                            .as_i64()
                            .unwrap()
                            .checked_add(val(right).as_i64().unwrap())
                            .ok_or(Fault::Overflow)?;
                        write = Some((dst, Operand::Data(json!(sum))));
                    }
                    Adjust {
                        dst,
                        src,
                        delta,
                        scale,
                        floor,
                        cap,
                        conditional,
                    } => {
                        let exact = |text: &String| text.parse().unwrap();
                        let number =
                            crate::number::Number::of(&cfg.layouts[data(ty(src))]).unwrap();
                        let value = number.adjust_enabled(
                            &val(src),
                            &exact(delta),
                            &exact(scale),
                            floor.as_ref().map(exact),
                            cap.as_ref().map(exact),
                            conditional.iter().filter(|(id, _)| val(id) == true)
                                .map(|(_, n)| n.parse(number).unwrap()),
                        )?;
                        write = Some((dst, Operand::Data(value)));
                    }
                    Less(dst, a, b) => write = Some((dst, Operand::Data(json!(int(a) < int(b))))),
                    Add(dst, a, b) => {
                        write = Some((
                            dst,
                            Operand::Data(json!(
                                int(a).checked_add(int(b)).ok_or(Fault::Overflow)?
                            )),
                        ))
                    }
                    Copy(dst, src) => write = Some((dst, slots[src].clone())),
                    Local(dst, src) | ReadOnlyLocal(dst, src) => {
                        let value = val(src);
                        if cfg.layouts[data(ty(src))] == Layout::SaveTicket {
                            frame.slots.remove(src);
                        }
                        write = Some((
                            dst,
                            Operand::Place(state.world.local(
                                frame.activation,
                                data(ty(src)),
                                &value,
                                cfg,
                            )),
                        ))
                    }
                    Resource(dst, key) => {
                        write = Some((
                            dst,
                            Operand::Place(Place {
                                root: Root::Resource(key.clone()),
                                path: vec![],
                            }),
                        ))
                    }
                    Component(dst, born, key) => {
                        write = Some((
                            dst,
                            Operand::Place(Place {
                                root: state.world.component(*born, key)?,
                                path: vec![],
                            }),
                        ))
                    }
                    Field(dst, src, arg)
                    | Case(dst, src, arg)
                    | Index(dst, src, arg)
                    | Key(dst, src, arg) => {
                        let projection = match &step.op {
                            Field(..) => Projection::Field(arg.clone()),
                            Case(..) => Projection::Case(arg.clone()),
                            Index(..) => Projection::Index(array_index(arg)?),
                            Key(..) => Projection::Key(key_name(arg)),
                            _ => unreachable!(),
                        };
                        write = Some((
                            dst,
                            Operand::Place(state.world.project(place(src), projection)?),
                        ))
                    }
                    KeyPlace(dst, src, key) => {
                        write = Some((dst, Operand::Place(state.world.key_place(place(src), key_name(key))?)))
                    }
                    Read(dst, src) => {
                        write = Some((dst, Operand::Data(state.world.read(&place(src))?)))
                    }
                    TakeLocal(dst, src) => {
                        write = Some((
                            dst,
                            Operand::Data(state.world.take_local(frame.activation, &place(src))?),
                        ))
                    }
                    TryRead(dst, src) => {
                        write = Some((
                            dst,
                            Operand::Data(match state.world.read(&place(src)) {
                                Ok(value) => json!({"some":value}),
                                Err(Fault::InvalidLocation) => Value::Null,
                                Err(fault) => return Err(fault),
                            }),
                        ))
                    }
                    Write(dst, src) => {
                        state
                            .world
                            .write(&place(dst), data(ty(src)), &val(src), cfg)?;
                        if self.trace.is_some() {
                            label += &format!(" {}", val(src));
                        }
                    }
                    Put(dst, key, src) => state.world.put(&place(dst), key_name(key), data(ty(src)), &val(src), cfg)?,
                    Remove(dst, key) => {
                        if let Some(removed) = state.world.take_key(&place(dst), &key_name(key))? {
                            observe(&mut self.observed, &mut state.world, dst, Some(&removed));
                        }
                    }
                    Insert(dst, key, src) => state.world.resize(
                        &place(dst),
                        int(key),
                        Some((data(ty(src)), &val(src))),
                        cfg,
                    )?,
                    Erase(dst, key) => state.world.resize(&place(dst), int(key), None, cfg)?,
                    Sort(dst) | Clear(dst) => state
                        .world
                        .reorder(&place(dst), matches!(step.op, Clear(..)))?,
                    Install(born, key, src) => {
                        state.world.install(*born, key, &val(src), cfg)?;
                        components(&mut self.observed, &mut state.world, *born, Some(key), true);
                    }
                    Detach(born, key) => {
                        components(&mut self.observed, &mut state.world, *born, Some(key), false);
                        state.world.detach(*born, key)?;
                    }
                    Open(dst, key) => {
                        write = Some((
                            dst,
                            Operand::Cursor {
                                candidates: state.world.candidates(key),
                                index: 0,
                            },
                        ))
                    }
                    Row(dst, cursor, end) => {
                        let Operand::Cursor { candidates, index } =
                            &mut frame.slots.get_mut(cursor).unwrap()
                        else {
                            unreachable!()
                        };
                        let mut found = None;
                        while let Some(root) = candidates.get(*index) {
                            *index += 1;
                            if state.world.installed(root) {
                                found = Some(root.clone());
                                break;
                            }
                        }
                        if let Some(root) = found {
                            write = Some((dst, Operand::Place(Place { root, path: vec![] })))
                        } else {
                            next = Some(end.parse().unwrap());
                            label += " end"
                        }
                    }
                    Call(_, _, _) | Next(_, _) | Back(_) => {
                        let transition = match &step.op {
                            Call(dst, _, args) | Next(dst, args) => {
                                let target = match &step.op {
                                    Call(_, key, _) => key,
                                    Next(..) => region.header.lower.as_ref().unwrap(),
                                    _ => unreachable!(),
                                };
                                let layer = matches!(step.op, Next(..));
                                let mut window = if layer {
                                    frame.window.clone()
                                } else {
                                    Names::new()
                                };
                                for (key, src) in args {
                                    window.insert(key.clone(), slots[src].clone());
                                }
                                let mut exclusive = vec![];
                                label = "Disjoint".into();
                                for (key, ty) in
                                    &self.program.regions[target].header.signature.params
                                {
                                    if matches!(ty, Ty::Inout(_)) {
                                        let Operand::Place(p) = &window[key] else {
                                            unreachable!()
                                        };
                                        if exclusive.iter().any(|other| p.overlaps(other)) {
                                            return Err(Fault::OverlappingInout);
                                        }
                                        exclusive.push(p.clone());
                                    }
                                }
                                emit(&mut self.trace, ordinal, &label);
                                ordinal = sites.next().unwrap();
                                Some((dst, target, layer, window))
                            }
                            _ => None,
                        };
                        label = format!("Charge {}", frame.owner.as_deref().unwrap_or("base"));
                        self.charge(owner.is_some())?;
                        if self.trace.is_some() {
                            label += &format!(" {}/{}", self.budget, self.fuel);
                        }
                        emit(&mut self.trace, ordinal, &label);
                        ordinal = sites.next().unwrap();
                        if let Some((dst, target, layer, window)) = transition {
                            let args = match &step.op {
                                Call(_, _, args) | Next(_, args) => args,
                                _ => unreachable!(),
                            };
                            for (param, kind) in
                                &self.program.regions[target].header.signature.params
                            {
                                if matches!(kind, Ty::Value(layout) if cfg.layouts[layout] == Layout::SaveTicket)
                                {
                                    frame.slots.remove(&args[param]);
                                }
                            }
                            label = format!("{} {target}", if layer { "Next" } else { "Call" });
                            let activation = if layer {
                                frame.activation
                            } else {
                                state.serial += 1;
                                state.serial
                            };
                            child = Some(self.program.segment(
                                target,
                                activation,
                                window,
                                frame.owner.clone(),
                                Some(dst.clone()),
                                layer,
                            ))
                        } else if let Back(key) = &step.op {
                            if self.trace.is_some() {
                                label = "Back".into();
                            }
                            next = Some(key.parse().unwrap());
                        }
                    }
                    Branch(test, yes, no) => {
                        let target = if val(test) == json!(true) { yes } else { no };
                        next = Some(target.parse().unwrap());
                        if self.trace.is_some() {
                            label += &format!(" {target}");
                        }
                    }
                    Jump(key) => next = Some(key.parse().unwrap()),
                    Yield => suspend = true,
                    Todo => return Err(Fault::Todo),
                    Return(src) => {
                        let result = val(src);
                        if self.trace.is_some() {
                            label += &format!(" {result}");
                        }
                        done = Some(result)
                    }
                }
                Ok(())
            })();
            // 故障、挂起和根返回之后没有下一步。与原生结算点一致，若回调在返回
            // 故障前已取消本工作，先报告取消，仍保留本次操作的位置。
            let ending = result.is_err() || suspend || (done.is_some() && frame.result.is_none());
            let result = if ending && cancelled() { Err(Fault::Abandoned) } else { result };
            if let Err(fault) = result {
                let owner = frame.owner.as_deref().unwrap_or("base");
                let owner = owner.to_owned();
                let chain = state
                    .task
                    .segments
                    .iter()
                    .map(|segment| segment.region.as_str())
                    .collect::<Vec<_>>()
                    .join("/");
                emit(
                    &mut self.trace,
                    ordinal,
                    &format!("{label} ! {fault:?} owner={owner} chain={chain}"),
                );
                return Err(ExecutionFault {
                    kind: fault,
                    frame: state.frame - 1,
                    segment: self.segment,
                    site: Site {
                        node: step.site.node.clone(),
                        ordinal,
                    },
                });
            }
            if let Some((id, operand)) = write {
                if let Operand::Data(v) = &operand
                    && self.trace.is_some()
                {
                    label += &format!(" {v}");
                }
                frame.slots.insert(id.clone(), operand);
            }
            emit(&mut self.trace, ordinal, &label);
            if let Some(result) = done {
                let finished = state.task.segments.pop().unwrap();
                if !finished.layer {
                    state.world.leave(finished.activation)
                }
                if let Some(parent) = state.task.segments.last_mut() {
                    parent
                        .slots
                        .insert(finished.result.unwrap(), Operand::Data(result));
                } else {
                    return Ok(Stepped::Stop(Status::Done(result)));
                }
                Ok(Stepped::Next { redirected: false })
            } else {
                let redirected = next.is_some();
                frame.point = next.or(fall).unwrap();
                if let Some(child) = child {
                    state.task.segments.push(child)
                }
                if suspend {
                    return Ok(Stepped::Stop(Status::Suspended));
                }
                Ok(Stepped::Next { redirected })
            }
        }
    }
}

/// 执行一步之后。
#[derive(Clone, Debug, PartialEq)]
pub enum Stepped {
    /// 接着执行。`redirected` 指这一步没有落到下一步，而是去了操作指定的位点：跳转、分支、回边，
    /// 或带第二个出口的操作走了耗尽出口。
    Next { redirected: bool },
    /// 段执行完毕或挂起。
    Stop(Status),
}

/// 提交一帧的存档请求：核对票据与槽名，留痕到 `saves`，并写一行日志。
pub fn commit_saves(
    frame: u64,
    log: &mut Vec<String>,
    out: &mut Vec<StoredSave>,
    saves: Vec<StoredSave>,
) {
    for save in saves {
        log.push(if save.issued == save.slot {
            format!("第 {frame} 帧：已存档到「{}」", save.slot)
        } else {
            format!(
                "第 {frame} 帧：拒绝存档。票是发给「{}」的，请求写的是「{}」",
                save.issued, save.slot
            )
        });
        out.push(save);
    }
}

/// 借参考语义逐步执行：别的执行器用它执行单个执行形操作和计费，故障种类、位点、计费与参考执行器
/// 完全相同。预算、燃料、本帧快照表和出箱跟着它走；一个 `Stepper` 活一帧；它不运行帧首系统，
/// 不回滚；默认按 `State::advance_metered` 的设置（无输入/事件/定时器/外部函数），也可通过
/// `with_context` 传入会话上下文以执行多段会话。
pub struct Stepper<'p> {
    program: &'p Program,
    addresses: Arc<Addresses<'p>>,
    pub budget: u64,
    pub fuel: u64,
    /// 故障里报的段序号。
    pub segment: u64,
    visible: Vec<Event>,
    inputs: Vec<Event>,
    timers: Vec<(u64, Launch)>,
    snapshots: Snapshots,
    externs: Arc<BTreeMap<String, ExternFn>>,
    extern_handler: Option<TypedHandler<Value>>,
    outbox: Outbox,
}

impl<'p> Stepper<'p> {
    pub fn new(program: &'p Program, budget: u64, fuel: u64, segment: u64) -> Self {
        Self {
            program,
            addresses: Arc::new(addresses(program)),
            budget,
            fuel,
            segment,
            visible: vec![],
            inputs: vec![],
            timers: vec![],
            snapshots: Snapshots::default(),
            externs: Arc::new(BTreeMap::new()),
            extern_handler: None,
            outbox: Outbox::default(),
        }
    }

    /// 接入多段会话的上下文（共用地址缓存、可见事件、输入、未到期定时动作、本帧快照表和外部函数）。
    #[allow(clippy::too_many_arguments)]
    pub fn with_context(
        mut self,
        addresses: Arc<Addresses<'p>>,
        visible: Vec<Event>,
        inputs: Vec<Event>,
        timers: Vec<(u64, Launch)>,
        snapshots: Snapshots,
        externs: Arc<BTreeMap<String, ExternFn>>,
        extern_handler: Option<ExternHandler>,
    ) -> Self {
        self.addresses = addresses;
        self.visible = visible;
        self.inputs = inputs;
        self.timers = timers;
        self.snapshots = snapshots;
        self.externs = externs;
        self.extern_handler = extern_handler.map(by_name);
        self
    }

    /// 执行 `state` 最上面一段当前位点的那一步。
    pub fn step(&mut self, state: &mut State) -> Result<Stepped, ExecutionFault> {
        let mut driver = Driver {
            observed: None,
            program: self.program,
            addresses: &self.addresses,
            trace: None,
            budget: self.budget,
            fuel: self.fuel,
            segment: self.segment,
            visible: &self.visible,
            inputs: &self.inputs,
            timers: &self.timers,
            snapshots: std::mem::take(&mut self.snapshots),
            externs: Some(&self.externs),
            extern_handler: self.extern_handler.as_ref(),
            outbox: std::mem::take(&mut self.outbox),
        };
        let result = driver.step(state, &|| false);
        self.budget = driver.budget;
        self.fuel = driver.fuel;
        self.snapshots = driver.snapshots;
        self.outbox = driver.outbox;
        result
    }

    /// 计一次费：先看预算，再按 `metered` 看燃料。
    pub fn charge(&mut self, metered: bool) -> Outcome<()> {
        spend(&mut self.budget, &mut self.fuel, metered)
    }

    /// 把定时动作加入本帧出箱。帧号从零起算。
    pub fn schedule(
        &mut self,
        frame: u64,
        delay: i32,
        target: Id,
        args: Names<Operand>,
        owner: Option<Id>,
    ) -> Outcome<()> {
        self.outbox.schedule(frame, delay, Launch { target, args, owner })
    }

    /// 捕获世界、会话挂着的和本帧排队的定时动作，返回本帧快照表里的新句柄。帧号从零起算。
    pub fn snapshot(&mut self, world: &World, frame: u64) -> Outcome<u64> {
        let snapshot = self.outbox.capture(world, frame, &self.timers)?;
        Ok(self.snapshots.capture(snapshot))
    }

    /// 取出这一帧积累的出箱和快照表。
    pub fn into_effects(self) -> FrameEffects {
        FrameEffects {
            outbox: self.outbox,
            snapshots: self.snapshots,
        }
    }
}
