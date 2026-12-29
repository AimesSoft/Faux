//! 原生调度器的 Rust 入口。装载一次，之后让原生和 VM 共用此会话的世界。
//! `begin` 只在整个混合帧入口调用一次；调用和恢复不启动子事务、不重置账本。
//! 区域参数按执行形签名的顺序传递，值用逻辑布局，位置用运行时见证。
//! 续体只供同一会话的调度器在后续帧恢复，不是序列化格式。
//! 把 `Loaded::published_backend()` 的 `SessionPlan` 传给 `Code::mixed_session_with_backend`，
//! 在开帧前一次解析签版或桥接符号。VM 的普通调用和 `next` 都遵从这张冻结表。
//! 模拟域根和排队任务也按冻结表进入；函数值和恢复格式不由宿主重选。
//! 原生代码经宿主桥接 `MixedNative`；不能把这里的 Rust 类型当成 C ABI。
//! 结构修改必须走 `MixedWorld`，不能另建世界或绕过它直接修改列：该接口与 VM
//! 共用实体编号、安装见证、查询失效状态和回滚日志。
//! 原生端用 `Code::mixed_session_with_ids` 链接各域身份。注册表标量用
//! `Value::Word` 传条目编号；注册表映射用 `Key::Int((id ^ 0x8000_0000) as i32)`，
//! 使有符号键次序与条目次序相同。存档与对外值仍用规范身份字符串。
//! 已执行互斥检查和计费的入口用 `MixedFrame::enter`，否则用 `MixedFrame::call`。
//! 调度器负责段边界、任务队列和外层续体；不得将内部帧的挂起当作提交。
//! 宿主和原生回调必须向外传播区域故障，不能继续执行或提交部分结果。

use super::*;
use faux_exec::{abi::{Binding, Domain, EntryKind, Meter, SessionPlan, Signature}, reference::{Event, FrameMeter}};
use std::{cell::Cell, collections::BTreeMap, sync::Arc};
mod location;
pub use location::MixedLocation;
mod reenter;
#[cfg(test)]
mod retention;
mod words;
pub use reenter::{MixedCode, MixedCodeArg, MixedReturn};
pub use words::{MixedNativeWords, MixedRegionContext, MixedWords};

/// 链接后的入口及其参数布局，只能用于签发它的会话。
pub struct MixedEntry {
    session: Rc<()>,
    target: usize,
    view_only: bool,
    local_handles: bool,
    signature: Signature,
    places: Vec<Option<Rc<faux_runtime::AbiShape>>>,
}

impl MixedEntry {
    /// 参数窗口顺序和返回值布局与执行形签名相同。
    pub fn signature(&self) -> &Signature { &self.signature }
    /// 独立宿主调用也必须进入只读表现段。双域和未分域的入口仍按调用方选域。
    pub fn view_only(&self) -> bool { self.view_only }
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
type AfterCall = Rc<dyn Fn(&mut MixedNativeContext<'_, '_>, Value) -> MixedNativeResult>;
pub type MixedNativeResult = Result<MixedNativeOutcome, Failure>;
pub enum MixedNativeOutcome {
    Returned(Value),
    Suspended(MixedNativeResume),
    /// 由 `MixedNativeContext::defer_call` 签发；子帧在当前工作栈上执行。
    Call(AfterCall),
}

/// 原生区域在其内部调用 VM 时，保留这个句柄作为自己的逻辑续体的一部分。
#[derive(Clone)]
pub struct MixedVmContinuation {
    world: Arc<()>,
    committed: Rc<Cell<bool>>,
    path: Rc<SuspendedPath>,
    frame: u64,
    saved: VmStack,
}

#[derive(Clone)]
pub(super) enum VmStack {
    Canonical(Saved),
    Parked(Rc<[Parked]>),
    Runtime(Stack),
}

impl Driver<'_> {
    fn world_id(&self) -> &Arc<()> { self.mixed_world_id.as_ref().unwrap() }

    fn mixed_world(&mut self) -> MixedWorld<'_> {
        MixedWorld { world: &mut self.world, cfg: &self.code.cfg, identity: self.mixed_world_id.as_ref().unwrap() }
    }

    /// 无论从哪种续体重试，返回时都会归还工作栈，恢复时先借用空闲容器。
    fn resume_mixed(&mut self, saved: &VmStack) -> Result<Stack, String> {
        let stack = match saved {
            VmStack::Canonical(saved) => self.code.resume_into(
                saved.clone(), &mut self.world, self.task_stacks.pop().unwrap_or_default(),
            )?,
            VmStack::Parked(parked) => self.unpark(parked),
            VmStack::Runtime(stack) => {
                let mut frames = self.task_stacks.pop().unwrap_or_default();
                frames.clone_from(&stack.frames);
                Stack { head: stack.head.clone(), frames }
            }
        };
        self.serial = self.serial.max(stack.max_activation());
        Ok(stack)
    }
}

fn save_stack(code: &Code, stack: Stack, world: &World) -> VmStack {
    if stack.has_native() {
        VmStack::Runtime(stack)
    } else {
        VmStack::Canonical(code.suspend(stack, world))
    }
}

pub enum MixedVmOutcome {
    Returned(Value),
    Suspended(MixedVmContinuation),
}

#[derive(Clone)]
pub(super) enum NativeState {
    Enter(MixedNative),
    Resume(MixedNativeResume, Option<Rc<SuspendedPath>>),
    AfterCall(AfterCall),
}

#[derive(Clone)]
enum Route {
    Code(usize),
    Native(MixedNative, Option<MixedNativeWords>),
}

pub(super) struct Routes {
    entries: Vec<[Option<Route>; 2]>,
    words: words::Calls,
}

fn resolve_route(route: Option<&Route>, target: usize) -> (usize, Option<NativeState>) {
    match route {
        Some(Route::Code(region)) => (*region, None),
        Some(Route::Native(handler, _)) => (target, Some(NativeState::Enter(handler.clone()))),
        None => (target, None),
    }
}

impl Routes {
    fn link(code: &Code, entries: Vec<[Option<Route>; 2]>) -> Self {
        let words = words::Calls::link(code, &entries);
        Self { entries, words }
    }

    pub(super) fn resolve(&self, target: usize, inherited: bool) -> (usize, Option<NativeState>) {
        let routes = &self.entries[target];
        resolve_route(routes[usize::from(inherited)].as_ref().or(routes[0].as_ref()), target)
    }
}

/// 同一事务内的结构与位置访问。不暴露可改变事务、实体或查询状态的裸运行时。
pub struct MixedWorld<'a> {
    world: &'a mut World,
    cfg: &'a faux_exec::ir::Config,
    identity: &'a Arc<()>,
}

/// 冻结查询的候选和安装见证；结构修改后由同一世界复核。
#[derive(Clone)]
pub struct MixedQuery {
    world: Arc<()>,
    rows: crate::runtime::Entities,
    pairs: bool,
    width: usize,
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
        self.world.entity_place(entity, self.world.component_id(component))
    }
    /// 已获得的位置根携带物理出生号，不能再按逻辑实体号重映射。
    pub fn component_slot(&self, born: u64) -> faux_runtime::Result<faux_runtime::EntitySlot> {
        self.world.native_read().entity_slot(born)
    }
    pub fn install_fixed(&mut self, born: u64, key: &str, value: &Value) -> Outcome<()> {
        let layout = self.cfg.components.get(key).ok_or(Fault::InvalidLocation)?;
        if !crate::verify::fits(value, layout, &self.cfg.layouts) { return Err(Fault::InvalidLocation); }
        self.world.install(born, key, value, self.cfg)
    }
    pub fn detach_fixed(&mut self, born: u64, key: &str) -> Outcome<()> {
        if !self.cfg.components.contains_key(key) { return Err(Fault::InvalidLocation); }
        self.world.detach(born, key)
    }
    pub fn query(&mut self, required: &[&str], without: &[&str]) -> Outcome<MixedQuery> {
        self.open_query(required, without, false)
    }
    pub fn query_pairs(&mut self, required: &[&str], without: &[&str]) -> Outcome<MixedQuery> {
        self.open_query(required, without, true)
    }
    fn open_query(&mut self, required: &[&str], without: &[&str], pairs: bool) -> Outcome<MixedQuery> {
        let ids = |names: &[&str]| names.iter().map(|name| {
            if !self.cfg.components.contains_key(*name) { return Err(Fault::InvalidLocation); }
            Ok(self.world.component_id(name))
        }).collect::<Outcome<Vec<_>>>();
        let (required, without) = (ids(required)?, ids(without)?);
        Ok(MixedQuery { world: self.identity.clone(), rows: self.world.entities(&required, &without), pairs, width: required.len() })
    }
    pub fn advance(&mut self, query: &mut MixedQuery) -> Outcome<Option<u64>> {
        if query.pairs || !Arc::ptr_eq(self.identity, &query.world) { return Err(Fault::InvalidLocation); }
        Ok(self.world.advance_entities(&mut query.rows, false).and_then(|row| row[0]))
    }
    pub fn advance_pair(&mut self, query: &mut MixedQuery) -> Outcome<Option<[u64; 2]>> {
        if !query.pairs || !Arc::ptr_eq(self.identity, &query.world) { return Err(Fault::InvalidLocation); }
        Ok(self.world.advance_entities(&mut query.rows, true).map(|row| row.map(Option::unwrap)))
    }
    /// 按查询捕获时的必需列顺序交付安装见证，而不是重绑到当前安装。
    pub fn advance_rows(&mut self, query: &mut MixedQuery) -> Outcome<Option<[Option<(u64, Vec<Place>)>; 2]>> {
        if !Arc::ptr_eq(self.identity, &query.world) { return Err(Fault::InvalidLocation); }
        Ok(self.world.advance_entity_rows(&mut query.rows, query.pairs).map(|rows| rows.map(|row| {
            row.map(|row| (row.entity, (0..query.width).map(|field| Place {
                root: query.rows.root(row, field), path: vec![],
            }).collect()))
        })))
    }
    /// 由逻辑实体号解析物理槽；区域页号为 `slot / 64`，出生号不能代替槽号。
    pub fn entity_slot(&self, entity: u64) -> Outcome<faux_runtime::EntitySlot> {
        self.world.entity_slot(entity)
    }
    pub fn load_place_word(&self, place: &Place) -> faux_runtime::Result<u64> {
        self.world.native_read().load_place_word(place)
    }
    pub fn store_place_word(&mut self, place: &Place, word: u64) -> faux_runtime::Result<()> {
        self.world.native_data().store_place_word(place, word)
    }

    pub fn resource_storage(&mut self, place: &Place) -> faux_runtime::Result<*mut faux_runtime::Fast> {
        if !matches!(place.root, Root::Resource(_)) || !place.path.is_empty() {
            return Err(faux_runtime::Fault::InvalidLocation);
        }
        Ok(self.world.native_data())
    }
    /// 读运行时 ABI 值（含记录、数组和可选值），不把世界地址交给调用方。
    pub fn read(&self, place: &Place) -> faux_runtime::Result<faux_runtime::Value> {
        self.world.native_read().read(place)
    }
    /// 写符合已验证布局的 ABI 值，或编辑容器；和 VM 共用事务与见证。
    pub fn edit(&mut self, place: &Place, edit: &faux_runtime::Edit)
        -> faux_runtime::Result<Option<faux_runtime::Value>>
    {
        self.world.native_data().edit(place, edit)
    }
    /// 从现有位置取得带见证的投影；可选值内部用对应的 `Step::Case`。
    pub fn project(&self, place: &Place, step: faux_runtime::Step) -> faux_runtime::Result<Place> {
        self.world.native_read().project(place, step)
    }
    /// 追加符合区域 ABI 的数组元素。
    pub fn array_push(&mut self, place: &Place, item: faux_runtime::Value) -> faux_runtime::Result<()> {
        self.world.native_data().array_push(place, item)
    }
    /// 移除并返回末尾元素；空数组返回 `None`。
    pub fn array_pop(&mut self, place: &Place) -> faux_runtime::Result<Option<faux_runtime::Value>> {
        self.world.native_data().array_pop(place)
    }
    pub fn collection_len(&self, place: &Place) -> faux_runtime::Result<i32> {
        self.world.native_read().collection_len(place)
    }
    pub fn map_keys(&self, place: &Place) -> faux_runtime::Result<Vec<faux_runtime::Key>> {
        self.world.native_read().map_keys(place)
    }
    pub fn key_place(&self, place: &Place, key: faux_runtime::Key) -> faux_runtime::Result<Place> {
        self.world.native_read().key_place(place, key)
    }
    pub fn check_place(&self, place: &Place) -> faux_runtime::Result<()> {
        self.world.native_read().check_place(place)
    }
    pub fn array_first(&self, place: &Place) -> faux_runtime::Result<Option<faux_runtime::Value>> {
        self.world.native_read().array_first(place)
    }
    pub fn array_contains(&self, place: &Place, value: &faux_runtime::Value) -> faux_runtime::Result<bool> {
        self.world.native_read().array_contains(place, value)
    }
    /// 同步借用共享世界的数组记录页；段退出时归还，不保存页地址。
    pub fn with_array_page<T>(&self, place: &Place, page: usize,
        run: impl for<'page> FnOnce(faux_runtime::ArrayPage<'page, &'page [u64]>) -> T,
    ) -> faux_runtime::Result<T> {
        self.world.native_read().with_array_page(place, page, run)
    }
    /// 前置计费及见证检查后进入写段；运行时在交付字槽前负责帧撤销。
    pub fn with_array_page_mut<T>(&mut self, place: &Place, page: usize,
        run: impl for<'page> FnOnce(faux_runtime::ArrayPage<'page, &'page mut [u64]>) -> T,
    ) -> faux_runtime::Result<T> {
        self.world.native_data().with_array_page_mut(place, page, run)
    }
    pub fn row_words(&self, root: Root, span: &faux_runtime::FieldSpan) -> faux_runtime::Result<&[u64]> {
        self.world.native_read().row_words(root, span)
    }
    pub fn row_words_mut(&mut self, root: Root, span: &faux_runtime::FieldSpan) -> faux_runtime::Result<&mut [u64]> {
        self.world.native_data().row_words_mut(root, span)
    }
    /// 用本会话 `RuntimeIds` 的组件、字段域编号链接投影。
    pub fn link_field_span(&self, component: u32, fields: &[u32]) -> faux_runtime::Result<faux_runtime::FieldSpan> {
        self.world.native_read().link_field_span(component, fields)
    }
}

/// 原生区域借走世界数据期间的实体目录。结构修改与 VM 共用实体编号、拓扑版本和回滚检查点；
/// `fast` 必须是区域回调这次交来的世界。
pub struct MixedEntities<'a> {
    directory: crate::runtime::EntityDirectory<'a>,
    cfg: &'a faux_exec::ir::Config,
}

impl MixedEntities<'_> {
    pub fn spawn(&mut self, fast: &mut faux_runtime::Fast) -> Outcome<u64> { self.directory.spawn(fast) }
    pub fn destroy(&mut self, fast: &mut faux_runtime::Fast, entity: u64) { self.directory.destroy(fast, entity) }
    /// 逻辑实体号是否仍与世界数据的出生号一致。
    pub fn direct(&self) -> bool { self.directory.direct() }
    /// 安装或整体替换组件，值按执行形布局。
    pub fn attach(&mut self, fast: &mut faux_runtime::Fast, entity: u64, component: &str, value: &Value) -> Outcome<()> {
        let layout = self.cfg.components.get(component).ok_or(Fault::InvalidLocation)?;
        if !crate::verify::fits(value, layout, &self.cfg.layouts) { return Err(Fault::InvalidLocation); }
        self.directory.attach(fast, entity, component, value, self.cfg)
    }
    /// `segment` 此刻看得见的某种事件，按发出的先后；值按区域 ABI。
    pub fn events(&self, fast: &faux_runtime::Fast, segment: u64, layout: &str) -> Vec<faux_runtime::Value> {
        self.directory.events(fast, segment, layout)
    }
    /// 发出一个事件；`value` 须符合布局。
    pub fn emit(&mut self, fast: &mut faux_runtime::Fast, segment: u64, layout: &str, value: faux_runtime::Value) {
        self.directory.emit(fast, segment, layout, value);
    }
}

/// 同步区域内可用的宿主回调与副作用入口；只借用外部处理器与副作用列表，与世界和账本互不重叠。
pub struct MixedRegionHost<'a> {
    extern_handler: Option<&'a TypedHandler<faux_runtime::Value>>,
    effects: &'a mut Vec<Effect>,
    segment: u64,
    visible: Option<&'a [Event]>,
    event_pending: &'a mut bool,
}

impl MixedRegionHost<'_> {
    pub fn segment(&self) -> u64 { self.segment }
    /// 表现根由调度器直接给出事件；其余的段从世界里取，得到 `None`。
    pub fn visible_events(&self, layout: &str) -> Option<impl Iterator<Item = &Value>> {
        self.visible.map(|events| events.iter().filter(move |event| event.layout == layout).map(|event| &event.value))
    }
    /// 段里发过事件，段末须发布。
    pub fn announce(&mut self) { *self.event_pending = true; }
    pub fn call_extern(
        &self,
        site: ExternalCall<'_>,
        args: &[faux_runtime::Value],
    ) -> Option<Result<faux_runtime::Value, String>> {
        self.extern_handler
            .as_ref()
            .and_then(|handler| handler(site, args))
    }

    pub fn effect(&mut self, effect: MixedEffect) {
        self.effects.push(match effect {
            MixedEffect::Print(text) => Effect::Print(text),
            MixedEffect::Save(issued, slot, snap) => Effect::Save(issued, slot, snap),
            MixedEffect::Overlay(value) => Effect::Overlay(value),
            MixedEffect::HostRequest(request) => Effect::HostRequest(request),
        });
    }
}

/// 只借用当前帧的世界和账本；返回、故障和挂起由 VM 外层统一处理。
pub struct MixedNativeContext<'frame, 'code> {
    pub(super) driver: &'frame mut Driver<'code>,
    pub(super) activation: u64,
    pub(super) owner: Option<usize>,
    pub(super) target: usize,
    pub(super) suspended: Option<Rc<SuspendedPath>>,
    pub(super) child: Option<Frame>,
    #[cfg(feature = "count")]
    pub(super) child_span: Option<crate::count::Guard>,
}

impl<'code> MixedNativeContext<'_, 'code> {
    pub fn region(&mut self) -> MixedRegionContext<'_, 'code> {
        MixedRegionContext { driver: self.driver, metered: self.owner.is_some(), owner: self.owner }
    }
    pub fn world(&mut self) -> MixedWorld<'_> {
        self.driver.mixed_world()
    }
    /// 旧桥的资源编号入口；其他身份用 `runtime_ids` 对应的域。
    pub fn symbol(&self, name: &str) -> u32 { self.driver.world.resource_id(name) }
    pub fn runtime_ids(&self) -> &faux_runtime::RuntimeIds { self.driver.world.runtime_ids() }
    pub fn activation(&self) -> u64 { self.activation }
    pub fn frame(&self) -> u64 { self.driver.frame - 1 }

    pub fn emit(&mut self, layout: &str, value: &Value) {
        self.driver.world.emit(self.driver.segment, layout, value, &self.driver.code.cfg);
        self.driver.event_pending = true;
    }

    pub fn effect(&mut self, effect: MixedEffect) {
        self.driver.effects.push(match effect {
            MixedEffect::Print(text) => Effect::Print(text),
            MixedEffect::Save(issued, slot, snap) => Effect::Save(issued, slot, snap),
            MixedEffect::Overlay(value) => Effect::Overlay(value),
            MixedEffect::HostRequest(request) => Effect::HostRequest(request),
        });
    }

    pub fn capture_snapshot(&mut self) -> Result<u64, String> {
        self.driver.capture_snapshot()
    }

    pub fn take_snapshot(&mut self, handle: u64) -> Option<crate::save::SaveData> {
        self.driver.take_snapshot(handle)
    }

    pub fn call_extern(
        &self,
        site: ExternalCall<'_>,
        args: &[faux_runtime::Value],
    ) -> Option<Result<faux_runtime::Value, String>> {
        self.driver
            .extern_handler
            .as_ref()
            .and_then(|handler| handler(site, args))
    }

    pub fn value_fits(&self, value: &faux_runtime::Value, layout: &str) -> bool {
        self.driver
            .world
            .value_fits(value, &self.driver.code.cfg, layout)
    }

    pub fn events(&self, layout: &str) -> Value {
        if let Some(events) = &self.driver.visible_events {
            events.iter().filter(|event| event.layout == layout).map(|event| event.value.clone()).collect()
        } else {
            self.driver.world.events(self.driver.segment, layout, &self.driver.code.cfg)
        }
    }

    pub fn inputs(&self, layout: &str) -> impl Iterator<Item = &Value> {
        self.driver.inputs.iter().filter(move |(name, _)| name == layout).flat_map(|(_, values)| values.iter())
    }
    /// 位置属于当前激活。普通返回时由 VM 清理，`next` 返回时保留给上层。
    pub fn local_place(&mut self, layout: &str, value: &Value) -> Result<Place, String> {
        native_local(self.driver, self.activation, layout, value)
    }

    pub fn take_local(&mut self, place: &Place, layout: &str) -> Outcome<Value> {
        self.driver.world.take_local(self.activation, place, &self.driver.code.cfg, layout)
    }
    pub fn metered(&self) -> bool { self.owner.is_some() }
    /// 返回预算、燃料。基础原生桥也必须遵从 `metered`，因为继承调用可复用它。
    pub fn meter(&mut self) -> (&mut u64, &mut u64) { (&mut self.driver.budget, &mut self.driver.fuel) }
    /// 同步借用当前事务的记录页和两个账本。先结算任何本地计量，再进入区域。
    /// 回调只能用区域 ABI，不得重入、保存地址、绕过写屏障或修改见证。
    /// 回调状态码原样返回；桥接层须用原语义位点上报故障并让帧回滚。
    pub fn with_region(
        &mut self,
        fields: &[(&faux_runtime::FieldSpan, u64)],
        entry: faux_runtime::RegionEntry,
        data: *mut std::ffi::c_void,
    ) -> faux_runtime::Result<u32> {
        let driver = &mut self.driver;
        driver.world.native_data().with_region(fields, &mut driver.budget, &mut driver.fuel, entry, data)
    }
    /// 逻辑实体号是否与世界数据的出生号一致；原生区域只在一致时进入。
    pub fn direct_entities(&self) -> bool { self.driver.world.direct_entities() }
    /// 同步借出世界数据、实体目录和两本账给原生区域；区域只能用回调交来的世界，
    /// 结构修改经 `MixedEntities`，不得保存地址、重入 VM 或跨出这次调用。
    pub fn with_native_region<T>(&mut self,
        run: impl FnOnce(&mut faux_runtime::Fast, &mut MixedEntities<'_>, &mut u64, &mut u64) -> T) -> T
    {
        let driver = &mut *self.driver;
        let (fast, directory) = driver.world.split_native();
        let mut entities = MixedEntities { directory, cfg: &driver.code.cfg };
        run(fast, &mut entities, &mut driver.budget, &mut driver.fuel)
    }
    /// 与 `with_native_region` 相同，同时借出外部调用处理器与副作用列表，供原生区域直接分派 `ExternCall`。
    pub fn with_native_region_extern<T>(
        &mut self,
        run: impl FnOnce(
            &mut faux_runtime::Fast,
            &mut MixedEntities<'_>,
            &mut MixedRegionHost<'_>,
            &mut u64,
            &mut u64,
        ) -> T,
    ) -> T {
        self.region().with_native_region_extern(run)
    }
}

impl MixedRegionContext<'_, '_> {
    /// 借出世界、宿主和账本的范围仅限本次同步区域，不得建立局部位置或重入 VM。
    pub fn with_native_region_extern<T>(
        &mut self,
        run: impl FnOnce(
            &mut faux_runtime::Fast,
            &mut MixedEntities<'_>,
            &mut MixedRegionHost<'_>,
            &mut u64,
            &mut u64,
        ) -> T,
    ) -> T {
        let driver = &mut *self.driver;
        let (fast, directory) = driver.world.split_native();
        let mut entities = MixedEntities { directory, cfg: &driver.code.cfg };
        let mut host = MixedRegionHost {
            extern_handler: driver.extern_handler.as_ref(),
            effects: &mut driver.effects,
            segment: driver.segment,
            visible: driver.visible_events.as_deref(),
            event_pending: &mut driver.event_pending,
        };
        run(fast, &mut entities, &mut host, &mut driver.budget, &mut driver.fuel)
    }
}

impl MixedNativeContext<'_, '_> {
    pub fn failure(&self, kind: Fault, site: Site) -> Failure {
        Failure { kind, frame: self.driver.frame - 1, segment: self.driver.segment, site }
    }

    /// 仅用于调用者已做完互斥和计费的入口；继续遵从同一冻结表。
    pub fn enter(&mut self, entry: &MixedEntry, args: Vec<MixedArgument>) -> Result<Result<MixedVmOutcome, Failure>, String> {
        self.enter_region(entry, args, false)
    }

    /// 进入签名中的直接下层。调用者负责 `next` 的计费和完整实参窗口；共享激活，不提前释放局部位置。
    pub fn enter_next(&mut self, entry: &MixedEntry, args: Vec<MixedArgument>) -> Result<Result<MixedVmOutcome, Failure>, String> {
        self.enter_region(entry, args, true)
    }

    /// 从这里开始统计 `defer_call` 的跨界传输，直到子调用返回、故障或首次真正挂起。
    #[inline]
    pub fn measure_child(&mut self, _profile: &crate::count::Bridge) {
        #[cfg(feature = "count")]
        { self.child_span = Some(_profile.enter()); }
    }

    /// 完成互斥和计费后把子调用交给当前执行循环，直接返回这里得到的结果。
    /// 子帧正常返回时，在原激活上调用 `resume`。只有真正的挂起才交还调度器；
    /// 此时 `resume` 也随工作保存，回滚后可重试。传入 `next` 时须提供完整窗口。
    pub fn defer_call(&mut self, entry: &MixedEntry, args: Vec<MixedArgument>, next: bool, resume: AfterCall)
        -> Result<MixedNativeOutcome, String>
    {
        if self.child.is_some() { return Err("当前入口已交出子调用".into()); }
        let child = self.prepare_call(entry, args, next)?;
        if !self.driver.code.funcs[self.target].suspendable && self.driver.code.funcs[child.func].suspendable {
            return Err("同步入口不能交出可挂起的子调用".into());
        }
        self.child = Some(child);
        Ok(MixedNativeOutcome::Call(resume))
    }

    pub fn enqueue(&mut self, entry: &MixedEntry, args: Vec<MixedArgument>, delay: Option<i32>) -> Result<Outcome<()>, String> {
        if !Rc::ptr_eq(self.driver.mixed_identity.as_ref().unwrap(), &entry.session) {
            return Err("排队入口不属于此混合会话".into());
        }
        if entry.local_handles { return Err("排队入口不能传递快照或存档票据".into()); }
        let due = if let Some(delay) = delay {
            match (self.driver.frame - 1).checked_add(delay.max(1) as u64) {
                Some(due) => Some(due),
                None => return Ok(Err(Fault::Overflow)),
            }
        } else { None };
        let args = arguments(self.driver, entry, args, false)?.map_err(|()| "排队实参不符")?;
        self.driver.launches.push((due, Launch { target: entry.target, owner: self.owner, args }));
        Ok(Ok(()))
    }

    pub fn resume(&mut self, continuation: &MixedVmContinuation) -> Result<Result<MixedVmOutcome, Failure>, String> {
        if !Arc::ptr_eq(self.driver.world_id(), &continuation.world) {
            return Err("原生所持的 VM 续体不属于当前世界".into());
        }
        if !continuation.committed.get() || continuation.frame >= self.driver.frame {
            return Err("原生所持的 VM 续体尚未提交或不在后续帧".into());
        }
        continuation.path.used.check(self.driver.mixed_commit.as_ref())?;
        let stack = self.driver.resume_mixed(&continuation.saved)?;
        continuation.path.used.claim(self.driver.mixed_commit.as_ref().unwrap());
        Ok(self.execute(stack))
    }

    fn prepare_call(&mut self, entry: &MixedEntry, args: Vec<MixedArgument>, layer: bool) -> Result<Frame, String> {
        if !Rc::ptr_eq(self.driver.mixed_identity.as_ref().unwrap(), &entry.session) {
            return Err("入口不属于此混合会话".into());
        }
        if layer && self.driver.code.funcs[self.target].lower != Some(entry.target) {
            return Err("入口不是当前区域的直接下层".into());
        }
        prepare_entry::<true>(self.driver, entry, args.into_iter(), self.owner, layer.then_some(self.activation))
    }

    fn enter_region(&mut self, entry: &MixedEntry, args: Vec<MixedArgument>, layer: bool) -> Result<Result<MixedVmOutcome, Failure>, String> {
        let child = self.prepare_call(entry, args, layer)?;
        if child.native.is_none() { crate::count::crossing(false); }
        let stack = self.driver.stack_with(child);
        Ok(self.execute(stack))
    }

    fn execute(&mut self, mut stack: Stack) -> Result<MixedVmOutcome, Failure> {
        match self.driver.execute::<false, true>(&mut stack)? {
            status @ (SegmentExit::Returned(..) | SegmentExit::Native(_)) => {
                if stack.frames.capacity() != 0 { self.driver.task_stacks.push(stack.frames); }
                Ok(MixedVmOutcome::Returned(status.value(self.driver.code)))
            }
            SegmentExit::Suspended => {
                // 原生调用者只暴露恢复函数。在回到调用者之前记录它正在等待的子栈。
                let path = SuspendedPath::capture(&stack);
                self.suspended = Some(path.clone());
                Ok(MixedVmOutcome::Suspended(MixedVmContinuation {
                    world: self.driver.world_id().clone(),
                    committed: self.driver.mixed_commit.as_ref().unwrap().clone(),
                    path,
                    frame: if self.driver.visible_events.is_some() { self.driver.frame - 1 } else { self.driver.frame },
                    saved: save_stack(self.driver.code, stack, &self.driver.world),
                }))
            }
        }
    }
}

fn prepare_entry<const INTERNAL: bool>(driver: &mut Driver<'_>, entry: &MixedEntry, args: impl ExactSizeIterator<Item = MixedArgument>, owner: Option<usize>, shared: Option<u64>) -> Result<Frame, String> {
    let mut slots = std::mem::take(&mut driver.argument_slots);
    if let Err(error) = arguments_into::<INTERNAL>(driver, entry, args, false, &mut slots) {
        slots.clear();
        driver.argument_slots = slots;
        return Err(error);
    }
    let (target, native) = driver.resolve_call(entry.target, owner);
    let activation = shared.unwrap_or_else(|| {
        driver.serial += 1;
        driver.serial
    });
    let mut frame = driver.reuse_frame(target, activation, owner, shared.is_some());
    if let Some(window) = &mut frame.window {
        Rc::make_mut(window).clone_from(&slots);
    }
    for (reg, slot) in slots.drain(..).enumerate() { frame.regs.set(reg, slot); }
    driver.argument_slots = slots;
    frame.native = native;
    Ok(frame)
}

fn arguments(driver: &mut Driver<'_>, entry: &MixedEntry, args: Vec<MixedArgument>, disjoint: bool) -> Result<Result<Vec<Slot>, ()>, String> {
    let mut slots = if args.is_empty() { vec![] } else { driver.launch_windows.pop().unwrap_or_default() };
    slots.reserve_exact(args.len());
    Ok(arguments_into::<false>(driver, entry, args.into_iter(), disjoint, &mut slots)?.map(|()| slots))
}

fn arguments_into<const INTERNAL: bool>(driver: &Driver<'_>, entry: &MixedEntry, args: impl ExactSizeIterator<Item = MixedArgument>, disjoint: bool, slots: &mut Vec<Slot>) -> Result<Result<(), ()>, String> {
    let func = &driver.code.funcs[entry.target];
    if args.len() != func.params { return Err("区域实参数量不符".into()); }
    for (index, arg) in args.enumerate() {
        let ty = &func.types[index];
        let slot = match (ty, arg) {
            // 已校验的原生调用者可以移动本帧签发的票据。外壳入口仍不能用文本构造票据。
            (Ty::Value(layout), MixedArgument::Value(value)) if INTERNAL && value.is_string()
                && driver.code.cfg.layouts[layout] == Layout::SaveTicket => Slot::data(value, ty),
            (Ty::Value(layout), MixedArgument::Value(value)) if driver.fits.internal(
                &value, layout, if INTERNAL { driver.snapshots.len() } else { 0 },
            ) => Slot::data(value, ty),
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
    Ok(Ok(()))
}

fn native_local(driver: &mut Driver<'_>, activation: u64, layout: &str, value: &Value) -> Result<Place, String> {
    let cfg = &driver.code.cfg;
    let fits = match cfg.layouts.get(layout) {
        Some(faux_exec::abi::Layout::SaveTicket) => value.is_string(),
        _ => driver.fits.internal(value, layout, driver.snapshots.len()),
    };
    if !fits {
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

/// 每个任务或挂起点只可用一次。借用当前帧的提交标记，回滚后下一帧可以重试。
/// 所有副本共享同一次尝试，不按重试次数积累记录。
#[derive(Default)]
struct Attempt(std::cell::RefCell<Option<Rc<Cell<bool>>>>);

impl Attempt {
    fn check(&self, frame: Option<&Rc<Cell<bool>>>) -> Result<(), String> {
        if let Some(last) = self.0.borrow().as_ref()
            && (last.get() || frame.is_some_and(|current| Rc::ptr_eq(current, last)))
        {
            return Err("任务或续体已执行或已取消".into());
        }
        Ok(())
    }

    fn claim(&self, frame: &Rc<Cell<bool>>) { self.0.replace(Some(frame.clone())); }
}

/// 各段共享子路径及其恢复记录，不复制参数、寄存器或世界。
pub(super) struct SuspendedPath {
    calls: Vec<(usize, u64)>,
    child: Option<Rc<SuspendedPath>>,
    used: Attempt,
}

impl SuspendedPath {
    fn capture(stack: &Stack) -> Rc<Self> {
        let frames = stack.all();
        let child = frames.last().and_then(|frame| match &frame.native {
            Some(NativeState::Resume(_, path)) => path.clone(),
            _ => None,
        });
        let calls = frames.iter().map(|frame| (frame.func, frame.activation)).collect();
        Rc::new(Self { calls, child, used: Attempt::default() })
    }

    fn chain(&self) -> impl Iterator<Item = &Self> {
        std::iter::successors(Some(self), |path| path.child.as_deref())
    }
}

/// VM 的逻辑栈、层窗口和活值保存在这个不透明句柄中。
#[derive(Clone)]
pub struct MixedContinuation {
    path: Rc<SuspendedPath>,
    world: Arc<()>,
    committed: Rc<Cell<bool>>,
    frame: u64,
    saved: VmStack,
}

pub enum MixedOutcome {
    Returned(Value),
    Suspended(MixedContinuation),
}

/// VM 产生的新任务；调度器按 `due` 排程，以 `start_task` 进入，不另计调用费。
pub struct MixedLaunch {
    world: Arc<()>,
    committed: Rc<Cell<bool>>,
    used: Attempt,
    pub due: Option<u64>,
    launch: Launch,
}

impl MixedLaunch {
    fn check(&self, frame: Option<&Rc<Cell<bool>>>) -> Result<(), String> {
        if !self.committed.get() && !frame.is_some_and(|current| Rc::ptr_eq(current, &self.committed)) {
            return Err("任务来自未提交的帧".into());
        }
        self.used.check(frame)
    }
}

/// 只有帧提交之后才交付的外壳效果。
pub enum MixedEffect {
    Print(String),
    Save(String, String, Option<Box<crate::save::SaveData>>),
    Overlay(Overlay),
    HostRequest(HostRequest),
}

pub struct MixedSession<'a> {
    driver: Driver<'a>,
    identity: Rc<()>,
    roots: Vec<Option<Route>>,
    view_roots: Vec<Option<Route>>,
    view_calls: Option<Routes>,
    view_only: Vec<bool>,
    local_layouts: std::collections::BTreeSet<String>,
    tasks: Vec<Option<Route>>,
    kickoff_events: Vec<Event>,
}

pub struct MixedSnapshot {
    pub resources: BTreeMap<String, Value>,
    pub entities: BTreeMap<u64, BTreeMap<String, Value>>,
    pub events: Vec<Event>,
}

/// 事务由调度器在整个帧结束时明确提交；丢弃、故障或显式回滚会撤销帧。
pub struct MixedFrame<'session, 'code> {
    session: &'session mut MixedSession<'code>,
    meter: &'session mut FrameMeter,
    committed: Rc<Cell<bool>>,
    initial_serial: u64,
    faulted: bool,
    view: bool,
    finished: bool,
}

impl Code {
    /// 建立混合会话。原生端须使用这个会话提供的世界，不另建 `n3_v1_new` 世界。
    pub fn mixed_session(&self) -> MixedSession<'_> {
        let mut driver = self.driver();
        driver.publish_events = true;
        let identity = Rc::new(());
        driver.mixed_identity = Some(identity.clone());
        driver.mixed_world_id = Some(Arc::default());
        MixedSession {
            driver, identity, roots: Vec::new(), view_roots: Vec::new(),
            view_calls: None, view_only: Vec::new(), local_layouts: self.cfg.work_local_layouts(),
            tasks: Vec::new(), kickoff_events: Vec::new(),
        }
    }

    /// 冻结模拟域的 `Call` 入口。缺席的区域执行 VM；显式原生绑定必须解析成功。
    /// 当前执行形的区域名已实例化，不接受同一区域名下另加实例键。
    /// 计费优先选继承入口，缺席时使用发布的基础入口，继承的归属仍照常传给它。
    pub fn mixed_session_with_backend(&self, plan: &SessionPlan, mut resolve: impl FnMut(&Binding) -> Option<MixedNative>)
        -> Result<MixedSession<'_>, String>
    {
        self.mixed_session_with_ids(plan, |binding, _| resolve(binding))
    }

    /// 装载原生入口时借用世界和解释器共用的冻结编号表。
    pub fn mixed_session_with_ids(&self, plan: &SessionPlan,
        mut resolve: impl FnMut(&Binding, &faux_runtime::RuntimeIds) -> Option<MixedNative>)
        -> Result<MixedSession<'_>, String>
    {
        self.mixed_session_with_words(plan, |binding, ids| resolve(binding, ids).map(|handler| (handler, None)))
    }

    /// 同步的值参数入口可同时提供字调用；其他调用仍经逻辑值入口。
    pub fn mixed_session_with_words(&self, plan: &SessionPlan,
        mut resolve: impl FnMut(&Binding, &faux_runtime::RuntimeIds) -> Option<(MixedNative, Option<MixedNativeWords>)>)
        -> Result<MixedSession<'_>, String>
    {
        if self.cfg.session != plan.session { return Err("入口表不属于此会话".into()); }
        let mut session = self.mixed_session();
        let mut routes: Vec<_> = self.funcs.iter().map(|_| [None, None]).collect();
        let mut view_routes: Vec<_> = self.funcs.iter().map(|_| [None, None]).collect();
        session.view_roots = self.funcs.iter().map(|_| None).collect();
        session.roots = self.funcs.iter().map(|_| None).collect();
        session.tasks = self.funcs.iter().map(|_| None).collect();
        let mut native = false;
        for (key, binding) in &plan.entries {
            if !matches!(key.kind, EntryKind::Call | EntryKind::Root | EntryKind::QueuedAction) { continue; }
            if !key.instance.is_empty() { return Err("模拟调用的区域名必须已实例化".into()); }
            let target = session.target(&key.region)?;
            let resolved = match binding {
                Binding::CheckedCode(name) => {
                    let region = session.target(name)?;
                    let (source, dest) = (&self.funcs[target], &self.funcs[region]);
                    if dest.ops.is_empty() { return Err(format!("解释入口缺少字节码：{name}")); }
                    if !source.suspendable && dest.suspendable {
                        return Err(format!("同步入口 {} 不能转到可挂起的解释入口 {name}", key.region));
                    }
                    if source.params != dest.params || source.types[..source.params] != dest.types[..dest.params]
                        || source.result != dest.result || source.owner != dest.owner || source.lower != dest.lower
                    { return Err(format!("解释入口与发布签名或层契约不符：{}", key.region)); }
                    Route::Code(region)
                }
                Binding::Signed(name) | Binding::Bridge(name) => {
                    native = true;
                    let (handler, words) = resolve(binding, session.runtime_ids()).ok_or_else(|| format!("未链接原生入口：{name}"))?;
                    Route::Native(handler, words)
                }
            };
            let route = match key.kind {
                EntryKind::Call if key.domain == Domain::View => &mut view_routes[target][usize::from(key.meter == Meter::Inherited)],
                EntryKind::Root if key.domain == Domain::View && key.meter == Meter::Base => &mut session.view_roots[target],
                EntryKind::QueuedAction if key.domain != Domain::Sim => return Err("只有模拟域能启动任务".into()),
                EntryKind::Call => &mut routes[target][usize::from(key.meter == Meter::Inherited)],
                EntryKind::Root if key.meter == Meter::Base => &mut session.roots[target],
                EntryKind::QueuedAction if key.meter == Meter::Base => &mut session.tasks[target],
                _ => return Err(format!("根或排队入口须使用基础计费键：{}", key.region)),
            };
            if route.replace(resolved).is_some() { return Err(format!("重复的混合入口：{}", key.region)); }
        }
        for (index, func) in self.funcs.iter().enumerate() {
            if func.ops.is_empty() && routes[index][0].is_none() && view_routes[index][0].is_none() {
                return Err(format!("原生入口缺少冻结绑定：{}", func.name));
            }
        }
        // 在给内部调用补上跨域入口之前，保留每个宿主入口实际发布的域。
        // 无世界的 GPU 函数在 CPU 上执行已发布的普通入口，不会成为表现系统。
        session.view_only = (0..self.funcs.len()).map(|i| {
            routes[i][0].is_none() && session.roots[i].is_none()
                && (view_routes[i][0].is_some() || session.view_roots[i].is_some())
        }).collect();
        // 检查过的调用可跨模块。只发布一个域时，两个调用方共用该域的冻结入口。
        // 双域分别选版时，保留各自的计量路径。根入口仍由调度器按域进入。
        for (view, sim) in view_routes.iter_mut().zip(&mut routes) {
            let (empty, published) = match (view[0].is_some(), sim[0].is_some()) {
                (false, true) => (view, sim),
                (true, false) => (sim, view),
                _ => continue,
            };
            empty[0] = published[0].clone();
            if empty[1].is_none() { empty[1] = published[1].clone(); }
        }
        let view_crosses = view_routes.iter().enumerate().any(|(target, entries)| entries.iter().any(|route| matches!(route, Some(Route::Native(..))) || matches!(route, Some(Route::Code(region)) if *region != target)));
        if view_crosses { session.view_calls = Some(Routes::link(self, view_routes)); }
        let crosses = native || view_crosses || routes.iter().enumerate().any(|(target, entries)|
            entries.iter().any(|route| matches!(route, Some(Route::Code(region)) if *region != target)));
        if crosses {
            session.driver.routes = Some(Routes::link(self, routes));
            for entry in session.driver.hot.entries.iter_mut().flatten() {
                if *entry == hot::Entry::Words { *entry = hot::Entry::Ordinary; }
            }
        }
        Ok(session)
    }
}

impl<'code> MixedSession<'code> {
    pub fn set_extern_handler(&mut self, handler: Option<ExternHandler>) {
        self.set_typed_handler(handler.map(by_name));
    }

    pub fn set_typed_handler(&mut self, handler: Option<TypedHandler<faux_runtime::Value>>) {
        self.driver.extern_handler = handler;
    }

    pub fn set_save_meta(&mut self, meta: crate::save::SaveMeta) {
        self.driver.save_meta = meta;
    }

    /// 同步本帧尚未到期的定时器与挂起任务数，供帧内 `Snapshot` 捕获完整状态。
    pub fn set_save_context(
        &mut self,
        timers: Vec<crate::save::SavedTimer>,
        dropped_tasks: usize,
    ) {
        self.driver.active_timers.clear();
        self.driver.active_timers.extend(timers.into_iter().map(Ok));
        self.driver.dropped_tasks = dropped_tasks;
    }

    /// 用调度器的未到期队列开始一帧。编码错误留到实际执行 Snapshot 时报告。
    pub fn set_save_launches<'a>(
        &mut self,
        timers: impl IntoIterator<Item = &'a (u64, MixedLaunch)>,
        dropped_tasks: usize,
    ) {
        self.driver.active_timers.clear();
        self.append_save_launches(timers, dropped_tasks);
    }

    fn append_save_launches<'a>(
        &mut self,
        timers: impl IntoIterator<Item = &'a (u64, MixedLaunch)>,
        dropped_tasks: usize,
    ) {
        for (due, launch) in timers {
            let encoded = self.encode_timer(*due, launch);
            self.driver.active_timers.push(encoded);
        }
        self.driver.dropped_tasks = dropped_tasks;
    }

    pub fn encode_timer(
        &self,
        due_frame: u64,
        launch: &MixedLaunch,
    ) -> Result<crate::save::SavedTimer, String> {
        if !Arc::ptr_eq(&launch.world, self.driver.world_id()) {
            return Err("定时器任务不属于当前世界".into());
        }
        launch.check(self.driver.mixed_commit.as_ref())?;
        self.driver.encode_launch_timer(due_frame, &launch.launch)
    }

    pub fn decode_timer(&self, timer: &crate::save::SavedTimer) -> Result<MixedLaunch, String> {
        let target = self.target(&timer.func)?;
        let func = &self.driver.code.funcs[target];
        crate::save::check_timer_handles(func, &self.local_layouts)?;
        if timer.args.len() != func.params {
            return Err(format!(
                "定时器函数 `{}` 参数数量不匹配：需要 {} 项，实际 {} 项",
                func.name,
                func.params,
                timer.args.len()
            ));
        }
        let mut warnings = Vec::new();
        let mut max_tag = 0;
        let mut args = Vec::with_capacity(func.params);
        for (idx, encoded) in timer.args.iter().enumerate() {
            let Ty::Value(layout_name) = &func.types[idx] else {
                return Err(format!(
                    "定时器函数 `{}` 的第 {idx} 个参数不是值类型",
                    func.name
                ));
            };
            let rt_val = crate::save::decode_rt_value(
                &self.driver.code.cfg,
                self.driver.world.runtime_ids(),
                layout_name,
                encoded,
                &self.driver.save_meta,
                &mut warnings,
                &mut max_tag,
            )?;
            let json_val =
                self.driver
                    .world
                    .unpack_value(&rt_val, &self.driver.code.cfg, layout_name);
            args.push(Slot::data(json_val, &func.types[idx]));
        }
        Ok(MixedLaunch {
            world: self.driver.world_id().clone(),
            committed: Rc::new(Cell::new(true)),
            used: Attempt::default(),
            due: Some(timer.due_frame),
            launch: Launch {
                target,
                owner: timer.metered.then_some(target),
                args,
            },
        })
    }

    pub fn export_save(
        &self,
        frame: u64,
        timers: &[crate::save::SavedTimer],
    ) -> Result<crate::save::SaveData, String> {
        self.export_save_with_dropped(frame, timers, 0)
    }

    pub fn export_save_with_dropped(
        &self,
        frame: u64,
        timers: &[crate::save::SavedTimer],
        dropped_tasks: usize,
    ) -> Result<crate::save::SaveData, String> {
        crate::save::capture_world_with_dropped(
            self.driver.code,
            &self.driver.world,
            frame,
            timers,
            dropped_tasks,
            &self.driver.save_meta,
        )
    }

    /// 原子读档（R-6）：全部解码与校验通过后才替换世界状态，返回读档报告与规范化后的有效定时器列表。
    pub fn import_save(
        &mut self,
        save: &crate::save::SaveData,
    ) -> Result<(crate::save::LoadReport, Vec<crate::save::SavedTimer>), String> {
        let decoded = crate::save::decode_world_for_restore(
            self.driver.code,
            self.driver.world.runtime_ids(),
            save,
            &self.driver.save_meta,
        )?;
        self.driver.world.restore_from_decoded(
            decoded.frame,
            decoded.born,
            decoded.installs,
            decoded.tags,
            decoded.resources,
            decoded.entities,
        )?;
        self.driver.mixed_world_id = Some(Arc::default());
        self.driver
            .hot
            .refresh_after_restore(self.driver.code, &self.driver.world);
        self.driver.frame = decoded.frame;
        self.driver.segment = 0;
        self.driver.serial = faux_exec::reference::activation_seed(decoded.born);
        self.driver.inputs.clear();
        self.driver.visible_events = None;
        self.driver.event_pending = false;
        self.driver.recycle_launches();
        self.driver.effects.clear();
        self.driver.snapshots.clear();
        self.driver.active_timers.clear();
        self.driver.dropped_tasks = 0;
        self.kickoff_events.clear();
        Ok((decoded.report, decoded.valid_timers))
    }

    /// 仅供发布到尚未接纳工作的候选会话。任务必须由旧调度器排空。
    pub fn inherit(
        &mut self, old: &MixedSession<'_>, state: &faux_exec::model::MigratedState,
        mut convert: impl FnMut(&str, &str, &Value, &str) -> Result<Value, String>,
    ) -> Result<(), String> {
        let driver = &mut self.driver;
        driver.world.inherit(&old.driver.world, &old.driver.code.cfg, &driver.code.cfg, state, &mut convert)?;
        driver.mixed_world_id = Some(Arc::default());
        self.kickoff_events = old.kickoff_events.iter().map(|event| {
            let ty = &event.layout;
            let value = convert(ty, ty, &event.value, &format!("根调用事件 {ty}"))?;
            if !crate::verify::fits(&value, ty, &driver.code.cfg.layouts) { return Err(format!("根事件 {ty} 布局不符")); }
            Ok(Event { layout: ty.clone(), value })
        }).collect::<Result<_, _>>()?;
        driver.hot.refresh_after_restore(driver.code, &driver.world);
        driver.frame = old.driver.frame;
        driver.serial = old.driver.serial;
        driver.save_meta = old.driver.save_meta.clone();
        Ok(())
    }

    /// 只在查询阻塞者时将函数号解析为所属版本的名称。
    pub fn continuation_path(&self, continuation: &MixedContinuation) -> Result<String, String> {
        if !Arc::ptr_eq(self.driver.world_id(), &continuation.world) {
            return Err("续体不属于当前世界".into());
        }
        let mut calls = Vec::new();
        for path in continuation.path.chain() {
            for &(func, activation) in &path.calls {
                calls.push(format!("{}#{activation}", self.driver.code.funcs[func].name));
            }
        }
        Ok(calls.join(" → "))
    }

    /// 调度器决定放弃已提交的续体。释放跨原生边界的全部局部根，不推进帧或过期事件。
    /// 同一 next 链共享一个激活。撤销一个续体同时使其全部副本失效。
    pub fn discard_continuation(&mut self, continuation: MixedContinuation, others_pending: bool) -> Result<(), String> {
        if !Arc::ptr_eq(self.driver.world_id(), &continuation.world) || !continuation.committed.get() {
            return Err("不能取消其他世界或尚未提交的续体".into());
        }
        for path in continuation.path.chain() {
            path.used.check(None)?;
        }
        let mut previous = None;
        let world = &mut self.driver.world;
        world.begin();
        for path in continuation.path.chain() {
            // 取消发生在帧外，用已提交的签发帧使所有层的副本立即失效。
            path.used.claim(&continuation.committed);
            for &(_, activation) in &path.calls {
                if previous != Some(activation) {
                    world.leave(activation);
                    previous = Some(activation);
                }
            }
        }
        world.commit_root(others_pending, &self.driver.code.cfg);
        Ok(())
    }

    pub fn launch_name(&self, launch: &MixedLaunch) -> Result<&str, String> {
        if !Arc::ptr_eq(self.driver.world_id(), &launch.world) { return Err("任务不属于当前世界".into()); }
        Ok(&self.driver.code.funcs[launch.launch.target].name)
    }

    /// 只枚举活实体和已安装的组件布局，不解包值或复制捕获环境。
    pub fn entity_layouts(&self) -> BTreeMap<u64, faux_exec::abi::Names<String>> {
        self.driver.world.entity_layouts(&self.driver.code.cfg)
    }

    /// 帧提交或回滚后的只读逻辑世界，不暴露物理槽、安装号或待发表事件。
    /// 任务队列和已提交外壳效果由宿主持有。
    pub fn snapshot(&self) -> MixedSnapshot {
        let driver = &self.driver;
        let cfg = &driver.code.cfg;
        MixedSnapshot {
            resources: driver.world.resource_snapshot(cfg),
            entities: driver.world.entity_snapshot(cfg),
            events: self.committed_events(),
        }
    }
    /// 检查事件可见窗口，无需解包事件或复制其载荷。
    pub fn has_committed_events(&self) -> bool {
        !self.kickoff_events.is_empty() || self.driver.world.has_frame_events()
    }
    pub fn committed_events(&self) -> Vec<Event> {
        let mut events = self.driver.world.frame_events(&self.driver.code.cfg);
        events.extend_from_slice(&self.kickoff_events);
        events
    }
    /// 原生入口链接时借用和 VM 相同的编号表；编号只在当前会话内有效。
    pub fn runtime_ids(&self) -> &faux_runtime::RuntimeIds { self.driver.world.runtime_ids() }
    /// 装载时链接字段跨度；结构修改后进入区域前还须解析实体槽和页号。
    pub fn link_field_span(&self, component: u32, fields: &[u32]) -> faux_runtime::Result<faux_runtime::FieldSpan> {
        self.driver.world.native_read().link_field_span(component, fields)
    }
    /// 在装载时解析入口和位置参数布局；热调用不按入口名查找。
    /// 装载时链接原生区域计划用的只读世界；不在帧内使用。
    pub fn native_world(&self) -> &faux_runtime::Fast { self.driver.world.native_read() }

    pub fn link(&self, region: &str) -> Result<MixedEntry, String> {
        let target = self.target(region)?;
        let function = &self.driver.code.funcs[target];
        let places = function.types[..function.params].iter().map(|ty| match ty {
            Ty::Inout(layout) | Ty::ReadOnly(layout) => Ok(Some(self.driver.world.native_shape(&self.driver.code.cfg, layout))),
            Ty::Value(_) => Ok(None),
            _ => Err("区域参数不能跨原生边界".to_owned()),
        }).collect::<Result<_, _>>()?;
        let signature = function.signature();
        let view_only = self.view_only.get(target).copied().unwrap_or(false);
        let local_handles = signature.has_local_handles(&self.local_layouts);
        Ok(MixedEntry { session: self.identity.clone(), target, view_only, local_handles, signature, places })
    }

    fn target(&self, region: &str) -> Result<usize, String> {
        self.driver.code.funcs.binary_search_by(|func| func.name.as_str().cmp(region))
            .map_err(|_| format!("区域入口不存在：{region}"))
    }

    /// `frame` 是故障记录使用的零起点帧号；账本在本帧由两端共同读写。
    pub fn begin<'session>(&'session mut self, frame: u64, inputs: Vec<Event>, meter: &'session mut FrameMeter)
        -> Result<MixedFrame<'session, 'code>, String>
    {
        self.begin_segment(frame, 0, inputs, meter, None)
    }

    pub fn begin_segment<'session>(&'session mut self, frame: u64, segment: u64, inputs: Vec<Event>,
        meter: &'session mut FrameMeter, visible: Option<Vec<Event>>)
        -> Result<MixedFrame<'session, 'code>, String>
    {
        if !self.driver.fits.events(&inputs) {
            return Err("外壳输入不合布局".into());
        }
        self.driver.frame = frame.checked_add(1).ok_or("帧号超出范围")?;
        self.driver.segment = segment;
        self.driver.inputs = group_inputs(inputs);
        self.driver.visible_events = visible;
        self.driver.world.begin();
        if self.driver.visible_events.is_none() { self.driver.world.expire_events(); }
        let initial_serial = self.driver.serial;
        let committed = Rc::new(Cell::new(false));
        self.driver.mixed_commit = Some(committed.clone());
        Ok(MixedFrame { session: self, meter, committed, initial_serial, faulted: false, view: false, finished: false })
    }

    pub fn begin_view<'session>(&'session mut self, frame: u64, segment: u64, inputs: Vec<Event>,
        meter: &'session mut FrameMeter, visible: Vec<Event>) -> Result<MixedFrame<'session, 'code>, String> {
        let mut frame = self.begin_segment(frame, segment, inputs, meter, Some(visible))?;
        let session = &mut *frame.session;
        std::mem::swap(&mut session.roots, &mut session.view_roots);
        std::mem::swap(&mut session.driver.routes, &mut session.view_calls);
        frame.view = true;
        Ok(frame)
    }
}

impl MixedFrame<'_, '_> {
    /// 根使用冻结根键；只有普通调用键时复用其基础版本，不扣调用费。
    pub fn enter_root(&mut self, entry: &MixedEntry) -> Result<Result<MixedOutcome, Failure>, String> {
        self.check_entry(entry)?;
        if !entry.signature.params.is_empty() { return Err("根入口不能带参数".into()); }
        let route = self.session.roots.get(entry.target).and_then(Option::as_ref);
        let (target, native) = route.map_or_else(
            || self.session.driver.resolve_call(entry.target, None),
            |route| resolve_route(Some(route), entry.target),
        );
        let stack = match native {
            Some(native) => self.session.driver.launch_native(target, native),
            None => self.session.driver.launch(Launch { target, owner: None, args: vec![] }),
        };
        Ok(self.execute(stack))
    }

    fn execute_boundary(&mut self, mut stack: Stack, native: Option<NativeState>) -> Result<MixedOutcome, Failure> {
        stack.frames.last_mut().unwrap().native = native;
        self.execute(stack)
    }
    /// 两本账由原生代码借用；VM 返回前同步剩余余额，包括故障出口。
    pub fn meter(&mut self) -> &mut FrameMeter { self.meter }

    /// 读取世界符号编号，以便链接期把原生声明和字段映射到同一套整数。
    /// 旧桥的资源编号入口；其他身份用 `runtime_ids` 对应的域。
    pub fn symbol(&self, name: &str) -> u32 { self.session.driver.world.resource_id(name) }
    pub fn runtime_ids(&self) -> &faux_runtime::RuntimeIds { self.session.runtime_ids() }

    /// 结构改动经世界适配层执行，避免绕过出生编号和查询失效处理。
    pub fn world(&mut self) -> MixedWorld<'_> {
        self.session.driver.mixed_world()
    }

    /// 原生栈帧与 VM 栈帧共用激活编号；活过挂起的激活应随续体保留。
    pub fn open_activation(&mut self) -> u64 {
        let driver = &mut self.session.driver;
        driver.serial += 1;
        driver.serial
    }

    /// 仅为实际取位置的原生局部值创建格。没有取位置的值留在原生栈帧。
    pub fn local(&mut self, activation: u64, layout: &str, value: &Value) -> Result<Place, String> {
        let driver = &mut self.session.driver;
        if self.session.local_layouts.contains(layout) || !driver.fits.value(value, layout) {
            return Err("外壳局部值不合布局".into());
        }
        Ok(driver.world.local(activation, layout, value, &driver.code.cfg))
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
        self.check_entry(entry)?;
        let frame = prepare_entry::<false>(&mut self.session.driver, entry, args.into_iter(), owner, None)?;
        let stack = self.session.driver.stack_with(frame);
        Ok(self.execute(stack))
    }

    /// 与 `enter` 的计量及返回约定相同。值实参可从固定窗口传递，不必分配 `Vec`；
    /// 复合值仍需要所有权，位置实参继续使用 `enter` 并携带见证。
    pub fn enter_values(&mut self, entry: &MixedEntry, args: &[Value], meter_owner: Option<&MixedEntry>)
        -> Result<Result<MixedOutcome, Failure>, String>
    {
        let owner = self.owner(meter_owner)?;
        self.check_entry(entry)?;
        let frame = prepare_entry::<false>(&mut self.session.driver, entry, args.iter().cloned().map(MixedArgument::Value), owner, None)?;
        let stack = self.session.driver.stack_with(frame);
        Ok(self.execute(stack))
    }

    /// 启动 VM 产生的任务，不另计调用费。调度器按 `due` 和帧顺序借用队列原件，
    /// 每帧尝试仅启动一次。整帧提交成功后才移除原件；回滚则丢弃本帧的新任务
    /// 和续体、保留原队列及顺序，重建帧账本后可用同一原件重试。
    pub fn start_task(&mut self, task: &MixedLaunch) -> Result<Result<MixedOutcome, Failure>, String> {
        self.check_world(&task.world)?;
        task.check(Some(&self.committed))?;
        task.used.claim(&self.committed);
        let launch = &task.launch;
        let route = self.session.tasks.get(launch.target).and_then(Option::as_ref);
        let (target, native) = route.map_or_else(
            || self.session.driver.resolve_call(launch.target, launch.owner),
            |route| resolve_route(Some(route), launch.target),
        );
        let driver = &mut self.session.driver;
        let stack = driver.launch_borrowed(target, launch);
        Ok(self.execute_boundary(stack, native))
    }

    /// 恢复已提交帧的逻辑续体；借用原件以便调度器在回滚后重试。
    pub fn resume(&mut self, continuation: &MixedContinuation) -> Result<Result<MixedOutcome, Failure>, String> {
        self.check_world(&continuation.world)?;
        let driver = &mut self.session.driver;
        if !continuation.committed.get() || continuation.frame >= driver.frame {
            return Err("续体尚未提交或不在后续帧".into());
        }
        for path in continuation.path.chain() {
            path.used.check(Some(&self.committed))?;
        }
        let stack = driver.resume_mixed(&continuation.saved)?;
        continuation.path.used.claim(&self.committed);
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
        let driver = &mut self.session.driver;
        let world = driver.mixed_world_id.as_ref().unwrap();
        driver.launches.drain(..).map(|(due, launch)| MixedLaunch {
            world: world.clone(), committed: self.committed.clone(), used: Attempt::default(), due, launch,
        }).collect()
    }

    /// 将调度器中的待触发定时器编码为持久化条目，供帧内 `Snapshot` 同步使用。
    pub fn encode_timer(
        &self,
        due_frame: u64,
        launch: &MixedLaunch,
    ) -> Result<crate::save::SavedTimer, String> {
        self.session.encode_timer(due_frame, launch)
    }

    /// 在帧内同步尚未到期的定时器与挂起任务数，供后续段内的 `Snapshot` 捕获。
    pub fn set_save_context(
        &mut self,
        timers: Vec<crate::save::SavedTimer>,
        dropped_tasks: usize,
    ) {
        self.session.set_save_context(timers, dropped_tasks);
    }

    /// 只追加本段排入的动作，先前各段的编码结果和错误继续保留。
    pub fn append_save_launches(&mut self, timers: &[(u64, MixedLaunch)], dropped_tasks: usize) {
        self.session.append_save_launches(timers, dropped_tasks);
    }

    pub fn commit(mut self) -> Result<Vec<MixedEffect>, String> {
        if self.view { return Err("表现根不能提交世界".into()); }
        if self.faulted || !self.session.driver.launches.is_empty() {
            return Err("故障帧不能提交，且提交前须移交新增任务".into());
        }
        let driver = &mut self.session.driver;
        if driver.visible_events.take().is_some() {
            self.session.kickoff_events.extend(driver.world.commit_root(driver.dropped_tasks != 0, &driver.code.cfg));
        } else {
            self.session.kickoff_events.clear();
            driver.world.commit(driver.dropped_tasks != 0);
        }
        driver.event_pending = false;
        driver.snapshots.clear();
        driver.active_timers.clear();
        driver.dropped_tasks = 0;
        self.committed.set(true);
        self.finished = true;
        Ok(Self::take_effects(driver))
    }

    /// 表现域只采集输出及本阶段后续根可见的事件，不提交世界写入。
    pub fn finish_view(self) -> Result<(Vec<MixedEffect>, Vec<Event>), String> {
        if !self.view { return Err("只有表现根可结束只读段".into()); }
        if self.faulted || !self.session.driver.launches.is_empty() {
            return Err("表现根故障或启动了任务".into());
        }
        let driver = &mut self.session.driver;
        let mut events = driver.visible_events.take().ok_or("表现根缺事件视图")?;
        events.extend(driver.world.pending_events(&driver.code.cfg));
        driver.snapshots.clear();
        driver.active_timers.clear();
        driver.dropped_tasks = 0;
        Ok((Self::take_effects(driver), events))
    }

    fn take_effects(driver: &mut Driver<'_>) -> Vec<MixedEffect> {
        driver.effects.drain(..).map(|effect| match effect {
            Effect::Print(text) => MixedEffect::Print(text),
            Effect::Save(key, value, snap) => MixedEffect::Save(key, value, snap),
            Effect::Overlay(value) => MixedEffect::Overlay(value),
            Effect::HostRequest(request) => MixedEffect::HostRequest(request),
        }).collect()
    }

    pub fn rollback(self) { drop(self); }

    fn check_entry(&self, entry: &MixedEntry) -> Result<(), String> {
        self.check(&entry.session)?;
        if entry.view_only && !self.view { return Err("表现入口需要只读表现段".into()); }
        // 普通函数可在段内传递快照。宿主不能以根调用、直接入口或位置参数跨出这段。
        if entry.local_handles { return Err("外壳入口不能传递快照或存档票据".into()); }
        Ok(())
    }

    fn check(&self, session: &Rc<()>) -> Result<(), String> {
        if self.faulted { return Err("混合帧已经故障".into()); }
        if !Rc::ptr_eq(session, &self.session.identity) { return Err("混合入口不属于此会话".into()); }
        Ok(())
    }

    fn check_world(&self, world: &Arc<()>) -> Result<(), String> {
        if self.faulted { return Err("混合帧已经故障".into()); }
        if !Arc::ptr_eq(world, self.session.driver.world_id()) { return Err("混合任务或续体不属于当前世界".into()); }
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
        self.check_entry(entry)?;
        match arguments(&mut self.session.driver, entry, args, disjoint.is_some())? {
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
            Ok(status @ (SegmentExit::Returned(..) | SegmentExit::Native(_))) => {
                if stack.frames.capacity() != 0 { driver.task_stacks.push(stack.frames); }
                Ok(MixedOutcome::Returned(status.value(driver.code)))
            }
            Ok(SegmentExit::Suspended) => Ok(MixedOutcome::Suspended(MixedContinuation {
                frame: if driver.visible_events.is_some() { driver.frame - 1 } else { driver.frame },
                world: driver.world_id().clone(), committed: self.committed.clone(),
                path: SuspendedPath::capture(&stack),
                saved: driver.sleep(stack),
            })),
            Err(fault) => { self.faulted = true; Err(fault) }
        }
    }
}

impl Drop for MixedFrame<'_, '_> {
    fn drop(&mut self) {
        self.session.driver.mixed_commit = None;
        if self.view {
            std::mem::swap(&mut self.session.roots, &mut self.session.view_roots);
            std::mem::swap(&mut self.session.driver.routes, &mut self.session.view_calls);
        }
        if self.finished { return; }
        let driver = &mut self.session.driver;
        driver.world.rollback();
        driver.serial = self.initial_serial;
        driver.event_pending = false;
        driver.visible_events = None;
        driver.recycle_launches();
        driver.effects.clear();
        driver.snapshots.clear();
        driver.active_timers.clear();
        driver.dropped_tasks = 0;
    }
}

#[test]
fn cancelling_a_committed_stack_frees_only_its_locals_and_rejects_saved_copies() {
    let code = crate::compile_text(r#"
{"session":"cancel","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"},"p":{"Inout":"i32"}},"owner":null,"lower":null}
main:0 - Int ["n",7]
main:1 - Local ["p","n"]
main:2 - Yield
main:3 ! Read ["n","p"]
main:4 - Return "n"
"#).unwrap();
    let mut session = code.mixed_session();
    let entry = session.link("main").unwrap();
    let mut meter = FrameMeter { budget: 8, fuel: 4 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    let mut run = || {
        let MixedOutcome::Suspended(task) = frame.enter_root(&entry).unwrap().unwrap() else { panic!() };
        task
    };
    let first = run();
    let second = run();
    frame.set_save_context(vec![], 2);
    frame.commit().unwrap();
    assert_eq!(session.driver.world.local_count(), 2);
    let copy = first.clone();
    assert!(code.mixed_session().discard_continuation(first.clone(), false).is_err());
    session.discard_continuation(first, true).unwrap();
    assert_eq!(session.driver.world.local_count(), 1);
    let mut frame = session.begin(1, vec![], &mut meter).unwrap();
    assert!(frame.resume(&copy).is_err());
    assert!(matches!(frame.resume(&second).unwrap().unwrap(), MixedOutcome::Returned(n) if n == 7));
    frame.commit().unwrap();
    assert_eq!(session.driver.world.local_count(), 0);
}
