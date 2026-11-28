use super::*;
use crate::record_page::{RecordBackup, RecordPage};
use Fault::{AlreadyInstalled, InvalidLocation};
use std::borrow::Cow;
use std::cell::Cell;
mod oracle;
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
    Component(usize, u64),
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
const PAGE_BLOCK: usize = 64;
type PageBlock<S> = [Option<Box<ResidentPage<S>>>; PAGE_BLOCK];
type PageColumn<S> = Vec<Option<Box<PageBlock<S>>>>;
struct PageDirectory<S> {
    components: Vec<PageColumn<S>>,
    flat: Vec<Option<Rc<AbiShape>>>,
    other: BTreeMap<(Kind, Option<Id>, u64), ResidentPage<S>>,
}
impl<S> PageDirectory<S> {
    #[inline]
    fn component(&self, column: usize, number: u64) -> Option<&ResidentPage<S>> {
        let number = usize::try_from(number).ok()?;
        self.components.get(column)?.get(number / PAGE_BLOCK)?.as_ref()?[number % PAGE_BLOCK].as_deref()
    }
    #[inline]
    fn get_mut(&mut self, key: PageKey) -> Option<&mut ResidentPage<S>> {
        match key {
            PageKey::Component(column, number) => {
                let number = usize::try_from(number).ok()?;
                self.components.get_mut(column)?.get_mut(number / PAGE_BLOCK)?.as_mut()?[number % PAGE_BLOCK].as_deref_mut()
            }
            PageKey::Other(kind, side, number) => self.other.get_mut(&(kind, side, number)),
        }
    }
    fn get_or_insert(&mut self, key: PageKey) -> &mut ResidentPage<S> {
        let empty = || ResidentPage { rows: Page::Rows(Vec::new()), dirty: false };
        match key {
            PageKey::Component(column, number) => {
                let number = usize::try_from(number).expect("组件页号超出地址空间");
                let blocks = &mut self.components[column];
                let block = number / PAGE_BLOCK;
                if blocks.len() <= block {
                    blocks.resize_with(block + 1, || None);
                }
                blocks[block].get_or_insert_with(|| Box::new(std::array::from_fn(|_| None)))
                    [number % PAGE_BLOCK].get_or_insert_with(|| Box::new(match &self.flat[column] {
                        Some(shape) => ResidentPage {
                            rows: Page::Flat(FlatPage { shape: shape.clone(), records: RecordPage::new(shape.cells) }),
                            dirty: false,
                        },
                        None => empty(),
                    }))
            }
            PageKey::Other(kind, side, number) => self.other.entry((kind, side, number)).or_insert_with(empty),
        }
    }
    fn remove(&mut self, key: PageKey) {
        match key {
            PageKey::Component(column, number) => {
                let number = usize::try_from(number).unwrap();
                let blocks = &mut self.components[column];
                let index = number / PAGE_BLOCK;
                let block = blocks[index].as_mut().unwrap();
                block[number % PAGE_BLOCK] = None;
                if block.iter().all(Option::is_none) {
                    blocks[index] = None;
                    while blocks.last().is_some_and(Option::is_none) {
                        blocks.pop();
                    }
                }
            }
            PageKey::Other(kind, side, number) => { self.other.remove(&(kind, side, number)); }
        }
    }
}
struct Pages<S> {
    now: PageDirectory<S>,
    component_ids: BTreeMap<(Id, Option<Id>), usize>,
    undo: PageUndo<S>,
    active: bool,
    copies: u64,
}
enum PageBackup<S> {
    Rows(Vec<Option<RowData<S>>>),
    Flat(RecordBackup),
}
struct PageUndo<S> {
    pages: Vec<(PageKey, PageBackup<S>)>,
    words: Vec<u64>,
}
impl<S: Clone> Pages<S> {
    fn declare_component(&mut self, id: Id, side: Option<Id>, flat: Option<Rc<AbiShape>>) {
        self.component_ids.insert((id, side), self.now.components.len());
        self.now.components.push(Vec::new());
        self.now.flat.push(flat);
    }
    fn key(&self, kind: Kind, side: Option<Id>, number: u64) -> PageKey {
        if let Kind::Component(id) = kind
            && let Some(&column) = self.component_ids.get(&(id, side)) {
            return PageKey::Component(column, number);
        }
        PageKey::Other(kind, side, number)
    }
    fn get(&self, key: PageKey) -> Option<&Page<S>> {
        match key {
            PageKey::Component(column, number) => self.now.component(column, number),
            PageKey::Other(kind, side, number) => self.now.other.get(&(kind, side, number)),
        }.map(|page| &page.rows)
    }
    #[inline]
    fn edit(&mut self, key: PageKey) -> &mut Page<S> {
        let page = self.now.get_or_insert(key);
        if self.active && !page.dirty {
            Self::save(&mut self.undo, &mut self.copies, key, page);
        }
        &mut page.rows
    }
    #[cold]
    fn save(undo: &mut PageUndo<S>, copies: &mut u64, key: PageKey, page: &mut ResidentPage<S>) {
        *copies += u64::from(!page.rows.is_empty());
        let backup = match &page.rows {
            Page::Rows(rows) => PageBackup::Rows(rows.clone()),
            Page::Flat(flat) => PageBackup::Flat(flat.records.backup(&mut undo.words)),
        };
        undo.pages.push((key, backup));
        page.dirty = true;
    }
    fn finish(&mut self, rollback: bool) {
        for (key, saved) in self.undo.pages.drain(..) {
            let page = self.now.get_mut(key).unwrap();
            if rollback {
                match (&mut page.rows, saved) {
                    (Page::Rows(rows), PageBackup::Rows(saved)) => *rows = saved,
                    (Page::Flat(flat), PageBackup::Flat(saved)) =>
                        flat.records.restore(saved, &self.undo.words),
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
    epoch: Option<Rc<()>>,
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
    locals: Bank<u64, Vec<(u64, Id)>>,
    mail: Bank<Serial, Envelope>,
    numbers: Counters,
    start: Option<Counters>,
    cache: QueryCache,
    epoch: Option<Rc<()>>,
    old_cache: Option<(QueryCache, Option<Rc<()>>)>,
    builds: u64,
    places: Cell<u64>,
}
pub type Fast = World<Packed>;
/// 链接期解析的固定字段路径，偏移和宽度以 64 位格计。
/// 句柄只适用于签发它的世界布局，不能持久化。仅允许无堆引用的积与标量；
/// 动态投影必须携带逐步见证。
pub struct FieldSpan {
    component: Id,
    column: usize,
    layout: Rc<AbiShape>,
    offset: usize,
    width: usize,
}
impl FieldSpan {
    pub fn width(&self) -> usize { self.width }
}
type QueryCache = BTreeMap<Query, (Cursor, Rc<Vec<(u64, u64)>>)>;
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
                now: PageDirectory { components: Vec::new(), flat: Vec::new(), other: BTreeMap::new() },
                component_ids: BTreeMap::new(),
                undo: PageUndo { pages: Vec::new(), words: Vec::new() },
                active: false, copies: 0,
            },
            alive: Life::default(),
            locals: Bank::default(),
            mail: Bank::default(),
            numbers: Counters {
                frame: 1,
                ..Default::default()
            },
            start: None,
            cache: BTreeMap::new(),
            epoch: None,
            old_cache: None,
            builds: 0,
            places: Cell::new(0),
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
        if let Kind::Component(id) = kind {
            let flat = |shape: &Rc<AbiShape>| (S::FLAT_COMPONENTS && S::PAGE_ROWS == 64 && shape.is_flat()).then(|| shape.clone());
            self.pages.declare_component(id, None, flat(&columns.base));
            for (&side, (shape, _)) in &columns.sides {
                self.pages.declare_component(id, Some(side), flat(shape));
            }
        }
        assert!(self.columns.insert(kind, columns).is_none(), "声明重复");
    }
    pub fn begin(&mut self) {
        assert!(self.start.is_none(), "帧已打开");
        self.start = Some(self.numbers);
        self.windows.begin();
        self.pages.active = true;
        self.locals.active = true;
        self.mail.active = true;
    }
    pub fn finish(&mut self, rollback: bool) {
        let old = self.start.take().expect("没有打开帧");
        self.windows.finish(rollback);
        self.pages.finish(rollback);
        self.alive.finish(rollback);
        self.locals.finish(rollback);
        self.mail.finish(rollback);
        if rollback {
            self.numbers = old;
            if let Some((cache, epoch)) = self.old_cache.take() {
                self.cache = cache;
                self.epoch = epoch;
            }
        } else {
            self.old_cache = None;
            self.numbers.frame += 1
        }
    }
    pub fn frame(&self) -> u64 {
        self.numbers.frame
    }
    fn invalidate(&mut self) {
        if self.start.is_some() && self.old_cache.is_none() {
            self.old_cache = Some((std::mem::take(&mut self.cache), self.epoch.take()));
        } else {
            self.cache.clear();
            self.epoch = None;
        }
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
    pub fn spawn(&mut self) -> u64 {
        let born = fresh(&mut self.numbers.born);
        self.alive.set(born, true);
        if self.start.is_some() {
            self.alive.undo.push((born, false));
        }
        self.invalidate();
        born
    }
    fn installed(&self, kind: Kind, row: u64, side: Option<Id>) -> Option<Serial> {
        self.pages
            .get(self.pages.key(kind, side, row / S::PAGE_ROWS))?
            .install((row % S::PAGE_ROWS) as usize)
    }
    fn checked_cell(&self, root: Root, side: Option<Id>) -> Result<(&Page<S>, usize)> {
        let (kind, row, stamp) = root.address();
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
    pub fn leave(&mut self, activation: u64) {
        if self.locals.now.contains_key(&activation) {
            for (identity, id) in self.locals.remove(&activation).unwrap() {
                self.drop_cell(Root::Local(identity, id), None);
            }
        }
    }
    pub fn install(&mut self, born: u64, id: Id, value: &Value) -> Result<Root> {
        if !self.alive.contains(born) {
            return Err(InvalidLocation);
        }
        if self.installed(Kind::Component(id), born, None).is_some() {
            return Err(AlreadyInstalled);
        }
        let root = Root::Component(born, id, fresh(&mut self.numbers.install));
        self.create(root, value);
        self.invalidate();
        Ok(root)
    }
    pub fn component(&self, born: u64, id: Id) -> Result<Root> {
        let stamp = self
            .installed(Kind::Component(id), born, None)
            .ok_or(InvalidLocation)?;
        Ok(Root::Component(born, id, stamp))
    }
    fn drop_cell(&mut self, root: Root, side: Option<Id>) {
        let (page, index) = self.page_mut(root, side);
        match page {
            Page::Rows(rows) => rows[index] = None,
            Page::Flat(page) => {
                page.records.remove(index);
            }
        }
        let (kind, row, _) = root.address();
        let key = self.pages.key(kind, side, row / S::PAGE_ROWS);
        if !self.pages.active && self.pages.get(key).unwrap().is_empty() {
            self.pages.now.remove(key);
        }
    }
    pub fn detach(&mut self, born: u64, id: Id) -> Result<()> {
        let root = self.component(born, id)?;
        let sides: Vec<_> = self.columns[&Kind::Component(id)]
            .sides
            .keys()
            .copied()
            .collect();
        for id in sides {
            self.drop_cell(root, Some(id))
        }
        self.drop_cell(root, None);
        self.invalidate();
        Ok(())
    }
    pub fn destroy(&mut self, born: u64) -> Result<()> {
        if !self.alive.set(born, false) { return Err(InvalidLocation); }
        if self.start.is_some() {
            self.alive.undo.push((born, true));
        }
        let ids: Vec<_> = self
            .columns
            .keys()
            .filter_map(|kind| match kind {
                Kind::Component(id) if self.component(born, *id).is_ok() => Some(*id),
                _ => None,
            })
            .collect();
        for id in ids {
            self.detach(born, id)?
        }
        self.invalidate();
        Ok(())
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
    pub fn open(&mut self, query: &Query) -> Cursor {
        if let Some((cursor, _)) = self.cache.get(query) {
            return cursor.clone();
        }
        let mut candidates = Vec::new();
        let mut masks: Vec<(u64, u64)> = Vec::new();
        let mut last_page = None;
        let mut required = Vec::new();
        let mut without = Vec::new();
        for born in self.alive.iter() {
            let page = born / S::PAGE_ROWS;
            let slot = (born % S::PAGE_ROWS) as usize;
            if last_page != Some(page) {
                let column = |id: &Id| self.pages.get(self.pages.key(Kind::Component(*id), None, page));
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
            let start = candidates.len();
            candidates.push(born);
            for col in &required {
                if let Some(stamp) = col.and_then(|page| page.install(slot)) {
                    candidates.push(stamp)
                } else {
                    candidates.truncate(start);
                    break;
                }
            }
            if candidates.len() > start && S::PAGE_ROWS == 64 {
                if masks.last().is_none_or(|item| item.0 != page) {
                    masks.push((page, 0));
                }
                masks.last_mut().unwrap().1 |= 1u64 << slot;
            }
        }
        let cursor = Cursor {
            query: Rc::new(query.clone()),
            candidates: Rc::new(Candidates(candidates)),
            next: 0,
            epoch: Some(self.epoch.get_or_insert_with(|| Rc::new(())).clone()),
        };
        self.cache
            .insert(query.clone(), (cursor.clone(), Rc::new(masks)));
        self.builds += 1;
        cursor
    }
    #[inline]
    pub fn next_born(&self, cursor: &mut Cursor) -> Option<u64> {
        if let (Some(current), Some(saved)) = (&self.epoch, &cursor.epoch)
            && Rc::ptr_eq(current, saved) {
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
}
impl Fast {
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
    pub fn store_place_word(&mut self, place: &Place, word: u64) -> Result<()> {
        let (side, path) = self.route(place);
        if let (Page::Flat(flat), _) = self.checked_cell(place.root, side)? {
            let (offset, shape) = flat.locate(path)?;
            if !matches!(shape.plan, Plan::Word) { return Err(InvalidLocation); }
            let (Page::Flat(flat), index) = self.page_mut(place.root, side) else { unreachable!() };
            flat.row_mut(index)[offset] = word;
            return Ok(());
        }
        self.load_place_word(place)?;
        self.edit(place,&Edit::Write(Value::Word(word))).map(|_| ())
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
        let column = self.pages.component_ids[&(component, side)];
        Ok(FieldSpan {component, column, layout:layout.clone(), offset, width:shape.cells})
    }

    /// 验证出生号、安装号及链接布局；返回的借用不能跨世界修改、宿主调用或让出。
    #[inline]
    pub fn row_words(&self, root: Root, span: &FieldSpan) -> Result<&[u64]> {
        let Root::Component(row, id, stamp) = root else { return Err(InvalidLocation) };
        if id != span.component { return Err(InvalidLocation); }
        let page = self.pages.now.component(span.column, row / Packed::PAGE_ROWS).ok_or(InvalidLocation)?;
        let index = (row % Packed::PAGE_ROWS) as usize;
        match &page.rows {
            Page::Flat(page) => {
                if !page.records.matches(index, stamp) || !Rc::ptr_eq(&page.shape, &span.layout) {
                    return Err(InvalidLocation);
                }
                Ok(&page.row(index)[span.offset..span.offset + span.width])
            }
            Page::Rows(rows) => rows.get(index).and_then(Option::as_ref)
                .filter(|cell| cell.install == stamp).ok_or(InvalidLocation)?
                .data.span(&span.layout, span.offset, span.width),
        }
    }
    /// 先验证安装号和布局，再测试页的脏位，同一帧首次写入才备份整页。
    /// 交付可写切片后，不得保存地址、重入世界或跨结构修改、让出和帧边界使用。
    #[inline]
    pub fn row_words_mut(&mut self, root: Root, span: &FieldSpan) -> Result<&mut [u64]> {
        let Root::Component(row, id, stamp) = root else { return Err(InvalidLocation) };
        if id != span.component { return Err(InvalidLocation); }
        let key = PageKey::Component(span.column, row / Packed::PAGE_ROWS);
        let index = (row % Packed::PAGE_ROWS) as usize;
        let page = self.pages.now.get_mut(key).ok_or(InvalidLocation)?;
        match &page.rows {
            Page::Flat(page) => {
                if !page.records.matches(index, stamp) || !Rc::ptr_eq(&page.shape, &span.layout) {
                    return Err(InvalidLocation);
                }
            }
            Page::Rows(rows) => {
                rows.get(index).and_then(Option::as_ref)
                    .filter(|cell| cell.install == stamp).ok_or(InvalidLocation)?
                    .data.span(&span.layout, span.offset, span.width)?;
            }
        }
        if self.pages.active && !page.dirty {
            Pages::save(&mut self.pages.undo, &mut self.pages.copies, key, page);
        }
        Ok(match &mut page.rows {
            Page::Flat(page) => &mut page.row_mut(index)[span.offset..span.offset + span.width],
            Page::Rows(rows) => rows[index].as_mut().unwrap().data.span_mut(span.offset, span.width),
        })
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
    pub fn array_push(&mut self, place: &Place, item: Value) -> Result<()> {
        let len = self.collection_len(place)?;
        self.edit(place, &Edit::Insert(len, item))?;
        Ok(())
    }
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
        if !self.cache.contains_key(query) {
            self.open(query);
        }
        for &(number, mut mask) in self.cache[query].1.iter() {
            let key = self.pages.key(kind, side, number);
            let page = self.pages.edit(key);
            while mask != 0 {
                let slot = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                let mut row = page.direct(slot);
                let value = update(number * 64 + slot as u64, &row);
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
        if !self.cache.contains_key(query) {
            self.open(query);
        }
        for &(number, mut mask) in self.cache[query].1.iter() {
            let key = self.pages.key(kind, side, number);
            let page = self.pages.edit(key);
            while mask != 0 {
                let slot = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                visit(
                    number * 64 + slot as u64,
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
        let (side, path) = self.route(place);
        if place.path.is_empty() && !self.columns[&place.root.address().0].sides.is_empty() {
            let cols = &self.columns[&place.root.address().0];
            let base = self.cell(place.root, None)?;
            let sides: Vec<_> = cols.sides.keys().map(|&id| {
                (cols.merged.field(id).0, self.cell(place.root, Some(id)).unwrap())
            }).collect();
            return Ok(Packed::merge(&cols.merged, &base, sides.iter().map(|(offset, data)| (*offset, data.as_ref()))));
        }
        self.cell(place.root, side)?.snapshot(path)
    }
    pub fn direct(&mut self, root: Root, side: Option<Id>) -> Result<Direct<'_>> {
        self.checked_cell(root, side)?;
        let (page, index) = self.page_mut(root, side);
        Ok(page.direct(index))
    }
    pub fn write_snapshot(&mut self, place: &Place, source: &Packed) -> Result<()> {
        let (side, path) = self.route(place);
        self.cell(place.root, side)?;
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
