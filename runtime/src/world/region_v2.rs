//! 定长区域 ABI v2；布局与借用协议见 `runtime/include/n3.h`。
use super::*;
use std::{ffi::c_void, ptr};

const ROWS: usize = crate::record_page::ROWS;
const NO_COLUMN: usize = usize::MAX;
/// 带原位点的故障出口，交由宿主按帧规则处理。
pub const REGION_V2_FAULT: u32 = 7;

/// 装载时产生的固定格区间；仅用于签发它的计划。偏移与宽度以字计。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RegionFieldV2 {
    pub column: usize,
    pub root_column: usize,
    pub offset: usize,
    pub width: usize,
    pub kind: u32,
}

/// 区域返回的逻辑故障引用，由调用方翻译为原语义位点；不计呈现字段。
#[repr(C)]
#[derive(Default, Debug, PartialEq, Eq)]
pub struct RegionFaultV2 {
    pub site: u64,
    pub operation: u32,
    pub kind: u32,
}

#[repr(C)]
struct RegionPageV2 {
    stamps: *const Serial,
    words: *mut u64,
    rows: *mut *mut u64,
    dirty: u32,
}

#[repr(C)]
struct RegionColumnV2 {
    pages: *mut RegionPageV2,
    count: usize,
    stride: usize,
}

type HostHandler<'a> = dyn FnMut(&mut Fast, &mut Option<Cursor>, &mut u64, &mut u64, &mut RegionFaultV2, u32, *mut c_void) -> u32 + 'a;

struct HostBinding<'a> {
    cursor: *mut Option<Cursor>,
    handle: &'a mut HostHandler<'a>,
}

struct RegionState<'a> {
    world: *mut Fast,
    plan: *mut RegionPlanV2,
    host: Option<HostBinding<'a>>,
    slot_epoch: Option<u64>,
    candidates: Option<Rc<Candidates>>,
}

#[repr(C)]
struct RegionCallbacksV2 {
    backup: unsafe extern "C" fn(*const RegionContextV2, usize, usize) -> u32,
    host: Option<unsafe extern "C" fn(*const RegionContextV2, u32, *mut c_void) -> u32>,
}

/// 仅在同步入口内有效；直接借用两本账，不在运行时补扣或重扣。
/// 任一回调返回后，入口必须重新从上下文加载目录、页、行及查询描述符。
#[repr(C)]
pub struct RegionContextV2 {
    columns: *const RegionColumnV2,
    owners: *const u64,
    slots: usize,
    rows: *const u32,
    births: usize,
    budget: *mut u64,
    fuel: *mut u64,
    callback_data: *mut c_void,
    fault: *mut RegionFaultV2,
    candidates: *const Serial,
    candidate_words: usize,
    next: *mut usize,
    required: *const usize,
    without: *const usize,
    optional: *const usize,
    required_count: usize,
    without_count: usize,
    optional_count: usize,
    recheck: u32,
    callbacks: &'static RegionCallbacksV2,
}

static PAGE_CALLBACKS: RegionCallbacksV2 = RegionCallbacksV2 { backup: backup_page, host: None };
static HOST_CALLBACKS: RegionCallbacksV2 = RegionCallbacksV2 { backup: backup_page, host: Some(call_host) };

#[cold]
unsafe extern "C" fn backup_page(context: *const RegionContextV2, column: usize, number: usize) -> u32 {
    // 入口已丢弃派生地址。只重借目标页、撤销账及目标描述符，不重借其他载荷。
    unsafe {
        let state = &*(*context).callback_data.cast::<RegionState<'_>>();
        let pages = &mut (*state.world).pages;
        let cache = pages.now.region.as_mut().unwrap();
        let Some(directory) = cache.directories.get_mut(column) else { return 1; };
        if directory.access != ColumnAccess::Words { return 1; }
        let Some(view) = directory.pages.get(number) else { return 1; };
        if view.stamps.is_null() { return 1; }
        if pages.active && view.dirty == 0 {
            let resident = pages.now.components[column][number].as_deref_mut().unwrap();
            Pages::save(&mut pages.undo, &mut pages.copies, PageKey::Column(column, number as u64), resident);
            directory.publish(number, Some(resident));
        }
        0
    }
}

#[cold]
unsafe extern "C" fn call_host(context: *const RegionContextV2, operation: u32, operands: *mut c_void) -> u32 {
    // context 来自同步入口的可写栈对象。入口已丢弃所有借出的地址；仅在这里重借世界、
    // 游标和两本账。桥不得重入、保存借用、换世界或跳出；重新发布前桥的借用已结束。
    unsafe {
        let context = context.cast_mut();
        let state = &mut *(*context).callback_data.cast::<RegionState<'_>>();
        let host = state.host.as_mut().unwrap();
        let status = (host.handle)(&mut *state.world, &mut *host.cursor, &mut *(*context).budget,
            &mut *(*context).fuel, &mut *(*context).fault, operation, operands);
        let cursor = (&mut *host.cursor).as_mut();
        state.refresh(context, cursor, false);
        status
    }
}

/// 同步入口只调用一次；冷操作在入口内返回，不建立宿主调用续点。
pub type RegionEntryV2 = extern "C" fn(*const RegionContextV2, *mut c_void) -> u32;

/// 会话内复用的链接计划。页描述符由世界共享，跨同步入口和帧保留；不进入续体。
pub struct RegionPlanV2 {
    world: Rc<()>,
    linked: BTreeMap<usize, ColumnAccess>,
    linked_pending: bool,
    query: Option<Rc<Query>>,
    query_recheck: bool,
    query_columns: usize,
    required: Vec<usize>,
    without: Vec<usize>,
    optional: Vec<usize>,
}

/// 世界独占；目录中的地址不跨回调交给生成代码保存。
#[derive(Default)]
pub(super) struct RegionCache {
    columns: Vec<RegionColumnV2>,
    directories: Vec<RegionDirectory>,
    pending: Vec<(usize, usize)>,
    slot_epoch: u64,
}

#[derive(Default)]
struct RegionDirectory {
    access: ColumnAccess,
    pages: Vec<RegionPageV2>,
    indirect: Vec<Option<Box<RegionRows>>>,
    pending: Vec<bool>,
    #[cfg(test)]
    published: usize,
}

struct RegionRows {
    stamps: [Serial; ROWS],
    words: [*mut u64; ROWS],
}

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum ColumnAccess { #[default] None, Stamps, Words }

impl RegionPlanV2 {
    fn query_columns(output: &mut Vec<usize>, ids: &[Id], columns: &BTreeMap<(Kind, Option<Id>), usize>) {
        output.clear();
        for &id in ids {
            output.push(columns.get(&(Kind::Component(id), None)).copied().unwrap_or(NO_COLUMN));
        }
    }
}

impl Fast {
    /// 新建区域列计划。只在本会话的装载和同步区域入口使用。
    pub fn region_plan_v2(&self) -> RegionPlanV2 {
        RegionPlanV2 { world: self.query_world.clone(), linked: BTreeMap::new(), linked_pending: false,
            query: None, query_recheck: false, query_columns: 0, required: Vec::new(), without: Vec::new(), optional: Vec::new() }
    }

    /// 链接组件根的安装号列；即使组件没有可内联的定长字段，也可在区域内探测。
    pub fn link_region_component_v2(&self, plan: &mut RegionPlanV2, component: Id) -> Result<usize> {
        if !Rc::ptr_eq(&plan.world, &self.query_world) { return Err(InvalidLocation); }
        let column = *self.pages.column_ids.get(&(Kind::Component(component), None)).ok_or(InvalidLocation)?;
        plan.linked.entry(column).or_insert(ColumnAccess::Stamps);
        plan.linked_pending = true;
        Ok(column)
    }

    /// 装载期解析静态字段，包括有动态兄弟字段的记录以及扩展列。
    /// 末端必须是不含堆和动态见证的定长积或标量；整根若有扩展列不能链接为一个区间。
    pub fn link_region_field_v2(&self, plan: &mut RegionPlanV2, kind: Kind, fields: &[Id]) -> Result<RegionFieldV2> {
        if !Rc::ptr_eq(&plan.world, &self.query_world) { return Err(InvalidLocation); }
        let kind_tag = match kind { Kind::Resource(_) => 1, Kind::Component(_) => 2, Kind::Local(_) => return Err(InvalidLocation) };
        let (path, shape) = self.link_fixed_path(kind, fields)?;
        if !shape.is_flat() || (fields.is_empty() && !self.columns[&kind].sides.is_empty()) {
            return Err(InvalidLocation);
        }
        let column = path.column.unwrap();
        let root_column = self.pages.column_ids[&(kind, None)];
        plan.linked.entry(root_column).or_insert(ColumnAccess::Stamps);
        plan.linked.insert(column, ColumnAccess::Words);
        plan.linked_pending = true;
        Ok(RegionFieldV2 { column, root_column, offset: path.offset, width: shape.cells, kind: kind_tag })
    }

    /// 同步借用所有已链接列及可选查询游标。不提前校验字段安装见证。
    /// 根探测和查询筛选只借安装号；已链接字段才借目标列的载荷。
    /// 此入口只启用页备份回调。需要普通宿主回调的代码使用 `with_region_v2_host`。
    pub fn with_region_v2(&mut self, plan: &mut RegionPlanV2, cursor: Option<&mut Cursor>,
        budget: &mut u64, fuel: &mut u64, fault: &mut RegionFaultV2, entry: RegionEntryV2,
        data: *mut c_void) -> Result<u32> {
        self.run_region_v2(plan, cursor, None, budget, fuel, fault, |context| entry(context, data))
    }

    /// 在同一同步区域内用 `host` 分发冷操作；返回前刷新受影响的页、实体表和查询描述符。
    /// `cursor` 是调用方帧的活动游标槽；桥可打开或切换查询，结构编辑不会重新冻结旧候选。
    /// `host` 得到现有的两本账，不另计费；返回故障种类时，入口在原操作位点记录故障。
    /// 若故障来自同步子调用，桥写入内层位点并返回 `REGION_V2_FAULT`，入口原样传回。
    ///
    /// # Safety
    /// 入口及桥须遵守头文件的同步协议：入口不跨回调保存借出地址，操作包只含调用方数据；
    /// 桥不得借助别名访问世界或账本，不得重入当前区域、替换世界、变更会话布局、
    /// 开始或结束事务、挂起或跨边界展开。
    /// 只可在桥的调用期间使用桥收到的借用；运行时不借用任何其他引擎状态。
    pub unsafe fn with_region_v2_host(&mut self, plan: &mut RegionPlanV2, cursor: &mut Option<Cursor>,
        budget: &mut u64, fuel: &mut u64, fault: &mut RegionFaultV2, entry: RegionEntryV2,
        data: *mut c_void, mut host: impl FnMut(&mut Fast, &mut Option<Cursor>, &mut u64, &mut u64, &mut RegionFaultV2, u32, *mut c_void) -> u32,
    ) -> Result<u32> {
        let slot = ptr::from_mut(cursor);
        // 绑定保存同一帧槽的裸指针；发布只短借槽内当前游标。
        let cursor = unsafe { (&mut *slot).as_mut() };
        self.run_region_v2(plan, cursor, Some(HostBinding { cursor: slot, handle: &mut host }),
            budget, fuel, fault, |context| entry(context, data))
    }

    fn run_region_v2(&mut self, plan: &mut RegionPlanV2, cursor: Option<&mut Cursor>, host: Option<HostBinding<'_>>,
        budget: &mut u64, fuel: &mut u64, fault: &mut RegionFaultV2,
        entry: impl FnOnce(*mut RegionContextV2) -> u32) -> Result<u32> {
        if !Rc::ptr_eq(&plan.world, &self.query_world) { return Err(InvalidLocation); }
        *fault = RegionFaultV2::default();
        let callbacks = if host.is_some() { &HOST_CALLBACKS } else { &PAGE_CALLBACKS };
        let mut state = RegionState { world: self, plan, host, slot_epoch: None, candidates: None };
        let mut context = RegionContextV2 { columns: ptr::null(), owners: ptr::null(), slots: 0, rows: ptr::null(), births: 0,
            budget, fuel, callback_data: ptr::from_mut(&mut state).cast(), fault, candidates: ptr::null(),
            candidate_words: 0, next: ptr::null_mut(), required: ptr::null(), without: ptr::null(), optional: ptr::null(),
            required_count: 0, without_count: 0, optional_count: 0, recheck: 0, callbacks };
        let context = &raw mut context;
        // 同步调用期间只发布裸指针；入口返回前，原始世界、计划和帧槽不会被外部再借用。
        unsafe { (&mut *(*context).callback_data.cast::<RegionState<'_>>()).refresh(context, cursor, true); }
        Ok(entry(context))
    }
}

impl RegionDirectory {
    fn resize(&mut self, len: usize) {
        self.pages.resize_with(len, RegionPageV2::empty);
        self.indirect.resize_with(len, || None);
    }

    fn publish(&mut self, number: usize, resident: Option<&mut ResidentPage<Packed>>) {
        #[cfg(test)]
        { self.published += 1; }
        let mut view = RegionPageV2::empty();
        if let Some(resident) = resident {
            view.dirty = u32::from(resident.dirty);
            match &mut resident.rows {
                Page::Flat(flat) if self.access == ColumnAccess::Words => {
                    let (stamps, words) = flat.records.region_parts();
                    view.stamps = stamps.as_ptr();
                    view.words = words.as_mut_ptr();
                }
                Page::Flat(flat) => view.stamps = flat.records.region_stamps().as_ptr(),
                Page::Rows(rows) => {
                    let indirect = self.indirect[number].get_or_insert_with(|| Box::new(RegionRows {
                        stamps: [0; ROWS], words: [ptr::null_mut(); ROWS],
                    }));
                    indirect.stamps.fill(0);
                    if self.access == ColumnAccess::Words {
                        indirect.words.fill(ptr::null_mut());
                        for (index, cell) in rows.iter_mut().enumerate() {
                            if let Some(cell) = cell {
                                indirect.stamps[index] = cell.install.max(1);
                                indirect.words[index] = cell.data.words_mut();
                            }
                        }
                        view.rows = indirect.words.as_mut_ptr();
                    } else {
                        for (stamp, cell) in indirect.stamps.iter_mut().zip(rows) {
                            if let Some(cell) = cell { *stamp = cell.install.max(1); }
                        }
                    }
                    view.stamps = indirect.stamps.as_ptr();
                }
            }
        }
        // 页目录已经按物理页数分配。用 Vec 的裸指针写一个元素，不以整个切片
        // 重借仍在 ctx 中的目录基址；扩缩时则由调用方重新发布基址。
        unsafe { self.pages.as_mut_ptr().add(number).write(view); }
    }
}

impl RegionPageV2 {
    fn empty() -> Self {
        Self { stamps: ptr::null(), words: ptr::null_mut(), rows: ptr::null_mut(), dirty: 0 }
    }
}

impl RegionCache {
    #[inline]
    pub(super) fn mark(&mut self, column: usize, number: usize) {
        let Some(directory) = self.directories.get_mut(column) else { return; };
        if directory.access == ColumnAccess::None { return; }
        if number >= directory.pending.len() { directory.pending.resize(number + 1, false); }
        if !directory.pending[number] {
            directory.pending[number] = true;
            self.pending.push((column, number));
        }
    }

    pub(super) fn slots_changed(&mut self) { fresh(&mut self.slot_epoch); }

    fn shape(&mut self, len: usize) {
        if len == self.columns.len() { return; }
        self.columns.resize_with(len, || RegionColumnV2 { pages: ptr::null_mut(), count: 0, stride: 0 });
        self.directories.resize_with(len, RegionDirectory::default);
    }

    fn register(&mut self, column: usize, access: ColumnAccess, residents: &mut PageColumn<Packed>, stride: usize) {
        let directory = &mut self.directories[column];
        if access <= directory.access { return; }
        directory.access = access;
        directory.resize(residents.len());
        directory.pending.resize(residents.len(), false);
        for (number, resident) in residents.iter_mut().enumerate() {
            directory.publish(number, resident.as_deref_mut());
        }
        self.columns[column] = RegionColumnV2 { pages: directory.pages.as_mut_ptr(), count: residents.len(), stride };
    }

    fn publish_pending(&mut self, components: &mut [PageColumn<Packed>]) {
        for (column, number) in self.pending.drain(..) {
            let residents = &mut components[column];
            let directory = &mut self.directories[column];
            directory.pending[number] = false;
            if directory.pages.len() != residents.len() {
                directory.resize(residents.len());
                self.columns[column].pages = directory.pages.as_mut_ptr();
                self.columns[column].count = residents.len();
            }
            if let Some(resident) = residents.get_mut(number) {
                directory.publish(number, resident.as_deref_mut());
            }
        }
    }
}

impl RegionState<'_> {
    // 页和实体表的载荷在独立分配里；重借/移动载荷之前登记页号或槽表代数。
    // 只在入口和桥的可变借用结束后发布裸指针。子区使用同一目录，父区桥返回后
    // 必须重新取目录基址；旧地址不跨回调。游标和两本账仍只借到本次入口返回。
    unsafe fn refresh(&mut self, context: *mut RegionContextV2, cursor: Option<&mut Cursor>, initial: bool) {
        let (world, plan, context) = unsafe { (&mut *self.world, &mut *self.plan, &mut *context) };
        let now = &mut world.pages.now;
        let cache = now.region.get_or_insert_with(RegionCache::default);
        let count = now.components.len();
        cache.shape(count);
        cache.publish_pending(&mut now.components);
        let stride = |column: usize| now.flat[column].as_ref().map_or(0, |shape| shape.cells);
        if plan.linked_pending {
            for (&column, &access) in &plan.linked {
                cache.register(column, access, &mut now.components[column], stride(column));
            }
            plan.linked_pending = false;
        }
        context.columns = cache.columns.as_ptr();
        let recheck = cursor.as_ref().is_some_and(|cursor| !cursor.epoch.as_ref().is_some_and(|(owner, revision)|
            *revision == world.revision && Rc::ptr_eq(owner, &world.query_world)));
        let query = cursor.as_ref().map(|cursor| &cursor.query);
        let same_query = match (plan.query.as_ref(), query) {
            (Some(old), Some(new)) => Rc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        let resolve = !same_query || plan.query_columns != count;
        if resolve {
            plan.query = query.cloned();
            plan.query_columns = count;
            plan.required.clear();
            plan.without.clear();
            plan.optional.clear();
            if let Some(query) = query {
                RegionPlanV2::query_columns(&mut plan.required, &query.required, &world.pages.column_ids);
                RegionPlanV2::query_columns(&mut plan.without, &query.without, &world.pages.column_ids);
                RegionPlanV2::query_columns(&mut plan.optional, &query.optional, &world.pages.column_ids);
            }
        }
        if resolve || recheck && !plan.query_recheck {
            let membership = [&plan.required[..], &plan.without[..]];
            for &column in membership.into_iter().filter(|_| recheck).flatten().chain(&plan.optional) {
                if column == NO_COLUMN { continue; }
                cache.register(column, ColumnAccess::Stamps, &mut now.components[column], stride(column));
            }
        }
        plan.query_recheck = recheck;
        if initial || resolve {
            context.required = plan.required.as_ptr();
            context.without = plan.without.as_ptr();
            context.optional = plan.optional.as_ptr();
            context.required_count = plan.required.len();
            context.without_count = plan.without.len();
            context.optional_count = plan.optional.len();
        }
        context.recheck = u32::from(recheck);
        if self.slot_epoch != Some(cache.slot_epoch) {
            context.owners = world.slots.owners.as_ptr();
            context.slots = world.slots.owners.len();
            context.rows = world.slots.rows.as_ptr();
            context.births = world.slots.rows.len();
            self.slot_epoch = Some(cache.slot_epoch);
        }
        if let Some(cursor) = cursor {
            if !self.candidates.as_ref().is_some_and(|old| Rc::ptr_eq(old, &cursor.candidates)) {
                self.candidates = Some(cursor.candidates.clone());
                context.candidates = cursor.candidates.0.as_ptr();
                context.candidate_words = cursor.candidates.0.len();
            }
            context.next = &raw mut cursor.next;
        } else if !context.next.is_null() {
            self.candidates = None;
            context.candidates = ptr::null();
            context.candidate_words = 0;
            context.next = ptr::null_mut();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_and_generic_edits_share_the_checkpoint() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Word), (1, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        let value = Value::Record([(0, Value::Word(17)), (1, Value::Array(vec![Value::Word(9)]))].into());
        let root = world.resource(0, &value);
        let array = world.project(&root, Step::Field(1)).unwrap();
        let mut plan = world.region_plan_v2();
        let field = world.link_region_field_v2(&mut plan, Kind::Resource(0), &[0]).unwrap();
        let (mut budget, mut fuel, mut fault) = (8, 5, RegionFaultV2::default());
        let mut runs = 0;
        let baseline = world.counts().0;
        world.begin();
        let result = world.run_region_v2(&mut plan, None, None, &mut budget, &mut fuel, &mut fault, |context| {
            runs += 1;
            unsafe {
                let page = (*(*context).columns.add(field.column)).pages;
                assert_eq!(*(*page).stamps, 1);
                assert_eq!((*page).dirty, 0);
                assert_eq!(((*context).callbacks.backup)(context, field.column, 0), 0);
                let page = &*(*(*context).columns.add(field.column)).pages;
                assert_eq!(page.dirty, 1);
                let word = (*page.rows).add(field.offset);
                assert_eq!(*word, 17);
                *word = 21;
                0
            }
        });
        assert_eq!(result, Ok(0));
        assert_eq!(runs, 1);
        assert_eq!((budget, fuel), (8, 5));
        world.array_push(&array, Value::Word(10)).unwrap();
        assert_eq!(world.counts().0, baseline + 1);
        world.finish(true);
        assert_eq!(world.read(&root), Ok(value));
    }

    #[test]
    fn hosted_region_reuses_world_undo_and_meter() {
        extern "C" fn entry(context: *const RegionContextV2, data: *mut c_void) -> u32 {
            // 模拟生成代码：只在回调间保存逻辑操作包，不持有任何世界地址。
            unsafe {
                let host = (*context).callbacks.host.unwrap();
                let mut output = 0u64;
                let output_ptr = (&raw mut output).cast();
                assert_eq!(host(context, 0, output_ptr), 0);
                assert_eq!(host(context, 1, output_ptr), 0);
                assert_eq!(output, 23);
                host(context, 2, data)
            }
        }

        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::OrderedMap(Box::new(Layout::Word)), extensions: vec![],
        });
        let key = Key::Int(7);
        let initial = Value::Map([(key.clone(), Value::Word(11))].into());
        let map = world.resource(0, &initial);
        let old = world.project(&map, Step::Key(key.clone())).unwrap();
        let mut plan = world.region_plan_v2();
        let (mut budget, mut fuel, mut fault) = (8, 5, RegionFaultV2::default());
        let mut calls = 0;
        world.begin();
        // 桥只使用收到的世界及余额，且只向本次调用方帧中的标量输出写入。
        let result = unsafe { world.with_region_v2_host(&mut plan, &mut None, &mut budget, &mut fuel, &mut fault,
            entry, ptr::null_mut(), |world, _, budget, fuel, fault, op, operands| {
                calls += 1;
                match op {
                    0 => {
                        world.edit(&map, &Edit::Remove(key.clone())).unwrap();
                        world.edit(&map, &Edit::Put(key.clone(), Value::Word(23))).unwrap();
                        world.enqueue(2, Packet::Event(8, Value::Word(3)));
                        world.publish(2);
                        0
                    }
                    1 => {
                        assert_eq!(world.events(3, 8).next(), Some(&Value::Word(3)));
                        let new = world.project(&map, Step::Key(key.clone())).unwrap();
                        operands.cast::<u64>().write(world.load_place_word(&new).unwrap());
                        *budget -= 2;
                        *fuel -= 1;
                        0
                    }
                    2 => {
                        assert_eq!(world.load_place_word(&old), Err(InvalidLocation));
                        *fault = RegionFaultV2 { kind: 1, site: 406, operation: 3 };
                        REGION_V2_FAULT
                    }
                    _ => unreachable!(),
                }
            }) };
        assert_eq!(result, Ok(REGION_V2_FAULT));
        assert_eq!((calls, budget, fuel), (3, 6, 4));
        assert_eq!(fault, RegionFaultV2 { kind: 1, site: 406, operation: 3 });
        world.finish(true);
        assert_eq!(world.read(&map), Ok(initial));
        assert_eq!(world.load_place_word(&old), Ok(11));
        assert_eq!(world.packets().count(), 0);
    }

    #[test]
    fn region_plan_is_session_local() {
        let world = Fast::default();
        let mut other = Fast::default();
        let mut plan = world.region_plan_v2();
        assert_eq!(other.run_region_v2(&mut plan, None, None, &mut 8, &mut 5, &mut RegionFaultV2::default(),
            |_| panic!("跨会话计划不能进入区域")), Err(InvalidLocation));
    }

    #[test]
    fn plans_share_pages_across_entry_commit_and_rollback() {
        let mut world = Fast::default();
        let kind = Kind::Resource(0);
        world.declare(kind, &Declaration { base: Layout::Word, extensions: vec![] });
        let root = world.resource(0, &Value::Word(4));
        let mut first = world.region_plan_v2();
        let mut second = world.region_plan_v2();
        let field = world.link_region_field_v2(&mut first, kind, &[]).unwrap();
        world.link_region_field_v2(&mut second, kind, &[]).unwrap();
        let with_page = |world: &mut Fast, plan: &mut RegionPlanV2, initial, dirty, write| {
            world.run_region_v2(plan, None, None, &mut 8, &mut 5, &mut RegionFaultV2::default(), |context| {
                // 只在同步入口中访问已链接资源；屏障后重新读取目录。
                unsafe {
                    let current = || (*(*context).columns.add(field.column)).pages;
                    assert_eq!((*current()).dirty, dirty);
                    assert_eq!(*(*current()).rows.read(), initial);
                    if let Some(value) = write {
                        assert_eq!(backup_page(context, field.column, 0), 0);
                        *(*current()).rows.read() = value;
                    }
                }
                0
            }).unwrap();
            world.pages.now.region.as_ref().unwrap().directories[field.column].published
        };
        assert_eq!(with_page(&mut world, &mut first, 4, 0, Some(5)), 1);
        assert_eq!(with_page(&mut world, &mut second, 5, 0, None), 1);
        world.begin();
        assert_eq!(with_page(&mut world, &mut first, 5, 0, Some(6)), 2);
        assert_eq!(with_page(&mut world, &mut second, 6, 1, None), 2);
        world.finish(false);
        world.begin();
        assert_eq!(with_page(&mut world, &mut second, 6, 0, Some(7)), 4);
        world.finish(true);
        assert_eq!(world.read(&root), Ok(Value::Word(6)));
        assert_eq!(with_page(&mut world, &mut first, 6, 0, None), 5);
        world.begin();
        for value in 8..20 { world.store_place_word(&root, value).unwrap(); }
        assert_eq!(with_page(&mut world, &mut second, 19, 1, None), 6);
        world.finish(true);
        assert_eq!(with_page(&mut world, &mut first, 6, 0, None), 7);
    }

    #[test]
    fn region_query_only_materializes_live_checks() {
        let mut world = Fast::default();
        for id in 0..3 {
            world.declare(Kind::Component(id), &Declaration {
                base: Layout::Record(vec![(0, Layout::Word), (1, Layout::Array(Box::new(Layout::Word)))]),
                extensions: vec![],
            });
        }
        let born = world.spawn();
        let value = Value::Record([(0, Value::Word(17)), (1, Value::Array(vec![]))].into());
        world.install(born, 0, &value).unwrap();
        world.install(born, 2, &value).unwrap();
        let excluded = world.spawn();
        world.install(excluded, 1, &value).unwrap();
        let mut cursor = world.open(&Query { required: vec![0], without: vec![1], optional: vec![2] });
        let mut plan = world.region_plan_v2();
        let (mut budget, mut fuel, mut fault) = (8, 5, RegionFaultV2::default());
        assert_eq!(world.run_region_v2(&mut plan, Some(&mut cursor), None, &mut budget, &mut fuel, &mut fault, |context| {
            let context = unsafe { &*context };
            assert_eq!((context.recheck, context.required_count, context.without_count, context.optional_count), (0, 1, 1, 1));
            0
        }), Ok(0));
        assert_eq!(world.pages.now.region.as_ref().unwrap().directories.iter().map(|dir| dir.pages.len()).sum::<usize>(), 1);
        world.install(born, 1, &value).unwrap();
        assert_eq!(world.run_region_v2(&mut plan, Some(&mut cursor), None, &mut budget, &mut fuel, &mut fault, |context| {
            assert_eq!(unsafe { (*context).recheck }, 1);
            0
        }), Ok(0));
        assert_eq!(world.pages.now.region.as_ref().unwrap().directories.iter().map(|dir| dir.pages.len()).sum::<usize>(), 3);
        world.link_region_field_v2(&mut plan, Kind::Component(2), &[0]).unwrap();
        world.link_region_component_v2(&mut plan, 2).unwrap();
        world.run_region_v2(&mut plan, Some(&mut cursor), None, &mut budget, &mut fuel, &mut fault, |_| 0).unwrap();
        let directories = &world.pages.now.region.as_ref().unwrap().directories;
        assert_eq!(directories.iter().map(|dir| dir.pages.len()).sum::<usize>(), 3);
        assert!(directories[0].pages[0].rows.is_null());
        assert!(directories[1].pages[0].rows.is_null());
        assert!(!directories[2].pages[0].rows.is_null());
    }

    #[test]
    fn host_refresh_keeps_other_columns_and_pages() {
        let mut world = Fast::default();
        let declaration = Declaration { base: Layout::Word, extensions: vec![] };
        world.declare(Kind::Component(0), &declaration);
        world.declare(Kind::Component(1), &declaration);
        let roots: Vec<_> = (0..ROWS * 2).map(|_| world.spawn()).collect();
        world.install(roots[0], 0, &Value::Word(10)).unwrap();
        world.install(roots[ROWS], 0, &Value::Word(11)).unwrap();
        world.install(roots[0], 1, &Value::Word(12)).unwrap();
        let mut plan = world.region_plan_v2();
        world.link_region_field_v2(&mut plan, Kind::Component(0), &[]).unwrap();
        world.link_region_field_v2(&mut plan, Kind::Component(1), &[]).unwrap();
        let mut cursor = None;
        let mut bridge = |world: &mut Fast, cursor: &mut Option<Cursor>, _: &mut u64, _: &mut u64,
            fault: &mut RegionFaultV2, op, _: *mut c_void| {
            match op {
                0 => { *cursor = Some(world.open(&Query { required: vec![0], ..Query::default() })); }
                1 => { world.install(roots[ROWS * 2 - 1], 0, &Value::Word(20)).unwrap(); }
                2 => { world.destroy(roots[0]).unwrap(); }
                3 => {
                    let born = world.spawn();
                    assert_eq!(world.entity_slot(born).unwrap().slot, 1);
                    *fault = RegionFaultV2 { site: 21, operation: 3, kind: 1 };
                    return REGION_V2_FAULT;
                }
                _ => unreachable!(),
            }
            0
        };
        let original = world.component(roots[0], 1).unwrap();
        world.begin();
        let (mut budget, mut fuel, mut fault) = (80, 50, RegionFaultV2::default());
        let slot = &raw mut cursor;
        let status = world.run_region_v2(&mut plan, None, Some(HostBinding { cursor: slot, handle: &mut bridge }),
            &mut budget, &mut fuel, &mut fault, |context| unsafe {
                let column = |index: usize| (*context).columns.add(index);
                let first = (*column(0)).pages.addr();
                let second = (*column(1)).pages.addr();
                let untouched = (*(*column(0)).pages.add(1)).stamps.addr();
                assert_eq!(call_host(context, 0, ptr::null_mut()), 0);
                assert_eq!((*context).recheck, 0);
                assert_eq!((*column(0)).pages.addr(), first);
                assert_eq!((*column(1)).pages.addr(), second);
                assert_eq!(call_host(context, 1, ptr::null_mut()), 0);
                assert_eq!((*context).recheck, 1);
                assert_eq!((*column(0)).count, 3);
                assert_eq!((*(*column(0)).pages.add(1)).stamps.addr(), untouched);
                assert_eq!((*column(1)).pages.addr(), second);
                assert_eq!(*(*(*column(0)).pages.add(2)).words, 20);
                assert_eq!(call_host(context, 2, ptr::null_mut()), 0);
                assert_eq!(*(*context).rows, 0);
                assert_eq!(*(*context).owners, 0);
                assert_eq!(*(*(*column(1)).pages).stamps.add(1), 0);
                assert_eq!(call_host(context, 3, ptr::null_mut()), REGION_V2_FAULT);
                assert_eq!(*(*context).owners, (ROWS * 2 + 1) as u64);
                REGION_V2_FAULT
            });
        assert_eq!(status, Ok(REGION_V2_FAULT));
        assert_eq!((budget, fuel, fault.site, fault.operation), (80, 50, 21, 3));
        let directories = &world.pages.now.region.as_ref().unwrap().directories;
        assert_eq!((directories[0].published, directories[1].published), (4, 2));
        world.finish(true);
        assert_eq!(world.component(roots[0], 1), Ok(original));
        assert_eq!(world.component(roots[ROWS * 2 - 1], 0), Err(InvalidLocation));
        assert!(world.entity_slot((ROWS * 2 + 1) as u64).is_err());
    }

    #[test]
    fn child_region_returns_page_changes_to_parent() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration { base: Layout::Word, extensions: vec![] });
        let root = world.resource(0, &Value::Word(4));
        let mut outer = world.region_plan_v2();
        let mut child = world.region_plan_v2();
        let field = world.link_region_field_v2(&mut outer, Kind::Resource(0), &[]).unwrap();
        world.link_region_field_v2(&mut child, Kind::Resource(0), &[]).unwrap();
        let mut bridge = |world: &mut Fast, _: &mut Option<Cursor>, budget: &mut u64, fuel: &mut u64,
            fault: &mut RegionFaultV2, _: u32, _: *mut c_void| {
            world.run_region_v2(&mut child, None, None, budget, fuel, fault, |context| unsafe {
                assert_eq!(backup_page(context, field.column, 0), 0);
                let page = (*(*context).columns.add(field.column)).pages;
                *(*page).rows.read() = 9;
                0
            }).unwrap()
        };
        world.begin();
        let mut cursor = None;
        let status = world.run_region_v2(&mut outer, None, Some(HostBinding { cursor: &raw mut cursor, handle: &mut bridge }),
            &mut 0, &mut 0, &mut RegionFaultV2::default(), |context| unsafe {
                assert_eq!(call_host(context, 0, ptr::null_mut()), 0);
                let page = (*(*context).columns.add(field.column)).pages;
                assert_eq!((*page).dirty, 1);
                assert_eq!(*(*page).rows.read(), 9);
                0
            });
        assert_eq!(status, Ok(0));
        world.finish(true);
        assert_eq!(world.read(&root), Ok(Value::Word(4)));
    }
}
