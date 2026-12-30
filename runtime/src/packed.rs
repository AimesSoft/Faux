use super::*;
use Fault::InvalidLocation;
use rustc_hash::FxHashMap;
use smallvec::{SmallVec, smallvec};
mod array;
use array::Records;
pub(crate) use array::ArrayTag;
pub use array::{ArrayBackup, ArrayPage, NestedPage, ARRAY_PAGE_ROWS};

#[derive(Clone)]
pub struct Packed {
    shape: Rc<AbiShape>,
    grid: Grid,
}
#[derive(Clone, Default)]
struct Grid {
    words: SmallVec<[u64; 2]>,
    heaps: BTreeMap<usize, Rc<Heap>>,
    epochs: Epochs,
}
#[derive(Clone, Default)]
enum Epochs {
    #[default]
    Empty,
    One(usize, Serial),
    Many(BTreeMap<usize, Serial>),
}
impl Epochs {
    fn insert(&mut self, slot: usize, stamp: Serial) {
        match self {
            Self::Empty => *self = Self::One(slot, stamp),
            Self::One(old_slot, old_stamp) if *old_slot == slot => *old_stamp = stamp,
            Self::One(old_slot, old_stamp) => {
                *self = Self::Many(BTreeMap::from([(*old_slot, *old_stamp), (slot, stamp)]));
            }
            Self::Many(entries) => { entries.insert(slot, stamp); }
        }
    }
    fn retain(&mut self, mut keep: impl FnMut(&usize, &mut Serial) -> bool) {
        match self {
            Self::Empty => (),
            Self::One(slot, stamp) => {
                if !keep(slot, stamp) { *self = Self::Empty; }
            }
            Self::Many(entries) => {
                entries.retain(keep);
                match entries.len() {
                    0 => *self = Self::Empty,
                    1 => {
                        let (&slot, &stamp) = entries.first_key_value().unwrap();
                        *self = Self::One(slot, stamp);
                    }
                    _ => (),
                }
            }
        }
    }
    fn range(&self, range: impl std::ops::RangeBounds<usize>) -> impl Iterator<Item = (usize, Serial)> + '_ {
        let (one, many) = match self {
            Self::Empty => (None, None),
            Self::One(slot, stamp) => (range.contains(slot).then_some((*slot, *stamp)), None),
            Self::Many(entries) => (None, Some(entries.range(range))),
        };
        one.into_iter().chain(many.into_iter().flatten().map(|(&slot, &stamp)| (slot, stamp)))
    }
}
impl std::ops::Index<&usize> for Epochs {
    type Output = Serial;

    #[inline]
    fn index(&self, slot: &usize) -> &Serial {
        match self {
            Self::One(at, stamp) if at == slot => stamp,
            Self::Many(entries) => &entries[slot],
            _ => unreachable!("缺少容器代数"),
        }
    }
}
impl Extend<(usize, Serial)> for Epochs {
    fn extend<T: IntoIterator<Item = (usize, Serial)>>(&mut self, entries: T) {
        for (slot, stamp) in entries { self.insert(slot, stamp); }
    }
}
impl FromIterator<(usize, Serial)> for Epochs {
    fn from_iter<T: IntoIterator<Item = (usize, Serial)>>(entries: T) -> Self {
        let mut epochs = Self::Empty;
        epochs.extend(entries);
        epochs
    }
}
#[cfg(test)]
mod epoch_tests {
    use super::Epochs;

    #[test]
    fn copy_and_retain_preserve_slot_epochs() {
        let mut epochs = Epochs::default();
        epochs.insert(4, 11);
        epochs.insert(4, 12);
        assert!(matches!(epochs, Epochs::One(4, 12)));
        epochs.extend([(0, 13), (8, 14)]);
        let mut copy: Epochs = epochs.range(4..9).map(|(slot, stamp)| (slot - 4, stamp)).collect();
        assert_eq!(copy.range(..).collect::<Vec<_>>(), [(0, 12), (4, 14)]);
        copy.retain(|slot, _| *slot == 4);
        assert!(matches!(copy, Epochs::One(4, 14)));
        copy.retain(|_, _| false);
        assert!(matches!(copy, Epochs::Empty));
        assert_eq!(epochs[&0], 13);
    }
}
enum GridHop {
    Large(usize),
    Array(usize, usize),
    Map(usize, usize),
}
#[derive(Default)]
pub(crate) struct GridPath {
    hops: SmallVec<[GridHop; 4]>,
    at: usize,
}
#[derive(Clone)]
struct Entry {
    serial: Serial,
    item: Packed,
}
#[derive(Clone)]
enum MapSlots {
    Words(Grid),
    Packed(Vec<Option<Entry>>),
}
#[derive(Clone)]
struct Table {
    index: KeyIndex,
    slots: MapSlots,
    free: Vec<usize>,
}
#[derive(Clone, Default)]
struct KeyIndex {
    ints: FxHashMap<i32, usize>,
    bytes: FxHashMap<IndexKey, usize>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
enum IndexKey {
    Number(u64),
    Bytes(Rc<[u8]>),
}
impl IndexKey {
    fn of(bytes: &Rc<[u8]>) -> Self {
        if let Ok(word) = bytes.as_ref().try_into() {
            Self::Number(u64::from_be_bytes(word))
        } else {
            Self::Bytes(bytes.clone())
        }
    }
    fn key(&self) -> Key {
        match self {
            Self::Number(value) => Key::unsigned(*value),
            Self::Bytes(bytes) => Key::Bytes(bytes.clone()),
        }
    }
}
impl KeyIndex {
    #[inline]
    fn slot(&self, key: &Key) -> Option<usize> {
        match key {
            Key::Int(value) => self.ints.get(value).copied(),
            Key::Bytes(bytes) => self.bytes.get(&IndexKey::of(bytes)).copied(),
        }
    }
    fn insert(&mut self, key: &Key, slot: usize) {
        match key {
            Key::Int(value) => { self.ints.insert(*value, slot); }
            Key::Bytes(bytes) => { self.bytes.insert(IndexKey::of(bytes), slot); }
        }
    }
    fn remove(&mut self, key: &Key) -> Option<usize> {
        match key {
            Key::Int(value) => self.ints.remove(value),
            Key::Bytes(bytes) => self.bytes.remove(&IndexKey::of(bytes)),
        }
    }
    fn len(&self) -> usize { self.ints.len() + self.bytes.len() }
    fn iter(&self) -> impl Iterator<Item = (Key, usize)> + '_ {
        self.ints.iter().map(|(&key, &slot)| (Key::Int(key), slot))
            .chain(self.bytes.iter().map(|(key, &slot)| (key.key(), slot)))
    }
}
impl Table {
    fn new(shape: &AbiShape) -> Self {
        let slots = if matches!(shape.plan, Plan::Word) {
            MapSlots::Words(Grid::default())
        } else {
            MapSlots::Packed(Vec::new())
        };
        Self { index: KeyIndex::default(), slots, free: Vec::new() }
    }
    fn slot(&self, key: &Key) -> Option<usize> {
        self.index.slot(key)
    }
    fn stamp(&self, slot: usize) -> Serial {
        match &self.slots {
            MapSlots::Words(grid) => grid.words[2 * slot],
            MapSlots::Packed(slots) => slots[slot].as_ref().unwrap().serial,
        }
    }
    fn cell(&self, slot: usize) -> (&Grid, usize) {
        match &self.slots {
            MapSlots::Words(grid) => (grid, 2 * slot + 1),
            MapSlots::Packed(slots) => (&slots[slot].as_ref().unwrap().item.grid, 0),
        }
    }
    fn cell_mut(&mut self, slot: usize) -> (&mut Grid, usize) {
        match &mut self.slots {
            MapSlots::Words(grid) => (grid, 2 * slot + 1),
            MapSlots::Packed(slots) => (&mut slots[slot].as_mut().unwrap().item.grid, 0),
        }
    }
    fn words(&mut self) -> &mut Grid {
        let MapSlots::Words(grid) = &mut self.slots else { unreachable!() };
        grid
    }
    fn put(&mut self, key: &Key, shape: &Rc<AbiShape>, value: &Value, clock: &mut Serial) {
        if matches!(shape.plan, Plan::Word) {
            let Value::Word(word) = value else { unreachable!() };
            WordMap::new(self, clock).put_key(key, *word);
            return;
        }
        if let Some(slot) = self.slot(key) {
            self.cell_mut(slot).0.assign(0, shape, value, clock);
            return;
        }
        let MapSlots::Packed(slots) = &mut self.slots else { unreachable!() };
        let entry = Some(Entry { serial: fresh(clock), item: Packed::make(shape, value, clock) });
        let slot = if let Some(slot) = self.free.pop() {
            slots[slot] = entry;
            slot
        } else {
            let slot = slots.len();
            slots.push(entry);
            slot
        };
        self.index.insert(key, slot);
    }
    fn remove(&mut self, key: &Key) -> Option<Value> {
        let slot = self.index.remove(key)?;
        self.free.push(slot);
        Some(match &mut self.slots {
            MapSlots::Words(grid) => Value::Word(grid.words[2 * slot + 1]),
            MapSlots::Packed(slots) => slots[slot].take().unwrap().item.value(),
        })
    }
}
/// 一个已检查路径、已做页屏障的标量映射短借用。仅当前回调有效，
/// 不得跨宿主调用、让出、其他世界操作或帧边界。
/// 每个物理槽连续存放见证和字；空槽不在键索引中，重新使用时发新见证。
/// 整数键与字节键在内部独立索引，共用槽和见证；逻辑键及有序映射的顺序不变。
pub struct WordMap<'a> {
    index: &'a mut KeyIndex,
    words: &'a mut SmallVec<[u64; 2]>,
    free: &'a mut Vec<usize>,
    clock: &'a mut Serial,
}
impl WordMap<'_> {
    fn new<'a>(table: &'a mut Table, clock: &'a mut Serial) -> WordMap<'a> {
        let MapSlots::Words(grid) = &mut table.slots else { unreachable!() };
        WordMap { index: &mut table.index, words: &mut grid.words, free: &mut table.free, clock }
    }
    /// 插入或覆盖一个键；插入分配新的元素见证，覆盖保留现有见证。
    /// 键、字的编码须符合装载时验证的布局；调用方仍按原顺序逐操作计量。
    #[inline]
    pub fn put(&mut self, key: Key, word: u64) {
        self.put_key(&key, word)
    }
    #[inline]
    fn put_key(&mut self, key: &Key, word: u64) {
        match key {
            Key::Int(value) => Self::put_slot(self.index.ints.entry(*value), self.words, self.free, self.clock, word),
            Key::Bytes(bytes) => Self::put_slot(self.index.bytes.entry(IndexKey::of(bytes)), self.words, self.free, self.clock, word),
        }
    }
    #[inline]
    fn put_slot<K>(entry: std::collections::hash_map::Entry<'_, K, usize>, words: &mut SmallVec<[u64; 2]>,
        free: &mut Vec<usize>, clock: &mut Serial, word: u64)
    {
        use std::collections::hash_map::Entry as IndexEntry;
        match entry {
            IndexEntry::Occupied(entry) => {
                words[2 * *entry.get() + 1] = word;
            }
            IndexEntry::Vacant(entry) => {
                let serial = fresh(clock);
                let slot = if let Some(slot) = free.pop() {
                    words[2 * slot..2 * slot + 2].copy_from_slice(&[serial, word]);
                    slot
                } else {
                    let slot = words.len() / 2;
                    words.extend_from_slice(&[serial, word]);
                    slot
                };
                entry.insert(slot);
            }
        }
    }
    /// 批量写入已求值的键和值，按输入顺序逐键插入或覆盖。未分配槽的空表
    /// 按批长预留槽，并按两种键各自的输入条数预留索引，再直接追加槽；
    /// 有空闲槽的表仍复用原槽。
    /// 重复键仍只在首次插入时发号。无额外的计量或故障检查。
    pub fn put_all(&mut self, entries: &[(Key, u64)]) {
        if self.words.is_empty() && !entries.is_empty() {
            let integers = entries.iter().filter(|(key, _)| matches!(key, Key::Int(_))).count();
            self.index.ints.reserve(integers);
            self.index.bytes.reserve(entries.len() - integers);
            self.words.reserve(entries.len() * 2);
            for (key, word) in entries {
                match key {
                    Key::Int(key) => Self::append_slot(self.index.ints.entry(*key), self.words, self.clock, *word),
                    Key::Bytes(key) => Self::append_slot(self.index.bytes.entry(IndexKey::of(key)), self.words, self.clock, *word),
                }
            }
            return;
        }
        for (key, word) in entries { self.put_key(key, *word); }
    }

    #[inline]
    fn append_slot<K>(entry: std::collections::hash_map::Entry<'_, K, usize>,
        words: &mut SmallVec<[u64; 2]>, clock: &mut Serial, word: u64)
    {
        use std::collections::hash_map::Entry as IndexEntry;
        match entry {
            IndexEntry::Occupied(entry) => words[2 * *entry.get() + 1] = word,
            IndexEntry::Vacant(entry) => {
                let slot = words.len() / 2;
                words.extend_from_slice(&[fresh(clock), word]);
                entry.insert(slot);
            }
        }
    }

    /// 在当前已校验的映射窗口内，按键借出一个既有字槽。缺键是位置故障，
    /// 不插入也不发号；覆盖保留成员见证。这里只按当前键查找，不校验旧的元素位置；
    /// 已持有元素位置时应改用 [`Fast::with_word_map_entry_mut`]。
    pub fn with_entry_mut<T>(&mut self, key: &Key, run: impl FnOnce(&mut u64) -> T) -> Result<T> {
        let slot = self.index.slot(key).ok_or(InvalidLocation)?;
        Ok(run(&mut self.words[2 * slot + 1]))
    }
    /// 删除一个键并返回原字；重插不会恢复旧元素见证。
    pub fn remove(&mut self, key: &Key) -> Option<u64> {
        let slot = self.index.remove(key)?;
        self.free.push(slot);
        Some(self.words[2 * slot + 1])
    }
}
#[derive(Clone)]
enum Heap {
    Records(Records),
    Words(Grid, Vec<Serial>),
    Map(Table),
    Set(BTreeSet<Key>),
    Text(String),
    Large(Packed),
    Captures(BTreeMap<Id, Value>),
}
#[derive(Clone, Copy)]
enum Change<'a> {
    Edit(&'a Edit),
    Copy(&'a Packed),
    SignedPair([i64; 2]),
    /// 平铺记录的全部字，按格次序。
    Cells(&'a [u64]),
}
impl Grid {
    fn follow_mut(&mut self, path: &GridPath) -> &mut Grid {
        let mut grid = self;
        for hop in &path.hops {
            grid = match *hop {
                GridHop::Large(at) => {
                    let Heap::Large(item) = grid.unique(at) else { unreachable!() };
                    &mut item.grid
                }
                GridHop::Array(at, index) => match grid.unique(at) {
                    Heap::Records(items) => items.grid_mut(index),
                    Heap::Words(words, _) => words,
                    _ => unreachable!(),
                },
                GridHop::Map(at, slot) => {
                    let Heap::Map(table) = grid.unique(at) else { unreachable!() };
                    table.cell_mut(slot).0
                }
            };
        }
        grid
    }
    fn copy_range(&self, at: usize, len: usize) -> Self {
        let range = at..at + len;
        Self {
            words: SmallVec::from_slice(&self.words[range.clone()]),
            heaps: self
                .heaps
                .range(range.clone())
                .map(|(slot, handle)| (slot - at, handle.clone()))
                .collect(),
            epochs: self
                .epochs
                .range(range)
                .map(|(slot, stamp)| (slot - at, stamp))
                .collect(),
        }
    }
    fn assign_snapshot(
        &mut self,
        at: usize,
        src: &Grid,
        from: usize,
        shape: &AbiShape,
        clock: &mut Serial,
    ) {
        match &shape.plan {
            Plan::Unit => (),
            Plan::Word => self.words[at] = src.words[from],
            Plan::Fields(fields) => {
                for (offset, ty) in fields.values() {
                    self.assign_snapshot(at + offset, src, from + offset, ty, clock)
                }
            }
            Plan::Arms(arms) => {
                let tag = src.words[from];
                if self.words[at] != tag {
                    let end = at + shape.cells;
                    self.heaps.retain(|idx, _| !(at..end).contains(idx));
                    self.epochs.retain(|idx, _| !(at..end).contains(idx));
                    let copy = src.copy_range(from, shape.cells);
                    self.words[at..end].copy_from_slice(&copy.words);
                    self.heaps.extend(
                        copy.heaps
                            .into_iter()
                            .map(|(slot, handle)| (at + slot, handle)),
                    );
                    self.epochs.extend(
                        copy.epochs
                            .range(..)
                            .map(|(slot, stamp)| (at + slot, stamp)),
                    );
                    self.epochs.insert(at, fresh(clock));
                } else {
                    self.assign_snapshot(at + 1, src, from + 1, &arms[&(tag as Id)], clock)
                }
            }
            Plan::Large(_) => {
                let Heap::Large(rhs) = &*src.heaps[&from] else {
                    unreachable!()
                };
                let Heap::Large(lhs) = self.unique(at) else {
                    unreachable!()
                };
                lhs.assign_snapshot(rhs, clock)
            }
            _ => {
                self.set(at, src.heaps[&from].clone());
                self.epochs.insert(at, fresh(clock));
            }
        }
    }
    fn set(&mut self, at: usize, heap: Rc<Heap>) {
        self.words[at] = Rc::as_ptr(&heap) as usize as u64;
        self.heaps.insert(at, heap);
    }
    fn unique(&mut self, at: usize) -> &mut Heap {
        let handle = self.heaps.get_mut(&at).unwrap();
        let heap = Rc::make_mut(handle);
        self.words[at] = std::ptr::from_ref(heap) as usize as u64;
        heap
    }
    fn init(&mut self, at: usize, shape: &AbiShape, value: &Value, clock: &mut Serial) {
        match (&shape.plan, value) {
            (Plan::Unit, Value::Unit) => (),
            (Plan::Word, Value::Word(word)) => self.words[at] = *word,
            (Plan::Fields(fields), Value::Record(values)) => {
                for (id, (offset, ty)) in fields {
                    self.init(at + offset, ty, &values[id], clock)
                }
            }
            (Plan::Arms(arms), Value::Case(tag, payload)) => {
                self.words[at] = (*tag).into();
                self.epochs.insert(at, fresh(clock));
                self.init(at + 1, &arms[tag], payload, clock)
            }
            (plan, value) => {
                let heap = match (plan, value) {
                    (Plan::Array(ty), Value::Array(items)) => {
                        let mut records = Records::default();
                        for item in items { records.insert(records.len(), ty, item, clock).unwrap(); }
                        Heap::Records(records)
                    }
                    (Plan::Map(ty, _), Value::Map(items)) => {
                        let mut table = Table::new(ty);
                        for (key, item) in items {
                            table.put(key, ty, item, clock);
                        }
                        Heap::Map(table)
                    }
                    (Plan::Set, Value::Set(keys)) => Heap::Set(keys.clone()),
                    (Plan::Text, Value::Text(text)) => Heap::Text(text.clone()),
                    (Plan::Large(ty), value) => Heap::Large(Packed::make(ty, value, clock)),
                    (Plan::Captures(ids), Value::Record(fields)) if ids.iter().eq(fields.keys()) => {
                        Heap::Captures(fields.clone())
                    }
                    _ => panic!("值与布局不符"),
                };
                self.set(at, Rc::new(heap));
                self.epochs.insert(at, fresh(clock));
            }
        }
    }
    fn value(&self, at: usize, shape: &AbiShape) -> Value {
        match &shape.plan {
            Plan::Unit => Value::Unit,
            Plan::Word => Value::Word(self.words[at]),
            Plan::Fields(fields) => Value::Record(
                fields
                    .iter()
                    .map(|(id, (offset, ty))| (*id, self.value(at + offset, ty)))
                    .collect(),
            ),
            Plan::Arms(arms) => {
                let tag = self.words[at] as Id;
                Value::Case(tag, Box::new(self.value(at + 1, &arms[&tag])))
            }
            _ => match &*self.heaps[&at] {
                Heap::Words(grid, _) => {
                    Value::Array(grid.words.iter().copied().map(Value::Word).collect())
                }
                Heap::Large(item) => item.value(),
                Heap::Records(items) => {
                    let Plan::Array(ty) = &shape.plan else { unreachable!() };
                    Value::Array((0..items.len()).map(|index| items.value(index, ty)).collect())
                }
                Heap::Map(table) => Value::Map(
                    table
                        .index
                        .iter()
                        .map(|(key, slot)| {
                            let Plan::Map(item, _) = &shape.plan else { unreachable!() };
                            let (grid, offset) = table.cell(slot);
                            (key, grid.value(offset, item))
                        })
                        .collect(),
                ),
                Heap::Set(keys) => Value::Set(keys.clone()),
                Heap::Text(text) => Value::Text(text.clone()),
                Heap::Captures(fields) => Value::Record(fields.clone()),
            },
        }
    }
    fn witness(&self, at: usize, shape: &AbiShape, step: Step) -> Result<Witness> {
        match (&shape.plan, step.clone()) {
            (Plan::Large(_), _) => {
                let Heap::Large(item) = &*self.heaps[&at] else {
                    unreachable!()
                };
                item.witness(&[], step)
            }
            (Plan::Fields(fields), Step::Field(id)) if fields.contains_key(&id) => Ok((0, 0)),
            (Plan::Arms(_), Step::Case(tag)) if self.words[at] == u64::from(tag) => {
                Ok((self.epochs[&at], 0))
            }
            (Plan::Array(_), Step::Index(index)) => {
                if let Heap::Records(items) = &*self.heaps[&at] {
                    return Ok((self.epochs[&at], items.stamp(index as usize).ok_or(InvalidLocation)?));
                }
                if let Heap::Words(_, serials) = &*self.heaps[&at] {
                    return Ok((
                        self.epochs[&at],
                        *serials.get(index as usize).ok_or(InvalidLocation)?,
                    ));
                }
                unreachable!()
            }
            (Plan::Map(..), Step::Key(key)) => {
                let Heap::Map(table) = &*self.heaps[&at] else {
                    unreachable!()
                };
                Ok((
                    self.epochs[&at],
                    table.stamp(table.slot(&key).ok_or(InvalidLocation)?),
                ))
            }
            _ => Err(InvalidLocation),
        }
    }
    fn locate<'a>(
        &'a self,
        at: usize,
        shape: &'a AbiShape,
        path: &[(Step, Witness)],
    ) -> Result<(&'a Grid, usize, &'a AbiShape)> {
        self.locate_with(at, shape, path, &mut |_| ())
    }
    fn locate_with<'a>(
        &'a self,
        at: usize,
        shape: &'a AbiShape,
        path: &[(Step, Witness)],
        hop: &mut impl FnMut(GridHop),
    ) -> Result<(&'a Grid, usize, &'a AbiShape)> {
        let Some(((step, stamp), tail)) = path.split_first() else {
            return Ok((self, at, shape));
        };
        match (&shape.plan, step) {
            (Plan::Fields(fields), Step::Field(id)) if *stamp == (0, 0) => {
                let (offset, ty) = fields.get(id).ok_or(InvalidLocation)?;
                self.locate_with(at + offset, ty, tail, hop)
            }
            (Plan::Arms(tags), Step::Case(tag)) if self.words[at] == u64::from(*tag) && *stamp == (self.epochs[&at], 0) => {
                self.locate_with(at + 1, &tags[tag], tail, hop)
            }
            (Plan::Large(_), _) => {
                let Heap::Large(item) = &*self.heaps[&at] else { unreachable!() };
                hop(GridHop::Large(at));
                item.grid.locate_with(0, &item.shape, path, hop)
            }
            (Plan::Array(ty), Step::Index(index)) if stamp.0 == 0 || self.epochs[&at] == stamp.0 => {
                let index = *index as usize;
                match &*self.heaps[&at] {
                    Heap::Records(items) if items.stamp(index) == Some(stamp.1) => {
                        hop(GridHop::Array(at, index));
                        items.grid(index).locate_with(Records::offset(index, ty), ty, tail, hop)
                    }
                    Heap::Words(grid, serials) if serials.get(index) == Some(&stamp.1) => {
                        hop(GridHop::Array(at, index));
                        grid.locate_with(index, ty, tail, hop)
                    }
                    _ => Err(InvalidLocation),
                }
            }
            (Plan::Map(item, _), Step::Key(key)) if stamp.0 == 0 || self.epochs[&at] == stamp.0 => {
                let Heap::Map(table) = &*self.heaps[&at] else { unreachable!() };
                let slot = table.slot(key).ok_or(InvalidLocation)?;
                if table.stamp(slot) != stamp.1 { return Err(InvalidLocation); }
                hop(GridHop::Map(at, slot));
                let (grid, offset) = table.cell(slot);
                grid.locate_with(offset, item, tail, hop)
            }
            _ => Err(InvalidLocation),
        }
    }
    fn edit(
        &mut self,
        at: usize,
        shape: &AbiShape,
        path: &[(Step, Witness)],
        edit: Change<'_>,
        clock: &mut Serial,
    ) -> Result<Option<Value>> {
        if matches!(shape.plan, Plan::Large(_)) {
            let Heap::Large(item) = self.unique(at) else {
                unreachable!()
            };
            if let Change::Copy(rhs) = edit
                && path.is_empty()
            {
                let Heap::Large(src) = &*rhs.grid.heaps[&0] else {
                    unreachable!()
                };
                item.assign_snapshot(src, clock);
                return Ok(None);
            }
            return item.grid.edit(0, &item.shape, path, edit, clock);
        }
        if let Some(((step, stamp), tail)) = path.split_first() {
            if self.witness(at, shape, step.clone())? != *stamp {
                return Err(InvalidLocation);
            }
            return match (&shape.plan, step.clone()) {
                (Plan::Fields(_), Step::Field(id)) => {
                    let (offset, ty) = shape.field(id);
                    self.edit(at + offset, ty, tail, edit, clock)
                }
                (Plan::Arms(arms), Step::Case(id)) => {
                    self.edit(at + 1, &arms[&id], tail, edit, clock)
                }
                _ => match (self.unique(at), step.clone()) {
                    (Heap::Records(items), Step::Index(index)) => {
                        let Plan::Array(ty) = &shape.plan else { unreachable!() };
                        let index = index as usize;
                        items.grid_mut(index).edit(Records::offset(index, ty), ty, tail, edit, clock)
                    }
                    (Heap::Words(grid, _), Step::Index(index)) => {
                        let Plan::Array(ty) = &shape.plan else {
                            unreachable!()
                        };
                        grid.edit(index as usize, ty, tail, edit, clock)
                    }
                    (Heap::Map(table), Step::Key(key)) => {
                        let Plan::Map(item, _) = &shape.plan else { unreachable!() };
                        let slot = table.slot(&key).unwrap();
                        let (grid, offset) = table.cell_mut(slot);
                        grid.edit(offset, item, tail, edit, clock)
                    }
                    _ => unreachable!(),
                },
            };
        }
        let edit = match edit {
            Change::Cells(words) => {
                if !matches!(shape.plan, Plan::Fields(_)) || shape.cells != words.len() { return Err(InvalidLocation); }
                debug_assert!(shape.is_flat());
                self.words[at..at + words.len()].copy_from_slice(words);
                return Ok(None);
            }
            Change::SignedPair(words) => {
                let Plan::Fields(fields) = &shape.plan else { return Err(InvalidLocation) };
                if fields.len() != 2 || !fields.values().all(|(_, child)| matches!(child.scalar, Some(Scalar::I32 | Scalar::I64 | Scalar::Fix))) {
                    return Err(InvalidLocation);
                }
                for ((offset, _), word) in fields.values().zip(words) {
                    self.words[at + offset] = word as u64;
                }
                return Ok(None);
            }
            Change::Edit(edit) => edit,
            Change::Copy(rhs) => {
                self.assign_snapshot(at, &rhs.grid, 0, shape, clock);
                return Ok(None);
            }
        };
        match edit {
            Edit::Write(value) => self.assign(at, shape, value, clock),
            Edit::Put(key, value) => {
                let Plan::Map(ty, _) = &shape.plan else {
                    unreachable!()
                };
                let Heap::Map(table) = self.unique(at) else {
                    unreachable!()
                };
                table.put(key, ty, value, clock);
            }
            Edit::Remove(key) => {
                let Heap::Map(table) = self.unique(at) else {
                    unreachable!()
                };
                return Ok(table.remove(key));
            }
            Edit::Include(key) | Edit::Exclude(key) => {
                let Heap::Set(keys) = self.unique(at) else {
                    unreachable!()
                };
                return Ok(Some(Value::Word(if matches!(edit, Edit::Include(_)) {
                    keys.insert(key.clone())
                } else {
                    keys.remove(key)
                } as u64)));
            }
            _ => {
                let Plan::Array(ty) = &shape.plan else {
                    unreachable!()
                };
                let heap = self.unique(at);
                if let Heap::Records(items) = heap { return items.edit(edit, ty, clock).map(|()| None); }
                if let Heap::Words(grid, serials) = heap {
                    let start = match edit {
                        Edit::Insert(index, Value::Word(value)) => {
                            let index = *index as usize;
                            if index > serials.len() {
                                return Err(InvalidLocation);
                            }
                            grid.words.insert(index, *value);
                            serials.insert(index, 0);
                            index
                        }
                        Edit::Erase(index) => {
                            let index = *index as usize;
                            if index >= serials.len() {
                                return Err(InvalidLocation);
                            }
                            grid.words.remove(index);
                            serials.remove(index);
                            index
                        }
                        Edit::Clear => {
                            grid.words.clear();
                            serials.clear();
                            0
                        }
                        Edit::Sort => {
                            grid.words.sort_by_key(|word| *word as i32);
                            0
                        }
                        _ => unreachable!(),
                    };
                    for serial in &mut serials[start..] {
                        *serial = fresh(clock)
                    }
                    return Ok(None);
                }
                unreachable!()
            }
        }
        Ok(None)
    }
    fn assign(&mut self, at: usize, shape: &AbiShape, value: &Value, clock: &mut Serial) {
        match (&shape.plan, value) {
            (Plan::Fields(fields), Value::Record(values)) => {
                for (id, (offset, ty)) in fields {
                    self.assign(at + offset, ty, &values[id], clock)
                }
            }
            (Plan::Arms(arms), Value::Case(tag, payload)) if self.words[at] == u64::from(*tag) => {
                self.assign(at + 1, &arms[tag], payload, clock)
            }
            (Plan::Large(_), _) => {
                let Heap::Large(item) = self.unique(at) else {
                    unreachable!()
                };
                item.grid.assign(0, &item.shape, value, clock)
            }
            _ => {
                let end = at + shape.cells;
                self.heaps.retain(|idx, _| !(at..end).contains(idx));
                self.epochs.retain(|idx, _| !(at..end).contains(idx));
                self.init(at, shape, value, clock)
            }
        }
    }
}
impl Packed {
    pub(crate) fn array_window(&self, path: &[(Step, Witness)], page: usize, backup: ArrayBackup)
        -> Result<ArrayPage<'_, &[u64]>>
    {
        self.grid.array_window(0, &self.shape, path, page, backup)
    }

    pub(crate) fn prepared_array_window(&mut self, path: &[(Step, Witness)], page: usize, backup: ArrayBackup)
        -> ArrayPage<'_, &mut [u64]>
    {
        self.grid.prepared_array_window(0, &self.shape, path, page, backup)
    }
    fn collection(&self, path: &[(Step, Witness)]) -> Result<(&Heap, &AbiShape)> {
        let (grid, at, shape) = self.grid.locate(0, &self.shape, path)?;
        match &*grid.heaps[&at] {
            Heap::Large(inner) => inner.collection(&[]),
            heap => Ok((heap, shape)),
        }
    }
    pub fn text(&self, path: &[(Step, Witness)]) -> Result<&str> {
        let (Heap::Text(text), _) = self.collection(path)? else {
            unreachable!()
        };
        Ok(text)
    }
    pub fn collection_len(&self, path: &[(Step, Witness)]) -> Result<i32> {
        let count = match self.collection(path)?.0 {
            Heap::Records(items) => items.len(),
            Heap::Words(_, stamps) => stamps.len(),
            Heap::Map(table) => table.index.len(),
            Heap::Set(keys) => keys.len(),
            _ => unreachable!(),
        };
        Ok(count.try_into().expect("集合长度超过 i32"))
    }
    pub fn has_key(&self, path: &[(Step, Witness)], key: &Key) -> Result<bool> {
        Ok(match self.collection(path)?.0 {
            Heap::Map(table) => table.slot(key).is_some(),
            Heap::Set(keys) => keys.contains(key),
            _ => unreachable!(),
        })
    }
    /// 表里的键，次序不定。
    pub fn map_keys(&self, path: &[(Step, Witness)]) -> Result<Vec<Key>> {
        Ok(match self.collection(path)?.0 {
            Heap::Map(table) => table.index.iter().map(|(key, _)| key).collect(),
            Heap::Set(keys) => keys.iter().cloned().collect(),
            _ => unreachable!(),
        })
    }
    pub fn array_first(&self, path: &[(Step, Witness)]) -> Result<Option<Value>> {
        let (heap, shape) = self.collection(path)?;
        Ok(match heap {
            Heap::Records(items) => {
                let Plan::Array(ty) = &shape.plan else { unreachable!() };
                (items.len() != 0).then(|| items.value(0, ty))
            }
            Heap::Words(grid, _) => grid.words.first().copied().map(Value::Word),
            _ => unreachable!(),
        })
    }
    pub fn array_contains(&self, path: &[(Step, Witness)], needle: &Value) -> Result<bool> {
        let (heap, shape) = self.collection(path)?;
        let Plan::Array(elem) = &shape.plan else {
            unreachable!()
        };
        Ok(match heap {
            Heap::Records(items) => (0..items.len()).any(|index| equal_value(elem, &items.value(index, elem), needle)),
            Heap::Words(grid, _) => grid
                .words
                .iter()
                .any(|word| equal_value(elem, &Value::Word(*word), needle)),
            _ => unreachable!(),
        })
    }
    pub fn array_push(
        &mut self,
        path: &[(Step, Witness)],
        value: Value,
        clock: &mut Serial,
    ) -> Result<()> {
        let end = self.collection_len(path)?;
        self.edit(path, &Edit::Insert(end, value), clock)?;
        Ok(())
    }
    pub fn array_pop(
        &mut self,
        path: &[(Step, Witness)],
        clock: &mut Serial,
    ) -> Result<Option<Value>> {
        let (heap, shape) = self.collection(path)?;
        let last = match heap {
            Heap::Records(items) => {
                let Plan::Array(ty) = &shape.plan else { unreachable!() };
                items.len().checked_sub(1).map(|index| items.value(index, ty))
            }
            Heap::Words(grid, _) => grid.words.last().copied().map(Value::Word),
            _ => unreachable!(),
        };
        if last.is_some() {
            let end = self.collection_len(path)? - 1;
            self.edit(path, &Edit::Erase(end), clock)?;
        }
        Ok(last)
    }
    pub(crate) fn slice(&self, at: usize, shape: &Rc<AbiShape>) -> Self {
        Self {
            shape: shape.clone(),
            grid: self.grid.copy_range(at, shape.cells),
        }
    }
    pub(crate) fn write_copy(
        &mut self,
        path: &[(Step, Witness)],
        source: &Self,
        clock: &mut Serial,
    ) -> Result<()> {
        self.grid
            .edit(0, &self.shape, path, Change::Copy(source), clock)?;
        Ok(())
    }
    pub(crate) fn merge<'a>(
        shape: &Rc<AbiShape>,
        base: &Self,
        sides: impl Iterator<Item = (usize, &'a Self)>,
    ) -> Self {
        let mut grid = base.grid.clone();
        grid.words.resize(shape.cells, 0);
        for (offset, item) in sides {
            grid.words[offset..offset + item.shape.cells].copy_from_slice(&item.grid.words);
            grid.heaps.extend(
                item.grid
                    .heaps
                    .iter()
                    .map(|(slot, handle)| (offset + slot, handle.clone())),
            );
            grid.epochs.extend(
                item.grid
                    .epochs
                    .range(..)
                    .map(|(slot, stamp)| (offset + slot, stamp)),
            );
        }
        Self {
            shape: shape.clone(),
            grid,
        }
    }
    pub(crate) fn snapshot_shape(&self) -> &AbiShape {
        &self.shape
    }
    pub fn snapshot(&self, path: &[(Step, Witness)]) -> Result<Self> {
        let (grid, at, shape) = self.grid.locate(0, &self.shape, path)?;
        Ok(Self {
            shape: Rc::new(shape.clone()),
            grid: grid.copy_range(at, shape.cells),
        })
    }
    pub(crate) fn check_path(&self, path: &[(Step,Witness)]) -> Result<()> {
        self.grid.locate(0,&self.shape,path).map(|_| ())
    }
    pub(crate) fn path_word(&self, path: &[(Step,Witness)]) -> Result<u64> {
        let (grid, at, shape) = self.grid.locate(0,&self.shape,path)?;
        match &shape.plan {
            Plan::Word => Ok(grid.words[at]),
            Plan::Large(_) => {
                let Heap::Large(inner) = &*grid.heaps[&at] else {unreachable!()};
                inner.path_word(&[])
            }
            _ => Err(InvalidLocation),
        }
    }
    fn resolve_path(&self, path: &[(Step, Witness)]) -> Result<(GridPath, &AbiShape)> {
        let mut resolved = GridPath::default();
        let (mut grid, mut at, mut shape) = self.grid.locate_with(0, &self.shape, path,
            &mut |hop| resolved.hops.push(hop))?;
        while matches!(shape.plan, Plan::Large(_)) {
            let Heap::Large(item) = &*grid.heaps[&at] else { unreachable!() };
            resolved.hops.push(GridHop::Large(at));
            (grid, at, shape) = (&item.grid, 0, &item.shape);
        }
        resolved.at = at;
        Ok((resolved, shape))
    }
    pub(crate) fn resolve_word(&self, path: &[(Step, Witness)]) -> Result<GridPath> {
        let (resolved, shape) = self.resolve_path(path)?;
        if !matches!(shape.plan, Plan::Word) { return Err(InvalidLocation); }
        Ok(resolved)
    }
    #[inline]
    pub(crate) fn inline_word_offset(&self, path: &[(Step, Witness)]) -> Option<usize> {
        match (&self.shape.plan, path) {
            (Plan::Word, []) => Some(0),
            (Plan::Fields(fields), [(Step::Field(id), (0, 0))]) => {
                let (offset, field) = fields.get(id)?;
                matches!(field.plan, Plan::Word).then_some(*offset)
            }
            _ => None,
        }
    }
    #[inline]
    pub(crate) fn inline_word_mut(&mut self, offset: usize) -> &mut u64 {
        &mut self.grid.words[offset]
    }
    #[inline]
    pub(crate) fn is_root_map(&self) -> bool {
        matches!(self.shape.plan, Plan::Map(..))
    }
    #[inline]
    pub(crate) fn protected_root_map_word_mut(&mut self, key: &Key, stamp: Witness) -> Result<&mut u64> {
        if self.grid.epochs[&0] != stamp.0 { return Err(InvalidLocation); }
        let handle = self.grid.heaps.get_mut(&0).unwrap();
        let Heap::Map(table) = &**handle else { unreachable!() };
        let MapSlots::Words(grid) = &table.slots else { return Err(InvalidLocation) };
        let offset = 2 * table.slot(key).ok_or(InvalidLocation)?;
        if grid.words[offset] != stamp.1 { return Err(InvalidLocation); }
        let heap = Rc::make_mut(handle);
        self.grid.words[0] = std::ptr::from_ref(heap) as usize as u64;
        let Heap::Map(table) = heap else { unreachable!() };
        Ok(&mut table.words().words[offset + 1])
    }
    pub(crate) fn root_map_word_slot(&self, key: &Key, stamp: Witness) -> Option<Result<usize>> {
        let Plan::Map(item, _) = &self.shape.plan else { return None };
        Some((|| {
            if !matches!(item.plan, Plan::Word) || self.grid.epochs[&0] != stamp.0 {
                return Err(InvalidLocation);
            }
            let Heap::Map(table) = &*self.grid.heaps[&0] else { unreachable!() };
            let slot = table.slot(key).ok_or(InvalidLocation)?;
            if table.stamp(slot) != stamp.1 { return Err(InvalidLocation); }
            Ok(slot)
        })())
    }
    pub(crate) fn root_map_word_mut(&mut self, slot: usize) -> &mut u64 {
        let Heap::Map(table) = self.grid.unique(0) else { unreachable!() };
        &mut table.words().words[2 * slot + 1]
    }
    pub(crate) fn resolved_word_mut(&mut self, path: &GridPath) -> &mut u64 {
        &mut self.grid.follow_mut(path).words[path.at]
    }
    #[inline]
    pub(crate) fn word_map_item(&self) -> Result<&Rc<AbiShape>> {
        match &self.shape.plan {
            Plan::Map(item, _) if matches!(item.plan, Plan::Word) => Ok(item),
            _ => Err(InvalidLocation),
        }
    }
    #[inline]
    pub(crate) fn root_word_map_mut<'a>(&'a mut self, clock: &'a mut Serial) -> WordMap<'a> {
        self.word_map_at(0, clock)
    }
    pub(crate) fn resolve_word_map(&self, path: &[(Step, Witness)]) -> Result<GridPath> {
        let (resolved, shape) = self.resolve_path(path)?;
        let Plan::Map(item, _) = &shape.plan else { return Err(InvalidLocation) };
        if !matches!(item.plan, Plan::Word) { return Err(InvalidLocation); }
        Ok(resolved)
    }
    pub(crate) fn word_map<'a>(&'a mut self, path: &GridPath, clock: &'a mut Serial) -> WordMap<'a> {
        let Heap::Map(table) = self.grid.follow_mut(path).unique(path.at) else { unreachable!() };
        WordMap::new(table, clock)
    }
    pub(crate) fn word_map_at<'a>(&'a mut self, offset: usize, clock: &'a mut Serial) -> WordMap<'a> {
        let Heap::Map(table) = self.grid.unique(offset) else { unreachable!() };
        WordMap::new(table, clock)
    }
    pub(crate) fn field_word(&self, path: &[(Step, Witness)], id: Id) -> Result<u64> {
        let (grid, at, shape) = self.grid.locate(0, &self.shape, path)?;
        if matches!(shape.plan, Plan::Large(_)) {
            let Heap::Large(inner) = &*grid.heaps[&at] else { unreachable!() };
            return inner.field_word(&[], id);
        }
        let Plan::Fields(fields) = &shape.plan else { return Err(InvalidLocation) };
        let (offset, field) = fields.get(&id).ok_or(InvalidLocation)?;
        if !matches!(field.plan, Plan::Word) { return Err(InvalidLocation); }
        Ok(grid.words[at + offset])
    }
    pub(crate) fn signed_pair(&self, path: &[(Step, Witness)]) -> Result<[i64; 2]> {
        let (grid, at, shape) = self.grid.locate(0, &self.shape, path)?;
        let Plan::Fields(fields) = &shape.plan else { return Err(InvalidLocation) };
        if fields.len() != 2 {
            return Err(InvalidLocation);
        }
        let mut words = [0; 2];
        for (word, (offset, field)) in words.iter_mut().zip(fields.values()) {
            let bits = grid.words[at + offset];
            *word = match field.scalar {
                Some(Scalar::I32) => i64::from(bits as i32),
                Some(Scalar::I64 | Scalar::Fix) => bits as i64,
                _ => return Err(InvalidLocation),
            };
        }
        Ok(words)
    }
    pub(crate) fn store_signed_pair(&mut self, path: &[(Step, Witness)], words: [i64; 2], clock: &mut Serial) -> Result<()> {
        self.grid.edit(0, &self.shape, path, Change::SignedPair(words), clock).map(|_| ())
    }
    /// 平铺记录的全部字；另存的大记录没有连续的字。
    pub(crate) fn cells(&self, path: &[(Step, Witness)], count: usize) -> Result<Option<&[u64]>> {
        let (grid, at, shape) = self.grid.locate(0, &self.shape, path)?;
        if !matches!(shape.plan, Plan::Fields(_)) || shape.cells != count { return Ok(None); }
        debug_assert!(shape.is_flat());
        Ok(Some(&grid.words[at..at + count]))
    }
    pub(crate) fn store_cells(&mut self, path: &[(Step, Witness)], words: &[u64], clock: &mut Serial) -> Result<()> {
        self.grid.edit(0, &self.shape, path, Change::Cells(words), clock).map(|_| ())
    }
    pub(crate) fn pair_i32(&self, path: &[(Step, Witness)]) -> Result<u64> {
        let (grid, at, shape) = self.grid.locate(0, &self.shape, path)?;
        let Plan::Fields(fields) = &shape.plan else { return Err(InvalidLocation) };
        if fields.len() != 2 || !fields.values().all(|(offset, field)| match field.scalar {
            Some(Scalar::I32) => true,
            Some(Scalar::I64) => i32::try_from(grid.words[at + offset] as i64).is_ok(),
            _ => false,
        }) { return Err(InvalidLocation); }
        Ok(u64::from(grid.words[at] as u32) | (grid.words[at+1] << 32))
    }
    pub fn assign_snapshot(&mut self, source: &Self, clock: &mut Serial) {
        self.grid
            .assign_snapshot(0, &source.grid, 0, &self.shape, clock)
    }
    /// 连续字槽的旧 ABI：首次借用将分页标量数组物化为连续存储，保留每个下标的见证。
    #[inline]
    pub fn array_words_mut(&mut self) -> &mut [u64] {
        let Plan::Array(element) = &self.shape.plan else { unreachable!() };
        assert!(matches!(element.plan, Plan::Word), "连续字槽只适用于标量数组");
        let heap = self.grid.unique(0);
        if let Heap::Records(items) = heap {
            let words = (0..items.len()).map(|index| items.grid(index).words[Records::offset(index, element)]).collect();
            let stamps = (0..items.len()).map(|index| items.stamp(index).unwrap()).collect();
            *heap = Heap::Words(Grid { words, ..Default::default() }, stamps);
        }
        let Heap::Words(grid, _) = heap else {
            unreachable!()
        };
        &mut grid.words
    }
    pub(crate) fn words_mut(&mut self) -> *mut u64 {
        self.grid.words.as_mut_ptr()
    }
    #[inline]
    pub(crate) fn span(&self, layout: &Rc<AbiShape>, offset: usize, width: usize) -> Result<&[u64]> {
        if !Rc::ptr_eq(layout, &self.shape) {return Err(InvalidLocation)}
        Ok(&self.grid.words[offset..offset+width])
    }
    /// 固定偏移上平铺元素数组里一个元素的 `width` 个字；下标越界时没有值。
    #[inline]
    pub(crate) fn array_element(&self, layout: &Rc<AbiShape>, offset: usize, index: i64,
        stride: usize, inside: usize, width: usize) -> Result<Option<&[u64]>>
    {
        if !Rc::ptr_eq(layout, &self.shape) { return Err(InvalidLocation) }
        let Ok(index) = usize::try_from(index) else { return Ok(None) };
        Ok(match &*self.grid.heaps[&offset] {
            Heap::Records(items) => items.span(index, stride, inside, width),
            Heap::Words(grid, stamps) => (index < stamps.len()).then(|| &grid.words[index * stride + inside..][..width]),
            _ => return Err(InvalidLocation),
        })
    }
    /// 同 [`Self::array_element`]，可写；调用方已核对过布局和下标。
    pub(crate) fn array_element_mut(&mut self, offset: usize, index: usize, stride: usize, inside: usize, width: usize) -> &mut [u64] {
        match self.grid.unique(offset) {
            Heap::Records(items) => items.span_mut(index, stride, inside, width),
            Heap::Words(grid, _) => &mut grid.words[index * stride + inside..][..width],
            _ => unreachable!(),
        }
    }
    #[inline]
    pub(crate) fn span_mut(&mut self, offset: usize, width: usize) -> &mut [u64] {
        &mut self.grid.words[offset..offset+width]
    }
    #[inline]
    pub fn word(&self, offset: usize) -> u64 {
        self.grid.words[offset]
    }
    #[inline]
    pub fn set_word(&mut self, offset: usize, value: u64) {
        self.grid.words[offset] = value
    }
    pub fn value(&self) -> Value {
        self.grid.value(0, &self.shape)
    }
    pub fn semantic_eq(&self, other: &Self) -> bool {
        equal_value(&self.shape, &self.value(), &other.value())
    }
    pub fn semantic_hash(&self) -> u64 {
        let mut value = self.value();
        normalize(&self.shape, &mut value);
        serde_json::to_vec(&value)
            .unwrap()
            .into_iter()
            .fold(14695981039346656037, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(1099511628211)
            })
    }
    #[inline]
    pub fn array_word_mut(&mut self, index: usize) -> Result<&mut u64> {
        let Plan::Array(shape) = &self.shape.plan else { unreachable!() };
        assert!(matches!(shape.plan, Plan::Word), "字槽索引只适用于标量数组");
        match self.grid.unique(0) {
            Heap::Records(items) if index < items.len() => Ok(&mut items.grid_mut(index).words[Records::offset(index, shape)]),
            Heap::Records(_) => Err(InvalidLocation),
            Heap::Words(grid, _) => grid.words.get_mut(index).ok_or(InvalidLocation),
            _ => unreachable!(),
        }
    }
    #[inline]
    pub fn map_word(&self, key: i32) -> Result<u64> {
        let Heap::Map(table) = &*self.grid.heaps[&0] else {
            unreachable!()
        };
        let slot = table
            .index
            .ints
            .get(&key)
            .ok_or(InvalidLocation)?;
        let (grid, offset) = table.cell(*slot);
        Ok(grid.words[offset])
    }
    pub fn map_number(&self, key: u64) -> Result<u64> {
        let Heap::Map(table) = &*self.grid.heaps[&0] else {
            unreachable!()
        };
        let slot = table
            .index
            .bytes
            .get(&IndexKey::Number(key))
            .ok_or(InvalidLocation)?;
        let (grid, offset) = table.cell(*slot);
        Ok(grid.words[offset])
    }
    pub fn ordered_keys(&self) -> Vec<Key> {
        if let Plan::Large(_) = self.shape.plan {
            let Heap::Large(inner) = &*self.grid.heaps[&0] else {
                unreachable!()
            };
            return inner.ordered_keys();
        }
        match (&self.shape.plan, &*self.grid.heaps[&0]) {
            (Plan::Map(_, true), Heap::Map(table)) => {
                let mut keys: Vec<_> = table.index.iter().map(|(key, _)| key).collect();
                keys.sort_unstable();
                keys
            }
            (Plan::Set, Heap::Set(keys)) => keys.iter().cloned().collect(),
            _ => panic!("普通表不可遍历"),
        }
    }
}
fn normalize(shape: &AbiShape, value: &mut Value) -> bool {
    match (&shape.plan, value) {
        (Plan::Large(inner), value) => normalize(inner, value),
        (Plan::Word, Value::Word(bits)) => match shape.scalar {
            Some(Scalar::F32) => {
                let value = f32::from_bits(*bits as u32);
                if value == 0.0 {
                    *bits = 0
                }
                !value.is_nan()
            }
            Some(Scalar::F64) => {
                let value = f64::from_bits(*bits);
                if value == 0.0 {
                    *bits = 0
                }
                !value.is_nan()
            }
            _ => true,
        },
        (Plan::Fields(fields), Value::Record(items)) => {
            items.iter_mut().fold(true, |valid, (id, item)| {
                normalize(&fields[id].1, item) & valid
            })
        }
        (Plan::Arms(arms), Value::Case(tag, item)) => normalize(&arms[tag], item),
        (Plan::Array(elem), Value::Array(items)) => items
            .iter_mut()
            .fold(true, |valid, item| normalize(elem, item) & valid),
        (Plan::Map(elem, _), Value::Map(items)) => items
            .values_mut()
            .fold(true, |valid, item| normalize(elem, item) & valid),
        _ => true,
    }
}
fn equal_value(shape: &AbiShape, left: &Value, right: &Value) -> bool {
    let mut left = left.clone();
    let mut right = right.clone();
    normalize(shape, &mut left) && normalize(shape, &mut right) && left == right
}
impl Storage for Packed {
    const PAGE_ROWS: u64 = 64;
    const FLAT_COMPONENTS: bool = true;
    fn from_flat_words(shape: &Rc<AbiShape>, words: &[u64]) -> Self {
        Self { shape: shape.clone(), grid: Grid { words: SmallVec::from_slice(words), ..Default::default() } }
    }
    fn flat_words(&self) -> &[u64] { &self.grid.words }
    fn flat_words_mut(&mut self) -> &mut [u64] { &mut self.grid.words }
    fn make(shape: &Rc<AbiShape>, value: &Value, clock: &mut Serial) -> Self {
        let mut grid = Grid {
            words: smallvec![0; shape.cells],
            ..Default::default()
        };
        grid.init(0, shape, value, clock);
        Self {
            shape: shape.clone(),
            grid,
        }
    }
    fn read(&self, path: &[(Step, Witness)]) -> Result<Value> {
        let (grid, at, shape) = self.grid.locate(0, &self.shape, path)?;
        Ok(grid.value(at, shape))
    }
    fn witness(&self, path: &[(Step, Witness)], step: Step) -> Result<Witness> {
        let (grid, at, shape) = self.grid.locate(0, &self.shape, path)?;
        grid.witness(at, shape, step)
    }
    fn edit(
        &mut self,
        path: &[(Step, Witness)],
        edit: &Edit,
        clock: &mut Serial,
    ) -> Result<Option<Value>> {
        self.grid
            .edit(0, &self.shape, path, Change::Edit(edit), clock)
    }
}
