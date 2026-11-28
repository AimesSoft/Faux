//! 原生调度器的 Rust 入口。装载一次，之后让原生和 VM 共用此会话的世界。
//! `begin` 只在整个混合帧入口调用一次；调用和恢复不启动子事务、不重置账本。
//! 区域参数按执行形签名的顺序传递，值用逻辑布局，位置用运行时见证。
//! 续体只供同一会话的调度器在后续帧恢复，不是序列化格式。
//! 把 `Loaded::published_backend()` 的 `SessionPlan` 传给 `Code::mixed_session_with_backend`，
//! 在开帧前一次解析签版或桥接符号。VM 的普通调用和 `next` 都遵从这张冻结表。
//! 这里只接模拟域调用键。根、排队任务、函数值和恢复键仍由宿主调度。
//! 原生代码经宿主桥接 `MixedNative`；不能把这里的 Rust 类型当成 C ABI。
//! 结构修改必须走 `MixedWorld`，不能另建世界或绕过它直接修改列：该接口与 VM
//! 共用实体编号、安装见证、查询失效状态和回滚日志。
//! 已执行互斥检查和计费的入口用 `MixedFrame::enter`，否则用 `MixedFrame::call`。
//! 调度器负责段边界、任务队列和外层续体；不得将内部帧的挂起当作提交。
//! 宿主和原生回调必须向外传播区域故障，不能继续执行或提交部分结果。

use super::*;
use faux_exec::{abi::{Binding, Domain, EntryKind, Meter, SessionPlan, Signature}, reference::{Event, FrameMeter}};
use std::cell::Cell;

/// 链接后的入口及其参数布局，只能用于签发它的会话。
pub struct MixedEntry {
    session: Rc<()>,
    target: usize,
    signature: Signature,
    places: Vec<Option<Rc<faux_runtime::AbiShape>>>,
}

impl MixedEntry {
    /// 参数窗口顺序和返回值布局与执行形签名相同。
    pub fn signature(&self) -> &Signature { &self.signature }
}

/// 按签名传递值或位置。位置保留整条路径的见证，不传格地址。
pub enum MixedArgument {
    Value(Value),
    Place(Place),
}

/// 已链接的原生区域。VM 已做传递互斥检查及调用计费，不得再扣该次调用费。
pub type MixedNative = Rc<dyn Fn(&mut MixedNativeContext<'_, '_>, Vec<MixedArgument>) -> MixedNativeResult>;
/// 原生续体必须是可重复恢复的逻辑快照；失败或回滚后可能用同一个续体重试。
pub type MixedNativeResume = Rc<dyn Fn(&mut MixedNativeContext<'_, '_>) -> MixedNativeResult>;
pub type MixedNativeResult = Result<MixedNativeOutcome, Failure>;
pub enum MixedNativeOutcome {
    Returned(Value),
    Suspended(MixedNativeResume),
}

/// 原生区域在其内部调用 VM 时，保留这个句柄作为自己的逻辑续体的一部分。
#[derive(Clone)]
pub struct MixedVmContinuation {
    session: Rc<()>,
    committed: Rc<Cell<bool>>,
    frame: u64,
    saved: Saved,
}

pub enum MixedVmOutcome {
    Returned(Value),
    Suspended(MixedVmContinuation),
}

#[derive(Clone)]
pub(super) enum NativeState {
    Enter(MixedNative),
    Resume(MixedNativeResume),
}

enum Route {
    Code(usize),
    Native(MixedNative),
}

pub(super) struct Routes(Vec<[Option<Route>; 2]>);

impl Routes {
    pub(super) fn resolve(&self, target: usize, inherited: bool) -> (usize, Option<NativeState>) {
        let routes = &self.0[target];
        match routes[usize::from(inherited)].as_ref().or(routes[0].as_ref()) {
            Some(Route::Code(region)) => (*region, None),
            Some(Route::Native(handler)) => (target, Some(NativeState::Enter(handler.clone()))),
            None => (target, None),
        }
    }
}

/// 同一事务内的结构与位置访问。不暴露可改变事务、实体或查询状态的裸运行时。
pub struct MixedWorld<'a> {
    world: &'a mut World,
    cfg: &'a faux_exec::ir::Config,
    session: &'a Rc<()>,
}

/// 冻结查询的候选和安装见证；结构修改后由同一世界复核。
pub struct MixedQuery {
    session: Rc<()>,
    rows: crate::runtime::Entities,
}

impl MixedWorld<'_> {
    pub fn spawn(&mut self) -> Outcome<u64> { self.world.spawn_entity() }
    pub fn destroy(&mut self, entity: u64) { self.world.destroy_entity(entity); }

    /// 安装或整体替换组件；替换后先前的安装见证失效。
    pub fn attach(&mut self, entity: u64, component: &str, value: &Value) -> Outcome<()> {
        let layout = self.cfg.components.get(component).ok_or(Fault::InvalidLocation)?;
        if !crate::verify::fits(value, layout, &self.cfg.layouts) { return Err(Fault::InvalidLocation); }
        self.world.attach(entity, component, value, self.cfg)
    }
    pub fn detach(&mut self, entity: u64, component: &str) -> Outcome<()> {
        if !self.cfg.components.contains_key(component) { return Err(Fault::InvalidLocation); }
        self.world.detach_entity(entity, component)
    }
    pub fn component(&self, entity: u64, component: &str) -> Outcome<Place> {
        if !self.cfg.components.contains_key(component) { return Err(Fault::InvalidLocation); }
        self.world.entity_place(entity, self.world.id(component))
    }
    pub fn query(&mut self, required: &[&str], without: &[&str]) -> Outcome<MixedQuery> {
        let ids = |names: &[&str]| names.iter().map(|name| {
            if !self.cfg.components.contains_key(*name) { return Err(Fault::InvalidLocation); }
            Ok(self.world.id(name))
        }).collect::<Outcome<Vec<_>>>();
        let (required, without) = (ids(required)?, ids(without)?);
        Ok(MixedQuery { session: self.session.clone(), rows: self.world.entities(&required, &without) })
    }
    pub fn advance(&mut self, query: &mut MixedQuery) -> Outcome<Option<u64>> {
        if !Rc::ptr_eq(self.session, &query.session) { return Err(Fault::InvalidLocation); }
        Ok(self.world.advance_entities(&mut query.rows, false).and_then(|row| row[0]))
    }
    pub fn load_place_word(&self, place: &Place) -> faux_runtime::Result<u64> {
        self.world.native_read().load_place_word(place)
    }
    pub fn store_place_word(&mut self, place: &Place, word: u64) -> faux_runtime::Result<()> {
        self.world.native_data().store_place_word(place, word)
    }
    pub fn row_words(&self, root: Root, span: &faux_runtime::FieldSpan) -> faux_runtime::Result<&[u64]> {
        self.world.native_read().row_words(root, span)
    }
    pub fn row_words_mut(&mut self, root: Root, span: &faux_runtime::FieldSpan) -> faux_runtime::Result<&mut [u64]> {
        self.world.native_data().row_words_mut(root, span)
    }
    pub fn link_field_span(&self, component: u32, fields: &[u32]) -> faux_runtime::Result<faux_runtime::FieldSpan> {
        self.world.native_read().link_field_span(component, fields)
    }
}

/// 只借用当前帧的世界和账本；返回、故障和挂起由 VM 外层统一处理。
pub struct MixedNativeContext<'frame, 'code> {
    pub(super) driver: &'frame mut Driver<'code>,
    pub(super) activation: u64,
    pub(super) owner: Option<usize>,
    pub(super) target: usize,
}

impl MixedNativeContext<'_, '_> {
    pub fn world(&mut self) -> MixedWorld<'_> {
        MixedWorld { world: &mut self.driver.world, cfg: &self.driver.code.cfg, session: self.driver.mixed_identity.as_ref().unwrap() }
    }
    pub fn symbol(&self, name: &str) -> u32 { self.driver.world.id(name) }
    pub fn activation(&self) -> u64 { self.activation }
    /// 位置属于当前激活。普通返回时由 VM 清理，`next` 返回时保留给上层。
    pub fn local_place(&mut self, layout: &str, value: &Value) -> Result<Place, String> {
        native_local(self.driver, self.activation, layout, value)
    }
    pub fn metered(&self) -> bool { self.owner.is_some() }
    /// 返回预算、燃料。基础原生桥也必须遵从 `metered`，因为继承调用可复用它。
    pub fn meter(&mut self) -> (&mut u64, &mut u64) { (&mut self.driver.budget, &mut self.driver.fuel) }
    pub fn failure(&self, kind: Fault, site: Site) -> Failure {
        Failure { kind, frame: self.driver.frame - 1, segment: self.driver.segment, site }
    }

    /// 仅用于调用者已做完互斥和计费的入口；继续遵从同一冻结表。
    pub fn enter(&mut self, entry: &MixedEntry, args: Vec<MixedArgument>) -> Result<Result<MixedVmOutcome, Failure>, String> {
        self.enter_region(entry, args, false)
    }

    /// 进入签名中的直接下层。调用者负责 `next` 的计费和完整实参窗口；共享激活，不提前释放局部位置。
    pub fn enter_next(&mut self, entry: &MixedEntry, args: Vec<MixedArgument>) -> Result<Result<MixedVmOutcome, Failure>, String> {
        if self.driver.code.funcs[self.target].lower != Some(entry.target) {
            return Err("入口不是当前区域的直接下层".into());
        }
        self.enter_region(entry, args, true)
    }

    pub fn resume(&mut self, continuation: &MixedVmContinuation) -> Result<Result<MixedVmOutcome, Failure>, String> {
        if !Rc::ptr_eq(self.driver.mixed_identity.as_ref().unwrap(), &continuation.session) {
            return Err("原生所持的 VM 续体不属于此会话".into());
        }
        if !continuation.committed.get() || continuation.frame >= self.driver.frame {
            return Err("原生所持的 VM 续体尚未提交或不在后续帧".into());
        }
        let stack = self.driver.code.resume(continuation.saved.clone(), &self.driver.schema)?;
        Ok(self.execute(stack))
    }

    fn enter_region(&mut self, entry: &MixedEntry, args: Vec<MixedArgument>, layer: bool) -> Result<Result<MixedVmOutcome, Failure>, String> {
        if !Rc::ptr_eq(self.driver.mixed_identity.as_ref().unwrap(), &entry.session) {
            return Err("入口不属于此混合会话".into());
        }
        let args = arguments(self.driver, entry, args, false)?.unwrap();
        let (target, native) = self.driver.resolve_call(entry.target, self.owner);
        let activation = if layer { self.activation } else {
            self.driver.serial += 1;
            self.driver.serial
        };
        let mut frame = Frame::new(self.driver.code, target, activation, self.owner, None, layer, args);
        frame.native = native;
        Ok(self.execute(Stack::one(frame)))
    }

    fn execute(&mut self, mut stack: Stack) -> Result<MixedVmOutcome, Failure> {
        match self.driver.execute::<false, true>(&mut stack)? {
            Status::Done(value) => Ok(MixedVmOutcome::Returned(value)),
            Status::Suspended => Ok(MixedVmOutcome::Suspended(MixedVmContinuation {
                session: self.driver.mixed_identity.as_ref().unwrap().clone(),
                committed: self.driver.mixed_commit.as_ref().unwrap().clone(),
                frame: self.driver.frame,
                saved: self.driver.code.suspend(stack, &self.driver.schema),
            })),
            Status::Failed(_) => unreachable!(),
        }
    }
}

fn arguments(driver: &Driver<'_>, entry: &MixedEntry, args: Vec<MixedArgument>, disjoint: bool) -> Result<Result<Vec<Slot>, ()>, String> {
    let func = &driver.code.funcs[entry.target];
    if args.len() != func.params { return Err("区域实参数量不符".into()); }
    let mut slots = Vec::with_capacity(args.len());
    for (index, arg) in args.into_iter().enumerate() {
        let ty = &func.types[index];
        let slot = match (ty, arg) {
            (Ty::Value(layout), MixedArgument::Value(value)) if crate::verify::fits(&value, layout, &driver.code.cfg.layouts) => Slot::data(value, ty),
            (Ty::Inout(_) | Ty::ReadOnly(_), MixedArgument::Place(place)) => {
                if driver.world.native_read().check_place_shape(&place, entry.places[index].as_ref().unwrap()).is_err() {
                    return Err("区域位置布局不符".into());
                }
                if disjoint && matches!(ty, Ty::Inout(_)) && slots.iter().enumerate().any(|(i, slot): (usize, &Slot)| {
                    matches!(func.types[i], Ty::Inout(_)) && place.overlaps(slot.place())
                }) { return Ok(Err(())); }
                Slot::Location(place)
            }
            _ => return Err("区域实参与执行形签名不符".into()),
        };
        slots.push(slot);
    }
    Ok(Ok(slots))
}

fn native_local(driver: &mut Driver<'_>, activation: u64, layout: &str, value: &Value) -> Result<Place, String> {
    let cfg = &driver.code.cfg;
    if !crate::verify::fits(value, layout, &cfg.layouts) {
        return Err("原生局部值不合布局".into());
    }
    Ok(driver.world.local(activation, layout, value, cfg))
}

/// 普通调用的原始语义位点，以及调用者当前的燃料归属。
/// `meter_owner` 是装载时链接的补丁区域；无补丁归属时传 `None`。
pub struct MixedCall<'a> {
    pub disjoint: Site,
    pub charge: Site,
    pub meter_owner: Option<&'a MixedEntry>,
}

/// VM 的逻辑栈、层窗口和活值保存在这个不透明句柄中。
#[derive(Clone)]
pub struct MixedContinuation {
    session: Rc<()>,
    committed: Rc<Cell<bool>>,
    frame: u64,
    saved: Saved,
}

pub enum MixedOutcome {
    Returned(Value),
    Suspended(MixedContinuation),
}

/// VM 产生的新任务；调度器按 `due` 排程，以 `start_task` 进入，不另计调用费。
pub struct MixedLaunch {
    session: Rc<()>,
    committed: Rc<Cell<bool>>,
    pub due: Option<u64>,
    launch: Launch,
}

/// 只有帧提交之后才交付的外壳效果。
pub enum MixedEffect {
    Print(String),
    Save(String, String),
    Overlay(Value),
}

pub struct MixedSession<'a> {
    driver: Driver<'a>,
    identity: Rc<()>,
}

/// 事务由调度器在整个帧结束时明确提交；丢弃、故障或显式回滚会撤销帧。
pub struct MixedFrame<'session, 'code> {
    session: &'session mut MixedSession<'code>,
    meter: &'session mut FrameMeter,
    committed: Rc<Cell<bool>>,
    initial_serial: u64,
    faulted: bool,
    finished: bool,
}

impl Code {
    /// 建立混合会话。原生端须使用这个会话提供的世界，不另建 `n3_v1_new` 世界。
    pub fn mixed_session(&self) -> MixedSession<'_> {
        let mut driver = self.driver();
        driver.publish_events = true;
        let identity = Rc::new(());
        driver.mixed_identity = Some(identity.clone());
        MixedSession { driver, identity }
    }

    /// 冻结模拟域的 `Call` 入口。缺席的区域执行 VM；显式原生绑定必须解析成功。
    /// 当前执行形的区域名已实例化，不接受同一区域名下另加实例键。
    /// 计费优先选继承入口，缺席时使用发布的基础入口，继承的归属仍照常传给它。
    pub fn mixed_session_with_backend(&self, plan: &SessionPlan, mut resolve: impl FnMut(&Binding) -> Option<MixedNative>)
        -> Result<MixedSession<'_>, String>
    {
        if self.cfg.session != plan.session { return Err("入口表不属于此会话".into()); }
        let mut session = self.mixed_session();
        let mut routes: Vec<_> = self.funcs.iter().map(|_| [None, None]).collect();
        let mut native = false;
        for (key, binding) in &plan.entries {
            if key.domain != Domain::Sim || !matches!(key.kind, EntryKind::Call) { continue; }
            if !key.instance.is_empty() { return Err("模拟调用的区域名必须已实例化".into()); }
            let target = session.target(&key.region)?;
            let route = &mut routes[target][usize::from(key.meter == Meter::Inherited)];
            if route.is_some() { return Err(format!("重复的调用入口：{}", key.region)); }
            *route = Some(match binding {
                Binding::CheckedCode(name) => {
                    let region = session.target(name)?;
                    let (source, dest) = (&self.funcs[target], &self.funcs[region]);
                    if source.params != dest.params || source.types[..source.params] != dest.types[..dest.params]
                        || source.result != dest.result || source.owner != dest.owner || source.lower != dest.lower
                    { return Err(format!("解释入口与发布签名或层契约不符：{}", key.region)); }
                    Route::Code(region)
                }
                Binding::Signed(name) | Binding::Bridge(name) => {
                    native = true;
                    Route::Native(resolve(binding).ok_or_else(|| format!("未链接原生入口：{name}"))?)
                }
            });
        }
        let crosses = native || routes.iter().enumerate().any(|(target, entries)|
            entries.iter().any(|route| matches!(route, Some(Route::Code(region)) if *region != target)));
        if crosses {
            session.driver.routes = Some(Routes(routes));
            for entry in session.driver.hot.entries.iter_mut().flatten() {
                if *entry == hot::Entry::Words { *entry = hot::Entry::Ordinary; }
            }
        }
        Ok(session)
    }
}

impl<'code> MixedSession<'code> {
    /// 在装载时解析入口和位置参数布局；热调用不按入口名查找。
    pub fn link(&self, region: &str) -> Result<MixedEntry, String> {
        let target = self.target(region)?;
        let function = &self.driver.code.funcs[target];
        let places = function.types[..function.params].iter().map(|ty| match ty {
            Ty::Inout(layout) | Ty::ReadOnly(layout) => Ok(Some(self.driver.world.native_shape(&self.driver.code.cfg, layout))),
            Ty::Value(_) => Ok(None),
            _ => Err("区域参数不能跨原生边界".to_owned()),
        }).collect::<Result<_, _>>()?;
        let signature = Signature {
            params: function.names.iter().cloned().zip(function.types.iter().cloned()).take(function.params).collect(),
            result: function.result.clone(),
        };
        Ok(MixedEntry { session: self.identity.clone(), target, signature, places })
    }

    fn target(&self, region: &str) -> Result<usize, String> {
        self.driver.code.funcs.binary_search_by(|func| func.name.as_str().cmp(region))
            .map_err(|_| format!("区域入口不存在：{region}"))
    }

    /// `frame` 是故障记录使用的零起点帧号；账本在本帧由两端共同读写。
    pub fn begin<'session>(&'session mut self, frame: u64, inputs: Vec<Event>, meter: &'session mut FrameMeter)
        -> Result<MixedFrame<'session, 'code>, String>
    {
        if !inputs.iter().all(|event| crate::verify::fits(&event.value, &event.layout, &self.driver.code.cfg.layouts)) {
            return Err("外壳输入不合布局".into());
        }
        self.driver.frame = frame.checked_add(1).ok_or("帧号超出范围")?;
        self.driver.segment = 0;
        self.driver.inputs = inputs;
        self.driver.world.begin();
        self.driver.world.expire_events();
        let initial_serial = self.driver.serial;
        let committed = Rc::new(Cell::new(false));
        self.driver.mixed_commit = Some(committed.clone());
        Ok(MixedFrame { session: self, meter, committed, initial_serial, faulted: false, finished: false })
    }
}

impl MixedFrame<'_, '_> {
    /// 两本账由原生代码借用；VM 返回前同步剩余余额，包括故障出口。
    pub fn meter(&mut self) -> &mut FrameMeter { self.meter }

    /// 读取世界符号编号，以便链接期把原生声明和字段映射到同一套整数。
    pub fn symbol(&self, name: &str) -> u32 { self.session.driver.world.id(name) }

    /// 结构改动经世界适配层执行，避免绕过出生编号和查询失效处理。
    pub fn world(&mut self) -> MixedWorld<'_> {
        let driver = &mut self.session.driver;
        MixedWorld { world: &mut driver.world, cfg: &driver.code.cfg, session: &self.session.identity }
    }

    /// 原生栈帧与 VM 栈帧共用激活编号；活过挂起的激活应随续体保留。
    pub fn open_activation(&mut self) -> u64 {
        let driver = &mut self.session.driver;
        driver.serial += 1;
        driver.serial
    }

    /// 仅为实际取位置的原生局部值创建格。没有取位置的值留在原生栈帧。
    pub fn local(&mut self, activation: u64, layout: &str, value: &Value) -> Result<Place, String> {
        native_local(&mut self.session.driver, activation, layout, value)
    }

    /// 原生栈帧正常返回后释放自己的格；故障则由整个帧回滚。
    pub fn close_activation(&mut self, activation: u64) { self.session.driver.world.leave(activation); }

    /// 借用同一个物理世界给原生读写。只允许读写已有位置；不得发布、改拓扑、
    /// 开关事务或在闭包外保存地址。需要结构操作时用 `world`。
    pub fn with_columns<T>(&mut self, run: impl FnOnce(&mut MixedWorld<'_>) -> T) -> T {
        run(&mut self.world())
    }

    /// 进入普通调用，先检查互斥，再按调用者归属计预算和燃料。
    /// 若原生调度器已执行这两个 ABI 位点，使用 `enter`，不要重复计费。
    pub fn call(&mut self, entry: &MixedEntry, args: Vec<MixedArgument>, site: MixedCall<'_>)
        -> Result<Result<MixedOutcome, Failure>, String>
    {
        let owner = self.owner(site.meter_owner)?;
        let launch = self.arguments(entry, args, owner, Some(&site.disjoint))?;
        let launch = match launch { Ok(launch) => launch, Err(fault) => return Ok(Err(fault)) };
        let Some(budget) = self.meter.budget.checked_sub(1) else {
            return Ok(Err(self.fail(Fault::Abandoned, site.charge)));
        };
        self.meter.budget = budget;
        if owner.is_some() {
            let Some(fuel) = self.meter.fuel.checked_sub(1) else {
                return Ok(Err(self.fail(Fault::FuelExhausted, site.charge)));
            };
            self.meter.fuel = fuel;
        }
        Ok(self.launch(launch, true))
    }

    /// 进入顶层区域，或进入调用者已做完互斥和计费的普通调用。
    pub fn enter(&mut self, entry: &MixedEntry, args: Vec<MixedArgument>, meter_owner: Option<&MixedEntry>)
        -> Result<Result<MixedOutcome, Failure>, String>
    {
        let owner = self.owner(meter_owner)?;
        Ok(self.arguments(entry, args, owner, None)?.and_then(|launch| self.launch(launch, true)))
    }

    /// 启动 VM 产生的任务；调度器负责按 `due` 和帧顺序取出。
    pub fn start_task(&mut self, task: MixedLaunch) -> Result<Result<MixedOutcome, Failure>, String> {
        self.check(&task.session)?;
        if !Rc::ptr_eq(&task.committed, &self.committed) && !task.committed.get() {
            return Err("任务来自未提交的帧".into());
        }
        Ok(self.launch(task.launch, false))
    }

    /// 恢复已提交帧的逻辑续体；借用原件以便调度器在回滚后重试。
    pub fn resume(&mut self, continuation: &MixedContinuation) -> Result<Result<MixedOutcome, Failure>, String> {
        self.check(&continuation.session)?;
        let driver = &self.session.driver;
        if !continuation.committed.get() || continuation.frame >= driver.frame {
            return Err("续体尚未提交或不在后续帧".into());
        }
        let stack = driver.code.resume(continuation.saved.clone(), &driver.schema)?;
        Ok(self.execute(stack))
    }

    /// 结束当前段，发布其事件并推进段序号。跨 VM 调用本身不构成段边界。
    pub fn publish_segment(&mut self) {
        let driver = &mut self.session.driver;
        driver.world.publish(driver.segment);
        driver.segment += 1;
    }

    /// 取出区域启动的任务。调度器须随同整个原生帧回滚其队列增量。
    pub fn take_launches(&mut self) -> Vec<MixedLaunch> {
        self.session.driver.launches.drain(..).map(|(due, launch)| MixedLaunch {
            session: self.session.identity.clone(), committed: self.committed.clone(), due, launch,
        }).collect()
    }

    pub fn commit(mut self) -> Result<Vec<MixedEffect>, String> {
        if self.faulted || !self.session.driver.launches.is_empty() {
            return Err("故障帧不能提交，且提交前须移交新增任务".into());
        }
        let driver = &mut self.session.driver;
        driver.world.commit();
        driver.event_pending = false;
        self.committed.set(true);
        self.finished = true;
        Ok(driver.effects.drain(..).map(|effect| match effect {
            Effect::Print(text) => MixedEffect::Print(text),
            Effect::Save(key, value) => MixedEffect::Save(key, value),
            Effect::Overlay(value) => MixedEffect::Overlay(value),
        }).collect())
    }

    pub fn rollback(self) { drop(self); }

    fn check(&self, session: &Rc<()>) -> Result<(), String> {
        if self.faulted { return Err("混合帧已经故障".into()); }
        if !Rc::ptr_eq(session, &self.session.identity) { return Err("混合入口或续体不属于此会话".into()); }
        Ok(())
    }

    fn owner(&self, owner: Option<&MixedEntry>) -> Result<Option<usize>, String> {
        owner.map(|entry| {
            self.check(&entry.session)?;
            let target = entry.target;
            self.session.driver.code.funcs[target].owner.as_ref().ok_or("计费归属不是补丁区域")?;
            Ok(target)
        }).transpose()
    }

    fn arguments(&mut self, entry: &MixedEntry, args: Vec<MixedArgument>, owner: Option<usize>, disjoint: Option<&Site>)
        -> Result<Result<Launch, Failure>, String>
    {
        self.check(&entry.session)?;
        match arguments(&self.session.driver, entry, args, disjoint.is_some())? {
            Ok(args) => Ok(Ok(Launch { target: entry.target, owner, args })),
            Err(()) => match disjoint {
                Some(site) => Ok(Err(self.fail(Fault::OverlappingInout, site.clone()))),
                None => Err("区域独占位置重叠".into()),
            },
        }
    }

    fn fail(&mut self, kind: Fault, site: Site) -> Failure {
        self.faulted = true;
        let driver = &self.session.driver;
        Failure { kind, frame: driver.frame - 1, segment: driver.segment, site }
    }

    fn launch(&mut self, mut launch: Launch, call: bool) -> Result<MixedOutcome, Failure> {
        let native = if call {
            let (target, native) = self.session.driver.resolve_call(launch.target, launch.owner);
            launch.target = target;
            native
        } else { None };
        let mut stack = self.session.driver.launch(launch);
        stack.frames.last_mut().unwrap().native = native;
        self.execute(stack)
    }

    fn execute(&mut self, mut stack: Stack) -> Result<MixedOutcome, Failure> {
        let driver = &mut self.session.driver;
        driver.budget = self.meter.budget;
        driver.fuel = self.meter.fuel;
        let outcome = driver.execute::<false, true>(&mut stack);
        self.meter.budget = driver.budget;
        self.meter.fuel = driver.fuel;
        match outcome {
            Ok(Status::Done(value)) => Ok(MixedOutcome::Returned(value)),
            Ok(Status::Suspended) => Ok(MixedOutcome::Suspended(MixedContinuation {
                frame: driver.frame, session: self.session.identity.clone(), committed: self.committed.clone(),
                saved: driver.code.suspend(stack, &driver.schema),
            })),
            Err(fault) => { self.faulted = true; Err(fault) }
            Ok(Status::Failed(_)) => unreachable!(),
        }
    }
}

impl Drop for MixedFrame<'_, '_> {
    fn drop(&mut self) {
        if self.finished { return; }
        let driver = &mut self.session.driver;
        driver.world.rollback();
        driver.serial = self.initial_serial;
        driver.event_pending = false;
        driver.launches.clear();
        driver.effects.clear();
    }
}
