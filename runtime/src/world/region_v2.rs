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

/// 追加快路径：`*len < limit` 时下一个元素落在尾页第 `*len % 64` 行，见证和字都可就地写。
#[repr(C)]
struct ArrayTail {
    stamps: *mut Serial,
    words: *mut u64,
    limit: usize,
}

/// 长度是运行时 `Records` 里长度单元的地址，不是副本；区域追加就地加一。
#[repr(C)]
struct ArrayView {
    pages: *const ArrayPageView,
    len: *mut usize,
    epoch: Serial,
    tail: ArrayTail,
}

/// 父行缺失时长度指向它；`limit` 为 0，区域不会写，父检查也会先失败。
static EMPTY_LEN: usize = 0;

impl ArrayView {
    fn empty() -> Self {
        Self { pages: ptr::null(), len: ptr::from_ref(&EMPTY_LEN).cast_mut(), epoch: 0,
            tail: ArrayTail { stamps: ptr::null_mut(), words: ptr::null_mut(), limit: 0 } }
    }
}

struct ArrayLink {
    column: usize,
    offset: usize,
    element: Rc<AbiShape>,
    pages: Vec<ArrayPageView>,
    /// 上次发布页描述符时的（区域代数、父列回滚次数、可否就地写、数组指纹）；判据见 `refresh_arrays`。
    cached: Option<(u64, u64, bool, ArrayTag)>,
    /// 重描述的次数，供测试和计量读。
    describes: u64,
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
    array_push: unsafe extern "C" fn(*const RegionContextV2, usize, *const u64) -> u32,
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
    /// 世界的见证计数器。经世界的原始指针做字段投影取得，入口初次刷新之后和每个回调
    /// 返回之前重写：运行时在其间借过整个世界，旧的派生地址不能沿用。
    witness: *mut Serial,
    sparse: *const c_void,
    lookup: slots::Lookup,
}

impl RegionContextV2 {
    /// 本进程内的 JIT 生成同步标量调用入口时使用。目标地址仅在两次回调之间有效。
    pub const METER_OFFSETS: [usize; 2] = [
        std::mem::offset_of!(Self, budget),
        std::mem::offset_of!(Self, fuel),
    ];

    /// 仅用于同一同步区域中嵌套的原生入口，在不同 ABI 的两本账之间交接。
    ///
    /// # Safety
    /// 当前上下文有效且独占两本账。回调前必须写回，返回后须重新读取。
    #[inline]
    pub unsafe fn meter(context: *const Self) -> [u64; 2] {
        unsafe { [*(*context).budget, *(*context).fuel] }
    }

    /// # Safety
    /// 同 `meter`，不得在宿主仍借用两本账时读写上下文。
    #[inline]
    pub unsafe fn set_meter(context: *const Self, [budget, fuel]: [u64; 2]) {
        unsafe {
            *(*context).budget = budget;
            *(*context).fuel = fuel;
        }
    }
}

static PAGE_CALLBACKS: RegionCallbacksV2 = RegionCallbacksV2 { backup: backup_page, host: None,
    array_backup: backup_array, array_push: push_array };
static HOST_CALLBACKS: RegionCallbacksV2 = RegionCallbacksV2 { backup: backup_page, host: Some(call_host),
    array_backup: backup_array, array_push: push_array };

#[cold]
unsafe extern "C" fn push_array(context: *const RegionContextV2, array: usize, item: *const u64) -> u32 {
    // 父位置已在原位点验过；入口没有跨回调保存借出地址，item 指向区域自己的字槽。
    // 先备份父记录页，再独占数组堆和尾页（满则新建一页），发一个新见证后追加。
    unsafe {
        let state = &mut *(*context).callback_data.cast::<RegionState<'_>>();
        let world = &mut *state.world;
        let link = &(*state.plan).arrays.as_slice()[array];
        let width = link.element.cells;
        let item = if width == 0 { &[][..] } else { std::slice::from_raw_parts(item, width) };
        let stamp = fresh(&mut world.numbers.witness);
        world.region_pushes += 1;
        let Page::Rows(rows) = world.pages.edit_existing(PageKey::Column(link.column, 0)) else { unreachable!() };
        rows[0].as_mut().unwrap().data.push_record_array(link.offset, width, item, stamp);
        state.refresh_arrays(context.cast_mut(), Some(link.column));
        state.publish_witness(context.cast_mut());
    }
    0
}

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
        state.publish_witness(context.cast_mut());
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
            // 这里直接重借物理页，不经过 mark。其他计划也须重新核对父页可写性。
            if directory.has_arrays { fresh(&mut cache.array_revision); }
            directory.publish(number, Some(resident));
            if (*state.plan).arrays.iter().any(|link| link.column == column) {
                state.refresh_arrays(context.cast_mut(), Some(column));
            }
        }
        state.publish_witness(context.cast_mut());
        0
    }
}

/// 保留 21–36 给查询、资源、数组和解释器调用。生成器和回调共用这些编号。
pub const REGION_TEXT_LEN: u32 = 37;
pub const REGION_TEXT_TAKE: u32 = 38;
pub const REGION_TEXT_DROP: u32 = 39;
pub const REGION_TEXT_CONTAINS: u32 = 40;
pub const REGION_MAP_HAS: u32 = 41;
// 带位置见证的只读访问和编辑；只有后者会使区域缓存失效。
pub const REGION_INSPECT: u32 = 42;
pub const REGION_EDIT: u32 = 43;

/// 只读操作号：这些宿主操作不改变世界、游标和两本账，回调返回后无需重新发布任何描述符。
/// 11 = 数组或表取长，41 = 表键存在性探测。
/// 17 = 文本相等比较，18 = 文本拼接，19 = 数值格式化，20 = 外部函数调用（只收到参数，不收到世界），
/// 26 = 取本段可见的事件，28、29 = 文本与码点数组互换，32 = 取得嵌套数组的一页只读地址（见 `native/src/program/run.rs`
/// 的 `callback` 分派与 `n3.h` 的宿主回调说明）。37–40 只读文本。新增操作号时必须重新审一遍这里。
/// 桥借过整个世界，所以即使不刷新，见证计数器的地址也要重新派生。
pub fn region_v2_reads_only(operation: u32) -> bool {
    matches!(operation, 11 | 17..=20 | 26 | 28 | 29 | 32 | REGION_TEXT_LEN | REGION_TEXT_TAKE | REGION_TEXT_DROP | REGION_TEXT_CONTAINS | REGION_MAP_HAS | REGION_INSPECT)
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
        if region_v2_reads_only(operation) {
            state.publish_witness(context);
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
    readonly_revision: Option<u64>,
    /// 完整发布过的数组读地址。即使父页已脏，快照共享变化也只影响写权限。
    read_revision: Option<u64>,
}

impl RegionPlanV2 {
    /// 本计划里这个数组的描述符被重描述了几次。
    pub fn array_describes(&self, array: RegionArrayV2) -> u64 { self.arrays[array.index].describes }

    /// 链接相同、发布状态从头开始的另一份计划。区域里重入另一个区域时两层各用一份，
    /// 内层不改外层已交给生成代码的描述符；同一字段和数组在两份计划里编号相同。
    pub fn fork(&self) -> Self {
        Self { world: self.world.clone(), linked: self.linked.clone(), linked_pending: true, cache_epoch: None,
            query: None, query_recheck: false, query_columns: 0, required: Vec::new(), without: Vec::new(), optional: Vec::new(),
            arrays: self.arrays.iter().map(|link| ArrayLink { column: link.column, offset: link.offset,
                element: link.element.clone(), pages: Vec::new(), cached: None, describes: 0 }).collect(),
            array_views: Vec::new(), readonly_revision: None, read_revision: None }
    }
}

/// 生成代码里 `n3_region_v2_host` 的 Rust 写法，供宿主自己写的入口使用。
///
/// # Safety
/// `context` 来自当前同步入口，且该入口启用了宿主桥；操作包按桥的约定填好。
pub unsafe fn region_v2_host(context: *const RegionContextV2, operation: u32, operands: *mut c_void) -> u32 {
    unsafe { ((*context).callbacks.host.expect("区域入口没有宿主桥"))(context, operation, operands) }
}

/// 世界独占；目录中的地址不跨回调交给生成代码保存。
#[derive(Default)]
pub(super) struct RegionCache {
    columns: Vec<RegionColumnV2>,
    directories: Vec<RegionDirectory>,
    pending: Vec<(usize, usize)>,
    slot_epoch: u64,
    /// 任何已发布数组的父列被重借时递增。同一世界的所有计划共用。
    array_revision: u64,
    /// 每列被回滚恢复的次数。回滚把父行倒回旧堆，帧序号也随之倒回，同样的编辑可能在
    /// 同一地址上重建出指纹相同的堆；数组描述符的缓存键带上它，恢复过的列必定重描述。
    restores: Vec<u64>,
}

#[derive(Default)]
struct RegionDirectory {
    access: ColumnAccess,
    has_arrays: bool,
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
            without: Vec::new(), optional: Vec::new(), arrays: Vec::new(), array_views: Vec::new(),
            readonly_revision: None, read_revision: None }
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
                plan.arrays.push(ArrayLink { column, offset: path.offset, element: element.clone(), pages: Vec::new(),
                    cached: None, describes: 0 });
                plan.arrays.len() - 1
            });
        // 重新链接（例如恢复快照后复用计划）必须重描述，旧页地址不再可信。
        plan.arrays[index].cached = None;
        plan.readonly_revision = None;
        plan.read_revision = None;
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
    /// 桥不得借助别名访问世界或账本，替换世界、变更会话布局、
    /// 开始或结束事务、挂起或跨边界展开。桥可以同步进入另一个区域，但要用另一份计划（见 `RegionPlanV2::fork`），
    /// 并且在那次进入期间不碰自己收到的借用。
    /// 只可在桥的调用期间使用桥收到的借用；运行时不借用任何其他引擎状态。
    pub unsafe fn with_region_v2_host(&mut self, plan: &mut RegionPlanV2, cursor: &mut Option<Cursor>,
        budget: &mut u64, fuel: &mut u64, fault: &mut RegionFaultV2, entry: RegionEntryV2,
        data: *mut c_void, host: impl FnMut(&mut Fast, &mut Option<Cursor>, &mut u64, &mut u64, &mut RegionFaultV2, u32, *mut c_void) -> u32,
    ) -> Result<u32> {
        unsafe { self.with_region_v2_host_access(plan, cursor, budget, fuel, fault, entry, data, false, host) }
    }

    /// 同 `with_region_v2_host`，允许只读数组的入口复用已发布的读视图。
    ///
    /// # Safety
    /// 除普通区域协议外，`reads_arrays_only` 为真时入口及其所有同步被调者不得使用数组页
    /// 的写指针或尾页追加描述符。数组的宿主编辑仍须经世界接口，回调后照常刷新。
    pub unsafe fn with_region_v2_host_access(&mut self, plan: &mut RegionPlanV2, cursor: &mut Option<Cursor>,
        budget: &mut u64, fuel: &mut u64, fault: &mut RegionFaultV2, entry: RegionEntryV2,
        data: *mut c_void, reads_arrays_only: bool,
        mut host: impl FnMut(&mut Fast, &mut Option<Cursor>, &mut u64, &mut u64, &mut RegionFaultV2, u32, *mut c_void) -> u32,
    ) -> Result<u32> {
        let slot = ptr::from_mut(cursor);
        // 绑定保存同一帧槽的裸指针；发布只短借槽内当前游标。
        let cursor = unsafe { (&mut *slot).as_mut() };
        self.enter_region_v2(plan, cursor, Some(HostBinding { cursor: slot, handle: &mut host }), reads_arrays_only,
            budget, fuel, fault, |context| entry(context, data))
    }

    fn run_region_v2(&mut self, plan: &mut RegionPlanV2, cursor: Option<&mut Cursor>, host: Option<HostBinding<'_>>,
        budget: &mut u64, fuel: &mut u64, fault: &mut RegionFaultV2,
        entry: impl FnOnce(*mut RegionContextV2) -> u32) -> Result<u32> {
        self.enter_region_v2(plan, cursor, host, false, budget, fuel, fault, entry)
    }

    fn enter_region_v2(&mut self, plan: &mut RegionPlanV2, cursor: Option<&mut Cursor>, host: Option<HostBinding<'_>>,
        reads_arrays_only: bool, budget: &mut u64, fuel: &mut u64, fault: &mut RegionFaultV2,
        entry: impl FnOnce(*mut RegionContextV2) -> u32) -> Result<u32> {
        if !Rc::ptr_eq(&plan.world, &self.query_world) { return Err(InvalidLocation); }
        *fault = RegionFaultV2::default();
        let callbacks = if host.is_some() { &HOST_CALLBACKS } else { &PAGE_CALLBACKS };
        let mut state = RegionState { world: self, plan, host, slot_epoch: None, candidates: None };
        let mut context = RegionContextV2 { columns: ptr::null(), owners: ptr::null(), slots: 0, rows: ptr::null(), births: 0,
            budget, fuel, callback_data: ptr::from_mut(&mut state).cast(), fault, candidates: ptr::null(),
            candidate_words: 0, next: ptr::null_mut(), required: ptr::null(), without: ptr::null(), optional: ptr::null(),
            required_count: 0, without_count: 0, optional_count: 0, recheck: 0, callbacks, arrays: ptr::null(),
            witness: ptr::null_mut(), sparse: ptr::null(), lookup: slots::lookup };
        let context = &raw mut context;
        // 同步调用期间只发布裸指针；入口返回前，原始世界、计划和帧槽不会被外部再借用。
        unsafe {
            let state = &mut *(*context).callback_data.cast::<RegionState<'_>>();
            if !reads_arrays_only || cursor.is_some() || !state.publish_ready(context) {
                state.refresh(context, cursor, true);
            }
        }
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
                    // 定长资源整列只可能有第零行，其余目录项自创建起一直为空。
                    let slots = if resident.flat_resource { 1 } else { ROWS };
                    indirect.stamps[..slots].fill(0);
                    if self.access == ColumnAccess::Words {
                        indirect.words[..slots].fill(ptr::null_mut());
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
        if directory.has_arrays { fresh(&mut self.array_revision); }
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
    /// 无游标的新入口。目录无待发布页、计划和世界未换代时，直接借本次调用的目录基址。
    /// 父列重借（含备份、回滚）推进数组代数。快照共享不会换读地址，但可能撤销写权限，
    /// 所以脏父页的读视图只用于不使用写指针和尾页描述符的入口。
    #[inline]
    unsafe fn publish_ready(&mut self, context: *mut RegionContextV2) -> bool {
        let (world, plan) = unsafe { (&*self.world, &*self.plan) };
        let now = &world.pages.now;
        let Some(cache) = &now.region else { return false };
        if plan.linked_pending || plan.cache_epoch != Some(now.region_epoch) || plan.query.is_some()
            || cache.columns.len() != now.components.len() || !cache.pending.is_empty()
        {
            return false;
        }
        let ctx = unsafe { &mut *context };
        if !plan.arrays.is_empty() {
            if plan.read_revision != Some(cache.array_revision) { return false; }
            ctx.arrays = plan.array_views.as_ptr();
        }
        ctx.columns = cache.columns.as_ptr();
        ctx.required = plan.required.as_ptr();
        ctx.without = plan.without.as_ptr();
        ctx.optional = plan.optional.as_ptr();
        ctx.owners = world.slots.owners.as_ptr();
        ctx.slots = world.slots.owners.len();
        ctx.rows = world.slots.rows.as_ptr();
        ctx.births = world.slots.rows.len();
        ctx.sparse = world.slots.overflow();
        self.slot_epoch = Some(cache.slot_epoch);
        unsafe { self.publish_witness(context); }
        true
    }

    // 运行时独占世界。共享堆或共享记录页只发布见证；先备份并分离才能发布写指针。
    // 重借父行可能使内联字槽的旧裸指针失效，发布数组后同步重发这些父页。
    //
    // 跳过判据：`describe_record_array` 交付的是每页的（见证、可写字、只读字）三个地址、
    // 长度单元的地址、容器代数和尾页（可写见证、可写字、追加上界）。它们的全部输入是：
    // 父记录页的行 0 载荷（含堆句柄与容器代数）、记录页自己的结构（页地址、页数）、各页与
    // 堆的独占，以及"可否就地写"（`!active || 父页脏`）。`ArrayTag` 是堆与结构的指纹：
    // 结构代数取自线程内单调计数器，改结构的路径和克隆（原件也换）都取新值，从不重复；
    // `unique`、`tail_unique` 覆盖堆和尾页重新独占。键另带可否就地写、区域代数和父列被
    // 回滚恢复的次数。长度以地址交付，区域就地追加不改变描述内容。
    // 因此键相同即描述符逐字节不变，可整段跳过。
    unsafe fn refresh_arrays(&mut self, context: *mut RegionContextV2, column: Option<usize>) {
        let (world, plan, context) = unsafe { (&mut *self.world, &mut *self.plan, &mut *context) };
        if plan.arrays.is_empty() { return; }
        let active = world.pages.active;
        let now = &mut world.pages.now;
        let epoch = now.region_epoch;
        // 帧内父页全都未备份时，视图没有写指针和可追加尾页。快照共享或释放只改变
        // 独占性，不会使这些只读地址失效。父页重借、备份和回滚推进世界代数；整份
        // 恢复和重新链接则清掉计划上的记录。局部刷新不能为其他列背书。
        let mut readonly = active && column.is_none();
        if readonly && plan.readonly_revision == Some(now.region.as_ref().unwrap().array_revision) {
            context.arrays = plan.array_views.as_ptr();
            return;
        }
        plan.readonly_revision = None;
        plan.read_revision = None;
        plan.array_views.resize_with(plan.arrays.len(), ArrayView::empty);
        let mut any = false;
        for (link, view) in plan.arrays.iter_mut().zip(&mut plan.array_views) {
            if column.is_some_and(|column| column != link.column) { continue; }
            now.region.as_mut().unwrap().directories[link.column].has_arrays = true;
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
            readonly &= matches!(tag, Some((_, _, false, _)));
            if tag.is_some() && link.cached == tag {
                continue;
            }
            link.cached = tag;
            link.describes += 1;
            world.region_describes += 1;
            any = true;
            link.pages.clear();
            *view = match now.component_mut(link.column, 0) {
                Some(ResidentPage { rows: Page::Rows(rows), dirty, .. }) => {
                    let described = rows[0].as_mut().unwrap().data.describe_record_array(link.offset, !active || *dirty,
                        |stamps, words, values| link.pages.push(ArrayPageView { stamps, words, values }));
                    ArrayView { pages: link.pages.as_ptr(), len: described.len, epoch: described.epoch,
                        tail: ArrayTail { stamps: described.tail_stamps, words: described.tail_words, limit: described.limit } }
                }
                None => ArrayView::empty(),
                Some(_) => unreachable!(),
            };
        }
        // 没有任何数组重描述时，页目录也没有新页需要发布：两者由同一批脏页驱动。
        if any {
            let cache = now.region.as_mut().unwrap();
            cache.publish_pending(&mut now.components);
        }
        if column.is_none() {
            plan.read_revision = Some(now.region.as_ref().unwrap().array_revision);
            if readonly { plan.readonly_revision = plan.read_revision; }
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
            plan.readonly_revision = None;
            plan.read_revision = None;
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
            context.sparse = world.slots.overflow();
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
        unsafe {
            self.refresh_arrays(ptr::from_mut(context), None);
            self.publish_witness(ptr::from_mut(context));
        }
    }

    /// 见证计数器的地址经世界的原始指针做字段投影，不经任何 `&mut Fast`；运行时每次借过
    /// 整个世界之后（初次刷新、每个回调返回前）都重写，旧的派生地址不沿用。
    unsafe fn publish_witness(&self, context: *mut RegionContextV2) {
        unsafe { (*context).witness = &raw mut (*self.world).numbers.witness; }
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
                assert_eq!(*(*view).len, 65);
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
                assert_eq!(*view.len, 66);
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
                assert_eq!(*view.len, 65);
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
                assert_eq!(*view.len, 70);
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
                assert_eq!(*(*(*ctx).arrays.add(res_arr.index)).len, 71);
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
                assert_eq!(*view.len, 70);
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
                seen.1 = *view.len;
                for page in 0..(*view.len).div_ceil(ROWS) {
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
                assert_eq!(*view.len, 70);
                first = (view.pages as *const _, *view.len, view.epoch);
            }
            0
        }).unwrap();
        world.run_region_v2(&mut plan, None, None, &mut budget, &mut fuel, &mut fault, |ctx| {
            unsafe {
                let view = &*(*ctx).arrays.add(array.index);
                assert_eq!((view.pages as *const _, *view.len, view.epoch), first);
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
                unsafe { seen.push(*(*(*ctx).arrays.add(index)).len); }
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
                page = ((*last).values, *view.len, view.epoch);
            }
            0
        }).unwrap();
        world.array_push(&world.project(&root, Step::Field(0)).unwrap(), Value::Word(7)).unwrap();
        let mut fresh = (ptr::null(), 0);
        world.run_region_v2(&mut plan, None, None, &mut budget, &mut fuel, &mut fault, |ctx| {
            unsafe {
                let view = &*(*ctx).arrays.add(link.index);
                let last = view.pages.add(1);
                fresh = ((*last).values, *view.len);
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

    /// 与 `n3.h` 的 `n3_region_v2_array_push` 逐句对应的 Rust 辅助函数。
    /// 保持原始指针传入回调，不经 `&RegionContextV2` 冻结上下文。
    unsafe fn region_push(ctx: *mut RegionContextV2, array: RegionArrayV2, item: &[u64]) -> u32 {
        unsafe {
            let column = (*ctx).columns.add(array.column);
            if (*column).count == 0 || (*(*column).pages).stamps.is_null() || *(*(*column).pages).stamps != 1 { return 1; }
            let view = (*ctx).arrays.add(array.index);
            let at = *(*view).len;
            if at >= (*view).tail.limit {
                let ptr = if array.width == 0 { ptr::null() } else { item.as_ptr() };
                return ((*ctx).callbacks.array_push)(ctx.cast_const(), array.index, ptr);
            }
            let row = at % ROWS;
            if array.width > 0 {
                let target = (*view).tail.words.add(row * array.width);
                for (word, &value) in item.iter().enumerate() {
                    target.add(word).write(value);
                }
            }
            let witness = (*ctx).witness;
            *witness += 1;
            (*view).tail.stamps.add(row).write(*witness);
            *(*view).len = at + 1;
            0
        }
    }

    /// 与 `n3.h` 的 `n3_region_v2_array_len` 逐句对应。
    unsafe fn region_len(ctx: *mut RegionContextV2, array: RegionArrayV2, out: &mut usize) -> u32 {
        unsafe {
            let column = (*ctx).columns.add(array.column);
            if (*column).count == 0 || (*(*column).pages).stamps.is_null() || *(*(*column).pages).stamps != 1 { return 1; }
            *out = *(*(*ctx).arrays.add(array.index)).len;
            0
        }
    }

    unsafe fn region_array_index(ctx: *mut RegionContextV2, array: RegionArrayV2, index: usize) -> Option<(usize, Serial, Serial)> {
        unsafe {
            let column = (*ctx).columns.add(array.column);
            if (*column).count == 0 || (*(*column).pages).stamps.is_null() || *(*(*column).pages).stamps != 1 { return None; }
            let view = (*ctx).arrays.add(array.index);
            if index >= *(*view).len { return None; }
            let stamp = *(*(*view).pages.add(index / ROWS)).stamps.add(index % ROWS);
            Some((index, (*view).epoch, stamp))
        }
    }

    unsafe fn region_check_element(ctx: *mut RegionContextV2, array: RegionArrayV2, elem: (usize, Serial, Serial)) -> bool {
        unsafe {
            let column = (*ctx).columns.add(array.column);
            if (*column).count == 0 || (*(*column).pages).stamps.is_null() || *(*(*column).pages).stamps != 1 { return false; }
            let view = (*ctx).arrays.add(array.index);
            if elem.1 != (*view).epoch || elem.0 >= *(*view).len { return false; }
            *(*(*view).pages.add(elem.0 / ROWS)).stamps.add(elem.0 % ROWS) == elem.2
        }
    }

    /// 完整读取视图的各页地址、长度指针、当前长度、容器代数与尾页描述，用于与全新计划比对。
    #[derive(Debug, PartialEq, Eq)]
    struct ObservedArray {
        pages: Vec<(usize, usize, usize)>,
        len_addr: usize,
        len: usize,
        epoch: Serial,
        tail_stamps: usize,
        tail_words: usize,
        tail_limit: usize,
    }

    fn observe_array_descriptor(world: &mut Fast, plan: &mut RegionPlanV2, index: usize) -> ObservedArray {
        let mut out = None;
        world.run_region_v2(plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| {
            unsafe {
                let view = &*(*ctx).arrays.add(index);
                let len = *view.len;
                let mut pages = Vec::new();
                for number in 0..len.div_ceil(ROWS) {
                    let page = &*view.pages.add(number);
                    pages.push((page.stamps.addr(), page.words.addr(), page.values.addr()));
                }
                out = Some(ObservedArray {
                    pages,
                    len_addr: view.len.addr(),
                    len,
                    epoch: view.epoch,
                    tail_stamps: view.tail.stamps.addr(),
                    tail_words: view.tail.words.addr(),
                    tail_limit: view.tail.limit,
                });
            }
            0
        }).unwrap();
        out.unwrap()
    }

    fn assert_full_descriptor_matches_fresh(world: &mut Fast, plan: &mut RegionPlanV2, index: usize, resource: Id, path: &[Id]) {
        let cached = observe_array_descriptor(world, plan, index);
        let mut fresh = world.region_plan_v2();
        let link = world.link_region_array_v2(&mut fresh, resource, path).unwrap();
        let truth = observe_array_descriptor(world, &mut fresh, link.index);
        assert_eq!(cached, truth, "缓存的数组描述符（含尾页）与新计划不一致");
    }

    #[test]
    fn repeated_read_entries_keep_snapshot_writes_and_rollback_isolated() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration { base: Layout::Array(Box::new(Layout::Word)), extensions: vec![] });
        let place = world.resource(0, &Value::Array(vec![Value::Word(7)]));
        let first = world.project(&place, Step::Index(0)).unwrap();
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[]).unwrap();
        let read = |world: &mut Fast, plan: &mut RegionPlanV2| {
            let mut word = 0;
            world.enter_region_v2(plan, None, None, true, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
                assert!(region_array_index(ctx, array, 0).is_some());
                word = *(*(*(*ctx).arrays.add(array.index)).pages).values;
                0
            }).unwrap();
            word
        };
        world.begin();
        world.store_place_word(&first, 19).unwrap();
        assert_eq!(read(&mut world, &mut plan), 19);
        let describes = plan.array_describes(array);
        let snapshot = world.snapshot(&place).unwrap();
        // 堆从独占变成共享，读地址仍可用，但下一次可写入口必须先撤销写权限。
        assert_eq!(read(&mut world, &mut plan), 19);
        assert_eq!(plan.array_describes(array), describes);
        assert_full_descriptor_matches_fresh(&mut world, &mut plan, array.index, 0, &[]);
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            assert_eq!(region_push(ctx, array, &[31]), 0);
            0
        }).unwrap();
        assert_eq!(snapshot.read(&[]).unwrap(), Value::Array(vec![Value::Word(19)]));
        assert_eq!(world.collection_len(&place), Ok(2));
        world.store_place_word(&first, 23).unwrap();
        assert_eq!(read(&mut world, &mut plan), 23);
        world.finish(true);
        assert_eq!(read(&mut world, &mut plan), 7);
        assert_eq!(world.collection_len(&place), Ok(1));
    }

    /// 帧内从空数组追加 200 个：慢路径恰好 4 次，见证逐个连续新发，读回准确；回滚归零。
    #[test]
    fn array_push_in_frame_allocates_pages_and_rolls_back() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![
                (1, Layout::Array(Box::new(Layout::Record(vec![(2, Layout::Word), (3, Layout::Word)])))),
            ]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(1, Value::Array(vec![]))].into()));
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[1]).unwrap();
        let place = world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(1)).unwrap();

        world.begin();
        let start_pushes = world.region_counts().array_pushes;
        let start_witness = world.numbers.witness;
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            let mut len = 99;
            assert_eq!(region_len(ctx, array, &mut len), 0);
            assert_eq!(len, 0);
            for i in 0..200u64 {
                assert_eq!(region_push(ctx, array, &[i, 1000 + i]), 0);
            }
            assert_eq!(region_len(ctx, array, &mut len), 0);
            assert_eq!(len, 200);
            for i in 0..200usize {
                let (_, _, stamp) = region_array_index(ctx, array, i).unwrap();
                assert_eq!(stamp, start_witness + 1 + i as u64);
                let page = &*(*(*ctx).arrays.add(array.index)).pages.add(i / ROWS);
                let words = page.values.add((i % ROWS) * 2);
                assert_eq!((*words, *words.add(1)), (i as u64, 1000 + i as u64));
            }
            assert_eq!(*(*ctx).witness, start_witness + 200);
            0
        }).unwrap();
        assert_eq!(world.region_counts().array_pushes - start_pushes, 4);
        assert_eq!(world.collection_len(&place), Ok(200));
        world.finish(true);
        assert_eq!(world.collection_len(&place), Ok(0));
        assert_eq!(world.numbers.witness, start_witness);
    }

    /// 弹出末尾再追加、弹到整页为空再追加：旧位置均失效，摘页后首追加走慢路径，回滚全部还原。
    #[test]
    fn array_push_after_pop_and_page_edge_preserves_invalidations() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(1, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(1, Value::Array((0..200).map(Value::Word).collect()))].into()));
        let place = world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(1)).unwrap();
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[1]).unwrap();
        let mut committed_stamps = Vec::new();
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            for i in 0..200 { committed_stamps.push(region_array_index(ctx, array, i).unwrap().2); }
            0
        }).unwrap();

        let mut bridge = |world: &mut Fast, _: &mut Option<Cursor>, _: &mut u64, _: &mut u64,
            _: &mut RegionFaultV2, op: u32, _: *mut c_void| {
            let idx = op as i32;
            world.edit(&place, &Edit::Erase(idx)).unwrap();
            0
        };
        world.begin();
        let mut cursor = None;
        world.run_region_v2(&mut plan, None, Some(HostBinding { cursor: &raw mut cursor, handle: &mut bridge }),
            &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
                let first = region_array_index(ctx, array, 0).unwrap();
                let last = region_array_index(ctx, array, 199).unwrap();
                assert_eq!(call_host(ctx, 199, ptr::null_mut()), 0);
                assert!(!region_check_element(ctx, array, last));
                assert_eq!(region_push(ctx, array, &[777]), 0);
                assert!(!region_check_element(ctx, array, last));
                assert_ne!(region_array_index(ctx, array, 199).unwrap().2, last.2);
                assert!(region_check_element(ctx, array, first));
                0
            }).unwrap();
        world.finish(true);

        // 连续弹到 192（整页为空并摘页），下一次追加走慢路径，再下一次走快路径。
        world.begin();
        let mut slow_before = 0;
        let mut slow_after_first = 0;
        let mut slow_after_second = 0;
        let mut cursor = None;
        world.run_region_v2(&mut plan, None, Some(HostBinding { cursor: &raw mut cursor, handle: &mut bridge }),
            &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
                let edge = region_array_index(ctx, array, 192).unwrap();
                for i in (192..=199).rev() {
                    assert_eq!(call_host(ctx, i, ptr::null_mut()), 0);
                }
                let mut len = 0;
                assert_eq!(region_len(ctx, array, &mut len), 0);
                assert_eq!(len, 192);
                assert!((*(*ctx).arrays.add(array.index)).tail.limit <= 192);
                let state = &*(*ctx).callback_data.cast::<RegionState<'_>>();
                slow_before = (*state.world).region_counts().array_pushes;
                assert_eq!(region_push(ctx, array, &[888]), 0);
                slow_after_first = (*state.world).region_counts().array_pushes;
                assert!(!region_check_element(ctx, array, edge));
                assert_eq!(region_push(ctx, array, &[889]), 0);
                slow_after_second = (*state.world).region_counts().array_pushes;
                0
            }).unwrap();
        assert_eq!(slow_after_first, slow_before + 1);
        assert_eq!(slow_after_second, slow_after_first);
        world.finish(true);

        let mut restored_stamps = Vec::new();
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            let mut len = 0;
            assert_eq!(region_len(ctx, array, &mut len), 0);
            assert_eq!(len, 200);
            for i in 0..200 { restored_stamps.push(region_array_index(ctx, array, i).unwrap().2); }
            0
        }).unwrap();
        assert_eq!(restored_stamps, committed_stamps);
    }

    /// 追加 70 个以后区域报故障，外壳回滚后长度与见证全部恢复。
    #[test]
    fn array_push_then_region_fault_rolls_back() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(1, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(1, Value::Array((0..10).map(Value::Word).collect()))].into()));
        let place = world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(1)).unwrap();
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[1]).unwrap();
        let mut fault = RegionFaultV2::default();
        world.begin();
        let status = world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut fault, |ctx| unsafe {
            for i in 0..70u64 { assert_eq!(region_push(ctx, array, &[100 + i]), 0); }
            *(*ctx).fault = RegionFaultV2 { site: 4242, operation: 2, kind: 1 };
            REGION_V2_FAULT
        }).unwrap();
        assert_eq!(status, REGION_V2_FAULT);
        assert_eq!(fault, RegionFaultV2 { site: 4242, operation: 2, kind: 1 });
        world.finish(true);
        assert_eq!(world.collection_len(&place), Ok(10));
    }

    /// 帧外可写尾页在进帧后撤销；首次追加走慢路径换址，旧尾页不被写，回滚原样。
    #[test]
    fn array_push_revokes_fast_path_on_frame_begin() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(0, Value::Array((0..5).map(Value::Word).collect()))].into()));
        let place = world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(0)).unwrap();
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();

        let mut old_tail = ptr::null_mut();
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            let view = &*(*ctx).arrays.add(array.index);
            assert_eq!(view.tail.limit, ROWS);
            old_tail = view.tail.words;
            0
        }).unwrap();

        world.begin();
        let before = world.region_counts().array_pushes;
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            let view = &*(*ctx).arrays.add(array.index);
            assert_eq!(view.tail.limit, 0);
            assert_eq!(region_push(ctx, array, &[50]), 0);
            let view = &*(*ctx).arrays.add(array.index);
            assert_ne!(view.tail.words, old_tail);
            assert_eq!(view.tail.limit, ROWS);
            for i in 1..6u64 { assert_eq!(region_push(ctx, array, &[50 + i]), 0); }
            0
        }).unwrap();
        assert_eq!(world.region_counts().array_pushes - before, 1);
        world.finish(true);
        assert_eq!(world.read(&place), Ok(Value::Array((0..5).map(Value::Word).collect())));
    }

    /// 尾页写满后再追加会换到新尾页；帧内写时复制跨页后回滚，旧页内容不变。
    #[test]
    fn array_push_across_page_boundary_moves_tail_and_rolls_back() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(0, Value::Array((0..64).map(Value::Word).collect()))].into()));
        let place = world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(0)).unwrap();
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();

        let mut page0_tail = ptr::null_mut();
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            let view = &*(*ctx).arrays.add(array.index);
            assert_eq!(*view.len, 64);
            assert_eq!(view.tail.limit, 64);
            page0_tail = view.tail.words;
            0
        }).unwrap();

        world.begin();
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            assert_eq!(region_push(ctx, array, &[6400]), 0);
            let view = &*(*ctx).arrays.add(array.index);
            assert_eq!(*view.len, 65);
            assert_eq!(view.tail.limit, 128);
            assert_ne!(view.tail.words, page0_tail);
            assert_eq!(*(*view.pages.add(1)).values, 6400);
            assert_eq!(*(*view.pages).values.add(63), 63);
            0
        }).unwrap();
        world.finish(true);
        assert_eq!(world.read(&place), Ok(Value::Array((0..64).map(Value::Word).collect())));
    }

    /// 回调中宿主末尾追加、头部插入、清空与整值替换与区域追加交错：见证单调，旧位置准确失效，回滚还原。
    #[test]
    fn array_push_interleaved_with_host_edits() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(0, Value::Array((0..4).map(Value::Word).collect()))].into()));
        let place = world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(0)).unwrap();
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();

        let mut bridge = |world: &mut Fast, _: &mut Option<Cursor>, _: &mut u64, _: &mut u64,
            _: &mut RegionFaultV2, op: u32, _: *mut c_void| {
            match op {
                0 => { world.array_push(&place, Value::Word(103)).unwrap(); }
                1 => { world.edit(&place, &Edit::Insert(0, Value::Word(999))).unwrap(); }
                2 => { world.edit(&place, &Edit::Clear).unwrap(); }
                3 => { world.edit(&place, &Edit::Write(Value::Array(vec![Value::Word(1), Value::Word(2)]))).unwrap(); }
                _ => unreachable!(),
            }
            0
        };
        world.begin();
        let mut cursor = None;
        world.run_region_v2(&mut plan, None, Some(HostBinding { cursor: &raw mut cursor, handle: &mut bridge }),
            &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
                let head = region_array_index(ctx, array, 0).unwrap();
                for i in 0..3u64 { assert_eq!(region_push(ctx, array, &[100 + i]), 0); }
                let s_reg = region_array_index(ctx, array, 6).unwrap().2;
                assert_eq!(call_host(ctx, 0, ptr::null_mut()), 0);
                let s_host = region_array_index(ctx, array, 7).unwrap().2;
                assert!(s_host > s_reg);
                assert_eq!(region_push(ctx, array, &[104]), 0);
                let s_after = region_array_index(ctx, array, 8).unwrap().2;
                assert!(s_after > s_host);
                for (offset, expected) in [100u64, 101, 102, 103, 104].into_iter().enumerate() {
                    let page = &*(*(*ctx).arrays.add(array.index)).pages;
                    assert_eq!(*page.values.add(4 + offset), expected);
                }
                // 头部插入
                assert_eq!(call_host(ctx, 1, ptr::null_mut()), 0);
                assert!(!region_check_element(ctx, array, head));
                assert_eq!(region_push(ctx, array, &[105]), 0);
                assert_eq!(*(*(*ctx).arrays.add(array.index)).len, 11);
                // 清空
                let mid = region_array_index(ctx, array, 3).unwrap();
                assert_eq!(call_host(ctx, 2, ptr::null_mut()), 0);
                assert_eq!(*(*(*ctx).arrays.add(array.index)).len, 0);
                assert_eq!(region_push(ctx, array, &[106]), 0);
                assert_eq!(*(*(*ctx).arrays.add(array.index)).len, 1);
                assert!(!region_check_element(ctx, array, mid));
                // 整值替换
                let zero = region_array_index(ctx, array, 0).unwrap();
                let old_epoch = (*(*ctx).arrays.add(array.index)).epoch;
                assert_eq!(call_host(ctx, 3, ptr::null_mut()), 0);
                assert_ne!((*(*ctx).arrays.add(array.index)).epoch, old_epoch);
                assert!(!region_check_element(ctx, array, zero));
                assert_eq!(region_push(ctx, array, &[107]), 0);
                assert_eq!(*(*(*ctx).arrays.add(array.index)).len, 3);
                assert_eq!(*(*(*(*ctx).arrays.add(array.index)).pages).values.add(2), 107);
                0
            }).unwrap();
        world.finish(true);
        assert_eq!(world.read(&place), Ok(Value::Array((0..4).map(Value::Word).collect())));
    }

    /// 同父页标量先触发 backup，随后两个同父页数组交错追加并回到第一个数组继续追加读回，回滚全恢复。
    #[test]
    fn array_push_after_parent_scalar_backup_with_sibling_array() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![
                (0, Layout::Word),
                (1, Layout::Array(Box::new(Layout::Word))),
                (2, Layout::Array(Box::new(Layout::Word))),
            ]),
            extensions: vec![],
        });
        let init = Value::Record([
            (0, Value::Word(7)),
            (1, Value::Array(vec![Value::Word(10)])),
            (2, Value::Array(vec![])),
        ].into());
        let root = world.resource(0, &init);
        let mut plan = world.region_plan_v2();
        let scalar = world.link_region_field_v2(&mut plan, Kind::Resource(0), &[0]).unwrap();
        let first = world.link_region_array_v2(&mut plan, 0, &[1]).unwrap();
        let second = world.link_region_array_v2(&mut plan, 0, &[2]).unwrap();

        world.begin();
        let before_pushes = world.region_counts().array_pushes;
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            assert_eq!(((*ctx).callbacks.backup)(ctx, scalar.column, 0), 0);
            let page = &*(*(*ctx).columns.add(scalar.column)).pages;
            (*page.rows).add(scalar.offset).write(99);
            assert_eq!((*(*ctx).arrays.add(first.index)).tail.limit, 0);
            assert_eq!((*(*ctx).arrays.add(second.index)).tail.limit, 0);
            assert_eq!(region_push(ctx, first, &[11]), 0);
            assert_eq!(region_push(ctx, first, &[12]), 0);
            assert_eq!(region_push(ctx, second, &[20]), 0);
            assert_eq!(region_push(ctx, second, &[21]), 0);
            // 回到第一个数组继续追加并逐个读回。
            assert_eq!(region_push(ctx, first, &[13]), 0);
            assert_eq!(region_push(ctx, first, &[14]), 0);
            let view1 = &*(*ctx).arrays.add(first.index);
            assert_eq!(*view1.len, 5);
            for (i, expected) in [10u64, 11, 12, 13, 14].into_iter().enumerate() {
                assert_eq!(*(*view1.pages).values.add(i), expected);
            }
            let view2 = &*(*ctx).arrays.add(second.index);
            assert_eq!(*view2.len, 2);
            assert_eq!((*(*view2.pages).values, *(*view2.pages).values.add(1)), (20, 21));
            0
        }).unwrap();
        assert_eq!(world.region_counts().array_pushes - before_pushes, 2);
        world.finish(true);
        assert_eq!(world.read(&root), Ok(init));
    }

    /// 父位置缺失（只声明未创建）：追加与取长均报位置失效，见证计数不变、不回调、取长不写输出。
    #[test]
    fn array_push_and_len_on_absent_parent_fail_cleanly() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        let mut plan = world.region_plan_v2();
        let absent = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();
        let before_witness = world.numbers.witness;
        let before_pushes = world.region_counts().array_pushes;
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            let mut out = 12345usize;
            assert_eq!(region_len(ctx, absent, &mut out), 1);
            assert_eq!(out, 12345);
            assert_eq!(region_push(ctx, absent, &[42]), 1);
            assert_eq!(*(*ctx).witness, before_witness);
            0
        }).unwrap();
        assert_eq!(world.numbers.witness, before_witness);
        assert_eq!(world.region_counts().array_pushes, before_pushes);
    }

    /// 零宽元素数组追加 65 个：只发见证、加长度，慢路径恰好 2 次。
    #[test]
    fn array_push_zero_width_elements() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Record(vec![]))))]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(0, Value::Array(vec![]))].into()));
        let mut plan = world.region_plan_v2();
        let units = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();
        assert_eq!(units.width, 0);
        world.begin();
        let before_witness = world.numbers.witness;
        let before_pushes = world.region_counts().array_pushes;
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            for _ in 0..65 { assert_eq!(region_push(ctx, units, &[]), 0); }
            let mut len = 0;
            assert_eq!(region_len(ctx, units, &mut len), 0);
            assert_eq!(len, 65);
            assert_eq!(region_array_index(ctx, units, 64).unwrap().2, before_witness + 65);
            0
        }).unwrap();
        assert_eq!(world.region_counts().array_pushes - before_pushes, 2);
        assert_eq!(world.numbers.witness, before_witness + 65);
        world.finish(true);
    }

    /// 帧外持有快照时追加：第一次走慢路径写时复制，快照不变；快照释放后快路径保持打开。
    #[test]
    fn push_outside_frame_respects_snapshot_sharing() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(0, Value::Array((0..5).map(Value::Word).collect()))].into()));
        let field = world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(0)).unwrap();
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();
        let snapshot = world.snapshot(&field).unwrap();
        let clock = world.numbers.witness;
        let before_pushes = world.region_counts().array_pushes;
        let mut limits = vec![];
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            limits.push((*(*ctx).arrays.add(array.index)).tail.limit);
            for value in 5..9 { assert_eq!(region_push(ctx, array, &[value]), 0); }
            limits.push((*(*ctx).arrays.add(array.index)).tail.limit);
            0
        }).unwrap();
        assert_eq!(limits, [0, ROWS]);
        assert_eq!(world.region_counts().array_pushes - before_pushes, 1);
        assert_eq!(world.numbers.witness, clock + 4);
        assert_eq!(snapshot.read(&[]).unwrap(), Value::Array((0..5).map(Value::Word).collect()));
        assert_eq!(world.read(&field), Ok(Value::Array((0..9).map(Value::Word).collect())));
        drop(snapshot);
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            assert_eq!((*(*ctx).arrays.add(array.index)).tail.limit, ROWS);
            0
        }).unwrap();
    }

    /// 同一帧追加两遍各自回滚：两遍发出的 70 个见证号逐个相同，回滚后长度为 0。
    #[test]
    fn rollback_restores_witness_clock_and_length() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(0, Value::Array(vec![]))].into()));
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();
        let mut runs = vec![];
        for _ in 0..2 {
            world.begin();
            let mut stamps = vec![];
            world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
                for value in 0..70 { assert_eq!(region_push(ctx, array, &[value]), 0); }
                for i in 0..70 { stamps.push(region_array_index(ctx, array, i).unwrap().2); }
                0
            }).unwrap();
            world.finish(true);
            runs.push(stamps);
        }
        assert_eq!(runs[0], runs[1]);
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            assert_eq!(*(*(*ctx).arrays.add(array.index)).len, 0);
            0
        }).unwrap();
    }

    /// 回滚后占住同尺寸分配块再重做同样的区域追加：缓存描述符（含尾页）必须与新计划一致。
    #[test]
    fn rollback_with_allocation_blockers_redescribes_push_tail() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(0, Value::Array((0..70).map(Value::Word).collect()))].into()));
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();

        world.begin();
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            assert_eq!(region_push(ctx, array, &[7]), 0);
            0
        }).unwrap();
        let first_tag = plan.arrays[array.index].cached;
        world.finish(true);

        let blockers: Vec<Vec<u8>> = [std::mem::size_of::<crate::record_page::RecordPage<crate::packed::Packed>>(), ROWS * 8]
            .into_iter()
            .flat_map(|size| (0..8).map(move |_| vec![0u8; size]))
            .collect();

        world.begin();
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            assert_eq!(region_push(ctx, array, &[7]), 0);
            0
        }).unwrap();
        assert_ne!(plan.arrays[array.index].cached, first_tag);
        assert_full_descriptor_matches_fresh(&mut world, &mut plan, array.index, 0, &[0]);
        world.finish(true);
        drop(blockers);
    }

    /// 无关列回滚不应导致数组重描述；被恢复的列必定重描述。
    #[test]
    fn unrelated_rollback_keeps_array_descriptors() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        world.declare(Kind::Resource(1), &Declaration { base: Layout::Word, extensions: vec![] });
        world.resource(0, &Value::Record([(0, Value::Array((0..200).map(Value::Word).collect()))].into()));
        let other = world.resource(1, &Value::Word(3));
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();
        let enter = |world: &mut Fast, plan: &mut RegionPlanV2| {
            world.run_region_v2(plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |_| 0).unwrap();
        };
        world.begin();
        enter(&mut world, &mut plan);
        let before = plan.array_describes(array);
        let total_before = world.region_counts().array_describes;
        world.store_place_word(&other, 4).unwrap();
        world.finish(true);
        world.begin();
        enter(&mut world, &mut plan);
        assert_eq!(plan.array_describes(array), before, "无关列回滚不应重描述");
        assert_eq!(world.region_counts().array_describes, total_before);
        let field = world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(0)).unwrap();
        world.array_push(&field, Value::Word(9)).unwrap();
        enter(&mut world, &mut plan);
        assert_eq!(plan.array_describes(array), before + 1);
        world.finish(true);
        world.begin();
        enter(&mut world, &mut plan);
        assert_eq!(plan.array_describes(array), before + 2, "被恢复的列必须重描述");
        world.finish(true);
    }

    /// 外层区域经桥进子区域，两份计划链接同一数组；子区域只走快路径时外层不重描述，长度同址。
    #[test]
    fn child_region_fast_pushes_share_length_with_parent() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(0, Value::Array(vec![]))].into()));
        let mut outer = world.region_plan_v2();
        let mut child = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut outer, 0, &[0]).unwrap();
        let inner = world.link_region_array_v2(&mut child, 0, &[0]).unwrap();
        let mut child_saw_limit = 0;
        let mut bridge = |world: &mut Fast, _: &mut Option<Cursor>, budget: &mut u64, fuel: &mut u64,
            fault: &mut RegionFaultV2, _: u32, _: *mut c_void| {
            world.run_region_v2(&mut child, None, None, budget, fuel, fault, |ctx| unsafe {
                child_saw_limit = (*(*ctx).arrays.add(inner.index)).tail.limit;
                for value in 1..10 { assert_eq!(region_push(ctx, inner, &[value]), 0); }
                0
            }).unwrap()
        };
        world.begin();
        let mut cursor = None;
        let mut describes_before = 0;
        let mut describes_after = 0;
        let status = world.run_region_v2(&mut outer, None, Some(HostBinding { cursor: &raw mut cursor, handle: &mut bridge }),
            &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
                assert_eq!(region_push(ctx, array, &[0]), 0);
                let len_ptr = (*(*ctx).arrays.add(array.index)).len;
                let plan_ptr = (*(*ctx).callback_data.cast::<RegionState<'_>>()).plan;
                describes_before = (*plan_ptr).array_describes(array);
                assert_eq!(call_host(ctx, 0, ptr::null_mut()), 0);
                let view = &*(*ctx).arrays.add(array.index);
                assert_eq!(view.len, len_ptr);
                assert_eq!(*view.len, 10);
                describes_after = (*plan_ptr).array_describes(array);
                assert_eq!(region_push(ctx, array, &[10]), 0);
                assert_eq!(*(*(*ctx).arrays.add(array.index)).len, 11);
                0
            });
        assert_eq!(status, Ok(0));
        assert_eq!(child_saw_limit, ROWS);
        assert_eq!(describes_after, describes_before);
        let field = world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(0)).unwrap();
        assert_eq!(world.read(&field), Ok(Value::Array((0..11).map(Value::Word).collect())));
        world.finish(true);
        assert_eq!(world.read(&field), Ok(Value::Array(vec![])));
    }

    /// 父页已保护、堆独占、尾页仍共享：此时 `limit` 必须为 0；首次追加走 1 次慢路径分离尾页后才开快路径。
    /// 覆盖帧内经 `array_backup` 写第 0 页、帧内经宿主写第 0 页、以及帧外持快照写第 0 页三种路径。
    #[test]
    fn protected_unique_heap_with_shared_tail_keeps_limit_zero() {
        let mut world = Fast::default();
        for id in 0..2 {
            world.declare(Kind::Resource(id), &Declaration {
                base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
                extensions: vec![],
            });
            world.resource(id, &Value::Record([(0, Value::Array((0..65).map(Value::Word).collect()))].into()));
        }
        let place = world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(0)).unwrap();
        let copy_place = world.project(&Place { root: Root::Resource(1), path: vec![] }, Step::Field(0)).unwrap();
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();

        // 情形 A：帧内经 array_backup 分离第 0 页，堆独占且父页脏，但尾页仍与撤销账共享。
        world.begin();
        let before = world.region_counts().array_pushes;
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            assert_eq!(((*ctx).callbacks.array_backup)(ctx, array.index, 0), 0);
            let view = &*(*ctx).arrays.add(array.index);
            assert!(!(*view.pages).words.is_null());
            assert!((*view.pages.add(1)).words.is_null());
            assert_eq!(view.tail.limit, 0);
            assert!(view.tail.stamps.is_null() && view.tail.words.is_null());
            (*view.pages).words.write(999);
            // 首次追加必须走 1 次慢路径分离尾页，随后打开 limit = 128。
            assert_eq!(region_push(ctx, array, &[6500]), 0);
            let view = &*(*ctx).arrays.add(array.index);
            assert_eq!(view.tail.limit, 128);
            assert_eq!(region_push(ctx, array, &[6600]), 0);
            0
        }).unwrap();
        assert_eq!(world.region_counts().array_pushes - before, 1);
        world.finish(true);
        assert_eq!(world.read(&place), Ok(Value::Array((0..65).map(Value::Word).collect())));
        assert_eq!(world.project(&place, Step::Index(65)), Err(InvalidLocation));

        // 情形 B：帧内经宿主写 a[0]，再进区域追加。
        world.begin();
        let a0 = world.project(&place, Step::Index(0)).unwrap();
        world.store_place_word(&a0, 888).unwrap();
        let before = world.region_counts().array_pushes;
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            let view = &*(*ctx).arrays.add(array.index);
            assert_eq!(view.tail.limit, 0);
            assert_eq!(region_push(ctx, array, &[6501]), 0);
            assert_eq!((*(*ctx).arrays.add(array.index)).tail.limit, 128);
            assert_eq!(region_push(ctx, array, &[6601]), 0);
            0
        }).unwrap();
        assert_eq!(world.region_counts().array_pushes - before, 1);
        world.finish(true);
        assert_eq!(world.read(&place), Ok(Value::Array((0..65).map(Value::Word).collect())));
        assert_eq!(world.project(&place, Step::Index(65)), Err(InvalidLocation));

        // 情形 C：帧外持快照，先写 a[0] 使堆独占但尾页仍与快照共享。
        let snapshot = world.snapshot(&place).unwrap();
        world.store_place_word(&a0, 777).unwrap();
        let before = world.region_counts().array_pushes;
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            let view = &*(*ctx).arrays.add(array.index);
            assert_eq!(view.tail.limit, 0);
            assert_eq!(region_push(ctx, array, &[6502]), 0);
            assert_eq!((*(*ctx).arrays.add(array.index)).tail.limit, 128);
            assert_eq!(region_push(ctx, array, &[6602]), 0);
            0
        }).unwrap();
        assert_eq!(world.region_counts().array_pushes - before, 1);
        assert_eq!(snapshot.read(&[]).unwrap(), Value::Array((0..65).map(Value::Word).collect()));
        // 将快照写进另一数组，确认快照里尾页下标 65 的见证仍为 0（未越界复活）。
        world.write_snapshot(&copy_place, &snapshot).unwrap();
        assert_eq!(world.project(&copy_place, Step::Index(65)), Err(InvalidLocation));
        assert_eq!(world.read(&world.project(&copy_place, Step::Index(64)).unwrap()), Ok(Value::Word(64)));
    }

    /// 另一数组经快照赋值共享堆后改写非尾页：原数组堆恢复独占但尾页共享，必须重描述且不破坏另一数组。
    #[test]
    fn sibling_cow_on_non_tail_invalidates_tail_and_preserves_other() {
        let mut world = Fast::default();
        for id in 0..2 {
            world.declare(Kind::Resource(id), &Declaration {
                base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
                extensions: vec![],
            });
            world.resource(id, &Value::Record([(0, Value::Array((0..65).map(Value::Word).collect()))].into()));
        }
        let field = |w: &Fast, id| w.project(&Place { root: Root::Resource(id), path: vec![] }, Step::Field(0)).unwrap();
        let (a, b) = (field(&world, 0), field(&world, 1));
        let mut plan = world.region_plan_v2();
        let link = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();
        // 先让 plan 缓存可写描述符（limit = 128）。
        assert_eq!(observe_array_descriptor(&mut world, &mut plan, link.index).tail_limit, 128);
        let describes_before = plan.array_describes(link);

        let snap = world.snapshot(&a).unwrap();
        world.write_snapshot(&b, &snap).unwrap();
        drop(snap);
        let b0 = world.project(&b, Step::Index(0)).unwrap();
        world.store_place_word(&b0, 123).unwrap();

        assert_full_descriptor_matches_fresh(&mut world, &mut plan, link.index, 0, &[0]);
        assert!(plan.array_describes(link) > describes_before);

        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            let view = &*(*ctx).arrays.add(link.index);
            assert_eq!(view.tail.limit, 0);
            assert!((*view.pages.add(1)).words.is_null());
            assert_eq!(region_push(ctx, link, &[7777]), 0);
            // 追加分离尾页后，可直接写 a[64]。
            let page1 = &*(*(*ctx).arrays.add(link.index)).pages.add(1);
            assert!(!page1.words.is_null());
            page1.words.write(8888);
            0
        }).unwrap();

        let b64 = world.project(&b, Step::Index(64)).unwrap();
        assert_eq!(world.read(&b64), Ok(Value::Word(64)));
        assert_eq!(world.collection_len(&b), Ok(65));
        assert_eq!(world.project(&b, Step::Index(65)), Err(InvalidLocation));
    }

    /// 另一数组经快照赋值共享堆后改为追加（分离尾页、非尾页仍共享）：写原数组非尾页必经 array_backup，不破坏对方。
    #[test]
    fn sibling_cow_on_tail_preserves_non_tail_write_barrier() {
        let mut world = Fast::default();
        for id in 0..2 {
            world.declare(Kind::Resource(id), &Declaration {
                base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
                extensions: vec![],
            });
            world.resource(id, &Value::Record([(0, Value::Array((0..65).map(Value::Word).collect()))].into()));
        }
        let field = |w: &Fast, id| w.project(&Place { root: Root::Resource(id), path: vec![] }, Step::Field(0)).unwrap();
        let (a, b) = (field(&world, 0), field(&world, 1));
        let mut plan = world.region_plan_v2();
        let link = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();
        assert_eq!(observe_array_descriptor(&mut world, &mut plan, link.index).tail_limit, 128);

        let snap = world.snapshot(&a).unwrap();
        world.write_snapshot(&b, &snap).unwrap();
        drop(snap);
        // b 追加只分离尾页，第 0 页仍共享。
        world.array_push(&b, Value::Word(999)).unwrap();

        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            let view = &*(*ctx).arrays.add(link.index);
            assert!((*view.pages).words.is_null(), "非尾页仍共享，不得发布可写地址");
            assert_eq!(((*ctx).callbacks.array_backup)(ctx, link.index, 0), 0);
            let page0 = &*(*(*ctx).arrays.add(link.index)).pages;
            page0.words.write(5555);
            0
        }).unwrap();

        let b0 = world.project(&b, Step::Index(0)).unwrap();
        assert_eq!(world.read(&b0), Ok(Value::Word(0)));
        let a0 = world.project(&a, Step::Index(0)).unwrap();
        assert_eq!(world.read(&a0), Ok(Value::Word(5555)));
    }

    /// 持快照时先写第 0 页使尾页共享（limit == 0），释放快照后下一次刷新立即重开快路径，不经回调。
    #[test]
    fn dropping_snapshot_reopens_tail_fast_path_without_callback() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(0, Value::Array((0..65).map(Value::Word).collect()))].into()));
        let place = world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(0)).unwrap();
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();

        let snapshot = world.snapshot(&place).unwrap();
        let a0 = world.project(&place, Step::Index(0)).unwrap();
        world.store_place_word(&a0, 42).unwrap();
        assert_eq!(observe_array_descriptor(&mut world, &mut plan, array.index).tail_limit, 0);

        drop(snapshot);
        let before_pushes = world.region_counts().array_pushes;
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            let view = &*(*ctx).arrays.add(array.index);
            assert_eq!(view.tail.limit, 128, "快照释放后尾页恢复独占，tail_unique 应促成重描述并直接开快路径");
            assert_eq!(region_push(ctx, array, &[6543]), 0);
            0
        }).unwrap();
        assert_eq!(world.region_counts().array_pushes, before_pushes);
        assert_eq!(world.read(&world.project(&place, Step::Index(65)).unwrap()), Ok(Value::Word(6543)));
    }

    /// 独占数组经连续字形态往返，两份计划零回滚交替使用；以及慢路径追加直接落在连续字形态的数组上。
    #[test]
    fn words_round_trip_alternating_plans_and_slow_push_on_words() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Array(Box::new(Layout::Word)),
            extensions: vec![],
        });
        world.resource(0, &Value::Array((0..3).map(Value::Word).collect()));
        let mut plan_a = world.region_plan_v2();
        let mut plan_b = world.region_plan_v2();
        let link_a = world.link_region_array_v2(&mut plan_a, 0, &[]).unwrap();
        let link_b = world.link_region_array_v2(&mut plan_b, 0, &[]).unwrap();

        // 两份计划在零回滚下与 array_words_mut 交替往返。
        for round in 0..3u64 {
            world.direct(Root::Resource(0), None).unwrap().array_words_mut();
            assert_full_descriptor_matches_fresh(&mut world, &mut plan_a, link_a.index, 0, &[]);
            assert_full_descriptor_matches_fresh(&mut world, &mut plan_b, link_b.index, 0, &[]);
            world.run_region_v2(&mut plan_a, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
                assert_eq!(region_push(ctx, link_a, &[100 + round]), 0);
                0
            }).unwrap();
            assert_full_descriptor_matches_fresh(&mut world, &mut plan_b, link_b.index, 0, &[]);
        }

        // 慢路径直接落在 Heap::Words 形态的数组上。
        world.direct(Root::Resource(0), None).unwrap().array_words_mut();
        let stamp = fresh(&mut world.numbers.witness);
        let col = world.pages.column_ids[&(Kind::Resource(0), None)];
        let Page::Rows(rows) = world.pages.edit_existing(PageKey::Column(col, 0)) else { unreachable!() };
        rows[0].as_mut().unwrap().data.push_record_array(0, 1, &[777], stamp);

        let root = Place { root: Root::Resource(0), path: vec![] };
        assert_eq!(world.collection_len(&root), Ok(7));
        let last = world.project(&root, Step::Index(6)).unwrap();
        assert_eq!(world.read(&last), Ok(Value::Word(777)));
        assert_eq!(last.path[0].1.1, stamp);
        assert_full_descriptor_matches_fresh(&mut world, &mut plan_a, link_a.index, 0, &[]);
    }

    /// 扩展侧列上的数组（`column != root_column`）和资源本身即数组（路径为空）：追加、取长、回滚。
    #[test]
    fn extension_side_column_and_root_array_push_and_rollback() {
        let mut world = Fast::default();
        let decl = Declaration {
            base: Layout::Record(vec![(0, Layout::Word)]),
            extensions: vec![(1, Layout::Array(Box::new(Layout::Word)), Value::Array(vec![]))],
        };
        world.declare(Kind::Resource(0), &decl);
        world.declare(Kind::Resource(1), &decl);
        world.declare(Kind::Resource(2), &Declaration {
            base: Layout::Array(Box::new(Layout::Word)),
            extensions: vec![],
        });
        let r0 = world.resource(0, &Value::Record([(0, Value::Word(55))].into()));
        let r2 = world.resource(2, &Value::Array(vec![]));
        let side_place = world.project(&r0, Step::Field(1)).unwrap();
        let base_place = world.project(&r0, Step::Field(0)).unwrap();

        let mut plan = world.region_plan_v2();
        let side_arr = world.link_region_array_v2(&mut plan, 0, &[1]).unwrap();
        let absent_side = world.link_region_array_v2(&mut plan, 1, &[1]).unwrap();
        let root_arr = world.link_region_array_v2(&mut plan, 2, &[]).unwrap();
        assert_ne!(side_arr.column, side_arr.root_column, "扩展侧列必须独立于基列");
        assert_eq!(root_arr.column, root_arr.root_column);

        world.begin();
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            let mut out = 999;
            assert_eq!(region_len(ctx, absent_side, &mut out), 1);
            assert_eq!(out, 999);
            assert_eq!(region_push(ctx, absent_side, &[1]), 1);
            for i in 0..70u64 {
                assert_eq!(region_push(ctx, side_arr, &[1000 + i]), 0);
                assert_eq!(region_push(ctx, root_arr, &[2000 + i]), 0);
            }
            assert_eq!(region_len(ctx, side_arr, &mut out), 0);
            assert_eq!(out, 70);
            assert_eq!(region_len(ctx, root_arr, &mut out), 0);
            assert_eq!(out, 70);
            0
        }).unwrap();
        assert_eq!(world.read(&base_place), Ok(Value::Word(55)));
        assert_eq!(world.read(&side_place), Ok(Value::Array((0..70).map(|i| Value::Word(1000 + i)).collect())));
        assert_eq!(world.read(&r2), Ok(Value::Array((0..70).map(|i| Value::Word(2000 + i)).collect())));
        // 写基列不干扰侧列数组。
        world.store_place_word(&base_place, 66).unwrap();
        assert_eq!(world.collection_len(&side_place), Ok(70));
        world.finish(true);
        assert_eq!(world.read(&base_place), Ok(Value::Word(55)));
        assert_eq!(world.read(&side_place), Ok(Value::Array(vec![])));
        assert_eq!(world.read(&r2), Ok(Value::Array(vec![])));
    }

    /// 同一列与不同列的多个数组跨慢路径交错追加并回到第一个数组：见证全局递增，慢路径次数等于页数之和。
    #[test]
    fn interleaved_slow_pushes_across_same_and_different_columns() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![
                (0, Layout::Array(Box::new(Layout::Record(vec![(10, Layout::Word), (11, Layout::Word)])))),
                (1, Layout::Array(Box::new(Layout::Word))),
            ]),
            extensions: vec![],
        });
        world.declare(Kind::Resource(1), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(0, Value::Array(vec![])), (1, Value::Array(vec![]))].into()));
        world.resource(1, &Value::Record([(0, Value::Array(vec![]))].into()));
        let mut plan = world.region_plan_v2();
        let a = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();
        let b = world.link_region_array_v2(&mut plan, 0, &[1]).unwrap();
        let c = world.link_region_array_v2(&mut plan, 1, &[0]).unwrap();
        assert_eq!(a.column, b.column);
        assert_ne!(a.column, c.column);

        world.begin();
        let before = world.region_counts().array_pushes;
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            let mut prev = *(*ctx).witness;
            for i in 0..70u64 {
                assert_eq!(region_push(ctx, a, &[i, i + 1000]), 0);
                let sa = region_array_index(ctx, a, i as usize).unwrap().2;
                assert!(sa > prev);
                prev = sa;
                assert_eq!(region_push(ctx, b, &[2000 + i]), 0);
                let sb = region_array_index(ctx, b, i as usize).unwrap().2;
                assert!(sb > prev);
                prev = sb;
                assert_eq!(region_push(ctx, c, &[3000 + i]), 0);
                let sc = region_array_index(ctx, c, i as usize).unwrap().2;
                assert!(sc > prev);
                prev = sc;
            }
            // 再回到第一个数组追加并读回。
            assert_eq!(region_push(ctx, a, &[99, 1099]), 0);
            assert!(region_array_index(ctx, a, 70).unwrap().2 > prev);
            assert_eq!(*(*(*ctx).arrays.add(a.index)).len, 71);
            assert_eq!(*(*(*ctx).arrays.add(b.index)).len, 70);
            assert_eq!(*(*(*ctx).arrays.add(c.index)).len, 70);
            0
        }).unwrap();
        // 每个数组各占 2 页，合计 6 次慢路径。
        assert_eq!(world.region_counts().array_pushes - before, 6);
        world.finish(true);
    }

    /// 对尾页调 `array_backup` 后立即追加走 0 次慢路径；快路径追加后立即写新元素走 0 次 `array_backup`。
    #[test]
    fn array_backup_on_tail_opens_fast_push_and_pushed_element_is_writable() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(0, Value::Array((0..65).map(Value::Word).collect()))].into()));
        let place = world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(0)).unwrap();
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();

        // 1) array_backup 尾页后直接快路径追加（0 次 array_push）。
        world.begin();
        let before = world.region_counts().array_pushes;
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            assert_eq!(((*ctx).callbacks.array_backup)(ctx, array.index, 1), 0);
            assert_eq!((*(*ctx).arrays.add(array.index)).tail.limit, 128);
            for v in 65..70u64 { assert_eq!(region_push(ctx, array, &[v]), 0); }
            0
        }).unwrap();
        assert_eq!(world.region_counts().array_pushes, before);
        assert_eq!(world.collection_len(&place), Ok(70));
        world.finish(true);
        assert_eq!(world.collection_len(&place), Ok(65));

        // 2) 快路径追加后立即改写刚追加的元素，无需再调 array_backup。
        world.begin();
        let before = world.region_counts().array_pushes;
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            assert_eq!(region_push(ctx, array, &[500]), 0);
            assert_eq!(region_push(ctx, array, &[501]), 0);
            let page1 = &*(*(*ctx).arrays.add(array.index)).pages.add(1);
            assert!(!page1.words.is_null(), "快路径尾页在 pages 里应同时可写");
            page1.words.add(2).write(9501);
            assert_eq!(*page1.values.add(2), 9501);
            0
        }).unwrap();
        assert_eq!(world.region_counts().array_pushes - before, 1);
        assert_eq!(world.read(&world.project(&place, Step::Index(66)).unwrap()), Ok(Value::Word(9501)));
        world.finish(true);
        assert_eq!(world.collection_len(&place), Ok(65));
    }

    /// 区域追加后 `restore_snapshot`，复用同一计划再次进入必须重描述并接在恢复后的长度后面追加。
    #[test]
    fn array_push_across_restore_snapshot_reuses_plan() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(0, Value::Array((0..10).map(Value::Word).collect()))].into()));
        let mut plan = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut plan, 0, &[0]).unwrap();

        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            for v in 10..15u64 { assert_eq!(region_push(ctx, array, &[v]), 0); }
            0
        }).unwrap();
        let (frame, born, installs, witness) = world.counters();
        let saved_resources = vec![(0, world.read_resource(0).unwrap())];

        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            for v in 15..80u64 { assert_eq!(region_push(ctx, array, &[v]), 0); }
            0
        }).unwrap();
        let describes_before = plan.array_describes(array);

        world.restore_snapshot(frame, born, installs, witness, saved_resources, vec![]).unwrap();
        world.run_region_v2(&mut plan, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            let mut len = 0;
            assert_eq!(region_len(ctx, array, &mut len), 0);
            assert_eq!(len, 15);
            assert_eq!(region_push(ctx, array, &[999]), 0);
            assert_eq!(region_len(ctx, array, &mut len), 0);
            assert_eq!(len, 16);
            0
        }).unwrap();
        assert_eq!(plan.array_describes(array), describes_before + 1);
        let place = world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(0)).unwrap();
        assert_eq!(world.read(&world.project(&place, Step::Index(15)).unwrap()), Ok(Value::Word(999)));
        assert_eq!(world.collection_len(&place), Ok(16));
    }

    /// 子区域追加越过页边界（走慢路径新建页）返回外层：外层因结构代数变化重描述，继续读写追加并回滚。
    #[test]
    fn child_region_slow_push_across_page_boundary_redescribes_outer() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![(0, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        world.resource(0, &Value::Record([(0, Value::Array((0..60).map(Value::Word).collect()))].into()));
        let place = world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(0)).unwrap();
        let mut outer = world.region_plan_v2();
        let mut child = world.region_plan_v2();
        let array = world.link_region_array_v2(&mut outer, 0, &[0]).unwrap();
        let inner = world.link_region_array_v2(&mut child, 0, &[0]).unwrap();

        let mut bridge = |world: &mut Fast, _: &mut Option<Cursor>, budget: &mut u64, fuel: &mut u64,
            fault: &mut RegionFaultV2, _: u32, _: *mut c_void| {
            world.run_region_v2(&mut child, None, None, budget, fuel, fault, |ctx| unsafe {
                for v in 62..72u64 { assert_eq!(region_push(ctx, inner, &[v]), 0); }
                0
            }).unwrap()
        };
        world.begin();
        let mut cursor = None;
        let mut describes_before = 0;
        let mut describes_after = 0;
        world.run_region_v2(&mut outer, None, Some(HostBinding { cursor: &raw mut cursor, handle: &mut bridge }),
            &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
                assert_eq!(region_push(ctx, array, &[60]), 0);
                assert_eq!(region_push(ctx, array, &[61]), 0);
                let plan_ptr = (*(*ctx).callback_data.cast::<RegionState<'_>>()).plan;
                describes_before = (*plan_ptr).array_describes(array);
                assert_eq!(call_host(ctx, 0, ptr::null_mut()), 0);
                describes_after = (*plan_ptr).array_describes(array);
                let view = &*(*ctx).arrays.add(array.index);
                assert_eq!(*view.len, 72);
                assert_eq!(view.tail.limit, 128);
                assert_eq!(*(*view.pages.add(1)).values, 64);
                assert_eq!(*(*view.pages.add(1)).values.add(7), 71);
                (*(*view.pages.add(1)).words.add(1)) = 6500;
                for v in 72..75u64 { assert_eq!(region_push(ctx, array, &[v]), 0); }
                assert_eq!(*(*(*ctx).arrays.add(array.index)).len, 75);
                0
            }).unwrap();
        assert!(describes_after > describes_before);
        assert_eq!(world.read(&world.project(&place, Step::Index(65)).unwrap()), Ok(Value::Word(6500)));
        assert_eq!(world.collection_len(&place), Ok(75));
        world.finish(true);
        assert_eq!(world.read(&place), Ok(Value::Array((0..60).map(Value::Word).collect())));
    }

    /// 供 Miri（Tree Borrows）集中校验区域追加的地址来源与重写规则：
    /// 快路径追加、缓存命中后再追加、宿主读同一数组后缓存命中再追加、子区域描述并快路径追加后外层再追加、
    /// 只读操作号 17/18/19 提前返回后追加、无关列 `backup_page` 后追加、双计划交替缓存命中快路径追加。
    #[test]
    fn miri_tree_borrows_array_push_provenance() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration {
            base: Layout::Record(vec![
                (0, Layout::Array(Box::new(Layout::Word))),
                (1, Layout::Array(Box::new(Layout::Record(vec![])))),
            ]),
            extensions: vec![],
        });
        world.declare(Kind::Resource(1), &Declaration { base: Layout::Word, extensions: vec![] });
        world.resource(0, &Value::Record([(0, Value::Array(vec![])), (1, Value::Array(vec![]))].into()));
        world.resource(1, &Value::Word(1));
        let place = world.project(&Place { root: Root::Resource(0), path: vec![] }, Step::Field(0)).unwrap();

        let mut plan_a = world.region_plan_v2();
        let mut plan_b = world.region_plan_v2();
        let mut child = world.region_plan_v2();
        let arr_a = world.link_region_array_v2(&mut plan_a, 0, &[0]).unwrap();
        let units_a = world.link_region_array_v2(&mut plan_a, 0, &[1]).unwrap();
        let other_scalar = world.link_region_field_v2(&mut plan_a, Kind::Resource(1), &[]).unwrap();
        let arr_b = world.link_region_array_v2(&mut plan_b, 0, &[0]).unwrap();
        let arr_child = world.link_region_array_v2(&mut child, 0, &[0]).unwrap();

        world.begin();
        // 1) 首入慢路径建立尾页，随后多次快路径与零宽快路径。
        world.run_region_v2(&mut plan_a, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            for v in 0..4u64 { assert_eq!(region_push(ctx, arr_a, &[v]), 0); }
            for _ in 0..3 { assert_eq!(region_push(ctx, units_a, &[]), 0); }
            0
        }).unwrap();
        // 2) 缓存命中后再快路径追加（中间经过 record_array_tag 共享读）。
        let desc_a = plan_a.array_describes(arr_a);
        world.run_region_v2(&mut plan_a, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            assert_eq!(region_push(ctx, arr_a, &[4]), 0);
            assert_eq!(region_push(ctx, units_a, &[]), 0);
            0
        }).unwrap();
        assert_eq!(plan_a.array_describes(arr_a), desc_a);

        // 3) 宿主回调只读（17/18/19）、宿主读同一数组、子区域描述同一数组并快路径追加、以及无关列 backup_page。
        let mut bridge = |world: &mut Fast, _: &mut Option<Cursor>, budget: &mut u64, fuel: &mut u64,
            fault: &mut RegionFaultV2, op: u32, _: *mut c_void| {
            match op {
                17..=19 => 0,
                1 => {
                    assert_eq!(world.collection_len(&place), Ok(7));
                    let elem = world.project(&place, Step::Index(6)).unwrap();
                    assert_eq!(world.load_place_word(&elem), Ok(6));
                    assert!(world.read(&place).is_ok());
                    0
                }
                2 => {
                    world.run_region_v2(&mut child, None, None, budget, fuel, fault, |ctx| unsafe {
                        assert_eq!(region_push(ctx, arr_child, &[8]), 0);
                        0
                    }).unwrap()
                }
                _ => unreachable!(),
            }
        };
        let mut cursor = None;
        world.run_region_v2(&mut plan_a, None, Some(HostBinding { cursor: &raw mut cursor, handle: &mut bridge }),
            &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
                // 只读操作 17/18/19 跳过刷新，但必须重写 ctx->witness。
                for ro in [17u32, 18, 19] {
                    assert_eq!(call_host(ctx, ro, ptr::null_mut()), 0);
                }
                assert_eq!(region_push(ctx, arr_a, &[5]), 0);
                // 无关列 backup_page 后重写 ctx->witness，继续快路径追加。
                assert_eq!(((*ctx).callbacks.backup)(ctx, other_scalar.column, 0), 0);
                assert_eq!(region_push(ctx, arr_a, &[6]), 0);
                // 宿主读同一数组，返回后缓存命中，继续快路径追加。
                assert_eq!(call_host(ctx, 1, ptr::null_mut()), 0);
                assert_eq!(region_push(ctx, arr_a, &[7]), 0);
                // 子区域描述并快路径追加，返回后外层缓存命中，继续快路径追加。
                assert_eq!(call_host(ctx, 2, ptr::null_mut()), 0);
                assert_eq!(region_push(ctx, arr_a, &[9]), 0);
                0
            }).unwrap();
        assert_eq!(plan_a.array_describes(arr_a), desc_a);

        // 4) 双计划交替缓存命中并快路径追加。
        world.run_region_v2(&mut plan_b, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
            assert_eq!(region_push(ctx, arr_b, &[10]), 0);
            0
        }).unwrap();
        let desc_b = plan_b.array_describes(arr_b);
        for round in 0..3u64 {
            let va = 11 + round * 2;
            let vb = va + 1;
            world.run_region_v2(&mut plan_a, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
                assert_eq!(region_push(ctx, arr_a, &[va]), 0);
                0
            }).unwrap();
            world.run_region_v2(&mut plan_b, None, None, &mut 0, &mut 0, &mut RegionFaultV2::default(), |ctx| unsafe {
                assert_eq!(region_push(ctx, arr_b, &[vb]), 0);
                0
            }).unwrap();
        }
        assert_eq!(plan_a.array_describes(arr_a), desc_a);
        assert_eq!(plan_b.array_describes(arr_b), desc_b);
        assert_eq!(world.read(&place), Ok(Value::Array((0..17).map(Value::Word).collect())));
        world.finish(true);
        assert_eq!(world.read(&place), Ok(Value::Array(vec![])));
    }
}
