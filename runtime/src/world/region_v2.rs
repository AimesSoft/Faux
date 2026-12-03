//! 定长区域 ABI v2；布局与借用协议见 `runtime/include/n3.h`。
use super::*;
use crate::packed::ArrayTag;
use std::{ffi::c_void, ptr};

const ROWS: usize = crate::record_page::ROWS;
const NO_COLUMN: usize = usize::MAX;
const READ_ONLY: u32 = 0x8000_0000;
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

/// 只读和型区间；首字是会话变体编号，活动载荷从第二字开始。
/// 区间宽度含最大载荷，不得读非活动部分，也不能拿来签发可写字段句柄。
#[repr(transparent)]
#[derive(Clone, Copy)]
pub struct RegionSumV2(RegionFieldV2);

/// 装载期签发的资源记录数组计划，页宽按会话布局确定，不进入续体。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RegionArrayV2 {
    pub index: usize,
    pub root_column: usize,
    pub column: usize,
    pub width: usize,
}

#[repr(C)]
struct ArrayPageView {
    stamps: *const Serial,
    words: *mut u64,
    values: *const u64,
}

#[repr(C)]
struct ArrayView {
    pages: *const ArrayPageView,
    len: usize,
    epoch: Serial,
}

struct ArrayLink {
    column: usize,
    offset: usize,
    element: Rc<AbiShape>,
    pages: Vec<ArrayPageView>,
    /// 上次发布页描述符时的（区域代数、父列回滚次数、可否就地写、数组指纹）；判据见 `refresh_arrays`。
    cached: Option<(u64, u64, bool, ArrayTag)>,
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
    array_backup: unsafe extern "C" fn(*const RegionContextV2, usize, usize) -> u32,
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
    arrays: *const ArrayView,
}

static PAGE_CALLBACKS: RegionCallbacksV2 = RegionCallbacksV2 { backup: backup_page, host: None, array_backup: backup_array };
static HOST_CALLBACKS: RegionCallbacksV2 = RegionCallbacksV2 { backup: backup_page, host: Some(call_host), array_backup: backup_array };

#[cold]
unsafe extern "C" fn backup_array(context: *const RegionContextV2, array: usize, number: usize) -> u32 {
    // 只接受本入口已核对的数组见证和页号；入口未跨回调保存任何借出地址。
    unsafe {
        let state = &mut *(*context).callback_data.cast::<RegionState<'_>>();
        let world = &mut *state.world;
        let link = &(*state.plan).arrays.as_slice()[array];
        let Page::Rows(rows) = world.pages.edit_existing(PageKey::Column(link.column, 0)) else { unreachable!() };
        rows[0].as_mut().unwrap().data.separate_record_array_page(link.offset, number);
        state.refresh_arrays(context.cast_mut(), Some(link.column));
    }
    0
}

#[cold]
unsafe extern "C" fn backup_page(context: *const RegionContextV2, column: usize, number: usize) -> u32 {
    // 入口已丢弃派生地址。只重借目标页、撤销账及目标描述符，不重借其他载荷。
    unsafe {
        let state = &mut *(*context).callback_data.cast::<RegionState<'_>>();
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
            if (*state.plan).arrays.iter().any(|link| link.column == column) {
                state.refresh_arrays(context.cast_mut(), Some(column));
            }
        }
        0
    }
}

/// 只读操作号：这些宿主操作不碰世界、游标和两本账，回调返回后无需重新发布任何描述符。
/// 17 = 文本相等比较，18 = 文本拼接，19 = 数值格式化（见 `native/src/program/run.rs`
/// 的 `callback` 分派与 `n3.h` 的操作表）。新增操作号时必须重新审一遍这里。
fn reads_only(operation: u32) -> bool { matches!(operation, 17 | 18 | 19) }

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
        if reads_only(operation) {
            return status;
        }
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
    cache_epoch: Option<u64>,
    query: Option<Rc<Query>>,
    query_recheck: bool,
    query_columns: usize,
    required: Vec<usize>,
    without: Vec<usize>,
    optional: Vec<usize>,
    arrays: Vec<ArrayLink>,
    array_views: Vec<ArrayView>,
}

/// 世界独占；目录中的地址不跨回调交给生成代码保存。
#[derive(Default)]
pub(super) struct RegionCache {
    columns: Vec<RegionColumnV2>,
    directories: Vec<RegionDirectory>,
    pending: Vec<(usize, usize)>,
    slot_epoch: u64,
    /// 每列被回滚恢复的次数。回滚把父行倒回旧堆，帧序号也随之倒回，同样的编辑可能在
    /// 同一地址上重建出指纹相同的堆；数组描述符的缓存键带上它，恢复过的列必定重描述。
    restores: Vec<u64>,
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
            cache_epoch: None, query: None, query_recheck: false, query_columns: 0, required: Vec::new(),
            without: Vec::new(), optional: Vec::new(), arrays: Vec::new(), array_views: Vec::new() }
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
    /// 定长积或标量可读写；定长和型只读。整根若有扩展列不能链接为一个区间。
    pub fn link_region_field_v2(&self, plan: &mut RegionPlanV2, kind: Kind, fields: &[Id]) -> Result<RegionFieldV2> {
        self.link_region_extent_v2(plan, kind, fields, |shape| shape.is_flat() || Self::region_sum(shape))
    }

    fn region_sum(shape: &AbiShape) -> bool {
        matches!(&shape.plan, Plan::Arms(arms) if arms.values().all(|arm| arm.is_flat()))
    }

    /// 链接末端和型的只读区间，要求所有分支载荷是定长积或标量（含空）。
    /// 在原读取位点校验安装见证；不能代替更早的父根检查或分支投影的独立见证。
    /// 任何回调后重取地址。写和型须经普通宿主编辑，不能绕过分支见证更新。
    pub fn link_region_sum_v2(&self, plan: &mut RegionPlanV2, kind: Kind, fields: &[Id]) -> Result<RegionSumV2> {
        self.link_region_extent_v2(plan, kind, fields, Self::region_sum).map(RegionSumV2)
    }

    fn link_region_extent_v2(&self, plan: &mut RegionPlanV2, kind: Kind, fields: &[Id],
        allowed: impl FnOnce(&AbiShape) -> bool) -> Result<RegionFieldV2> {
        if !Rc::ptr_eq(&plan.world, &self.query_world) { return Err(InvalidLocation); }
        let kind_tag = match kind { Kind::Resource(_) => 1, Kind::Component(_) => 2, Kind::Local(_) => return Err(InvalidLocation) };
        let (path, shape) = self.link_fixed_path(kind, fields)?;
        if !allowed(shape) || (fields.is_empty() && !self.columns[&kind].sides.is_empty()) {
            return Err(InvalidLocation);
        }
        let column = path.column.unwrap();
        let root_column = self.pages.column_ids[&(kind, None)];
        plan.linked.entry(root_column).or_insert(ColumnAccess::Stamps);
        plan.linked.insert(column, ColumnAccess::Words);
        plan.linked_pending = true;
        let kind = if Self::region_sum(shape) { kind_tag | READ_ONLY } else { kind_tag };
        Ok(RegionFieldV2 { column, root_column, offset: path.offset, width: shape.cells, kind })
    }

    /// 链接资源的静态数组路径，元素须为定长平铺记录或单字标量（`Plan::Word`）；长度在原下标位点检查。
    /// 不改变下标见证，也不提前备份。当前区域计划不接受组件数组。
    pub fn link_region_array_v2(&self, plan: &mut RegionPlanV2, resource: Id, fields: &[Id]) -> Result<RegionArrayV2> {
        if !Rc::ptr_eq(&plan.world, &self.query_world) { return Err(InvalidLocation); }
        let kind = Kind::Resource(resource);
        let (path, shape) = self.link_fixed_path(kind, fields)?;
        let Plan::Array(element) = &shape.plan else { return Err(InvalidLocation) };
        if !matches!(element.plan, Plan::Fields(_) | Plan::Word) || !element.is_flat() { return Err(InvalidLocation); }
        let column = path.column.unwrap();
        let root_column = self.pages.column_ids[&(kind, None)];
        plan.linked.entry(root_column).or_insert(ColumnAccess::Stamps);
        plan.linked.entry(column).or_insert(ColumnAccess::Stamps);
        plan.linked_pending = true;
        let index = plan.arrays.iter().position(|link| link.column == column && link.offset == path.offset)
            .unwrap_or_else(|| {
                plan.arrays.push(ArrayLink { column, offset: path.offset, element: element.clone(), pages: Vec::new(), cached: None });
                plan.arrays.len() - 1
            });
        // 重新链接（例如恢复快照后复用计划）必须重描述，旧页地址不再可信。
        plan.arrays[index].cached = None;
        Ok(RegionArrayV2 { index, root_column, column, width: element.cells })
    }

    /// 装载时按会话字段编号查询已链接元素的字偏移、宽度；不能按编号大小猜物理顺序。
    pub fn region_array_element_extent_v2(&self, plan: &RegionPlanV2, array: RegionArrayV2,
        fields: &[Id]) -> Result<(usize, usize)> {
        if !Rc::ptr_eq(&plan.world, &self.query_world) { return Err(InvalidLocation); }
        let element = &plan.arrays.get(array.index).ok_or(InvalidLocation)?.element;
        let mut shape = element;
        let mut offset = 0;
        for field in fields {
            let Plan::Fields(children) = &shape.plan else { return Err(InvalidLocation); };
            let (delta, child) = children.get(field).ok_or(InvalidLocation)?;
            shape = child;
            offset += delta;
        }
        Ok((offset, shape.cells))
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
            required_count: 0, without_count: 0, optional_count: 0, recheck: 0, callbacks, arrays: ptr::null() };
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

    pub(super) fn restored(&mut self, column: usize) {
        if let Some(count) = self.restores.get_mut(column) { *count += 1; }
    }

    fn shape(&mut self, len: usize) {
        if len == self.columns.len() { return; }
        self.columns.resize_with(len, || RegionColumnV2 { pages: ptr::null_mut(), count: 0, stride: 0 });
        self.directories.resize_with(len, RegionDirectory::default);
        self.restores.resize(len, 0);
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
    // 运行时独占世界。共享堆或共享记录页只发布见证；先备份并分离才能发布写指针。
    // 重借父行可能使内联字槽的旧裸指针失效，发布数组后同步重发这些父页。
    //
    // 跳过判据：`describe_record_array` 交付的只有每页的（见证、可写字、只读字）三个地址、
    // 数组长度和容器代数，它们的全部输入是：父记录页的行 0 载荷（含堆句柄与容器代数）、
    // 记录页自己的结构（页地址、页数、元素数）、以及"本页是否可就地写"（由 `active`、
    // 父页脏位和堆的独占性决定）。`ArrayTag` 正是这几项的指纹，并由 `Records` 在所有
    // 改结构的路径（push/pop/insert/erase/clear/sort、写时复制换页、`Words`→`Records`
    // 转换、整值替换）上递增；父页被登记为待发布或区域代数变化时也整体失效。
    // 回滚是例外：它把堆、计数器一起倒回，同样的编辑可能在同一地址上重建出同样的指纹，
    // 而页已经换过分配；所以键里还带父列被回滚恢复的次数，只让真正恢复过的列重描述。
    // 除此之外指纹相同即描述符内容逐字节不变，可整段跳过。
    unsafe fn refresh_arrays(&mut self, context: *mut RegionContextV2, column: Option<usize>) {
        let (world, plan, context) = unsafe { (&mut *self.world, &mut *self.plan, &mut *context) };
        if plan.arrays.is_empty() { return; }
        let active = world.pages.active;
        let now = &mut world.pages.now;
        let epoch = now.region_epoch;
        plan.array_views.resize_with(plan.arrays.len(), || ArrayView { pages: ptr::null(), len: 0, epoch: 0 });
        let mut any = false;
        for (link, view) in plan.arrays.iter_mut().zip(&mut plan.array_views) {
            if column.is_some_and(|column| column != link.column) { continue; }
            let tag = now.components.get(link.column).and_then(|pages| pages.first())
                .and_then(|page| page.as_deref())
                .filter(|page| matches!(page.rows, Page::Rows(_)))
                .and_then(|page| {
                    let Page::Rows(rows) = &page.rows else { unreachable!() };
                    // 与下面描述时传入的参数逐字相同：帧外和帧内已备份的页可就地写，帧内未备份的不可。
                    let writable = !active || page.dirty;
                    let restores = now.region.as_ref().unwrap().restores[link.column];
                    rows[0].as_ref().and_then(|row| row.data.record_array_tag(link.offset))
                        .map(|tag| (epoch, restores, writable, tag))
                });
            if tag.is_some() && link.cached == tag {
                continue;
            }
            link.cached = tag;
            any = true;
            link.pages.clear();
            let (epoch, len) = match now.component_mut(link.column, 0) {
                Some(ResidentPage { rows: Page::Rows(rows), dirty, .. }) => {
                    rows[0].as_mut().unwrap().data.describe_record_array(link.offset, !active || *dirty,
                        |stamps, words, values| link.pages.push(ArrayPageView { stamps, words, values }))
                }
                None => (0, 0),
                Some(_) => unreachable!(),
            };
            *view = ArrayView { pages: link.pages.as_ptr(), len, epoch };
        }
        // 没有任何数组重描述时，页目录也没有新页需要发布：两者由同一批脏页驱动。
        if any {
            let cache = now.region.as_mut().unwrap();
            cache.publish_pending(&mut now.components);
        }
        context.arrays = plan.array_views.as_ptr();
    }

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
        if plan.cache_epoch != Some(now.region_epoch) {
            plan.linked_pending = true;
            plan.query = None;
            plan.query_recheck = false;
            plan.cache_epoch = Some(now.region_epoch);
        }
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
        unsafe { self.refresh_arrays(ptr::from_mut(context), None); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sum_read_keeps_install_and_branch_witnesses() {
        let mut world = Fast::default();
        let kind = Kind::Component(0);
        let arms = Layout::Sum(vec![(7, Layout::Word), (9, Layout::Unit)]);
        world.declare(kind, &Declaration { base: Layout::Record(vec![(1, arms)]), extensions: vec![] });
        let some = Value::Case(7, Box::new(Value::Word(41)));
        let none = Value::Case(9, Box::new(Value::Unit));
        let born = world.spawn();
        let root = world.install(born, 0, &Value::Record([(1, some.clone())].into())).unwrap();
        let field = world.project(&Place { root, path: vec![] }, Step::Field(1)).unwrap();
        let branch = world.project(&field, Step::Case(7)).unwrap();
        let mut plan = world.region_plan_v2();
        let sum = world.link_region_sum_v2(&mut plan, kind, &[1]).unwrap().0;
        assert_eq!(sum.width, 2);
        assert_eq!(world.link_region_field_v2(&mut plan, kind, &[1]).unwrap().kind, 2 | READ_ONLY);
        let check = |world: &mut Fast, plan: &mut RegionPlanV2, tag, payload| {
            world.run_region_v2(plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| {
                // 只读取已安装行的活动载荷；地址不离开本次同步入口。
                unsafe {
                    let column = &*(*ctx).columns.add(sum.column);
                    let page = &*column.pages;
                    let Root::Component(_, _, install) = root else { unreachable!() };
                    assert_eq!(*page.stamps.add(1), install);
                    let row = (*page.rows.add(1)).add(sum.offset);
                    assert_eq!(*row, tag);
                    if let Some(word) = payload { assert_eq!(*row.add(1), word); }
                }
                0
            }).unwrap();
        };
        check(&mut world, &mut plan, 7, Some(41));
        world.begin();
        world.edit(&field, &Edit::Write(none)).unwrap();
        assert_eq!(world.read(&branch), Err(InvalidLocation));
        check(&mut world, &mut plan, 9, None);
        world.edit(&field, &Edit::Write(some)).unwrap();
        assert_eq!(world.read(&branch), Err(InvalidLocation));
        world.finish(true);
        assert_eq!(world.read(&branch), Ok(Value::Word(41)));
        check(&mut world, &mut plan, 7, Some(41));
    }

    #[test]
    fn array_region_preserves_snapshots_and_frame_undo() {
        fn record(word: u64) -> Value {
            Value::Record([(4, Value::Word(word)), (5, Value::Word(word + 1))].into())
        }
        let mut world = Fast::default();
        let kind = Kind::Resource(0);
        world.declare(kind, &Declaration {
            base: Layout::Record(vec![
                (1, Layout::Array(Box::new(Layout::Record(vec![(4, Layout::Word), (5, Layout::Word)])))),
                (2, Layout::Word),
                (3, Layout::Array(Box::new(Layout::Record(vec![(4, Layout::Word), (5, Layout::Word)])))),
            ]), extensions: vec![],
        });
        let root = world.resource(0, &Value::Record([
            (1, Value::Array((0..=64).map(record).collect())),
            (2, Value::Word(7)),
            (3, Value::Array(vec![record(12)])),
        ].into()));
        let place = world.project(&root, Step::Field(1)).unwrap();
        let element = world.project(&place, Step::Index(64)).unwrap();
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[1]).unwrap();
        let sibling = world.link_region_array_v2(&mut plan, 0, &[3]).unwrap();
        let word = world.link_region_field_v2(&mut plan, kind, &[2]).unwrap();
        let (mut budget, mut fuel) = (11, 13);
        let mut fault = RegionFaultV2::default();

        world.begin();
        let snapshot = world.snapshot(&place).unwrap();
        world.run_region_v2(&mut plan, None, None, &mut budget, &mut fuel, &mut fault, |ctx| {
            // 只借当前描述符；回调之后重新读取数组页和同父页普通字段。
            unsafe {
                let view = (*ctx).arrays.add(array.index);
                assert_eq!((*view).len, 65);
                assert_eq!(((*view).epoch, *(*(*view).pages.add(1)).stamps), element.path[1].1);
                assert!((*(*view).pages.add(1)).words.is_null());
                // 共享页没有写指针，只读字仍可读到当前值。
                assert_eq!(*(*(*view).pages.add(1)).values.add(1), 65);
                assert_eq!(((*ctx).callbacks.array_backup)(ctx, array.index, 1), 0);
                let page = (*(*ctx).arrays.add(array.index)).pages.add(1);
                assert_eq!(*(*page).words, 64);
                assert_eq!((*page).values, (*page).words.cast_const());
                (*page).words.write(80);
                (*page).words.add(1).write(81);
                assert_eq!(((*ctx).callbacks.array_backup)(ctx, sibling.index, 0), 0);
                let other = (*(*ctx).arrays.add(sibling.index)).pages;
                (*other).words.write(120);
                let parent = (*(*ctx).columns.add(word.column)).pages;
                (*(*parent).rows).add(word.offset).write(70);
                let page = (*(*ctx).arrays.add(array.index)).pages.add(1);
                assert_eq!(*(*page).words, 80);
            }
            0
        }).unwrap();
        assert_eq!(world.read(&element), Ok(record(80)));
        assert_eq!(snapshot.read(&[]).unwrap(), Value::Array((0..=64).map(record).collect()));
        world.edit(&place, &Edit::Insert(64, record(100))).unwrap();
        assert_eq!(world.read(&element), Err(InvalidLocation));
        world.run_region_v2(&mut plan, None, None, &mut budget, &mut fuel, &mut fault, |ctx| {
            // 新下标在独立的物理页，原见证不能指到插入的元素。
            unsafe {
                let view = &*(*ctx).arrays.add(array.index);
                assert_eq!(view.len, 66);
                assert_ne!((view.epoch, *(*view.pages.add(1)).stamps), element.path[1].1);
            }
            0
        }).unwrap();
        world.finish(true);
        assert_eq!(world.read(&element), Ok(record(64)));
        assert_eq!(world.read(&world.project(&root, Step::Field(2)).unwrap()), Ok(Value::Word(7)));
        assert_eq!((budget, fuel), (11, 13));
    }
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
    fn region_entry_reloads_removed_pages_and_reused_slots() {
        let mut world = Fast::default();
        let kind = Kind::Component(0);
        world.declare(kind, &Declaration { base: Layout::Word, extensions: vec![] });
        let born = (0..ROWS).map(|_| world.spawn()).last().unwrap();
        let root = world.install(born, 0, &Value::Word(3)).unwrap();
        let mut plan = world.region_plan_v2();
        let field = world.link_region_field_v2(&mut plan, kind, &[]).unwrap();
        let observe = |world: &mut Fast, plan: &mut RegionPlanV2, inspect: &dyn Fn(&RegionContextV2, &RegionColumnV2)| {
            world.run_region_v2(plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |context| {
                // 只读取本次入口发布的实体表及目标列描述符。
                unsafe { inspect(&*context, &*(*context).columns.add(field.column)); }
                0
            }).unwrap();
        };
        observe(&mut world, &mut plan, &|context, column| unsafe {
            assert_eq!(*context.owners.add(ROWS - 1), born);
            assert_eq!(column.count, 2);
            assert_eq!(*(*column.pages.add(1)).words, 3);
        });
        world.begin();
        world.destroy(born).unwrap();
        world.finish(false);
        observe(&mut world, &mut plan, &|context, column| unsafe {
            assert_eq!(*context.owners.add(ROWS - 1), 0);
            assert_eq!(*context.rows.add(ROWS - 1), 0);
            assert_eq!(column.count, 0);
        });
        let next = world.spawn();
        let next_root = world.install(next, 0, &Value::Word(9)).unwrap();
        assert_ne!(root, next_root);
        observe(&mut world, &mut plan, &|context, column| unsafe {
            assert_eq!(*context.owners.add(ROWS - 1), next);
            assert_eq!(*context.rows.add(ROWS), ROWS as u32);
            assert_eq!(column.count, 2);
            assert!((*column.pages).stamps.is_null());
            assert_eq!(*(*column.pages.add(1)).words, 9);
        });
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

    #[test]
    fn scalar_word_array_reads_writes_and_rolls_back() {
        let mut world = Fast::default();
        let kind = Kind::Resource(0);
        world.declare(kind, &Declaration {
            base: Layout::Record(vec![
                (1, Layout::Array(Box::new(Layout::Word))),
            ]),
            extensions: vec![],
        });
        let root = world.resource(0, &Value::Record([
            (1, Value::Array((0..=64).map(Value::Word).collect())),
        ].into()));
        let place = world.project(&root, Step::Field(1)).unwrap();
        let element = world.project(&place, Step::Index(64)).unwrap();
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[1]).unwrap();
        assert_eq!(array.width, 1);
        assert_eq!(world.region_array_element_extent_v2(&plan, array, &[]), Ok((0, 1)));
        assert_eq!(world.region_array_element_extent_v2(&plan, array, &[1]), Err(InvalidLocation));

        let (mut budget, mut fuel) = (10, 10);
        let mut fault = RegionFaultV2::default();
        world.begin();
        let snapshot = world.snapshot(&place).unwrap();
        world.run_region_v2(&mut plan, None, None, &mut budget, &mut fuel, &mut fault, |ctx| {
            unsafe {
                let view = &*(*ctx).arrays.add(array.index);
                assert_eq!(view.len, 65);
                assert_eq!((view.epoch, *(*view.pages.add(1)).stamps), element.path[1].1);
                assert_eq!(*(*view.pages.add(1)).values, 64);
                assert_eq!(((*ctx).callbacks.array_backup)(ctx, array.index, 1), 0);
                let page = &*(*(*ctx).arrays.add(array.index)).pages.add(1);
                assert_eq!(*page.words, 64);
                page.words.write(999);
            }
            0
        }).unwrap();
        assert_eq!(world.read(&element), Ok(Value::Word(999)));
        assert_eq!(snapshot.read(&[]).unwrap(), Value::Array((0..=64).map(Value::Word).collect()));
        world.edit(&place, &Edit::Insert(64, Value::Word(777))).unwrap();
        assert_eq!(world.read(&element), Err(InvalidLocation));
        world.finish(true);
        assert_eq!(world.read(&element), Ok(Value::Word(64)));
    }

    #[test]
    fn restore_snapshot_clears_region_v2_cache_and_serves_components_and_i32_array() {
        let mut world = Fast::default();
        let comp_kind = Kind::Component(0);
        let res_kind = Kind::Resource(0);
        world.declare(comp_kind, &Declaration {
            base: Layout::Record(vec![
                (0, Layout::Scalar(Scalar::I32)),
                (1, Layout::Scalar(Scalar::I32)),
            ]),
            extensions: vec![],
        });
        world.declare(res_kind, &Declaration {
            base: Layout::Record(vec![
                (0, Layout::Array(Box::new(Layout::Scalar(Scalar::I32)))),
                (1, Layout::Scalar(Scalar::I32)),
            ]),
            extensions: vec![],
        });

        let e1 = world.spawn();
        let e2 = world.spawn();
        let e3 = world.spawn();
        let e4 = world.spawn();
        let r1 = world.install(e1, 0, &Value::Record([(0, Value::Word(10)), (1, Value::Word(11))].into())).unwrap();
        world.install(e2, 0, &Value::Record([(0, Value::Word(20)), (1, Value::Word(21))].into())).unwrap();
        let r3 = world.install(e3, 0, &Value::Record([(0, Value::Word(30)), (1, Value::Word(31))].into())).unwrap();
        let r4 = world.install(e4, 0, &Value::Record([(0, Value::Word(40)), (1, Value::Word(41))].into())).unwrap();
        world.destroy(e2).unwrap();
        let initial_array: Vec<Value> = (0..70).map(|i| Value::Word(1000 + i)).collect();
        world.resource(0, &Value::Record([
            (0, Value::Array(initial_array.clone())),
            (1, Value::Word(42)),
        ].into()));

        // 在恢复前先构造并执行旧的 RegionPlanV2，让 world.pages.now.region 缓存旧页指针。
        let mut reused_plan = world.region_plan_v2();
        let comp_x = world.link_region_field_v2(&mut reused_plan, comp_kind, &[0]).unwrap();
        let comp_y = world.link_region_field_v2(&mut reused_plan, comp_kind, &[1]).unwrap();
        let res_arr = world.link_region_array_v2(&mut reused_plan, 0, &[0]).unwrap();
        let res_scalar = world.link_region_field_v2(&mut reused_plan, res_kind, &[1]).unwrap();
        let (mut budget, mut fuel, mut fault) = (100, 100, RegionFaultV2::default());
        world.run_region_v2(&mut reused_plan, None, None, &mut budget, &mut fuel, &mut fault, |ctx| {
            unsafe {
                let view = &*(*ctx).arrays.add(res_arr.index);
                assert_eq!(view.len, 70);
                assert_eq!(*(*view.pages.add(1)).values.add(5), 1069);
            }
            0
        }).unwrap();
        assert!(world.pages.now.region.is_some());

        // 导出快照
        let (frame, born, installs, witness) = world.counters();
        let live = world.live_entities();
        let entities: Vec<_> = live
            .iter()
            .map(|&id| (id, world.entity_components(id).unwrap()))
            .collect();
        let resources = vec![(0, world.read_resource(0).unwrap())];

        // 破坏性地改写世界并再次刷新 region cache，确保缓存指向不同页/槽。
        world.destroy(e1).unwrap();
        let e5 = world.spawn();
        world.install(e5, 0, &Value::Record([(0, Value::Word(500)), (1, Value::Word(501))].into())).unwrap();
        let arr_place = world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(0)).unwrap();
        world.array_push(&arr_place, Value::Word(9999)).unwrap();
        world.run_region_v2(&mut reused_plan, None, None, &mut budget, &mut fuel, &mut fault, |ctx| {
            unsafe {
                assert_eq!((*(*ctx).arrays.add(res_arr.index)).len, 71);
            }
            0
        }).unwrap();

        // 原子恢复快照：必须清空 region 缓存。
        world.restore_snapshot(frame, born, installs, witness, resources, entities).unwrap();
        assert!(world.pages.now.region.is_none());

        let Root::Component(_, _, i1) = r1 else { unreachable!() };
        let Root::Component(_, _, i3) = r3 else { unreachable!() };
        let Root::Component(_, _, i4) = r4 else { unreachable!() };

        // 1) 立刻复用恢复前的 RegionPlanV2：读写组件页与两页 [i32] 资源数组并验证事务回滚。
        world.begin();
        world.run_region_v2(&mut reused_plan, None, None, &mut budget, &mut fuel, &mut fault, |ctx| {
            unsafe {
                assert_eq!((*ctx).births, 4);
                assert_eq!((*ctx).slots, 3);
                assert_eq!(std::slice::from_raw_parts((*ctx).rows, 4), &[1, 0, 2, 3]);
                assert_eq!(std::slice::from_raw_parts((*ctx).owners, 3), &[1, 3, 4]);

                let col = &*(*ctx).columns.add(comp_x.column);
                assert_eq!(col.count, 1);
                let page = &*col.pages;
                assert_eq!(*page.stamps.add(1), i1);
                assert_eq!(*page.stamps.add(2), i3);
                assert_eq!(*page.stamps.add(3), i4);
                assert_eq!(*page.words.add(1 * col.stride + comp_x.offset), 10);
                assert_eq!(*page.words.add(2 * col.stride + comp_y.offset), 31);
                assert_eq!(*page.words.add(3 * col.stride + comp_x.offset), 40);

                // 通过回调备份组件页并写入
                assert_eq!(((*ctx).callbacks.backup)(ctx, comp_x.column, 0), 0);
                let page = &*(*(*ctx).columns.add(comp_x.column)).pages;
                assert_eq!(page.dirty, 1);
                *page.words.add(2 * col.stride + comp_x.offset) = 333;

                // 读写 [i32] 资源数组（含跨页元素）
                let view = &*(*ctx).arrays.add(res_arr.index);
                assert_eq!(view.len, 70);
                assert_eq!(*(*view.pages).values, 1000);
                assert_eq!(*(*view.pages.add(1)).values.add(5), 1069);
                assert_eq!(((*ctx).callbacks.array_backup)(ctx, res_arr.index, 1), 0);
                let arr_page = &*(*(*ctx).arrays.add(res_arr.index)).pages.add(1);
                arr_page.words.add(5).write(2069);

                // 读取标量字段
                let res_page = (*(*ctx).columns.add(res_scalar.column)).pages;
                assert_eq!(*(*res_page).rows.read().add(res_scalar.offset), 42);
            }
            0
        }).unwrap();
        assert_eq!(world.read(&Place { root: r3, path: vec![] }), Ok(Value::Record([(0, Value::Word(333)), (1, Value::Word(31))].into())));
        let arr_elem = world.project(&world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(0)).unwrap(), Step::Index(69)).unwrap();
        assert_eq!(world.read(&arr_elem), Ok(Value::Word(2069)));
        world.finish(true);
        assert_eq!(world.read(&Place { root: r3, path: vec![] }), Ok(Value::Record([(0, Value::Word(30)), (1, Value::Word(31))].into())));
        assert_eq!(world.read(&arr_elem), Ok(Value::Word(1069)));

        // 2) 新建 RegionPlanV2 提交一次写入，验证恢复后的持久化写入正常。
        let mut fresh_plan = world.region_plan_v2();
        let fresh_arr = world.link_region_array_v2(&mut fresh_plan, 0, &[0]).unwrap();
        world.begin();
        world.run_region_v2(&mut fresh_plan, None, None, &mut budget, &mut fuel, &mut fault, |ctx| {
            unsafe {
                assert_eq!(((*ctx).callbacks.array_backup)(ctx, fresh_arr.index, 0), 0);
                let arr_page = &*(*(*ctx).arrays.add(fresh_arr.index)).pages;
                arr_page.words.write(7777);
            }
            0
        }).unwrap();
        world.finish(false);
        let first_elem = world.project(&world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(0)).unwrap(), Step::Index(0)).unwrap();
        assert_eq!(world.read(&first_elem), Ok(Value::Word(7777)));
    }

    /// 进入一次区域，记下数组视图的长度和每页的（只读、可写）地址。
    fn observe_pages(world: &mut Fast, plan: &mut RegionPlanV2, index: usize) -> (Vec<usize>, usize) {
        let mut seen = (Vec::new(), 0);
        world.run_region_v2(plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| {
            unsafe {
                let view = &*(*ctx).arrays.add(index);
                seen.1 = view.len;
                for page in 0..view.len.div_ceil(ROWS) {
                    let page = &*view.pages.add(page);
                    seen.0.extend([page.values.addr(), page.words.addr()]);
                }
            }
            0
        }).unwrap();
        seen
    }

    /// 同一计划再次进入时看到的描述，必须和一份新计划看到的一样。
    fn assert_matches_fresh_plan(world: &mut Fast, plan: &mut RegionPlanV2, index: usize, path: &[Id]) {
        let cached = observe_pages(world, plan, index);
        let mut fresh = world.region_plan_v2();
        let link = world.link_region_array_v2(&mut fresh, 0, path).unwrap();
        assert_eq!(cached, observe_pages(world, &mut fresh, link.index), "缓存的描述符与当前数组不符");
    }

    /// 另一个数组经快照共享了同一个堆、随后写入并复制出自己的堆：原堆又回到独占，地址和
    /// 容器代数都没变，但页仍与对方共享。已发布的可写页必须作废，否则写入会改到对方。
    #[test]
    fn heap_shared_then_split_by_another_array_is_redescribed() {
        let mut world = Fast::default();
        for id in 0..2 {
            world.declare(Kind::Resource(id), &Declaration {
                base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
                extensions: vec![],
            });
            world.resource(id, &Value::Record([(0, Value::Array((0..65).map(Value::Word).collect()))].into()));
        }
        let field = |world: &Fast, id| world.project(&Place { root: Root::Resource(id), path: vec![] }, Step::Field(0)).unwrap();
        let (a, b) = (field(&world, 0), field(&world, 1));
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();
        observe_pages(&mut world, &mut plan, array.index);
        let snapshot = world.snapshot(&a).unwrap();
        world.write_snapshot(&b, &snapshot).unwrap();
        drop(snapshot);
        let b0 = world.project(&b, Step::Index(0)).unwrap();
        world.store_place_word(&b0, 99).unwrap();
        assert_matches_fresh_plan(&mut world, &mut plan, array.index, &[0]);
    }

    /// 独占的堆被原地转成连续字、又转回记录页：地址和容器代数都不变，旧记录页已经释放。
    #[test]
    fn words_round_trip_in_place_is_redescribed() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration { base: Layout::Array(Box::new(Layout::Word)), extensions: vec![] });
        world.resource(0, &Value::Array((0..3).map(Value::Word).collect()));
        // 先转成连续字，让第一次描述和往返后的描述都由同一种转换建出记录页。
        world.direct(Root::Resource(0), None).unwrap().array_words_mut();
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[]).unwrap();
        // 第一次进入时堆还是连续字，没有指纹可记；第二次进入才把转换后的指纹记进缓存。
        observe_pages(&mut world, &mut plan, array.index);
        observe_pages(&mut world, &mut plan, array.index);
        let before = plan.arrays[array.index].cached;
        world.direct(Root::Resource(0), None).unwrap().array_words_mut();
        let mut other = world.region_plan_v2();
        let link = world.link_region_array_v2(&mut other, 0, &[]).unwrap();
        observe_pages(&mut world, &mut other, link.index);
        // 新记录页可能恰好分配在旧页的地址上，比地址测不出来；缓存键必须变。
        assert_matches_fresh_plan(&mut world, &mut plan, array.index, &[]);
        assert_ne!(plan.arrays[array.index].cached, before, "旧记录页已释放，不能沿用旧指纹");
    }

    /// 回滚把堆和计数器一起倒回，重做同样的编辑可能在同一地址上得到同样的指纹；
    /// 被恢复过的列必须重描述，描述符要和新计划看到的一致。
    #[test]
    fn rollback_redescribes_restored_column() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(0, Value::Array((0..70).map(Value::Word).collect()))].into()));
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();
        let observe = observe_pages;
        let field = world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(0)).unwrap();
        world.begin();
        world.array_push(&field, Value::Word(7)).unwrap();
        observe(&mut world, &mut plan, array.index);
        let first = plan.arrays[array.index].cached;
        world.finish(true);
        world.begin();
        world.array_push(&field, Value::Word(7)).unwrap();
        let second = observe(&mut world, &mut plan, array.index);
        assert_ne!(plan.arrays[array.index].cached, first, "恢复过的列不能沿用回滚前的描述");
        let mut fresh = world.region_plan_v2();
        let link = world.link_region_array_v2(&mut fresh, 0, &[0]).unwrap();
        assert_eq!(second, observe(&mut world, &mut fresh, link.index));
        world.finish(true);
    }

    /// 帧外描述的页可以就地写；进帧以后、备份之前不能再交出可写页，否则写入绕过撤销账。
    #[test]
    fn entering_frame_revokes_writable_array_pages() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(0, Value::Array((0..3).map(Value::Word).collect()))].into()));
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();
        let writable = |world: &mut Fast, plan: &mut RegionPlanV2| {
            let mut seen = false;
            world.run_region_v2(plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| {
                unsafe { seen = !(*(*(*ctx).arrays.add(array.index)).pages).words.is_null(); }
                0
            }).unwrap();
            seen
        };
        assert!(writable(&mut world, &mut plan));
        world.begin();
        assert!(!writable(&mut world, &mut plan));
        world.finish(true);
        assert!(writable(&mut world, &mut plan));
    }

    #[test]
    fn unchanged_array_keeps_published_descriptors() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(0, Value::Array((0..70).map(Value::Word).collect()))].into()));
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();
        let (mut budget, mut fuel, mut fault) = (0, 0, RegionFaultV2::default());
        // 只读操作号不触发刷新：第二次进入必须仍是同一份描述符，而不是空表。
        let mut first = (ptr::null(), 0, 0);
        world.run_region_v2(&mut plan, None, None, &mut budget, &mut fuel, &mut fault, |ctx| {
            unsafe {
                let view = &*(*ctx).arrays.add(array.index);
                assert_eq!(view.len, 70);
                first = (view.pages as *const _, view.len, view.epoch);
            }
            0
        }).unwrap();
        world.run_region_v2(&mut plan, None, None, &mut budget, &mut fuel, &mut fault, |ctx| {
            unsafe {
                let view = &*(*ctx).arrays.add(array.index);
                assert_eq!((view.pages as *const _, view.len, view.epoch), first);
                assert_eq!(*(*view.pages.add(1)).values.add(5), 69);
            }
            0
        }).unwrap();
    }

    #[test]
    fn array_replacement_republishes_descriptors() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        let array = |items: Vec<Value>| Value::Array(items);
        world.resource(0, &Value::Record([(0, array((0..3).map(Value::Word).collect()))].into()));
        let root = Place { root: Root::Resource(0), path: vec![] };
        let field = world.project(&root, Step::Field(0)).unwrap();
        let mut plan = world.region_plan_v2();
        let link = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();
        let (mut budget, mut fuel, mut fault) = (0, 0, RegionFaultV2::default());
        let mut seen = vec![];
        fn probe(world: &mut Fast, plan: &mut RegionPlanV2, index: usize, seen: &mut Vec<usize>) {
            world.run_region_v2(plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| {
                unsafe { seen.push((*(*ctx).arrays.add(index)).len); }
                0
            }).unwrap();
        }
        probe(&mut world, &mut plan, link.index, &mut seen);
        assert_eq!(seen, [3]);
        // 整值替换换了堆：必须重描述，长度要跟着变。
        world.edit(&field, &Edit::Write(array((0..90).map(Value::Word).collect()))).unwrap();
        probe(&mut world, &mut plan, link.index, &mut seen);
        assert_eq!(seen, [3, 90]);
        // 追加元素跨页：页表与长度一起变，描述符里的页地址必须重新签发。
        let mut page = (ptr::null(), 0, 0);
        world.run_region_v2(&mut plan, None, None, &mut budget, &mut fuel, &mut fault, |ctx| {
            unsafe {
                let view = &*(*ctx).arrays.add(link.index);
                let last = view.pages.add(1);
                page = ((*last).values, view.len, view.epoch);
            }
            0
        }).unwrap();
        world.array_push(&world.project(&root, Step::Field(0)).unwrap(), Value::Word(7)).unwrap();
        let mut fresh = (ptr::null(), 0);
        world.run_region_v2(&mut plan, None, None, &mut budget, &mut fuel, &mut fault, |ctx| {
            unsafe {
                let view = &*(*ctx).arrays.add(link.index);
                let last = view.pages.add(1);
                fresh = ((*last).values, view.len);
                assert_eq!(*(*last).values.add(25), 89);
                assert_eq!(*(*last).values.add(26), 7);
            }
            0
        }).unwrap();
        assert_eq!(fresh.1, 91);
        assert_eq!(page.1, 90);
        // 新元素落在同一页内时页地址不变，但描述符的长度与见证必须已重发。
        assert_ne!(page.2, 0);
    }

    #[test]
    fn write_backed_array_becomes_writable_after_backup() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(0, Value::Array((0..70).map(Value::Word).collect()))].into()));
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();
        let (mut budget, mut fuel, mut fault) = (8, 5, RegionFaultV2::default());
        world.begin();
        world.run_region_v2(&mut plan, None, None, &mut budget, &mut fuel, &mut fault, |ctx| {
            unsafe {
                // 帧内未备份：共享页只给只读字。
                let page = (*(*ctx).arrays.add(array.index)).pages;
                assert!((*page).words.is_null());
                assert_eq!(*(*page).values, 0);
                assert_eq!(((*ctx).callbacks.array_backup)(ctx, array.index, 0), 0);
                // 备份返回后描述符必须已换成可写页。
                let page = (*(*ctx).arrays.add(array.index)).pages;
                assert!(!(*page).words.is_null());
                (*page).words.write(41);
            }
            0
        }).unwrap();
        let element = world.project(&world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(0)).unwrap(), Step::Index(0)).unwrap();
        assert_eq!(world.read(&element), Ok(Value::Word(41)));
        world.finish(true);
        assert_eq!(world.read(&element), Ok(Value::Word(0)));
    }
}
