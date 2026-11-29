//! 定长区域 ABI v2；布局与借用协议见 `runtime/include/n3.h`。
use super::*;
use std::{ffi::c_void, ptr};

const ROWS: usize = crate::record_page::ROWS;
const NO_COLUMN: usize = usize::MAX;
/// 冷写屏障出口，运行时消费后重新进入同一入口。
pub const REGION_V2_BACKUP: u32 = 6;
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
    rows: *const *mut u64,
    dirty: u32,
}

#[repr(C)]
struct RegionColumnV2 {
    pages: *const RegionPageV2,
    count: usize,
    stride: usize,
}

#[repr(C)]
struct BackupRequest {
    column: usize,
    number: usize,
}

/// 仅在同步入口内有效；直接借用两本账，不在运行时补扣或重扣。
#[repr(C)]
pub struct RegionContextV2 {
    columns: *const RegionColumnV2,
    owners: *const u64,
    slots: usize,
    rows: *const u32,
    births: usize,
    budget: *mut u64,
    fuel: *mut u64,
    backup: *mut BackupRequest,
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
}

/// 干净页返回备份请求后，从调用方帧中保存的写入续点再进；其余返回值原样交还。
pub type RegionEntryV2 = extern "C" fn(*const RegionContextV2, *mut c_void) -> u32;

struct IndirectPage {
    page: usize,
    stamps: [Serial; ROWS],
    words: [*mut u64; ROWS],
}

/// 会话内复用的列计划与描述符容量；不拥有世界数据，不进入续体。
pub struct RegionPlanV2 {
    world: Rc<()>,
    linked: BTreeSet<usize>,
    selected: Vec<bool>,
    required: Vec<usize>,
    without: Vec<usize>,
    optional: Vec<usize>,
    columns: Vec<RegionColumnV2>,
    pages: Vec<RegionPageV2>,
    indirect: Vec<IndirectPage>,
}

impl RegionPlanV2 {
    fn query_columns(output: &mut Vec<usize>, selected: &mut [bool], ids: &[Id], pages: &Pages<Packed>) {
        output.clear();
        for &id in ids {
            let column = match pages.key(Kind::Component(id), None, 0) {
                PageKey::Column(column, _) => { selected[column] = true; column }
                PageKey::Other(..) => NO_COLUMN,
            };
            output.push(column);
        }
    }
}

impl Fast {
    /// 新建区域列计划。只在本会话的装载和同步区域入口使用。
    pub fn region_plan_v2(&self) -> RegionPlanV2 {
        RegionPlanV2 { world: self.query_world.clone(), linked: BTreeSet::new(), selected: Vec::new(),
            required: Vec::new(), without: Vec::new(), optional: Vec::new(), columns: Vec::new(),
            pages: Vec::new(), indirect: Vec::new() }
    }

    /// 链接组件根的安装号列；即使组件没有可内联的定长字段，也可在区域内探测。
    pub fn link_region_component_v2(&self, plan: &mut RegionPlanV2, component: Id) -> Result<usize> {
        if !Rc::ptr_eq(&plan.world, &self.query_world) { return Err(InvalidLocation); }
        let column = *self.pages.column_ids.get(&(Kind::Component(component), None)).ok_or(InvalidLocation)?;
        plan.linked.insert(column);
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
        plan.linked.extend([column, root_column]);
        Ok(RegionFieldV2 { column, root_column, offset: path.offset, width: shape.cells, kind: kind_tag })
    }

    /// 同步借用所有已链接列及可选查询游标。不提前校验字段安装见证。
    /// 宿主调用、结构修改和让出须退出；冷屏障退出时先结束指针借用，再沿普通页撤销备份。
    /// 入口须从保存的写入续点继续，不得重做前序操作或计量。游标继续拥有原冻结候选。
    pub fn with_region_v2(&mut self, plan: &mut RegionPlanV2, cursor: Option<&mut Cursor>,
        budget: &mut u64, fuel: &mut u64, fault: &mut RegionFaultV2, entry: RegionEntryV2,
        data: *mut c_void) -> Result<u32> {
        self.run_region_v2(plan, cursor, budget, fuel, fault, |context| entry(context, data))
    }

    fn run_region_v2(&mut self, plan: &mut RegionPlanV2, mut cursor: Option<&mut Cursor>,
        budget: &mut u64, fuel: &mut u64, fault: &mut RegionFaultV2,
        mut entry: impl FnMut(&mut RegionContextV2) -> u32) -> Result<u32> {
        if !Rc::ptr_eq(&plan.world, &self.query_world) { return Err(InvalidLocation); }
        plan.selected.clear();
        plan.selected.resize(self.pages.now.components.len(), false);
        for &column in &plan.linked { plan.selected[column] = true; }
        plan.required.clear();
        plan.without.clear();
        plan.optional.clear();
        let mut recheck = false;
        if let Some(cursor) = &cursor {
            recheck = !cursor.epoch.as_ref().is_some_and(|(world, revision)|
                *revision == self.revision && Rc::ptr_eq(world, &self.query_world));
            RegionPlanV2::query_columns(&mut plan.required, &mut plan.selected, &cursor.query.required, &self.pages);
            RegionPlanV2::query_columns(&mut plan.without, &mut plan.selected, &cursor.query.without, &self.pages);
            RegionPlanV2::query_columns(&mut plan.optional, &mut plan.selected, &cursor.query.optional, &self.pages);
        }
        *fault = RegionFaultV2::default();
        loop {
            plan.pages.clear();
            plan.indirect.clear();
            plan.columns.clear();
            for (column, residents) in self.pages.now.components.iter_mut().enumerate() {
                let start = plan.pages.len();
                let mut stride = 0;
                if plan.selected[column] {
                    for resident in residents.iter_mut() {
                        let mut view = RegionPageV2 { stamps: ptr::null(), words: ptr::null_mut(), rows: ptr::null(), dirty: 0 };
                        if let Some(resident) = resident {
                            view.dirty = u32::from(!self.pages.active || resident.dirty);
                            match &mut resident.rows {
                                Page::Flat(flat) => {
                                    stride = flat.shape.cells;
                                    let (stamps, words) = flat.records.region_parts();
                                    view.stamps = stamps.as_ptr();
                                    view.words = words.as_mut_ptr();
                                }
                                Page::Rows(rows) => {
                                    let mut indirect = IndirectPage { page: plan.pages.len(), stamps: [0; ROWS], words: [ptr::null_mut(); ROWS] };
                                    for (index, cell) in rows.iter_mut().enumerate() {
                                        if let Some(cell) = cell {
                                            indirect.stamps[index] = cell.install.max(1);
                                            indirect.words[index] = cell.data.words_mut();
                                        }
                                    }
                                    plan.indirect.push(indirect);
                                }
                            }
                        }
                        plan.pages.push(view);
                    }
                }
                // 先记区间；页目录扩容结束后才生成指针。
                plan.columns.push(RegionColumnV2 { pages: ptr::null(), count: plan.pages.len() - start, stride });
            }
            for indirect in &plan.indirect {
                let view = &mut plan.pages[indirect.page];
                view.stamps = indirect.stamps.as_ptr();
                view.rows = indirect.words.as_ptr();
            }
            let mut offset = 0;
            for column in &mut plan.columns {
                column.pages = plan.pages.as_ptr().wrapping_add(offset);
                offset += column.count;
            }
            let mut backup = BackupRequest { column: NO_COLUMN, number: 0 };
            let (candidates, candidate_words, next) = match &mut cursor {
                Some(cursor) => (cursor.candidates.0.as_ptr(), cursor.candidates.0.len(), &mut cursor.next as *mut usize),
                None => (ptr::null(), 0, ptr::null_mut()),
            };
            let mut context = RegionContextV2 { columns: plan.columns.as_ptr(), owners: self.slots.owners.as_ptr(),
                slots: self.slots.owners.len(), rows: self.slots.rows.as_ptr(), births: self.slots.rows.len(),
                budget, fuel, backup: &mut backup, fault, candidates, candidate_words, next,
                required: plan.required.as_ptr(), without: plan.without.as_ptr(), optional: plan.optional.as_ptr(),
                required_count: plan.required.len(), without_count: plan.without.len(), optional_count: plan.optional.len(),
                recheck: u32::from(recheck) };
            let result = entry(&mut context);
            if result != REGION_V2_BACKUP { return Ok(result); }
            let key = PageKey::Column(backup.column, backup.number as u64);
            let page = self.pages.now.get_mut(key).expect("区域备份请求没有页");
            assert!(self.pages.active && !page.dirty, "区域备份请求不是干净页");
            Pages::save(&mut self.pages.undo, &mut self.pages.copies, key, page);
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
        let result = world.run_region_v2(&mut plan, None, &mut budget, &mut fuel, &mut fault, |context| {
            runs += 1;
            // 跟 C 入口一样，只在当前借用内访问已链接字段和资源页；
            // 返回备份请求前不读写字槽，也不保存临时指针。
            unsafe {
                let column = &*context.columns.add(field.column);
                let page = &*column.pages;
                assert_eq!(*page.stamps, 1);
                if page.dirty == 0 {
                    *context.backup = BackupRequest { column: field.column, number: 0 };
                    REGION_V2_BACKUP
                } else {
                    let word = (*page.rows).add(field.offset);
                    assert_eq!(*word, 17);
                    *word = 21;
                    0
                }
            }
        });
        assert_eq!(result, Ok(0));
        assert_eq!(runs, 2);
        assert_eq!((budget, fuel), (8, 5));
        world.array_push(&array, Value::Word(10)).unwrap();
        assert_eq!(world.counts().0, baseline + 1);
        world.finish(true);
        assert_eq!(world.read(&root), Ok(value));
    }

    #[test]
    fn region_plan_is_session_local() {
        let world = Fast::default();
        let mut other = Fast::default();
        let mut plan = world.region_plan_v2();
        assert_eq!(other.run_region_v2(&mut plan, None, &mut 8, &mut 5, &mut RegionFaultV2::default(),
            |_| panic!("跨会话计划不能进入区域")), Err(InvalidLocation));
    }
}
