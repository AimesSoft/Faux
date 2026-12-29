use super::*;
use crate::record_page::{RecordBackup, RecordPage};
use Fault::{AlreadyInstalled, InvalidLocation};
use smallvec::SmallVec;
use std::borrow::Cow;
use std::cell::Cell;
mod oracle;
mod region;
mod region_v2;
mod slots;
#[cfg(test)]
mod snapshot_tests;
#[cfg(test)]
mod undo_tests;
pub use slots::EntitySlot;
pub use region::{RegionContext, RegionEntry};
pub use region_v2::{REGION_TEXT_LEN, REGION_TEXT_TAKE, REGION_TEXT_DROP, REGION_TEXT_CONTAINS, REGION_MAP_HAS, REGION_INSPECT, REGION_EDIT, region_v2_reads_only};
pub use region_v2::{REGION_V2_FAULT, RegionArrayV2, RegionContextV2, RegionEntryV2, RegionFaultV2, RegionFieldV2, RegionPlanV2, RegionSumV2, region_v2_host};
mod nested;
mod windows;
pub use windows::{FramePlace, FrameSchema, FrameWindows};
pub use oracle::Oracle;

struct Bank<K, V> {
    now: BTreeMap<K, V>,
    undo: BTreeMap<K, Option<V>>,
    active: bool,
    copies: u64,
}
impl<K, V> Default for Bank<K, V> {
    fn default() -> Self {
        Self {
            now: BTreeMap::new(),
            undo: BTreeMap::new(),
            active: false,
            copies: 0,
        }
    }
}
impl<K: Ord + Clone, V: Clone> Bank<K, V> {
    fn barrier(&mut self, key: &K) {
        if self.active && !self.undo.contains_key(key) {
            let old = self.now.get(key).cloned();
            self.copies += u64::from(old.is_some());
            self.undo.insert(key.clone(), old);
        }
    }
    fn insert(&mut self, key: K, value: V) {
        self.barrier(&key);
        self.now.insert(key, value);
    }
    fn remove(&mut self, key: &K) -> Option<V> {
        self.barrier(key);
        self.now.remove(key)
    }
    fn finish(&mut self, rollback: bool) {
        if rollback {
            for (key, old) in std::mem::take(&mut self.undo) {
                if let Some(value) = old {
                    self.now.insert(key, value);
                } else {
                    self.now.remove(&key);
                }
            }
        } else {
            self.undo.clear()
        }
        self.active = false;
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Kind {
    Local(Id),
    Resource(Id),
    Component(Id),
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Declaration {
    pub base: Layout,
    pub extensions: Vec<(Id, Layout, Value)>,
}
struct Columns {
    merged: Rc<AbiShape>,
    base: Rc<AbiShape>,
    sides: BTreeMap<Id, (Rc<AbiShape>, Value)>,
}
impl Declaration {
    pub fn merged(&self) -> Layout {
        let mut layout = self.base.clone();
        if !self.extensions.is_empty() {
            let Layout::Record(fields) = &mut layout else {
                panic!("扩展目标不是积")
            };
            fields.extend(self.extensions.iter().map(|(id, ty, _)| (*id, ty.clone())));
        }
        layout
    }
}
#[derive(Clone, Copy)]
enum PageKey {
    Column(usize, u64),
    Other(Kind, Option<Id>, u64),
}
#[derive(Clone)]
struct RowData<S> {
    install: Serial,
    data: S,
}
enum Page<S> {
    Rows(Vec<Option<RowData<S>>>),
    Flat(FlatPage),
}
struct FlatPage {
    shape: Rc<AbiShape>,
    records: RecordPage,
}
impl FlatPage {
    fn locate(&self, path: &[(Step, Witness)]) -> Result<(usize, &AbiShape)> {
        let mut shape = self.shape.as_ref();
        let mut offset = 0;
        for (step, witness) in path {
            let (Step::Field(id), (0, 0), Plan::Fields(fields)) = (step, witness, &shape.plan) else {
                return Err(InvalidLocation);
            };
            let (delta, child) = fields.get(id).ok_or(InvalidLocation)?;
            offset += delta;
            shape = child;
        }
        Ok((offset, shape))
    }
    #[inline]
    fn row(&self, index: usize) -> &[u64] {
        self.records.row(index)
    }
    #[inline]
    fn row_mut(&mut self, index: usize) -> &mut [u64] {
        self.records.row_mut(index)
    }
}
impl<S> Page<S> {
    fn install(&self, index: usize) -> Option<Serial> {
        match self {
            Self::Rows(rows) => Some(rows.get(index)?.as_ref()?.install),
            Self::Flat(page) => page.records.witness(index),
        }
    }
    /// 本页已安装的行位图；定长记录页直接给出占用位图，行页逐行判断。
    fn occupied(&self) -> u64 {
        match self {
            Self::Rows(rows) => rows.iter().enumerate().fold(0, |mask, (index, row)| {
                if row.is_some() { mask | (1 << index) } else { mask }
            }),
            Self::Flat(page) => page.records.occupied(),
        }
    }
    fn is_empty(&self) -> bool {
        match self {
            Self::Rows(rows) => rows.iter().all(Option::is_none),
            Self::Flat(page) => page.records.is_empty(),
        }
    }
}
struct ResidentPage<S> {
    rows: Page<S>,
    dirty: bool,
    flat_resource: bool,
}
#[derive(Default)]
struct Life {
    pages: BTreeMap<u64, u64>,
    undo: Vec<(u64, bool)>,
}
impl Life {
    fn set(&mut self, born: u64, live: bool) -> bool {
        let page = born / 64;
        let bit = 1 << (born % 64);
        if live {
            let mask = self.pages.entry(page).or_default();
            let was_live = *mask & bit != 0;
            *mask |= bit;
            was_live
        } else if let std::collections::btree_map::Entry::Occupied(mut entry) = self.pages.entry(page) {
            let was_live = *entry.get() & bit != 0;
            *entry.get_mut() &= !bit;
            if *entry.get() == 0 {
                entry.remove();
            }
            was_live
        } else {
            false
        }
    }
    fn contains(&self, born: u64) -> bool {
        self.pages.get(&(born / 64)).is_some_and(|mask| mask & (1 << (born % 64)) != 0)
    }
    fn iter(&self) -> impl Iterator<Item = u64> + '_ {
        self.pages.iter().flat_map(|(&page, &bits)| {
            let mut mask = bits;
            std::iter::from_fn(move || {
                if mask == 0 { return None; }
                let slot = mask.trailing_zeros() as u64;
                mask &= mask - 1;
                Some(page * 64 + slot)
            })
        })
    }
    /// 当前存活实体数；按列枚举是否值得用来判断。
    fn len(&self) -> usize {
        self.pages.values().map(|mask| mask.count_ones() as usize).sum()
    }
    fn finish(&mut self, rollback: bool) {
        if rollback {
            while let Some((born, live)) = self.undo.pop() {
                self.set(born, live);
            }
        } else {
            self.undo.clear();
        }
    }
}
type PageColumn<S> = Vec<Option<Box<ResidentPage<S>>>>;
const IDLE_FLAT_PAGES: usize = 2;
type IdlePages<S> = SmallVec<[Box<ResidentPage<S>>; IDLE_FLAT_PAGES]>;
struct PageDirectory<S> {
    components: Vec<PageColumn<S>>,
    flat: Vec<Option<Rc<AbiShape>>>,
    flat_resources: Vec<bool>,
    idle: Vec<IdlePages<S>>,
    other: BTreeMap<(Kind, Option<Id>, u64), ResidentPage<S>>,
    region: Option<region_v2::RegionCache>,
    region_epoch: u64,
}
impl<S> PageDirectory<S> {
    fn get(&self, key: PageKey) -> Option<&ResidentPage<S>> {
        match key {
            PageKey::Column(column, number) => self.component(column, number),
            PageKey::Other(kind, side, number) => self.other.get(&(kind, side, number)),
        }
    }
    #[inline]
    fn component(&self, column: usize, number: u64) -> Option<&ResidentPage<S>> {
        let number = usize::try_from(number).ok()?;
        self.components.get(column)?.get(number)?.as_deref()
    }
    #[inline]
    fn component_mut(&mut self, column: usize, number: u64) -> Option<&mut ResidentPage<S>> {
        let number = usize::try_from(number).ok()?;
        let page = self.components.get_mut(column)?.get_mut(number)?.as_deref_mut()?;
        if let Some(region) = &mut self.region { region.mark(column, number); }
        Some(page)
    }
    #[inline]
    fn get_mut(&mut self, key: PageKey) -> Option<&mut ResidentPage<S>> {
        match key {
            PageKey::Column(column, number) => self.component_mut(column, number),
            PageKey::Other(kind, side, number) => self.other.get_mut(&(kind, side, number)),
        }
    }
    fn get_or_insert(&mut self, key: PageKey) -> &mut ResidentPage<S> {
        let empty = |flat_resource| ResidentPage { rows: Page::Rows(Vec::new()), dirty: false, flat_resource };
        match key {
            PageKey::Column(column, number) => {
                let number = usize::try_from(number).expect("列页号超出地址空间");
                if let Some(region) = &mut self.region { region.mark(column, number); }
                let pages = &mut self.components[column];
                if pages.len() <= number {
                    pages.resize_with(number + 1, || None);
                }
                pages[number].get_or_insert_with(|| {
                    self.idle[column].pop().unwrap_or_else(|| Box::new(match &self.flat[column] {
                        Some(shape) => ResidentPage {
                            rows: Page::Flat(FlatPage { shape: shape.clone(), records: RecordPage::new(shape.cells) }),
                            dirty: false,
                            flat_resource: false,
                        },
                        None => empty(self.flat_resources[column]),
                    }))
                })
            }
            PageKey::Other(kind, side, number) => self.other.entry((kind, side, number)).or_insert_with(|| empty(false)),
        }
    }
    /// 只摘除无安装见证的页。空定长页只在本列复用，不保留逻辑页号或脏位。
    fn remove(&mut self, key: PageKey) {
        match key {
            PageKey::Column(column, number) => {
                let number = usize::try_from(number).unwrap();
                if let Some(region) = &mut self.region { region.mark(column, number); }
                let pages = &mut self.components[column];
                let mut page = pages[number].take().unwrap();
                let idle = &mut self.idle[column];
                if self.flat[column].is_some() && idle.len() < IDLE_FLAT_PAGES {
                    page.dirty = false;
                    idle.push(page);
                }
                while pages.last().is_some_and(Option::is_none) { pages.pop(); }
            }
            PageKey::Other(kind, side, number) => { self.other.remove(&(kind, side, number)); }
        }
    }
}
struct Pages<S> {
    now: PageDirectory<S>,
    column_ids: BTreeMap<(Kind, Option<Id>), usize>,
    undo: PageUndo<S>,
    active: bool,
    copies: u64,
}
enum PageBackup {
    Rows(std::ops::Range<usize>),
    Flat(RecordBackup),
    ResourceWord(u64),
    ResourceWords(usize),
}
struct PageUndo<S> {
    pages: Vec<(PageKey, PageBackup)>,
    words: Vec<u64>,
    rows: Vec<Option<RowData<S>>>,
}
impl<S: Clone> PageUndo<S> {
    fn save_rows(&mut self, rows: &[Option<RowData<S>>]) -> PageBackup {
        let start = self.rows.len();
        self.rows.extend_from_slice(rows);
        PageBackup::Rows(start..self.rows.len())
    }
}
#[cold]
fn save_flat<S>(undo: &mut PageUndo<S>, copies: &mut u64, key: PageKey, page: &RecordPage) {
    let backup = page.backup(&mut undo.words);
    undo.pages.push((key, PageBackup::Flat(backup)));
    *copies += 1;
}
impl<S: Storage> Pages<S> {
    fn declare_column(&mut self, kind: Kind, side: Option<Id>, shape: &Rc<AbiShape>) {
        self.column_ids.insert((kind, side), self.now.components.len());
        self.now.components.push(Vec::new());
        self.now.flat.push((matches!(kind, Kind::Component(_)) && S::FLAT_COMPONENTS
            && S::PAGE_ROWS == 64 && shape.is_flat()).then(|| shape.clone()));
        self.now.flat_resources.push(S::FLAT_COMPONENTS && matches!(kind, Kind::Resource(_)) && shape.is_flat());
        self.now.idle.push(IdlePages::new());
    }
    fn key(&self, kind: Kind, side: Option<Id>, number: u64) -> PageKey {
        if !matches!(kind, Kind::Local(_)) && let Some(&column) = self.column_ids.get(&(kind, side)) {
            return PageKey::Column(column, number);
        }
        PageKey::Other(kind, side, number)
    }
    fn get(&self, key: PageKey) -> Option<&Page<S>> {
        self.now.get(key).map(|page| &page.rows)
    }
    #[inline]
    fn edit(&mut self, key: PageKey) -> &mut Page<S> {
        let page = self.now.get_or_insert(key);
        if self.active && !page.dirty {
            Self::save(&mut self.undo, &mut self.copies, key, page);
        }
        &mut page.rows
    }
    #[inline]
    fn edit_existing(&mut self, key: PageKey) -> &mut Page<S> {
        let page = self.now.get_mut(key).unwrap();
        if self.active && !page.dirty {
            Self::save(&mut self.undo, &mut self.copies, key, page);
        }
        &mut page.rows
    }
    #[inline]
    fn edit_checked<T>(&mut self, key: PageKey, check: impl FnOnce(&Page<S>) -> Result<T>) -> Result<(&mut Page<S>, T)> {
        let page = self.now.get_mut(key).ok_or(InvalidLocation)?;
        let target = check(&page.rows)?;
        if self.active && !page.dirty {
            Self::save(&mut self.undo, &mut self.copies, key, page);
        }
        Ok((&mut page.rows, target))
    }
    #[cold]
    fn save(undo: &mut PageUndo<S>, copies: &mut u64, key: PageKey, page: &mut ResidentPage<S>) {
        let (backup, occupied) = match &page.rows {
            Page::Rows(rows) => {
                // 已初始化的定长资源不能移除，行号、安装号和布局不变；没有堆句柄或内部见证。
                // 新建行仍备份原本的空页，撤销时整行移除。
                if page.flat_resource && let [Some(cell)] = rows.as_slice() {
                    let words = cell.data.flat_words();
                    if let [word] = words {
                        (PageBackup::ResourceWord(*word), true)
                    } else {
                        let start = undo.words.len();
                        undo.words.extend_from_slice(words);
                        (PageBackup::ResourceWords(start), true)
                    }
                } else {
                    (undo.save_rows(rows), !page.rows.is_empty())
                }
            }
            Page::Flat(flat) => (PageBackup::Flat(flat.records.backup(&mut undo.words)), !flat.records.is_empty()),
        };
        *copies += u64::from(occupied);
        undo.pages.push((key, backup));
        page.dirty = true;
    }
    fn finish(&mut self, rollback: bool) {
        for (key, saved) in self.undo.pages.drain(..) {
            if rollback && let PageKey::Column(column, _) = key && let Some(region) = &mut self.now.region {
                region.restored(column);
            }
            let page = self.now.get_mut(key).unwrap();
            if rollback {
                match (&mut page.rows, saved) {
                    (Page::Rows(rows), PageBackup::Rows(saved)) => {
                        rows.clear();
                        rows.extend(self.undo.rows[saved].iter_mut().map(Option::take));
                    }
                    (Page::Flat(flat), PageBackup::Flat(saved)) =>
                        flat.records.restore(saved, &self.undo.words),
                    (Page::Rows(rows), PageBackup::ResourceWord(word)) => {
                        rows[0].as_mut().unwrap().data.flat_words_mut()[0] = word;
                    }
                    (Page::Rows(rows), PageBackup::ResourceWords(start)) => {
                        let words = rows[0].as_mut().unwrap().data.flat_words_mut();
                        words.copy_from_slice(&self.undo.words[start..start + words.len()]);
                    }
                    _ => unreachable!(),
                }
            }
            if page.rows.is_empty() {
                self.now.remove(key);
            } else {
                page.dirty = false;
            }
        }
        self.undo.words.clear();
        self.undo.rows.clear();
        self.active = false;
    }
}
#[derive(Clone, Default, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Query {
    pub required: Vec<Id>,
    pub without: Vec<Id>,
    pub optional: Vec<Id>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Candidates(Vec<Serial>);
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Cursor {
    query: Rc<Query>,
    candidates: Rc<Candidates>,
    next: usize,
    #[serde(skip)]
    epoch: Option<(Rc<()>, Serial)>,
}
impl PartialEq for Cursor {
    fn eq(&self, other: &Self) -> bool {
        self.query == other.query && self.candidates == other.candidates && self.next == other.next
    }
}
impl Eq for Cursor {}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub born: u64,
    pub required: Vec<Place>,
    pub optional: Vec<Option<Value>>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeKey {
    pub region: String,
    pub point: String,
    pub execution: String,
    pub lowering: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Continuation {
    pub session: String,
    pub schemas: Vec<ResumeKey>,
    pub payload: Vec<u8>,
    pub places: Vec<Place>,
    pub cursors: Vec<Cursor>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Packet {
    Event(Id, Value),
    Task(Continuation),
    Action {
        due: u64,
        entry: Id,
        args: Vec<Value>,
    },
    Request(Value),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub frame: u64,
    pub segment: u64,
    pub published: bool,
    pub packet: Packet,
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Counters {
    born: Serial,
    install: Serial,
    witness: Serial,
    queue: Serial,
    frame: u64,
    random: u64,
    input: u64,
}
pub struct World<S: Storage> {
    pub windows: FrameWindows,
    columns: BTreeMap<Kind, Columns>,
    has_sides: bool,
    pages: Pages<S>,
    alive: Life,
    slots: slots::Slots,
    locals: Bank<u64, Vec<(u64, Id)>>,
    mail: Bank<Serial, Envelope>,
    numbers: Counters,
    start: Option<Counters>,
    cache: QueryCache,
    query_world: Rc<()>,
    revision: Serial,
    revision_clock: Serial,
    start_revision: Serial,
    builds: u64,
    places: Cell<u64>,
    /// 区域追加走慢路径回调的次数。
    region_pushes: u64,
    /// 区域数组描述符被重描述的次数（各计划合计）。
    region_describes: u64,
}
pub type Fast = World<Packed>;

/// 区域数组的计数，跨 crate 可读，供测试和计量核对追加与刷新的走向。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RegionCounts {
    /// 追加走慢路径回调的次数。
    pub array_pushes: u64,
    /// 数组描述符重描述的次数。
    pub array_describes: u64,
}

type ArrayCell<'a> = (PageKey, usize, Serial, &'a [(Step, Witness)]);

/// 固定记录安装计划，只能在签发它的世界中复用。不持有页地址或实体见证。
/// 不接受有扩展列、堆句柄或内部见证的组件。输入字槽按声明顺序平铺，
/// 动态字段可在装载时通过 [`InstallPlan::field_offset`] 解析，在线直接填进记录页。
#[derive(Clone)]
pub struct InstallPlan {
    component: Id,
    column: usize,
    layout: Rc<AbiShape>,
}
impl InstallPlan {
    pub fn width(&self) -> usize { self.layout.cells }

    /// 解析固定路径上的单字字段；只在装载时使用。
    pub fn field_offset(&self, path: &[Id]) -> Result<usize> {
        let mut shape = self.layout.as_ref();
        let mut offset = 0;
        for field in path {
            let Plan::Fields(fields) = &shape.plan else { return Err(InvalidLocation) };
            let (delta, child) = fields.get(field).ok_or(InvalidLocation)?;
            offset += delta;
            shape = child;
        }
        if !matches!(shape.plan, Plan::Word) { return Err(InvalidLocation); }
        Ok(offset)
    }
}

impl Fast {
    /// 装载时链接固定记录初始化；不支持的布局在选入口时拒绝。
    pub fn link_install(&self, component: Id) -> Result<InstallPlan> {
        let cols = self.columns.get(&Kind::Component(component)).ok_or(InvalidLocation)?;
        if !cols.sides.is_empty() || !matches!(cols.base.plan, Plan::Fields(_)) {
            return Err(InvalidLocation);
        }
        let column = self.pages.column_ids[&(Kind::Component(component), None)];
        let layout = self.pages.now.flat[column].as_ref().ok_or(InvalidLocation)?.clone();
        Ok(InstallPlan { component, column, layout })
    }

    /// 按已链接计划直接初始化记录页，不构造临时记录，也不跳过安装见证和页撤销。
    /// 布局、字槽宽度、活性或重复安装检查失败时，不修改世界或分配安装号。
    pub fn install_words(&mut self, born: u64, plan: &InstallPlan, words: &[u64]) -> Result<Root> {
        if words.len() != plan.width() { return Err(InvalidLocation); }
        self.install_words_with(born, plan, |target| target.copy_from_slice(words))
    }

    pub fn install_words_with_clock(
        &mut self,
        born: u64,
        plan: &InstallPlan,
        install: Serial,
        fill: impl FnOnce(&mut [u64]),
    ) -> Result<Root> {
        self.install_words_with_inner(born, plan, Some(install), fill)
    }

    /// 校验链接布局、实体活性、重复安装并执行页屏障后，直接借出目标行供初始化。
    /// 校验失败不调用回调，不修改世界，不分配安装号。回调必须同步、不可失败，
    /// 须填满全部字槽：页可被复用，不保证初始字为零。不得保存地址、重入世界、
    /// 让出或跨宿主调用。在调用本方法之前完成所有语言级求值、校验和计量；
    /// 回调只写已经求得的字。回调返回后才发布安装见证和查询拓扑变更，弃帧照常撤销。
    #[inline]
    pub fn install_words_with(&mut self, born: u64, plan: &InstallPlan, fill: impl FnOnce(&mut [u64])) -> Result<Root> {
        self.install_words_with_inner(born, plan, None, fill)
    }

    fn install_words_with_inner(
        &mut self,
        born: u64,
        plan: &InstallPlan,
        install: Option<Serial>,
        fill: impl FnOnce(&mut [u64]),
    ) -> Result<Root> {
        if !self.pages.now.flat.get(plan.column).and_then(Option::as_ref)
            .is_some_and(|layout| Rc::ptr_eq(layout, &plan.layout)) {
            return Err(InvalidLocation);
        }
        let row = self.slots.slot(born).ok_or(InvalidLocation)?;
        let key = PageKey::Column(plan.column, row / Packed::PAGE_ROWS);
        let index = (row % Packed::PAGE_ROWS) as usize;
        if self.pages.get(key).and_then(|page| page.install(index)).is_some() {
            return Err(AlreadyInstalled);
        }
        let install = install.unwrap_or_else(|| fresh(&mut self.numbers.install));
        self.numbers.install = self.numbers.install.max(install);
        let Page::Flat(page) = self.pages.edit(key) else { unreachable!() };
        page.records.replace_with(index, install, fill);
        self.slots.install_at(row, plan.component, self.start.is_some());
        self.invalidate();
        Ok(Root::Component(born, plan.component, install))
    }

    fn array_cell<'a>(&self, place: &'a Place) -> Result<ArrayCell<'a>> {
        let (kind, row, stamp) = place.root.address();
        let row = self.physical(kind, row).ok_or(InvalidLocation)?;
        self.columns.get(&kind).ok_or(InvalidLocation)?;
        let (side, path) = self.route(place);
        let key = self.pages.key(kind, side, row / Packed::PAGE_ROWS);
        let index = (row % Packed::PAGE_ROWS) as usize;
        Ok((key, index, stamp, path))
    }

    fn array_element_cell<'a>(&self, element: &'a Place) -> Result<(ArrayCell<'a>, usize, Witness)> {
        let (key, cell, stamp, path) = self.array_cell(element)?;
        let Some((&(Step::Index(index), witness), path)) = path.split_last() else {
            return Err(InvalidLocation);
        };
        let index = usize::try_from(index).map_err(|_| InvalidLocation)?;
        Ok(((key, cell, stamp, path), index, witness))
    }

    fn check_array_element(page: &ArrayPage<'_, &[u64]>, row: usize, witness: Witness) -> Result<()> {
        if page.epoch != witness.0 || page.witnesses.get(row) != Some(&witness.1) {
            return Err(InvalidLocation);
        }
        Ok(())
    }

    /// 验证数组位置后，同步借出一页载荷、见证和所属安装页的帧备份状态。
    /// `number` 是从零起的页号；空数组没有页。仅适用于元素布局无堆句柄、无内部
    /// 见证的分页数组，不接受旧连续字槽 ABI 物化的数组。
    /// 只可在这次调用的生成段内用借用；不得保存地址、重入世界、越过宿主回调、
    /// 结构修改、让出或帧边界。再次进入须重借并重新校验见证。
    pub fn with_array_page<T>(&self, place: &Place, number: usize,
        run: impl for<'page> FnOnce(ArrayPage<'page, &'page [u64]>) -> T) -> Result<T>
    {
        Ok(run(self.array_page(self.array_cell(place)?, number)?))
    }

    fn array_page(&self, (key, index, stamp, path): ArrayCell<'_>, number: usize)
        -> Result<ArrayPage<'_, &[u64]>>
    {
        let page = self.pages.now.get(key).ok_or(InvalidLocation)?;
        let Page::Rows(rows) = &page.rows else { return Err(InvalidLocation) };
        let cell = rows.get(index).and_then(Option::as_ref)
            .filter(|cell| cell.install == stamp).ok_or(InvalidLocation)?;
        let backup = match (self.pages.active, page.dirty) {
            (false, _) => ArrayBackup::OutsideFrame,
            (true, false) => ArrayBackup::Pending,
            (true, true) => ArrayBackup::Protected,
        };
        cell.data.array_window(path, number, backup)
    }

    /// 从动态数组的元素位置借出只读页和该元素的页内行号，不复制父路径。
    /// 校验根、父路径和目标元素的完整见证后才执行回调；其余行仍须各自核对见证。
    /// 不登记撤销，载荷、见证、备份状态和借用边界同 [`Fast::with_array_page`]。
    pub fn with_array_element_page<T>(&self, element: &Place,
        run: impl for<'page> FnOnce(ArrayPage<'page, &'page [u64]>, usize) -> T) -> Result<T>
    {
        let (cell, index, witness) = self.array_element_cell(element)?;
        let row = index % ARRAY_PAGE_ROWS;
        let page = self.array_page(cell, index / ARRAY_PAGE_ROWS)?;
        Self::check_array_element(&page, row, witness)?;
        Ok(run(page, row))
    }

    /// 同 [`Fast::with_array_page`]，但在交付写权限前先校验位置、布局和页号，
    /// 登记世界帧撤销，并分离目标数组记录页。写权限不覆盖见证列或动态堆句柄。
    /// 有活动帧时交付的状态总是 [`ArrayBackup::Protected`]；段内写字槽不用再测屏障。
    /// 写字槽没有替换元素的语义。编辑结构请退出窗口，调用 [`Fast::edit`] 后再进入。
    ///
    /// ```compile_fail,E0521
    /// # use faux_runtime::{Fast, Place};
    /// fn escape(world: &mut Fast, place: &Place) {
    ///     let mut saved = None;
    ///     world.with_array_page_mut(place, 0, |page| saved = Some(page.words)).unwrap();
    /// }
    /// ```
    /// ```compile_fail,E0500
    /// # use faux_runtime::{Fast, Place};
    /// fn reenter(world: &mut Fast, place: &Place) {
    ///     world.with_array_page_mut(place, 0, |_| world.finish(false)).unwrap();
    /// }
    /// ```
    pub fn with_array_page_mut<T>(&mut self, place: &Place, number: usize,
        run: impl for<'page> FnOnce(ArrayPage<'page, &'page mut [u64]>) -> T) -> Result<T>
    {
        let cell = self.array_cell(place)?;
        self.with_checked_array_page_mut(cell, number, |_| Ok(()), run)
    }

    /// 从动态数组的元素位置借出可写页和该元素的页内行号，不复制父路径。
    /// 最后一段必须是下标投影；先校验根、父路径、数组代数和目标元素见证，
    /// 失败不执行回调，也不登记撤销。其余行仍须各自核对完整见证。
    /// 载荷、见证、备份状态和借用边界同 [`Fast::with_array_page_mut`]。
    pub fn with_array_element_page_mut<T>(&mut self, element: &Place,
        run: impl for<'page> FnOnce(ArrayPage<'page, &'page mut [u64]>, usize) -> T) -> Result<T>
    {
        let (cell, index, witness) = self.array_element_cell(element)?;
        let row = index % ARRAY_PAGE_ROWS;
        self.with_checked_array_page_mut(cell, index / ARRAY_PAGE_ROWS,
            |page| Self::check_array_element(&page, row, witness), |page| run(page, row))
    }

    fn with_checked_array_page_mut<T>(&mut self,
        (key, index, stamp, path): ArrayCell<'_>, number: usize,
        check: impl FnOnce(ArrayPage<'_, &[u64]>) -> Result<()>,
        run: impl for<'page> FnOnce(ArrayPage<'page, &'page mut [u64]>) -> T) -> Result<T>
    {
        let page = self.pages.now.get_mut(key).ok_or(InvalidLocation)?;
        let Page::Rows(rows) = &page.rows else { return Err(InvalidLocation) };
        let cell = rows.get(index).and_then(Option::as_ref)
            .filter(|cell| cell.install == stamp).ok_or(InvalidLocation)?;
        check(cell.data.array_window(path, number, ArrayBackup::OutsideFrame)?)?;
        let backup = if self.pages.active {
            if !page.dirty { Pages::save(&mut self.pages.undo, &mut self.pages.copies, key, page); }
            ArrayBackup::Protected
        } else { ArrayBackup::OutsideFrame };
        let Page::Rows(rows) = &mut page.rows else { unreachable!() };
        Ok(run(rows[index].as_mut().unwrap().data.prepared_array_window(path, number, backup)))
    }
}
/// 链接期解析的固定字段路径，偏移和宽度以 64 位格计。
/// 句柄只适用于签发它的世界布局，不能持久化。仅允许无堆引用的积与标量；
/// 动态投影必须携带逐步见证。
#[derive(Clone)]
pub struct FieldSpan {
    component: Id,
    column: usize,
    layout: Rc<AbiShape>,
    stride: usize,
    offset: usize,
    width: usize,
}

impl FieldSpan {
    /// 行内的字偏移；用来判断同一列里两个字的存放次序。
    pub fn offset(&self) -> usize { self.offset }
}

/// 装载时解析的组件根列，不保存页地址，不进入续体。
#[derive(Clone)]
pub struct ComponentColumn {
    component: Id,
    column: usize,
    world: Rc<()>,
}

/// 会话内的物理组件根缓存。缓存槽不等于缓存校验结果；每个读、写、投影位点都须重新校验。
/// 转发及续体只用 `root()` 给出的逻辑根，恢复时重新解析物理槽。不得跨会话使用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoundComponent {
    entity: EntitySlot,
    component: Id,
    install: Serial,
}
impl BoundComponent {
    /// 不指向任何实体；所有校验都失败。
    pub const DEAD: Self = Self { entity: EntitySlot { slot: 0, generation: 0 }, component: 0, install: 0 };
    #[inline]
    pub fn component(self) -> Id { self.component }
    pub fn root(self) -> Root {
        Root::Component(self.entity.generation, self.component, self.install)
    }
}

#[derive(Clone)]
struct FixedPath {
    kind: Kind,
    column: Option<usize>,
    layout: Rc<AbiShape>,
    offset: usize,
}
impl FixedPath {
    fn page(&self, number: u64) -> PageKey {
        match self.column {
            Some(column) => PageKey::Column(column, number),
            None => PageKey::Other(self.kind, None, number),
        }
    }
}

/// 装载时解析的资源字槽。本会话内可复用；不保存页地址，不进入续体。
#[derive(Clone)]
pub struct ResourceWordPlan(FixedPath);

/// 装载时解析的资源数组元素内的位置。使用范围同 [`ResourceWordPlan`]。
#[derive(Clone)]
pub struct ResourceArrayPlan {
    path: FixedPath,
    inside: usize,
    stride: usize,
    width: usize,
}

impl ResourceArrayPlan {
    /// 元素内的字偏移；用来判断两个字的存放次序。
    pub fn inside(&self) -> usize { self.inside }
    pub fn width(&self) -> usize { self.width }
}

/// 同一会话内记录根的字段投影计划。只含声明字段与基列编号，不保存位置、安装号或页地址。
pub struct RootFieldPlan {
    kind: Kind,
    column: usize,
    fields: Vec<Id>,
    world: Rc<()>,
}

/// 已链接的一级组件字段投影，只用于签发它的会话和静态 `Field` 位点。
/// 不持有位置、页地址或见证；不作为后续读写计划或续体内容。
#[derive(Clone)]
pub struct BoundFieldCheck(ComponentColumn);

/// 装载时解析的标量映射计划。可用于同一世界中该声明的不同安装或激活，
/// 当前活性仍在借用时检查。只含固定字段路径，不带容器内见证或物理地址。
#[derive(Clone)]
pub struct WordMapPlan {
    path: FixedPath,
}
impl FieldSpan {
    pub fn width(&self) -> usize { self.width }
}

#[cold]
fn row_span_mut<'a>(rows: &'a mut Vec<Option<RowData<Packed>>>, dirty: &mut bool,
    undo: &mut PageUndo<Packed>, copies: &mut u64, active: bool, number: u64, index: usize,
    stamp: Serial, span: &FieldSpan) -> Result<&'a mut [u64]>
{
    rows.get(index).and_then(Option::as_ref)
        .filter(|cell| cell.install == stamp).ok_or(InvalidLocation)?
        .data.span(&span.layout, span.offset, span.width)?;
    if active && !*dirty {
        let backup = undo.save_rows(rows);
        undo.pages.push((PageKey::Column(span.column, number), backup));
        *copies += 1;
        *dirty = true;
    }
    Ok(rows[index].as_mut().unwrap().data.span_mut(span.offset, span.width))
}
type QueryCache = BTreeMap<Rc<Query>, CachedQuery>;
struct CachedQuery {
    cursor: Cursor,
    spare: Rc<Candidates>,
    masks: Vec<(u64, u64)>,
}
/// 页屏障后的行借用；只能在当前世界借用期使用。
pub struct Direct<'a>(DirectRow<'a>);
enum DirectRow<'a> {
    Packed(&'a mut Packed),
    Words(&'a mut [u64]),
}
impl Page<Packed> {
    fn direct(&mut self, index: usize) -> Direct<'_> {
        Direct(match self {
            Self::Rows(rows) => DirectRow::Packed(&mut rows[index].as_mut().unwrap().data),
            Self::Flat(page) => DirectRow::Words(page.row_mut(index)),
        })
    }
}
impl Direct<'_> {
    #[inline]
    pub fn word(&self, offset: usize) -> u64 {
        match &self.0 { DirectRow::Packed(row) => row.word(offset), DirectRow::Words(words) => words[offset] }
    }
    #[inline]
    pub fn set_word(&mut self, offset: usize, value: u64) {
        match &mut self.0 { DirectRow::Packed(row) => row.set_word(offset, value), DirectRow::Words(words) => words[offset] = value }
    }
    pub(crate) fn words_mut(&mut self) -> *mut u64 {
        match &mut self.0 { DirectRow::Packed(row) => row.words_mut(), DirectRow::Words(words) => words.as_mut_ptr() }
    }
    #[inline]
    pub fn array_words_mut(&mut self) -> &mut [u64] {
        match &mut self.0 { DirectRow::Packed(row) => row.array_words_mut(), DirectRow::Words(_) => panic!("固定布局行不是动态数组") }
    }
}
pub type Reference = World<Simple>;
impl<S: Storage> Default for World<S> {
    fn default() -> Self {
        Self {
            columns: BTreeMap::new(),
            has_sides: false,
            windows: FrameWindows::default(),
            pages: Pages {
                now: PageDirectory { components: Vec::new(), flat: Vec::new(), flat_resources: Vec::new(),
                    idle: Vec::new(), other: BTreeMap::new(), region: None, region_epoch: 0 },
                column_ids: BTreeMap::new(),
                undo: PageUndo { pages: Vec::new(), words: Vec::new(), rows: Vec::new() },
                active: false, copies: 0,
            },
            alive: Life::default(),
            slots: slots::Slots::default(),
            locals: Bank::default(),
            mail: Bank::default(),
            numbers: Counters {
                frame: 1,
                ..Default::default()
            },
            start: None,
            cache: BTreeMap::new(),
            query_world: Rc::new(()),
            revision: 0,
            revision_clock: 0,
            start_revision: 0,
            builds: 0,
            places: Cell::new(0),
            region_pushes: 0,
            region_describes: 0,
        }
    }
}
impl Root {
    fn address(self) -> (Kind, u64, Serial) {
        match self {
            Root::Local(activation, id) => (Kind::Local(id), activation, 0),
            Root::Resource(id) => (Kind::Resource(id), 0, 0),
            Root::Component(born, id, install) => (Kind::Component(id), born, install),
        }
    }
}
impl<S: Storage> World<S> {
    fn physical(&self, kind: Kind, row: u64) -> Option<u64> {
        match kind { Kind::Component(_) => self.slots.slot(row), _ => Some(row) }
    }
    /// 将逻辑出生号解析为当前槽与代数；销毁后不能重新解析旧出生号。
    pub fn entity_slot(&self, born: u64) -> Result<EntitySlot> {
        Ok(EntitySlot { slot: self.slots.slot(born).ok_or(InvalidLocation)? as u32, generation: born })
    }
    pub fn declare(&mut self, kind: Kind, decl: &Declaration) {
        assert!(self.start.is_none(), "帧中不能声明布局");
        let merged = decl.merged().compile();
        let columns = if matches!(kind, Kind::Local(_)) {
            Columns {
                merged: merged.clone(),
                base: merged,
                sides: BTreeMap::new(),
            }
        } else {
            Columns {
                merged,
                base: decl.base.compile(),
                sides: decl
                    .extensions
                    .iter()
                    .map(|(id, ty, default)| (*id, (ty.compile(), default.clone())))
                    .collect(),
            }
        };
        self.has_sides |= !columns.sides.is_empty();
        if !matches!(kind, Kind::Local(_)) {
            self.pages.declare_column(kind, None, &columns.base);
            for (&side, (shape, _)) in &columns.sides {
                self.pages.declare_column(kind, Some(side), shape);
            }
        }
        assert!(self.columns.insert(kind, columns).is_none(), "声明重复");
    }
    pub fn begin(&mut self) {
        assert!(self.start.is_none(), "帧已打开");
        self.start = Some(self.numbers);
        self.start_revision = self.revision;
        self.windows.begin();
        self.pages.active = true;
        self.locals.active = true;
        self.mail.active = true;
    }
    pub fn finish(&mut self, rollback: bool) {
        self.close(rollback, !rollback);
    }
    /// 提交两帧之间的一次根调用，保持上一帧事件的可见窗口。
    pub fn commit_root(&mut self) {
        self.close(false, false);
    }
    fn close(&mut self, rollback: bool, advance_frame: bool) {
        let old = self.start.take().expect("没有打开帧");
        self.windows.finish(rollback);
        self.pages.finish(rollback);
        self.alive.finish(rollback);
        self.slots.finish(rollback);
        if rollback && let Some(region) = &mut self.pages.now.region { region.slots_changed(); }
        self.locals.finish(rollback);
        self.mail.finish(rollback);
        if rollback {
            self.numbers = old;
            self.revision = self.start_revision;
        } else if advance_frame {
            self.numbers.frame += 1
        }
    }
    pub fn frame(&self) -> u64 {
        self.numbers.frame
    }
    fn invalidate(&mut self) {
        self.revision = fresh(&mut self.revision_clock);
    }
    pub fn next_input(&mut self) -> u64 {
        fresh(&mut self.numbers.input)
    }
    pub fn random(&mut self) -> u64 {
        let next = self
            .numbers
            .random
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.numbers.random = next;
        next
    }
    pub fn counts(&self) -> (u64, u64, u64) {
        (self.pages.copies, self.builds, self.places.get())
    }
    /// 区域数组的追加慢路径与重描述计数；只增不减，不随帧回滚。
    pub fn region_counts(&self) -> RegionCounts {
        RegionCounts { array_pushes: self.region_pushes, array_describes: self.region_describes }
    }
    /// 当前帧平铺记录页撤销区已占用的字节（含安装号）。不计保留容量，
    /// 不含动态页副本、结构日志或经过 VM 的逻辑载荷。
    pub fn flat_undo_bytes(&self) -> usize {
        self.pages.undo.words.len() * std::mem::size_of::<u64>()
    }
    pub fn spawn(&mut self) -> u64 {
        let born = fresh(&mut self.numbers.born);
        if let Some(region) = &mut self.pages.now.region { region.slots_changed(); }
        self.slots.spawn(born, self.start.is_some());
        self.alive.set(born, true);
        if self.start.is_some() {
            self.alive.undo.push((born, false));
        }
        self.invalidate();
        born
    }
    fn installed(&self, kind: Kind, row: u64, side: Option<Id>) -> Option<Serial> {
        let row = self.physical(kind, row)?;
        self.pages
            .get(self.pages.key(kind, side, row / S::PAGE_ROWS))?
            .install((row % S::PAGE_ROWS) as usize)
    }
    fn checked_cell(&self, root: Root, side: Option<Id>) -> Result<(&Page<S>, usize)> {
        let (kind, row, stamp) = root.address();
        let row = self.physical(kind, row).ok_or(InvalidLocation)?;
        let page = self.pages.get(self.pages.key(kind, side, row / S::PAGE_ROWS)).ok_or(InvalidLocation)?;
        let index = (row % S::PAGE_ROWS) as usize;
        if page.install(index) != Some(stamp) { return Err(InvalidLocation); }
        Ok((page, index))
    }
    fn cell(&self, root: Root, side: Option<Id>) -> Result<Cow<'_, S>> {
        let (page, index) = self.checked_cell(root, side)?;
        Ok(match page {
            Page::Rows(rows) => Cow::Borrowed(&rows[index].as_ref().unwrap().data),
            Page::Flat(page) => Cow::Owned(S::from_flat_words(&page.shape, page.row(index))),
        })
    }
    fn page_mut(&mut self, root: Root, side: Option<Id>) -> (&mut Page<S>, usize) {
        let (kind, row, _) = root.address();
        let row = self.physical(kind, row).unwrap();
        let key = self.pages.key(kind, side, row / S::PAGE_ROWS);
        (self.pages.edit(key), (row % S::PAGE_ROWS) as usize)
    }
    fn put_cell(&mut self, root: Root, side: Option<Id>, data: S) {
        let (_, _, install) = root.address();
        let (page, index) = self.page_mut(root, side);
        match page {
            Page::Rows(rows) => {
                if index >= rows.len() { rows.resize_with(index + 1, || None); }
                rows[index] = Some(RowData { install, data });
            }
            Page::Flat(page) => {
                page.records.replace(index, install, data.flat_words());
            }
        }
    }
    fn with_cell_mut<T>(&mut self, root: Root, side: Option<Id>, edit: impl FnOnce(&mut S) -> Result<T>) -> Result<T> {
        self.checked_cell(root, side)?;
        let (page, index) = self.page_mut(root, side);
        match page {
            Page::Rows(rows) => edit(&mut rows[index].as_mut().unwrap().data),
            Page::Flat(page) => {
                let mut value = S::from_flat_words(&page.shape, page.row(index));
                let result = edit(&mut value)?;
                page.row_mut(index).copy_from_slice(value.flat_words());
                Ok(result)
            }
        }
    }
    fn create(&mut self, root: Root, value: &Value) {
        let (kind, _, _) = root.address();
        let cols = &self.columns[&kind];
        if cols.sides.is_empty() {
            let data = S::make(&cols.base, value, &mut self.numbers.witness);
            self.put_cell(root, None, data);
            return;
        }
        let mut base = value.clone();
        let mut extras = Vec::new();
        for (&id, (ty, default)) in &cols.sides {
            let Value::Record(fields) = &mut base else {
                unreachable!()
            };
            let val = fields.remove(&id).unwrap_or_else(|| default.clone());
            extras.push((id, S::make(ty, &val, &mut self.numbers.witness)));
        }
        let data = S::make(&cols.base, &base, &mut self.numbers.witness);
        self.put_cell(root, None, data);
        for (id, data) in extras {
            self.put_cell(root, Some(id), data);
        }
    }
    pub fn resource(&mut self, id: Id, value: &Value) -> Place {
        let root = Root::Resource(id);
        assert!(self.cell(root, None).is_err(), "资源重复初始化");
        self.create(root, value);
        self.place(root).unwrap()
    }
    pub fn local(&mut self, activation: u64, id: Id, value: &Value) -> Place {
        self.scoped_local(activation, activation, id, value)
    }
    pub fn scoped_local(&mut self, owner: u64, identity: u64, id: Id, value: &Value) -> Place {
        let root = Root::Local(identity, id);
        assert!(self.cell(root, None).is_err(), "局部槽重复初始化");
        self.create(root, value);
        self.locals.barrier(&owner);
        self.locals.now.entry(owner).or_default().push((identity, id));
        self.place(root).unwrap()
    }
    pub fn consume_local(&mut self, owner: u64, place: &Place) -> Result<()> {
        let Root::Local(identity, id) = place.root else { return Err(InvalidLocation) };
        if !place.path.is_empty() { return Err(InvalidLocation); }
        let index = self.locals.now.get(&owner).and_then(|cells| cells.iter().position(|cell| *cell == (identity, id))).ok_or(InvalidLocation)?;
        self.locals.barrier(&owner);
        let cells = self.locals.now.get_mut(&owner).unwrap();
        cells.swap_remove(index);
        if cells.is_empty() { self.locals.now.remove(&owner); }
        self.drop_cell(place.root, None);
        Ok(())
    }
    /// 提前结束激活名下的几个局部；其余照旧，到 `leave` 时离场。
    pub fn release_locals(&mut self, owner: u64, released: &[(u64, Id)]) {
        self.locals.barrier(&owner);
        let cells = self.locals.now.get_mut(&owner).expect("激活名下有局部");
        cells.retain(|cell| !released.contains(cell));
        if cells.is_empty() { self.locals.now.remove(&owner); }
        for &(identity, id) in released { self.drop_cell(Root::Local(identity, id), None); }
    }
    pub fn leave(&mut self, activation: u64) {
        if self.locals.now.contains_key(&activation) {
            for (identity, id) in self.locals.remove(&activation).unwrap() {
                self.drop_cell(Root::Local(identity, id), None);
            }
        }
    }
    pub fn install(&mut self, born: u64, id: Id, value: &Value) -> Result<Root> {
        let install = fresh(&mut self.numbers.install);
        self.install_with_clock(born, id, value, install)
    }

    pub fn install_with_clock(&mut self, born: u64, id: Id, value: &Value, install: Serial) -> Result<Root> {
        if !self.alive.contains(born) {
            return Err(InvalidLocation);
        }
        if self.installed(Kind::Component(id), born, None).is_some() {
            return Err(AlreadyInstalled);
        }
        self.numbers.install = self.numbers.install.max(install);
        let root = Root::Component(born, id, install);
        self.create(root, value);
        self.slots.install_at(self.slots.slot(born).unwrap(), id, self.start.is_some());
        self.invalidate();
        Ok(root)
    }
    pub fn component(&self, born: u64, id: Id) -> Result<Root> {
        let stamp = self
            .installed(Kind::Component(id), born, None)
            .ok_or(InvalidLocation)?;
        Ok(Root::Component(born, id, stamp))
    }
    /// 从当前会话的物理槽绑定组件。先校验槽代数，再读取当前安装号；
    /// 返回的仍是能进入逻辑续体的根，不把槽号当持久身份。
    pub fn component_at_slot(&self, entity: EntitySlot, id: Id) -> Result<Root> {
        if !self.slots.contains(entity) { return Err(InvalidLocation); }
        let row = u64::from(entity.slot);
        let key = self.pages.key(Kind::Component(id), None, row / S::PAGE_ROWS);
        let stamp = self.pages.get(key).and_then(|page| page.install((row % S::PAGE_ROWS) as usize))
            .ok_or(InvalidLocation)?;
        Ok(Root::Component(entity.generation, id, stamp))
    }
    fn drop_cell(&mut self, root: Root, side: Option<Id>) {
        let (kind, row, _) = root.address();
        let row = self.physical(kind, row).unwrap();
        let key = self.pages.key(kind, side, row / S::PAGE_ROWS);
        Self::drop_at(&mut self.pages, key, (row % S::PAGE_ROWS) as usize);
    }
    fn drop_at(pages: &mut Pages<S>, key: PageKey, index: usize) {
        let active = pages.active;
        let page = pages.edit_existing(key);
        match page {
            Page::Rows(rows) => rows[index] = None,
            Page::Flat(page) => {
                page.records.remove(index);
            }
        }
        if !active && page.is_empty() {
            pages.now.remove(key);
        }
    }
    fn drop_component_at(&mut self, row: u64, id: Id, base: PageKey) {
        let kind = Kind::Component(id);
        let number = row / S::PAGE_ROWS;
        let index = (row % S::PAGE_ROWS) as usize;
        if self.has_sides {
            for &side in self.columns[&kind].sides.keys() {
                let key = self.pages.key(kind, Some(side), number);
                Self::drop_at(&mut self.pages, key, index);
            }
        }
        Self::drop_at(&mut self.pages, base, index);
    }
    pub fn detach(&mut self, born: u64, id: Id) -> Result<()> {
        let row = self.slots.slot(born).ok_or(InvalidLocation)?;
        let key = self.pages.key(Kind::Component(id), None, row / S::PAGE_ROWS);
        self.pages.get(key).and_then(|page| page.install((row % S::PAGE_ROWS) as usize)).ok_or(InvalidLocation)?;
        self.detach_at(row, id, key);
        Ok(())
    }
    fn detach_at(&mut self, row: u64, id: Id, key: PageKey) {
        self.drop_component_at(row, id, key);
        self.slots.detach_at(row, id, self.start.is_some());
        self.invalidate();
    }

    fn checked_component_slot(&self, root: Root) -> Result<(u64, Id, u64, PageKey)> {
        let Root::Component(born, id, install) = root else { return Err(InvalidLocation) };
        let row = self.slots.slot(born).ok_or(InvalidLocation)?;
        let key = self.pages.key(Kind::Component(id), None, row / S::PAGE_ROWS);
        if self.pages.get(key).and_then(|page| page.install((row % S::PAGE_ROWS) as usize)) != Some(install) {
            return Err(InvalidLocation);
        }
        Ok((born, id, row, key))
    }

    /// 用完整安装根拆除组件；不会拆除同一槽中新安装的组件。
    pub fn detach_root(&mut self, root: Root) -> Result<()> {
        let (_, id, row, key) = self.checked_component_slot(root)?;
        self.detach_at(row, id, key);
        Ok(())
    }

    /// 用查询项的完整组件根销毁整个实体。一次解析出生号并确认安装号，
    /// 随后只遍历该槽的组件；失败不消耗活性、安装号或撤销条目。
    pub fn destroy_root(&mut self, root: Root) -> Result<()> {
        let (born, id, row, key) = self.checked_component_slot(root)?;
        self.destroy_at(born, row, Some((id, key)));
        Ok(())
    }

    pub fn destroy(&mut self, born: u64) -> Result<()> {
        let row = self.slots.slot(born).ok_or(InvalidLocation)?;
        self.destroy_at(born, row, None);
        Ok(())
    }
    fn destroy_at(&mut self, born: u64, row: u64, checked: Option<(Id, PageKey)>) {
        if let Some(region) = &mut self.pages.now.region { region.slots_changed(); }
        let was_live = self.alive.set(born, false);
        debug_assert!(was_live);
        if self.start.is_some() {
            self.alive.undo.push((born, true));
        }
        while let Some(id) = self.slots.pop_component(row, self.start.is_some()) {
            let key = match checked {
                Some((component, key)) if component == id => key,
                _ => self.pages.key(Kind::Component(id), None, row / S::PAGE_ROWS),
            };
            self.drop_component_at(row, id, key);
        }
        self.slots.destroy_at(born, row, self.start.is_some());
        self.invalidate();
    }
    pub fn place(&self, root: Root) -> Result<Place> {
        self.checked_cell(root, None)?;
        self.places.set(self.places.get() + 1);
        Ok(Place { root, path: vec![] })
    }
    pub(crate) fn check_root(&self, root: Root) -> Result<()> {
        self.checked_cell(root, None).map(|_| ())
    }
    fn route<'a>(&self, place: &'a Place) -> (Option<Id>, &'a [(Step, Witness)]) {
        if self.has_sides && let Some((&(Step::Field(id), (0, 0)), tail)) = place.path.split_first()
            && self.columns[&place.root.address().0]
                .sides
                .contains_key(&id)
        {
            return (Some(id), tail);
        }
        (None, &place.path)
    }
    /// 为字段、下标、映射键或变体内部构造位置；见证从当前世界取得，
    /// 不可由调用方用字节偏移或裸地址替代。
    pub fn project(&self, place: &Place, step: Step) -> Result<Place> {
        let mut result = Place {root:place.root,path:vec![]};
        self.project_into(place,step,&mut result)?;
        Ok(result)
    }
    /// 复用目标的路径容量。先检查父路径及新投影，失败不碰目标。
    pub fn project_into(&self, place: &Place, step: Step, result: &mut Place) -> Result<()> {
        let (side, tail) = self.route(place);
        let (page, index) = self.checked_cell(place.root, side)?;
        let stamp = if self.has_sides && place.path.is_empty()
            && matches!(step,Step::Field(id) if self.columns[&place.root.address().0].sides.contains_key(&id))
        {
            (0, 0)
        } else {
            match page {
                Page::Rows(rows) => rows[index].as_ref().unwrap().data.witness(tail, step.clone())?,
                Page::Flat(flat) => {
                    let (_, shape) = flat.locate(tail)?;
                    if !matches!((&shape.plan, &step), (Plan::Fields(fields), Step::Field(id)) if fields.contains_key(id)) {
                        return Err(InvalidLocation);
                    }
                    (0, 0)
                }
            }
        };
        result.root = place.root;
        result.path.reserve((place.path.len()+1).saturating_sub(result.path.len()));
        result.path.clone_from(&place.path);
        result.path.push((step, stamp));
        self.places.set(self.places.get() + 1);
        Ok(())
    }
    /// 校验位置后读出独立的 ABI 值，包括记录、数组和变体（含可选值）。
    /// 返回值不借用世界；读出值不会延长位置见证的有效期。
    pub fn read(&self, place: &Place) -> Result<Value> {
        let (side, tail) = self.route(place);
        let mut value = self.cell(place.root, side)?.read(tail)?;
        if self.has_sides && place.path.is_empty() {
            for &id in self.columns[&place.root.address().0].sides.keys() {
                let Value::Record(fields) = &mut value else {
                    unreachable!()
                };
                fields.insert(id, self.cell(place.root, Some(id))?.read(&[])?);
            }
        }
        Ok(value)
    }
    pub fn try_read(&self, place: &Place) -> Option<Value> {
        self.read(place).ok()
    }
    fn update(
        &mut self,
        root: Root,
        side: Option<Id>,
        tail: &[(Step, Witness)],
        edit: &Edit,
    ) -> Result<Option<Value>> {
        let mut clock = self.numbers.witness;
        let result = self.with_cell_mut(root, side, |cell| cell.edit(tail, edit, &mut clock))?;
        self.numbers.witness = clock;
        Ok(result)
    }
    /// 原生和 VM 共用的事务写入入口。`Write` 写整个 ABI 值，
    /// `Insert`/`Erase` 编辑数组，`Put`/`Remove` 编辑映射。
    /// 输入必须符合装载时验证的区域 ABI；位置由 `project` 取得。
    /// 不另开事务，复用当前帧的页备份与见证更新；`Remove` 返回移除的值。
    pub fn edit(&mut self, place: &Place, edit: &Edit) -> Result<Option<Value>> {
        let (side, tail) = self.route(place);
        if self.has_sides && place.path.is_empty()
            && let Edit::Write(Value::Record(values)) = edit
            && !self.columns[&place.root.address().0].sides.is_empty()
        {
            self.cell(place.root, None)?;
            let mut base = values.clone();
            let sides: Vec<_> = self.columns[&place.root.address().0]
                .sides
                .keys()
                .copied()
                .collect();
            for id in sides {
                self.update(
                    place.root,
                    Some(id),
                    &[],
                    &Edit::Write(base.remove(&id).unwrap()),
                )?;
            }
            return self.update(place.root, None, &[], &Edit::Write(Value::Record(base)));
        }
        self.update(place.root, side, tail, edit)
    }
    /// 按出生顺序冻结候选及其必需组件的安装号。仅缓存独占的缓冲可以回收，
    /// 已交付的游标不受结构编辑、回滚或下一次打开影响。
    /// 世界保留每种查询的描述及两份候选缓冲；稳定负载的重建复用既有容量。
    pub fn open(&mut self, query: &Query) -> Cursor {
        self.prepare_query(query).cursor.clone()
    }

    fn prepare_query(&mut self, query: &Query) -> &CachedQuery {
        if !self.cache.contains_key(query) {
            let query = Rc::new(query.clone());
            let cursor = Cursor { query: query.clone(), candidates: Rc::new(Candidates(Vec::new())), next: 0, epoch: None };
            self.cache.insert(query, CachedQuery { cursor, spare: Rc::new(Candidates(Vec::new())), masks: Vec::new() });
        }
        let cache = self.cache.get_mut(query).unwrap();
        if cache.cursor.epoch.as_ref().is_some_and(|(_, revision)| *revision == self.revision) {
            return cache;
        }
        if Rc::get_mut(&mut cache.cursor.candidates).is_none() {
            std::mem::swap(&mut cache.cursor.candidates, &mut cache.spare);
        }
        if Rc::get_mut(&mut cache.cursor.candidates).is_none() {
            cache.cursor.candidates = Rc::new(Candidates(Vec::new()));
        }
        let candidates = &mut Rc::get_mut(&mut cache.cursor.candidates).unwrap().0;
        let masks = &mut cache.masks;
        candidates.clear();
        masks.clear();
        Self::scan_query(&self.alive, &self.slots, &self.pages, query, |born, page, slot, stamps| {
            candidates.push(born);
            candidates.extend_from_slice(stamps);
            if S::PAGE_ROWS == 64 {
                if masks.last().is_none_or(|item| item.0 != page || item.1 >> slot != 0) {
                    masks.push((page, 0));
                }
                masks.last_mut().unwrap().1 |= 1u64 << slot;
            }
        });
        cache.cursor.epoch = Some((self.query_world.clone(), self.revision));
        self.builds += 1;
        cache
    }

    /// 同步枚举当前命中的出生号和必需组件根，按出生顺序、声明查询项顺序交付。
    /// 用于调用方已有冻结缓冲的装载；不新建运行时游标、不读取可选组件值。
    /// 各根带当前安装见证；调用方须在恢复或跨结构修改后正常校验见证。
    /// 查询的必需与排除项分别不超过八个时，运行时扫描和交付不分配；
    /// 回调若把根复制到自己的冻结缓冲，容量增长和载荷复制由调用方计量。
    pub fn visit_query_roots(&self, query: &Query, mut visit: impl FnMut(u64, &[Root])) {
        self.visit_query_bindings(query, BoundComponent::root, |entity, roots| visit(entity.generation, roots));
    }

    /// 与 `visit_query_roots` 顺序和见证相同，同时交付扫描时已定位的实体槽。
    /// 可将缓存拷入本会话冻结候选；推进旧候选时仍按原位点验证代数与安装号。
    pub fn visit_query_bound(&self, query: &Query, visit: impl FnMut(EntitySlot, &[BoundComponent])) {
        self.visit_query_bindings(query, std::convert::identity, visit);
    }

    fn visit_query_bindings<T>(&self, query: &Query, binding: impl Fn(BoundComponent) -> T,
        mut visit: impl FnMut(EntitySlot, &[T]))
    {
        let mut roots = SmallVec::<[T; 8]>::new();
        Self::scan_query(&self.alive, &self.slots, &self.pages, query, |born, page, slot, stamps| {
            let entity = EntitySlot { slot: (page * S::PAGE_ROWS + slot as u64) as u32, generation: born };
            roots.clear();
            roots.extend(query.required.iter().zip(stamps).map(|(&component, &install)|
                binding(BoundComponent { entity, component, install })));
            visit(entity, &roots);
        });
    }

    /// 按出生顺序枚举命中项。必需项非空且支点列的已安装行数少于全部存活实体时，
    /// 只枚举该列已安装的行并按出生号排序，其余必需与排除项逐项核对；
    /// 否则退回遍历全部存活实体。两种走法产出的顺序与见证相同。
    fn scan_query(alive: &Life, slots: &slots::Slots, pages: &Pages<S>, query: &Query,
        mut visit: impl FnMut(u64, u64, usize, &[Serial]))
    {
        let mut stamps = SmallVec::<[Serial; 8]>::new();
        if let Some(column) = Self::pivot_column(pages, alive, query) {
            let mut borns = SmallVec::<[u64; 64]>::new();
            // 列页可以被摘除（页内实体全部销毁），因此按页号遍历整个目录并跳过空位，
            // 不能停在第一个空位，否则会漏掉后面的页。
            for (row, page) in pages.now.components[column].iter().enumerate() {
                let Some(page) = page.as_ref() else { continue };
                let mut mask = page.rows.occupied();
                while mask != 0 {
                    let slot = mask.trailing_zeros() as usize;
                    mask &= mask - 1;
                    let born = slots.owner(row as u64 * S::PAGE_ROWS + slot as u64);
                    if born != 0 && alive.contains(born) {
                        borns.push(born);
                    }
                }
            }
            borns.sort_unstable();
            let mut last_page = None;
            let mut required = SmallVec::<[_; 8]>::new();
            let mut without = SmallVec::<[_; 8]>::new();
            for born in borns {
                let physical = slots.slot(born).unwrap();
                let page = physical / S::PAGE_ROWS;
                let slot = (physical % S::PAGE_ROWS) as usize;
                if last_page != Some(page) {
                    let column = |id: &Id| pages.get(pages.key(Kind::Component(*id), None, page));
                    required.clear();
                    required.extend(query.required.iter().map(column));
                    without.clear();
                    without.extend(query.without.iter().filter_map(column));
                    last_page = Some(page);
                }
                if without.iter().any(|col| col.install(slot).is_some()) {
                    continue;
                }
                stamps.clear();
                let hit = required.iter().all(|col| {
                    col.and_then(|page| page.install(slot)).map(|stamp| stamps.push(stamp)).is_some()
                });
                if hit {
                    visit(born, page, slot, &stamps);
                }
            }
            return;
        }
        let mut last_page = None;
        let mut required = SmallVec::<[_; 8]>::new();
        let mut without = SmallVec::<[_; 8]>::new();
        for born in alive.iter() {
            let physical = slots.slot(born).unwrap();
            let page = physical / S::PAGE_ROWS;
            let slot = (physical % S::PAGE_ROWS) as usize;
            if last_page != Some(page) {
                let column = |id: &Id| pages.get(pages.key(Kind::Component(*id), None, page));
                required.clear();
                required.extend(query.required.iter().map(column));
                without.clear();
                without.extend(query.without.iter().filter_map(column));
                last_page = Some(page);
            }
            if without
                .iter()
                .any(|col| col.install(slot).is_some())
            {
                continue;
            }
            stamps.clear();
            for col in &required {
                if let Some(stamp) = col.and_then(|page| page.install(slot)) {
                    stamps.push(stamp);
                } else {
                    break;
                }
            }
            if stamps.len() == required.len() {
                visit(born, page, slot, &stamps);
            }
        }
    }

    /// 选出已安装行数最少的必需组件列；只有该列明显稀疏（已安装行数少于存活实体的
    /// 四分之一）时才按列枚举再排序，否则直接遍历存活实体。
    fn pivot_column(pages: &Pages<S>, alive: &Life, query: &Query) -> Option<usize> {
        let total = alive.len() as u64;
        let mut best: Option<(usize, u64)> = None;
        for &id in &query.required {
            let Some(&column) = pages.column_ids.get(&(Kind::Component(id), None)) else { continue };
            let count = pages.now.components[column]
                .iter()
                .filter_map(|page| page.as_ref())
                .map(|page| u64::from(page.rows.occupied().count_ones()))
                .sum();
            if best.is_none_or(|(_, current)| count < current) {
                best = Some((column, count));
            }
        }
        best.filter(|&(_, count)| count.saturating_mul(4) <= total).map(|(column, _)| column)
    }
    #[inline]
    pub fn next_born(&self, cursor: &mut Cursor) -> Option<u64> {
        if let Some((world, revision)) = &cursor.epoch
            && *revision == self.revision && Rc::ptr_eq(&self.query_world, world) {
            let born = *cursor.candidates.0.get(cursor.next)?;
            cursor.next += 1 + cursor.query.required.len();
            return Some(born);
        }
        self.next_born_recheck(cursor)
    }
    #[cold]
    fn next_born_recheck(&self, cursor: &mut Cursor) -> Option<u64> {
        while let Some(&born) = cursor.candidates.0.get(cursor.next) {
            let start = cursor.next + 1;
            cursor.next = start + cursor.query.required.len();
            if self.alive.contains(born)
                && cursor
                    .query
                    .required
                    .iter()
                    .zip(&cursor.candidates.0[start..cursor.next])
                    .all(|(&id, &stamp)| {
                        self.installed(Kind::Component(id), born, None) == Some(stamp)
                    })
                && cursor
                    .query
                    .without
                    .iter()
                    .all(|&id| self.component(born, id).is_err())
            {
                return Some(born);
            }
        }
        None
    }
    pub fn row(&self, cursor: &mut Cursor) -> Option<Row> {
        let born = self.next_born(cursor)?;
        let required = cursor
            .query
            .required
            .iter()
            .map(|&id| self.place(self.component(born, id).unwrap()).unwrap())
            .collect();
        let optional = cursor
            .query
            .optional
            .iter()
            .map(|&id| {
                self.component(born, id)
                    .ok()
                    .map(|root| self.read(&self.place(root).unwrap()).unwrap())
            })
            .collect();
        Some(Row {
            born,
            required,
            optional,
        })
    }
    pub fn enqueue(&mut self, segment: u64, packet: Packet) -> Serial {
        let serial = fresh(&mut self.numbers.queue);
        self.mail.insert(
            serial,
            Envelope {
                frame: self.frame(),
                segment,
                published: false,
                packet,
            },
        );
        serial
    }
    pub fn publish(&mut self, segment: u64) {
        let ids: Vec<_> = self
            .mail
            .now
            .iter()
            .filter(|(_, env)| {
                !env.published && env.frame == self.frame() && env.segment == segment
            })
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.mail.barrier(&id);
            self.mail.now.get_mut(&id).unwrap().published = true;
        }
    }
    pub fn packets(&self) -> impl Iterator<Item = (Serial, &Envelope)> {
        self.mail.now.iter().map(|(&id, env)| (id, env))
    }
    pub fn events(&self, segment: u64, kind: Id) -> impl Iterator<Item = &Value> {
        self.mail
            .now
            .values()
            .filter_map(move |env| match &env.packet {
                Packet::Event(id, value)
                    if *id == kind
                        && env.published
                        && ((env.frame == self.frame() && segment > env.segment)
                            || (env.frame.checked_add(1) == Some(self.frame())
                                && segment <= env.segment)) =>
                {
                    Some(value)
                }
                _ => None,
            })
    }
    pub fn take(&mut self, id: Serial) -> Option<Envelope> {
        self.mail.remove(&id)
    }
    pub fn resume(
        &mut self,
        id: Serial,
        session: &str,
        schemas: &[ResumeKey],
    ) -> Result<Continuation> {
        let env = self.mail.now.get(&id).ok_or(InvalidLocation)?;
        let Packet::Task(task) = &env.packet else {
            unreachable!()
        };
        if task.session != session || task.schemas != schemas {
            return Err(Fault::ResumeMismatch);
        }
        if !env.published {
            return Err(InvalidLocation);
        }
        let Packet::Task(task) = self.take(id).unwrap().packet else {
            unreachable!()
        };
        Ok(task)
    }

    /// 返回世界当前核心计数器 `(frame, born, install, witness)`。
    pub fn counters(&self) -> (u64, u64, u64, u64) {
        (
            self.numbers.frame,
            self.numbers.born,
            self.numbers.install,
            self.numbers.witness,
        )
    }

    /// 按 `born` 升序返回全部存活实体 ID。
    pub fn live_entities(&self) -> Vec<u64> {
        self.alive.iter().collect()
    }

    /// 按组件 `Id` 升序读取实体 `born` 已安装的全部组件 `(component_id, install_serial, Value)`。
    pub fn entity_components(&self, born: u64) -> Result<Vec<(Id, Serial, Value)>> {
        let row = self.slots.slot(born).ok_or(InvalidLocation)?;
        let mut ids: SmallVec<[Id; 4]> = self.slots.components_at(row).iter().copied().collect();
        ids.sort_unstable();
        let mut out = Vec::with_capacity(ids.len());
        for comp_id in ids {
            let root = self.component(born, comp_id)?;
            let Root::Component(_, _, install) = root else {
                unreachable!()
            };
            let value = self.read(&Place { root, path: vec![] })?;
            out.push((comp_id, install, value));
        }
        Ok(out)
    }

    /// 读取全局资源 `id` 的当前值。
    pub fn read_resource(&self, id: Id) -> Result<Value> {
        if !self.columns.contains_key(&Kind::Resource(id)) {
            return Err(InvalidLocation);
        }
        self.read(&Place {
            root: Root::Resource(id),
            path: vec![],
        })
    }

    /// 原子恢复完整世界快照。先校验全部输入，发现任何非法数据直接返回 `Err` 且不破坏原世界状态。
    /// 快照必须带上每个声明过的资源。
    pub fn restore_snapshot(
        &mut self,
        frame: u64,
        born: u64,
        installs: u64,
        witness: u64,
        resources: Vec<(Id, Value)>,
        entities: Vec<(u64, Vec<(Id, Serial, Value)>)>,
    ) -> Result<()> {
        if self.start.is_some() {
            return Err(InvalidLocation);
        }
        usize::try_from(born).map_err(|_| InvalidLocation)?;
        u32::try_from(entities.len()).map_err(|_| InvalidLocation)?;

        let mut seen_resources = BTreeSet::new();
        for (res_id, value) in &resources {
            if !seen_resources.insert(*res_id) {
                return Err(InvalidLocation);
            }
            let cols = self
                .columns
                .get(&Kind::Resource(*res_id))
                .ok_or(InvalidLocation)?;
            if !matches_columns(cols, value) {
                return Err(InvalidLocation);
            }
        }

        let mut seen_entities = BTreeSet::new();
        for (id, comps) in &entities {
            if *id == 0 || *id > born || !seen_entities.insert(*id) {
                return Err(InvalidLocation);
            }
            let mut seen_comps = BTreeSet::new();
            for (comp_id, install, value) in comps {
                if !seen_comps.insert(*comp_id) {
                    return Err(AlreadyInstalled);
                }
                if *install == 0 || *install > installs {
                    return Err(InvalidLocation);
                }
                let cols = self
                    .columns
                    .get(&Kind::Component(*comp_id))
                    .ok_or(InvalidLocation)?;
                if !matches_columns(cols, value) {
                    return Err(InvalidLocation);
                }
            }
        }

        // 每个声明过的资源都存在，是世界的不变式：缺了某个资源的快照整份拒绝，不恢复出缺资源的世界。
        if self
            .columns
            .keys()
            .any(|kind| matches!(kind, Kind::Resource(id) if !seen_resources.contains(id)))
        {
            return Err(InvalidLocation);
        }

        for column in &mut self.pages.now.components {
            column.clear();
        }
        for idle in &mut self.pages.now.idle {
            idle.clear();
        }
        self.pages.now.other.clear();
        self.pages.now.region = None;
        self.pages.now.region_epoch = self.pages.now.region_epoch.wrapping_add(1);
        self.pages.undo.pages.clear();
        self.pages.undo.words.clear();
        self.pages.undo.rows.clear();
        self.pages.active = false;

        self.alive.pages.clear();
        self.alive.undo.clear();
        self.locals.now.clear();
        self.locals.undo.clear();
        self.locals.active = false;
        self.mail.now.clear();
        self.mail.undo.clear();
        self.mail.active = false;
        self.cache.clear();
        self.windows = FrameWindows::default();

        let live_entities: Vec<u64> = seen_entities.into_iter().collect();
        self.slots.restore(born, &live_entities);
        for &id in &live_entities {
            self.alive.set(id, true);
        }

        self.numbers.witness = 0;
        for (id, comps) in entities {
            let slot = self.slots.slot(id).unwrap();
            for (comp_id, install, value) in comps {
                let root = Root::Component(id, comp_id, install);
                self.create(root, &value);
                self.slots.install_at(slot, comp_id, false);
            }
        }
        for (res_id, value) in resources {
            self.create(Root::Resource(res_id), &value);
        }

        self.numbers = Counters {
            born,
            install: installs,
            witness: witness.max(self.numbers.witness),
            queue: 0,
            frame,
            random: 0,
            input: 0,
        };
        self.invalidate();
        Ok(())
    }
}

fn matches_shape(shape: &AbiShape, value: &Value) -> bool {
    match (&shape.plan, value) {
        (Plan::Unit, Value::Unit) => true,
        (Plan::Word, Value::Word(_)) => true,
        (Plan::Fields(fields), Value::Record(values)) => {
            values.len() == fields.len()
                && fields.iter().all(|(id, (_, ty))| {
                    values.get(id).is_some_and(|val| matches_shape(ty, val))
                })
        }
        (Plan::Arms(arms), Value::Case(tag, payload)) => {
            arms.get(tag).is_some_and(|ty| matches_shape(ty, payload))
        }
        (Plan::Array(ty), Value::Array(items)) => {
            items.iter().all(|item| matches_shape(ty, item))
        }
        (Plan::Map(ty, _), Value::Map(items)) => {
            items.values().all(|item| matches_shape(ty, item))
        }
        (Plan::Set, Value::Set(_)) => true,
        (Plan::Text, Value::Text(_)) => true,
        (Plan::Captures(ids), Value::Record(fields)) => ids.iter().eq(fields.keys()),
        (Plan::Large(ty), value) => matches_shape(ty, value),
        _ => false,
    }
}

fn matches_columns(cols: &Columns, value: &Value) -> bool {
    if cols.sides.is_empty() {
        return matches_shape(&cols.base, value);
    }
    let (Plan::Fields(base_fields), Value::Record(values)) = (&cols.base.plan, value) else {
        return false;
    };
    base_fields
        .iter()
        .all(|(id, (_, ty))| values.get(id).is_some_and(|val| matches_shape(ty, val)))
        && values.iter().all(|(id, val)| {
            if base_fields.contains_key(id) {
                true
            } else if let Some((ty, _)) = cols.sides.get(id) {
                matches_shape(ty, val)
            } else {
                false
            }
        })
}
impl Fast {
    pub fn witness_clock(&self) -> Serial {
        self.numbers.witness
    }

    /// 为规范续体重建物理组件缓存；实体已消失时保留一个必然失效的槽代数。
    pub fn restore_component(&self, root: Root) -> Option<BoundComponent> {
        let Root::Component(born, component, install) = root else {
            return None;
        };
        let entity = self.entity_slot(born).unwrap_or(EntitySlot { slot: 0, generation: born });
        Some(BoundComponent { entity, component, install })
    }

    /// 在装载时解析组件根列；既可绑定定长记录，也可绑定含动态字段的记录。
    pub fn link_component_column(&self, component: Id) -> Result<ComponentColumn> {
        let column = *self.pages.column_ids.get(&(Kind::Component(component), None)).ok_or(InvalidLocation)?;
        Ok(ComponentColumn { component, column, world: self.query_world.clone() })
    }

    /// 执行组件绑定位点：从本世界出生号查一次槽，读取当前安装号，不构造 `Place`。
    #[inline]
    pub fn bind_component(&self, born: u64, column: &ComponentColumn) -> Result<BoundComponent> {
        self.bind_resolved_component(self.entity_slot(born)?, column)
    }

    /// 已有物理槽时直接绑定组件。验证槽代数，不从出生号回查槽。
    #[inline]
    pub fn bind_component_at_slot(&self, entity: EntitySlot, column: &ComponentColumn) -> Result<BoundComponent> {
        if !self.slots.contains(entity) { return Err(InvalidLocation); }
        self.bind_resolved_component(entity, column)
    }

    #[inline]
    fn bind_resolved_component(&self, entity: EntitySlot, column: &ComponentColumn) -> Result<BoundComponent> {
        if !Rc::ptr_eq(&self.query_world, &column.world) { return Err(InvalidLocation); }
        let row = u64::from(entity.slot);
        let page = self.pages.now.component(column.column, row / Packed::PAGE_ROWS).ok_or(InvalidLocation)?;
        let install = page.rows.install((row % Packed::PAGE_ROWS) as usize).ok_or(InvalidLocation)?;
        Ok(BoundComponent { entity, component: column.component, install })
    }

    /// 为逻辑组件根重建可选物理缓存，不换安装号、不检查该安装是否仍在。
    /// 只在原语义位点使用后续校验的结果；缓存不存在不应使转发或恢复提前报错。
    #[inline]
    pub fn locate_component(&self, root: Root) -> Option<BoundComponent> {
        let Root::Component(born, component, install) = root else { return None };
        Some(BoundComponent { entity: self.entity_slot(born).ok()?, component, install })
    }

    /// 在根绑定复核或以根为父的投影位点校验代数与原安装号；不构造逻辑路径。
    #[inline]
    pub fn check_bound_component(&self, root: BoundComponent, column: &ComponentColumn) -> Result<()> {
        if root.component != column.component || !Rc::ptr_eq(&self.query_world, &column.world)
            || !self.slots.contains(root.entity) { return Err(InvalidLocation); }
        let row = u64::from(root.entity.slot);
        let page = self.pages.now.component(column.column, row / Packed::PAGE_ROWS).ok_or(InvalidLocation)?;
        if page.rows.install((row % Packed::PAGE_ROWS) as usize) != Some(root.install) { return Err(InvalidLocation); }
        Ok(())
    }

    fn link_fixed_path(&self, kind: Kind, path: &[Id]) -> Result<(FixedPath, &Rc<AbiShape>)> {
        let cols = self.columns.get(&kind).ok_or(InvalidLocation)?;
        let (side, layout, rest) = match path.split_first() {
            Some((field, rest)) if cols.sides.contains_key(field) =>
                (Some(*field), &cols.sides[field].0, rest),
            _ => (None, &cols.base, path),
        };
        let mut offset = 0;
        let mut shape = layout;
        for field in rest {
            let Plan::Fields(fields) = &shape.plan else { return Err(InvalidLocation) };
            let (delta, child) = fields.get(field).ok_or(InvalidLocation)?;
            offset += delta;
            shape = child;
        }
        let column = self.pages.column_ids.get(&(kind, side)).copied();
        Ok((FixedPath { kind, column, layout: layout.clone(), offset }, shape))
    }

    /// 链接组件或资源记录根的一级字段，包括扩展侧列。不是记录根则不生成计划。
    pub fn link_root_fields(&self, kind: Kind) -> Option<RootFieldPlan> {
        let columns = self.columns.get(&kind)?;
        let Plan::Fields(fields) = &columns.merged.plan else { return None };
        Some(RootFieldPlan {
            kind,
            column: *self.pages.column_ids.get(&(kind, None))?,
            fields: fields.keys().copied().collect(),
            world: self.query_world.clone(),
        })
    }

    /// 在装载时验证一级字段属于组件布局，包括扩展侧列；只链接父根基列。
    pub fn link_bound_field_check(&self, component: Id, field: Id) -> Option<BoundFieldCheck> {
        let columns = self.columns.get(&Kind::Component(component))?;
        let Plan::Fields(fields) = &columns.merged.plan else { return None };
        if !fields.contains_key(&field) { return None; }
        self.link_component_column(component).ok().map(BoundFieldCheck)
    }

    /// 在原 `Field` 位点验证实体代数和父根安装号，不构造逻辑路径。
    /// 不验证侧列或动态容器见证；后续读写仍在自己的位点检查目标。
    /// 只有调用方能证明位置不逃逸、后续仅由对应静态计划消费时，才能省去路径实体化。
    #[inline]
    pub fn check_bound_field(&self, bound: BoundComponent, plan: &BoundFieldCheck) -> Result<()> {
        self.check_bound_component(bound, &plan.0)
    }

    /// 在 `Field` 的原位点校验父根的基列安装号，再形成一级字段位置，复用输出路径容量。
    /// 即使字段在侧列，也只校验父根；后续访问在自己的位点校验实际路径。失败不修改输出。
    #[inline]
    pub fn project_root_field_into(&self, root: Root, plan: &RootFieldPlan, field: Id, result: &mut Place) -> Result<()> {
        let (kind, row, stamp) = root.address();
        if kind != plan.kind || !Rc::ptr_eq(&self.query_world, &plan.world) {
            return Err(InvalidLocation);
        }
        let row = self.physical(kind, row).ok_or(InvalidLocation)?;
        self.project_root_field_at(root, row, stamp, plan, field, result)
    }

    /// 以查询捕获的实体槽投影一级字段，不重复定位出生号。校验代数和父根安装号；
    /// 后续读写仍在各自位点校验目标列。输出仍是逻辑位置，失败不修改输出。
    #[inline]
    pub fn project_bound_field_into(&self, bound: BoundComponent, plan: &RootFieldPlan, field: Id, result: &mut Place) -> Result<()> {
        if plan.kind != Kind::Component(bound.component) || !Rc::ptr_eq(&self.query_world, &plan.world)
            || !self.slots.contains(bound.entity) {
            return Err(InvalidLocation);
        }
        self.project_root_field_at(bound.root(), u64::from(bound.entity.slot), bound.install, plan, field, result)
    }

    #[inline]
    fn project_root_field_at(&self, root: Root, row: u64, stamp: Serial, plan: &RootFieldPlan, field: Id, result: &mut Place) -> Result<()> {
        let page = self.pages.now.component(plan.column, row / Packed::PAGE_ROWS).ok_or(InvalidLocation)?;
        if page.rows.install((row % Packed::PAGE_ROWS) as usize) != Some(stamp)
            || plan.fields.binary_search(&field).is_err() {
            return Err(InvalidLocation);
        }
        result.root = root;
        result.path.clear();
        result.path.push((Step::Field(field), (0, 0)));
        self.places.set(self.places.get() + 1);
        Ok(())
    }

    /// 把资源根（空字段路径）或固定投影链接到页列及字偏移。
    /// 支持扩展侧列和含动态兄弟字段的记录；不跨数组、映射、和或间接值。
    pub fn link_resource_word(&self, resource: Id, fields: &[Id]) -> Result<ResourceWordPlan> {
        let (path, shape) = self.link_fixed_path(Kind::Resource(resource), fields)?;
        if !matches!(shape.plan, Plan::Word) { return Err(InvalidLocation); }
        Ok(ResourceWordPlan(path))
    }

    /// 在原读位点校验链接布局和资源活性，按列及字偏移直接读值。
    #[inline]
    pub fn load_resource_word(&self, plan: &ResourceWordPlan) -> Result<u64> {
        let ResourceWordPlan(path) = plan;
        let page = self.pages.get(path.page(0)).ok_or(InvalidLocation)?;
        let Page::Rows(rows) = page else { return Err(InvalidLocation) };
        let cell = rows.first().and_then(Option::as_ref).ok_or(InvalidLocation)?;
        Ok(cell.data.span(&path.layout, path.offset, 1)?[0])
    }

    /// 固定字段路径是否落在资源的一个记录上。
    pub fn has_resource_record(&self, resource: Id, fields: &[Id]) -> bool {
        self.link_fixed_path(Kind::Resource(resource), fields)
            .is_ok_and(|(_, shape)| matches!(shape.plan, Plan::Fields(_)))
    }

    /// 链接资源里一个数组的元素内的固定位置：`fields` 是到数组的字段路径，`inner` 是元素内的字段
    /// 路径。末端须是平铺的（一个字或字的记录）。
    pub fn link_resource_array(&self, resource: Id, fields: &[Id], inner: &[Id]) -> Result<ResourceArrayPlan> {
        let (path, shape) = self.link_fixed_path(Kind::Resource(resource), fields)?;
        let Plan::Array(item) = &shape.plan else { return Err(InvalidLocation) };
        let (mut inside, mut target) = (0, item);
        for field in inner {
            let Plan::Fields(fields) = &target.plan else { return Err(InvalidLocation) };
            let (delta, child) = fields.get(field).ok_or(InvalidLocation)?;
            inside += delta;
            target = child;
        }
        if !target.is_flat() { return Err(InvalidLocation); }
        Ok(ResourceArrayPlan { path, inside, stride: item.cells, width: target.cells })
    }

    /// 按链接好的位置读数组元素里的字，不构造位置；下标不在长度内时没有值。
    /// 每次都重新校验布局和资源活性，等同于在同一处投影再读。
    #[inline]
    pub fn load_resource_element(&self, plan: &ResourceArrayPlan, index: i64) -> Result<Option<&[u64]>> {
        let page = self.pages.get(plan.path.page(0)).ok_or(InvalidLocation)?;
        let Page::Rows(rows) = page else { return Err(InvalidLocation) };
        let cell = rows.first().and_then(Option::as_ref).ok_or(InvalidLocation)?;
        cell.data.array_element(&plan.path.layout, plan.path.offset, index, plan.stride, plan.inside, plan.width)
    }

    /// 写数组元素里的字，走同一帧的页屏障，不改元素见证；下标越界时返回假，不登记备份。
    #[inline]
    pub fn store_resource_element(&mut self, plan: &ResourceArrayPlan, index: i64, words: &[u64]) -> Result<bool> {
        if self.load_resource_element(plan, index)?.is_none() { return Ok(false); }
        let page = self.pages.edit_existing(plan.path.page(0));
        let Page::Rows(rows) = page else { unreachable!() };
        rows[0].as_mut().unwrap().data
            .array_element_mut(plan.path.offset, index as usize, plan.stride, plan.inside, plan.width)
            .copy_from_slice(words);
        Ok(true)
    }

    /// 写入链接好的资源字槽。先验证同一世界的布局和资源活性，再走同一帧的页屏障；
    /// 无效计划不登记备份。仅用于已证明目标是该静态资源投影的操作，不替代动态位置校验。
    #[inline]
    pub fn store_resource_word(&mut self, plan: &ResourceWordPlan, word: u64) -> Result<()> {
        let ResourceWordPlan(path) = plan;
        let (page, ()) = self.pages.edit_checked(path.page(0), |page| {
            let Page::Rows(rows) = page else { return Err(InvalidLocation) };
            let cell = rows.first().and_then(Option::as_ref).ok_or(InvalidLocation)?;
            cell.data.span(&path.layout, path.offset, 1).map(|_| ())
        })?;
        let Page::Rows(rows) = page else { unreachable!() };
        rows[0].as_mut().unwrap().data.span_mut(path.offset, 1)[0] = word;
        Ok(())
    }

    /// 解析根或固定字段路径上的单字映射；没有动态投影。局部声明用 `Kind::Local`。
    /// 末端必须为映射且元素为单字布局；键的逻辑编码仍由装载器按类型提供。
    pub fn link_word_map(&self, kind: Kind, fields: &[Id]) -> Result<WordMapPlan> {
        let (path, shape) = self.link_fixed_path(kind, fields)?;
        let Plan::Map(item, _) = &shape.plan else { return Err(InvalidLocation) };
        if !matches!(item.plan, Plan::Word) { return Err(InvalidLocation); }
        Ok(WordMapPlan { path })
    }

    /// 校验给定根的活性、安装号和布局，再借出一次已做页屏障的映射窗口。
    /// 只接受已证明能用此固定投影代替原位置的调用；借用内逐键操作仍要保持计量及故障次序。
    /// 不得重入世界、跨宿主调用、让出或帧边界；故障由调用方按原位点报告并整帧回滚。
    pub fn with_word_map_plan_mut<T>(&mut self, root: Root, plan: &WordMapPlan,
        run: impl FnOnce(WordMap<'_>) -> T) -> Result<T>
    {
        let (kind, born, stamp) = root.address();
        if kind != plan.path.kind { return Err(InvalidLocation); }
        let row = self.physical(kind, born).ok_or(InvalidLocation)?;
        let index = (row % Packed::PAGE_ROWS) as usize;
        let (page, ()) = self.pages.edit_checked(plan.path.page(row / Packed::PAGE_ROWS), |page| {
            let Page::Rows(rows) = page else { return Err(InvalidLocation) };
            let cell = rows.get(index).and_then(Option::as_ref).filter(|cell| cell.install == stamp)
                .ok_or(InvalidLocation)?;
            cell.data.span(&plan.path.layout, plan.path.offset, 1).map(|_| ())
        })?;
        let Page::Rows(rows) = page else { unreachable!() };
        let map = rows[index].as_mut().unwrap().data.word_map_at(plan.path.offset, &mut self.numbers.witness);
        Ok(run(map))
    }

    /// 用固定计划顺序写入一批已求值的键与字。重复键按顺序覆盖，逐键见证规则不变。
    /// 空批无访问；不能用本入口重排求值、扣费或其他故障点，交错操作应使用计划窗口。
    pub fn put_map_words(&mut self, root: Root, plan: &WordMapPlan, entries: &[(Key, u64)]) -> Result<()> {
        if entries.is_empty() { return Ok(()); }
        self.with_word_map_plan_mut(root, plan, |mut window| window.put_all(entries))
    }

    /// 检查逻辑位置的声明布局，不提前查活性或动态见证；见证故障归实际访存位点。
    pub fn check_place_shape(&self, place: &Place, expected: &AbiShape) -> Result<()> {
        let columns = self.columns.get(&place.root.address().0).ok_or(InvalidLocation)?;
        let mut shape = columns.merged.as_ref();
        for (step, _) in &place.path {
            while let Plan::Large(inner) = &shape.plan { shape = inner; }
            shape = match (&shape.plan, step) {
                (Plan::Fields(fields), Step::Field(id)) => &fields.get(id).ok_or(InvalidLocation)?.1,
                (Plan::Arms(arms), Step::Case(id)) => arms.get(id).ok_or(InvalidLocation)?,
                (Plan::Array(item), Step::Index(_)) | (Plan::Map(item, _), Step::Key(_)) => item,
                _ => return Err(InvalidLocation),
            };
        }
        if shape == expected { Ok(()) } else { Err(InvalidLocation) }
    }

    /// 校验全部动态见证，不构造快照、不复制格子。
    pub fn check_place(&self, place: &Place) -> Result<()> {
        let (side,path) = self.route(place);
        let (page, index) = self.checked_cell(place.root, side)?;
        match page {
            Page::Rows(rows) => rows[index].as_ref().unwrap().data.check_path(path),
            Page::Flat(flat) => flat.locate(path).map(|_| ()),
        }
    }
    /// 动态标量地址的类型化读。对非标量或失效的根、路径不返回格值。
    pub fn load_place_word(&self, place: &Place) -> Result<u64> {
        let (side,path) = self.route(place);
        let (page, index) = self.checked_cell(place.root, side)?;
        match page {
            Page::Rows(rows) => rows[index].as_ref().unwrap().data.path_word(path),
            Page::Flat(flat) => {
                let (offset, shape) = flat.locate(path)?;
                if !matches!(shape.plan, Plan::Word) { return Err(InvalidLocation); }
                Ok(flat.row(index)[offset])
            }
        }
    }
    /// 在同一个安装页内校验完整见证、触发首次写屏障并写入标量字。
    /// 失效或非标量位置不登记撤销；普通页与定长记录页共用当前帧的事务。
    pub fn store_place_word(&mut self, place: &Place, word: u64) -> Result<()> {
        self.with_place_word_mut(place, |target| *target = word)
    }

    /// 从 `project(…, Step::Key(…))` 得到的已有元素位置借出单字。校验整条路径和元素见证后
    /// 才登记页备份；删除重插不复活旧位置。回调只在当前同步操作使用，不得重入世界、调用宿主或让出。
    pub fn with_word_map_entry_mut<T>(&mut self, entry: &Place, run: impl FnOnce(&mut u64) -> T) -> Result<T> {
        if !matches!(entry.path.last(), Some((Step::Key(_), _))) { return Err(InvalidLocation); }
        self.with_place_word_mut(entry, run)
    }

    fn with_place_word_mut<T>(&mut self, place: &Place, run: impl FnOnce(&mut u64) -> T) -> Result<T> {
        use crate::packed::GridPath;
        enum Target { Rows(GridPath), Flat(usize), Inline(usize), Map(usize) }
        let (side, path) = self.route(place);
        let (kind, born, stamp) = place.root.address();
        let row = self.physical(kind, born).ok_or(InvalidLocation)?;
        let key = self.pages.key(kind, side, row / Packed::PAGE_ROWS);
        let index = (row % Packed::PAGE_ROWS) as usize;
        let page = self.pages.now.get_mut(key).ok_or(InvalidLocation)?;
        let backup = self.pages.active && !page.dirty;
        if !backup && let [(Step::Key(key), witness)] = path
            && let Page::Rows(rows) = &mut page.rows
        {
            let cell = rows.get_mut(index).and_then(Option::as_mut)
                .filter(|cell| cell.install == stamp).ok_or(InvalidLocation)?;
            let data = &mut cell.data;
            if data.is_root_map() {
                return data.protected_root_map_word_mut(key, *witness).map(run);
            }
        }
        if page.rows.install(index) != Some(stamp) { return Err(InvalidLocation); }
        let target = match &page.rows {
            Page::Rows(rows) => {
                let data = &rows[index].as_ref().unwrap().data;
                if let Some(offset) = data.inline_word_offset(path) {
                    Target::Inline(offset)
                } else if let [(Step::Key(key), witness)] = path
                    && let Some(slot) = data.root_map_word_slot(key, *witness)
                {
                    Target::Map(slot?)
                } else {
                    Target::Rows(data.resolve_word(path)?)
                }
            }
            Page::Flat(flat) => {
                let (offset, shape) = flat.locate(path)?;
                if !matches!(shape.plan, Plan::Word) { return Err(InvalidLocation); }
                Target::Flat(offset)
            }
        };
        if backup { Pages::save(&mut self.pages.undo, &mut self.pages.copies, key, page); }
        let target = match (&mut page.rows, target) {
            (Page::Rows(rows), Target::Rows(path)) => rows[index].as_mut().unwrap().data.resolved_word_mut(&path),
            (Page::Rows(rows), Target::Inline(offset)) => rows[index].as_mut().unwrap().data.inline_word_mut(offset),
            (Page::Rows(rows), Target::Map(slot)) => rows[index].as_mut().unwrap().data.root_map_word_mut(slot),
            (Page::Flat(flat), Target::Flat(offset)) => &mut flat.row_mut(index)[offset],
            _ => unreachable!(),
        };
        Ok(run(target))
    }
    /// 单次校验映射位置并保护其安装页，然后同步执行多个逐键操作。
    /// 只接受元素布局为一个标量字的映射；无效位置不登记撤销、不调用回调。
    /// 回调必须在结构修改其他位置、宿主调用或让出前退出。已完成的键编辑不会因
    /// 回调返回错误而单独撤销；调用方按原操作归属报告故障，并由当前帧统一回滚。
    /// 映射本身就是安装根时直接借用根上的表；嵌套映射仍校验完整投影。
    pub fn with_word_map_mut<T>(&mut self, place: &Place, run: impl FnOnce(WordMap<'_>) -> T) -> Result<T> {
        let (side, path) = self.route(place);
        let (kind, born, stamp) = place.root.address();
        let row = self.physical(kind, born).ok_or(InvalidLocation)?;
        let key = self.pages.key(kind, side, row / Packed::PAGE_ROWS);
        let index = (row % Packed::PAGE_ROWS) as usize;
        if path.is_empty() {
            let (page, ()) = self.pages.edit_checked(key, |page| {
                let Page::Rows(rows) = page else { return Err(InvalidLocation) };
                let cell = rows.get(index).and_then(Option::as_ref).ok_or(InvalidLocation)?;
                if cell.install != stamp { return Err(InvalidLocation); }
                cell.data.word_map_item().map(|_| ())
            })?;
            let Page::Rows(rows) = page else { unreachable!() };
            let map = rows[index].as_mut().unwrap().data.root_word_map_mut(&mut self.numbers.witness);
            return Ok(run(map));
        }
        let (page, path) = self.pages.edit_checked(key, |page| {
            let Page::Rows(rows) = page else { return Err(InvalidLocation) };
            let cell = rows.get(index).and_then(Option::as_ref).ok_or(InvalidLocation)?;
            if cell.install != stamp { return Err(InvalidLocation); }
            cell.data.resolve_word_map(path)
        })?;
        let Page::Rows(rows) = page else { unreachable!() };
        let map = rows[index].as_mut().unwrap().data.word_map(&path, &mut self.numbers.witness);
        Ok(run(map))
    }
    /// 装载时解析组件的固定标量路径。单字宽的记录不是标量，不能用此入口写入。
    pub fn link_component_word(&self, component: Id, fields: &[Id]) -> Result<FieldSpan> {
        let (path, shape) = self.link_fixed_path(Kind::Component(component), fields)?;
        if !matches!(shape.plan, Plan::Word) { return Err(InvalidLocation); }
        Ok(FieldSpan { component, column: path.column.unwrap(), stride: path.layout.cells,
            layout: path.layout, offset: path.offset, width: 1 })
    }

    /// 装载时把固定路径解析成物理列和格区间。调用者保留句柄和带见证的根，
    /// 每次访问再借用格区间；不能缓存列或页的地址。此句柄不是可供生成代码
    /// 解引用的 C ABI，不能据此依赖 Rust 页目录的内存布局。
    pub fn link_field_span(&self, component: Id, path: &[Id]) -> Result<FieldSpan> {
        let cols = self.columns.get(&Kind::Component(component)).ok_or(InvalidLocation)?;
        let (side, layout, rest) = match path.split_first() {
            Some((field, rest)) if cols.sides.contains_key(field) => (Some(*field), &cols.sides[field].0, rest),
            None if !cols.sides.is_empty() => return Err(InvalidLocation),
            _ => (None, &cols.base, path),
        };
        let mut offset = 0;
        let mut shape = layout.as_ref();
        for field in rest {
            let Plan::Fields(fields) = &shape.plan else {return Err(InvalidLocation)};
            let (delta, child) = fields.get(field).ok_or(InvalidLocation)?;
            offset += delta;
            shape = child;
        }
        if !shape.is_flat() {return Err(InvalidLocation)}
        let column = self.pages.column_ids[&(Kind::Component(component), side)];
        Ok(FieldSpan {component, column, layout:layout.clone(), stride:layout.cells, offset, width:shape.cells})
    }

    /// 验证出生号、安装号及链接布局；返回的借用不能跨世界修改、宿主调用或让出。
    #[inline(always)]
    pub fn row_words(&self, root: Root, span: &FieldSpan) -> Result<&[u64]> {
        let Root::Component(row, id, stamp) = root else { return Err(InvalidLocation) };
        if id != span.component { return Err(InvalidLocation); }
        let row = self.slots.slot(row).ok_or(InvalidLocation)?;
        self.row_words_at(row, stamp, span)
    }

    /// 从已定位的组件读固定字段；校验槽代数、字段所属列及安装号各一次。
    /// `FieldSpan` 必须对应当前操作的静态字段路径，不替代独立投影位点或动态见证。
    #[inline(always)]
    pub fn bound_row_words(&self, root: BoundComponent, span: &FieldSpan) -> Result<&[u64]> {
        if root.component != span.component || !self.slots.contains(root.entity) { return Err(InvalidLocation); }
        self.row_words_at(u64::from(root.entity.slot), root.install, span)
    }

    #[inline(always)]
    fn row_words_at(&self, row: u64, stamp: Serial, span: &FieldSpan) -> Result<&[u64]> {
        let page = self.pages.now.component(span.column, row / Packed::PAGE_ROWS).ok_or(InvalidLocation)?;
        let index = (row % Packed::PAGE_ROWS) as usize;
        match &page.rows {
            Page::Flat(page) => {
                if !page.records.matches(index, stamp) || !Rc::ptr_eq(&page.shape, &span.layout) {
                    return Err(InvalidLocation);
                }
                Ok(page.records.span(index, span.stride, span.offset, span.width))
            }
            Page::Rows(rows) => rows.get(index).and_then(Option::as_ref)
                .filter(|cell| cell.install == stamp).ok_or(InvalidLocation)?
                .data.span(&span.layout, span.offset, span.width),
        }
    }
    /// 先验证安装号和布局，再测试页的脏位，同一帧首次写入才备份整页。
    /// 交付可写切片后，不得保存地址、重入世界或跨结构修改、让出和帧边界使用。
    #[inline(always)]
    pub fn row_words_mut(&mut self, root: Root, span: &FieldSpan) -> Result<&mut [u64]> {
        let Root::Component(row, id, stamp) = root else { return Err(InvalidLocation) };
        if id != span.component { return Err(InvalidLocation); }
        let row = self.slots.slot(row).ok_or(InvalidLocation)?;
        self.row_words_at_mut(row, stamp, span)
    }

    /// 从已定位的组件写固定字段；与逻辑根入口共用校验后的页屏障和撤销。
    /// 不得跨宿主调用、让出、结构修改或帧边界保留切片或地址。
    #[inline(always)]
    pub fn bound_row_words_mut(&mut self, root: BoundComponent, span: &FieldSpan) -> Result<&mut [u64]> {
        if root.component != span.component || !self.slots.contains(root.entity) { return Err(InvalidLocation); }
        self.row_words_at_mut(u64::from(root.entity.slot), root.install, span)
    }

    #[inline(always)]
    fn row_words_at_mut(&mut self, row: u64, stamp: Serial, span: &FieldSpan) -> Result<&mut [u64]> {
        let number = row / Packed::PAGE_ROWS;
        let index = (row % Packed::PAGE_ROWS) as usize;
        let page = self.pages.now.component_mut(span.column, number).ok_or(InvalidLocation)?;
        match &mut page.rows {
            Page::Flat(flat) => {
                if !flat.records.matches(index, stamp) || !Rc::ptr_eq(&flat.shape, &span.layout) {
                    return Err(InvalidLocation);
                }
                if self.pages.active & !page.dirty {
                    save_flat(&mut self.pages.undo, &mut self.pages.copies,
                        PageKey::Column(span.column, number), &flat.records);
                    page.dirty = true;
                }
                Ok(flat.records.span_mut(index, span.stride, span.offset, span.width))
            }
            Page::Rows(rows) => row_span_mut(rows, &mut page.dirty, &mut self.pages.undo,
                &mut self.pages.copies, self.pages.active, number, index, stamp, span),
        }
    }
    pub fn read_field_word(&self, place: &Place, id: Id) -> Result<u64> {
        let (side, path) = self.route(place);
        let (page, index) = self.checked_cell(place.root, side)?;
        if self.has_sides && place.path.is_empty() && let Some((shape, _)) = self.columns[&place.root.address().0].sides.get(&id) {
            if !matches!(shape.plan, Plan::Word) {return Err(InvalidLocation);}
            let (page, index) = self.checked_cell(place.root, Some(id))?;
            return Ok(match page {
                Page::Rows(rows) => rows[index].as_ref().unwrap().data.word(0),
                Page::Flat(flat) => flat.row(index)[0],
            });
        }
        match page {
            Page::Rows(rows) => rows[index].as_ref().unwrap().data.field_word(path, id),
            Page::Flat(flat) => {
                let (offset, shape) = flat.locate(path)?;
                let Plan::Fields(fields) = &shape.plan else { return Err(InvalidLocation); };
                let (delta, field) = fields.get(&id).ok_or(InvalidLocation)?;
                if !matches!(field.plan, Plan::Word) { return Err(InvalidLocation); }
                Ok(flat.row(index)[offset + delta])
            }
        }
    }
    pub fn read_signed_pair(&self, place: &Place) -> Result<[i64; 2]> {
        let (side, path) = self.route(place);
        if self.has_sides && place.path.is_empty() && !self.columns.get(&place.root.address().0).ok_or(InvalidLocation)?.sides.is_empty() {
            return Err(InvalidLocation);
        }
        self.cell(place.root, side)?.signed_pair(path)
    }
    /// 按字段身份顺序写两个有符号格。跨扩展列的整积返回 false，需分列写；
    /// 其余路径检查安装号和逐段见证，页屏障先于格写入，不改变投影身份。
    pub fn store_signed_pair(&mut self, place: &Place, words: [i64; 2]) -> Result<bool> {
        let (side, path) = self.route(place);
        self.checked_cell(place.root, side)?;
        if self.has_sides && path.is_empty() && place.path.is_empty() && !self.columns[&place.root.address().0].sides.is_empty() {
            return Ok(false);
        }
        let mut clock = self.numbers.witness;
        self.with_cell_mut(place.root, side, |cell| cell.store_signed_pair(path, words, &mut clock))?;
        Ok(true)
    }
    /// 借出平铺记录的全部字，按会话布局的格次序。`count` 是布局的格数；跨扩展列的整积没有连续的字，返回空。
    pub fn with_cells<T>(&self, place: &Place, count: usize, read: impl FnOnce(&[u64]) -> T) -> Result<Option<T>> {
        let (side, path) = self.route(place);
        if self.has_sides && place.path.is_empty() && !self.columns.get(&place.root.address().0).ok_or(InvalidLocation)?.sides.is_empty() {
            return Ok(None);
        }
        Ok(self.cell(place.root, side)?.cells(path, count)?.map(read))
    }
    /// 整个写入平铺记录，检查与 `store_signed_pair` 相同；要分列写时返回假，什么也没写。
    pub fn store_cells(&mut self, place: &Place, words: &[u64]) -> Result<bool> {
        let (side, path) = self.route(place);
        if self.cell(place.root, side)?.cells(path, words.len())?.is_none() { return Ok(false); }
        if self.has_sides && path.is_empty() && place.path.is_empty() && !self.columns[&place.root.address().0].sides.is_empty() {
            return Ok(false);
        }
        let mut clock = self.numbers.witness;
        self.with_cell_mut(place.root, side, |cell| cell.store_cells(path, words, &mut clock))?;
        Ok(true)
    }
    pub fn read_pair_i32(&self, place: &Place) -> Result<u64> {
        let (side, path) = self.route(place);
        if self.has_sides && place.path.is_empty() && !self.columns.get(&place.root.address().0).ok_or(InvalidLocation)?.sides.is_empty() {
            return Err(InvalidLocation);
        }
        self.cell(place.root, side)?.pair_i32(path)
    }
    pub fn collection_len(&self, place: &Place) -> Result<i32> {
        let (side, path) = self.route(place);
        self.cell(place.root, side)?.collection_len(path)
    }
    pub fn has_key(&self, place: &Place, key: &Key) -> Result<bool> {
        let (side, path) = self.route(place);
        self.cell(place.root, side)?.has_key(path, key)
    }
    /// 遍历的一行：键还在时是它的位置，不在时是一个失效的位置，读写它才出故障。
    pub fn key_place(&self, place: &Place, key: Key) -> Result<Place> {
        if self.has_key(place, &key)? { return self.project(place, Step::Key(key)); }
        let mut place = place.clone();
        place.path.push((Step::Key(key), (0, 0)));
        Ok(place)
    }
    /// 表里的键，次序不定。
    pub fn map_keys(&self, place: &Place) -> Result<Vec<Key>> {
        let (side, path) = self.route(place);
        self.cell(place.root, side)?.map_keys(path)
    }
    pub fn text(&self, place: &Place) -> Result<&str> {
        let (side, path) = self.route(place);
        let (page, index) = self.checked_cell(place.root, side)?;
        let Page::Rows(rows) = page else { return Err(InvalidLocation); };
        rows[index].as_ref().unwrap().data.text(path)
    }
    pub fn array_first(&self, place: &Place) -> Result<Option<Value>> {
        let (side, path) = self.route(place);
        self.cell(place.root, side)?.array_first(path)
    }
    pub fn array_contains(&self, place: &Place, item: &Value) -> Result<bool> {
        let (side, path) = self.route(place);
        self.cell(place.root, side)?.array_contains(path, item)
    }
    /// 向数组末尾追加已按元素布局编码的 ABI 值，沿用当前事务和容器见证。
    pub fn array_push(&mut self, place: &Place, item: Value) -> Result<()> {
        let len = self.collection_len(place)?;
        self.edit(place, &Edit::Insert(len, item))?;
        Ok(())
    }
    /// 移除并读出数组末尾值；空数组返回 `None`，删去元素的旧位置失效。
    pub fn array_pop(&mut self, place: &Place) -> Result<Option<Value>> {
        let len = self.collection_len(place)?;
        if len == 0 {
            return Ok(None);
        }
        let pos = self.project(place, Step::Index(len - 1))?;
        let last = self.read(&pos)?;
        self.edit(place, &Edit::Erase(len - 1))?;
        Ok(Some(last))
    }
    /// 按查询顺序借用同一物理列的定长记录页。进入回调前已按页备份，
    /// 位图只包含当前查询命中的有效行。回调只可写第一个字段的命中行，
    /// 不可保存地址或重新进入世界；返回 `false` 时不再访问后续页。
    /// `false` 返回值表示布局不适用，且未调用回调。
    pub fn visit_flat_update_pages(
        &mut self,
        query: &Query,
        write: &FieldSpan,
        read: &FieldSpan,
        mut visit: impl FnMut(&mut [u64], u64, usize, usize, usize) -> bool,
    ) -> bool {
        if !query.required.contains(&write.component)
            || write.component != read.component || write.column != read.column
            || write.width != 1 || read.width != 1
            || !self.pages.now.flat.get(write.column).and_then(Option::as_ref)
                .is_some_and(|shape| Rc::ptr_eq(shape, &write.layout) && Rc::ptr_eq(shape, &read.layout))
        { return false; }
        self.prepare_query(query);
        for &(number, mask) in &self.cache[query].masks {
            let Page::Flat(page) = self.pages.edit(PageKey::Column(write.column, number)) else { unreachable!() };
            if !visit(page.records.words_mut(), mask, write.layout.cells, write.offset, read.offset) { break; }
        }
        true
    }

    /// 更新已证明为固定标量的格；回调不能编辑世界结构。
    pub fn update_column_word(
        &mut self,
        query: &Query,
        required: usize,
        side: Option<Id>,
        offset: usize,
        mut update: impl FnMut(u64, &Direct<'_>) -> u64,
    ) {
        let kind = Kind::Component(query.required[required]);
        self.prepare_query(query);
        for &(number, mut mask) in &self.cache[query].masks {
            let key = self.pages.key(kind, side, number);
            let page = self.pages.edit(key);
            while mask != 0 {
                let slot = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                let mut row = page.direct(slot);
                let value = update(self.slots.owner(number * 64 + slot as u64), &row);
                row.set_word(offset, value);
            }
        }
    }
    pub fn visit_column(
        &mut self,
        query: &Query,
        required: usize,
        side: Option<Id>,
        mut visit: impl FnMut(u64, Direct<'_>),
    ) {
        let kind = Kind::Component(query.required[required]);
        self.prepare_query(query);
        for &(number, mut mask) in &self.cache[query].masks {
            let key = self.pages.key(kind, side, number);
            let page = self.pages.edit(key);
            while mask != 0 {
                let slot = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                visit(
                    self.slots.owner(number * 64 + slot as u64),
                    page.direct(slot),
                );
            }
        }
    }
    /// 固定布局组件的整行值按需构造；热字段访问应使用链接后的格视图。
    pub fn root_data(&self, root: Root, side: Option<Id>) -> Result<Cow<'_, Packed>> {
        self.cell(root, side)
    }
}
impl<S: Storage> World<S> {
    pub fn field_access(&self, kind: Kind, id: Id) -> (Option<Id>, usize, &AbiShape) {
        let cols = &self.columns[&kind];
        if let Some((shape, _)) = cols.sides.get(&id) {
            (Some(id), 0, shape)
        } else {
            let (offset, shape) = cols.base.field(id);
            (None, offset, shape)
        }
    }
}
impl Fast {
    pub fn snapshot(&self, place: &Place) -> Result<Packed> {
        let cols = self.columns.get(&place.root.address().0).ok_or(InvalidLocation)?;
        let (side, path) = self.route(place);
        if place.path.is_empty() && !cols.sides.is_empty() {
            let base = self.cell(place.root, None)?;
            let sides: Vec<_> = cols.sides.keys().map(|&id| {
                (cols.merged.field(id).0, self.cell(place.root, Some(id)).unwrap())
            }).collect();
            return Ok(Packed::merge(&cols.merged, &base, sides.iter().map(|(offset, data)| (*offset, data.as_ref()))));
        }
        self.cell(place.root, side)?.snapshot(path)
    }
    /// 在可写借用触发页备份之前检查宿主指定列的容器布局。
    pub(crate) fn column_plan(&self, root: Root, side: Option<Id>) -> Option<&Plan> {
        let columns = self.columns.get(&root.address().0)?;
        Some(match side {
            None => &columns.base.plan,
            Some(id) => &columns.sides.get(&id)?.0.plan,
        })
    }
    pub fn direct(&mut self, root: Root, side: Option<Id>) -> Result<Direct<'_>> {
        self.checked_cell(root, side)?;
        let (page, index) = self.page_mut(root, side);
        Ok(page.direct(index))
    }
    pub fn write_snapshot(&mut self, place: &Place, source: &Packed) -> Result<()> {
        // 拆分侧列或借出可写页之前，先检查整个源值的布局和目标的动态见证。
        self.check_place_shape(place, source.snapshot_shape())?;
        self.check_place(place)?;
        let (side, path) = self.route(place);
        let cols = &self.columns[&place.root.address().0];
        let mut clock = self.numbers.witness;
        if place.path.is_empty() && !cols.sides.is_empty() {
            let base = source.slice(0, &cols.base);
            let sides: Vec<_> = cols
                .sides
                .iter()
                .map(|(&id, (ty, _))| (id, source.slice(cols.merged.field(id).0, ty)))
                .collect();
            self.with_cell_mut(place.root, None, |cell| { cell.assign_snapshot(&base, &mut clock); Ok(()) })?;
            for (id, value) in sides {
                self.with_cell_mut(place.root, Some(id), |cell| { cell.assign_snapshot(&value, &mut clock); Ok(()) })?;
            }
        } else {
            self.with_cell_mut(place.root, side, |cell| cell.write_copy(path, source, &mut clock))?;
        }
        self.numbers.witness = clock;
        Ok(())
    }
}
