use super::*;
use Fault::InvalidLocation;
use rustc_hash::FxHashMap;
use smallvec::{SmallVec, smallvec};

#[derive(Clone)]
pub struct Packed {
    shape: Rc<AbiShape>,
    grid: Grid,
}
#[derive(Clone, Default)]
struct Grid {
    words: SmallVec<[u64; 2]>,
    heaps: BTreeMap<usize, Rc<Heap>>,
    epochs: BTreeMap<usize, Serial>,
}
#[derive(Clone)]
struct Entry {
    serial: Serial,
    item: Packed,
}
#[derive(Clone, Default)]
struct Table {
    index: FxHashMap<IndexKey, usize>,
    slots: Vec<Option<Entry>>,
    free: Vec<usize>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
enum IndexKey {
    Int(i32),
    Number(u64),
    Bytes(Rc<[u8]>),
}
impl IndexKey {
    fn of(key: &Key) -> Self {
        match key {
            Key::Int(value) => Self::Int(*value),
            Key::Bytes(bytes) if bytes.len() == 8 => {
                Self::Number(u64::from_be_bytes(bytes.as_ref().try_into().unwrap()))
            }
            Key::Bytes(bytes) => Self::Bytes(bytes.clone()),
        }
    }
    fn key(&self) -> Key {
        match self {
            Self::Int(value) => Key::Int(*value),
            Self::Number(value) => Key::unsigned(*value),
            Self::Bytes(bytes) => Key::Bytes(bytes.clone()),
        }
    }
}
impl Table {
    fn get(&self, key: &Key) -> Option<&Entry> {
        self.slots[*self.index.get(&IndexKey::of(key))?].as_ref()
    }
    fn get_mut(&mut self, key: &Key) -> Option<&mut Entry> {
        self.slots[*self.index.get(&IndexKey::of(key))?].as_mut()
    }
    fn add(&mut self, key: Key, entry: Entry) {
        let slot = if let Some(slot) = self.free.pop() {
            self.slots[slot] = Some(entry);
            slot
        } else {
            self.slots.push(Some(entry));
            self.slots.len() - 1
        };
        self.index.insert(IndexKey::of(&key), slot);
    }
    fn remove(&mut self, key: &Key) -> Option<Entry> {
        let slot = self.index.remove(&IndexKey::of(key))?;
        self.free.push(slot);
        self.slots[slot].take()
    }
}
#[derive(Clone)]
enum Heap {
    Array(Vec<Entry>),
    Words(Grid, Vec<Serial>),
    Map(Table),
    Set(BTreeSet<Key>),
    Text(String),
    Large(Packed),
}
#[derive(Clone, Copy)]
enum Change<'a> {
    Edit(&'a Edit),
    Copy(&'a Packed),
    SignedPair([i64; 2]),
}
impl Grid {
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
                .map(|(slot, stamp)| (slot - at, *stamp))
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
                            .into_iter()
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
            (Plan::Array(ty), Value::Array(items)) if matches!(ty.plan, Plan::Word) => {
                let words = items
                    .iter()
                    .map(|item| {
                        if let Value::Word(word) = item {
                            *word
                        } else {
                            unreachable!()
                        }
                    })
                    .collect();
                self.set(
                    at,
                    Rc::new(Heap::Words(
                        Grid {
                            words,
                            ..Default::default()
                        },
                        (0..items.len()).map(|_| fresh(clock)).collect(),
                    )),
                );
                self.epochs.insert(at, fresh(clock));
            }
            (plan, value) => {
                let heap = match (plan, value) {
                    (Plan::Array(ty), Value::Array(items)) => Heap::Array(
                        items
                            .iter()
                            .map(|item| Entry {
                                serial: fresh(clock),
                                item: Packed::make(ty, item, clock),
                            })
                            .collect(),
                    ),
                    (Plan::Map(ty, _), Value::Map(items)) => {
                        let mut table = Table::default();
                        for (key, item) in items {
                            table.add(
                                key.clone(),
                                Entry {
                                    serial: fresh(clock),
                                    item: Packed::make(ty, item, clock),
                                },
                            )
                        }
                        Heap::Map(table)
                    }
                    (Plan::Set, Value::Set(keys)) => Heap::Set(keys.clone()),
                    (Plan::Text, Value::Text(text)) => Heap::Text(text.clone()),
                    (Plan::Large(ty), value) => Heap::Large(Packed::make(ty, value, clock)),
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
                Heap::Array(items) => {
                    Value::Array(items.iter().map(|entry| entry.item.value()).collect())
                }
                Heap::Map(table) => Value::Map(
                    table
                        .index
                        .iter()
                        .map(|(key, slot)| {
                            (key.key(), table.slots[*slot].as_ref().unwrap().item.value())
                        })
                        .collect(),
                ),
                Heap::Set(keys) => Value::Set(keys.clone()),
                Heap::Text(text) => Value::Text(text.clone()),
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
                if let Heap::Words(_, serials) = &*self.heaps[&at] {
                    return Ok((
                        self.epochs[&at],
                        *serials.get(index as usize).ok_or(InvalidLocation)?,
                    ));
                }
                let Heap::Array(items) = &*self.heaps[&at] else {
                    unreachable!()
                };
                Ok((
                    self.epochs[&at],
                    items.get(index as usize).ok_or(InvalidLocation)?.serial,
                ))
            }
            (Plan::Map(..), Step::Key(key)) => {
                let Heap::Map(table) = &*self.heaps[&at] else {
                    unreachable!()
                };
                Ok((
                    self.epochs[&at],
                    table.get(&key).ok_or(InvalidLocation)?.serial,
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
        let Some(((step, stamp), tail)) = path.split_first() else {
            return Ok((self, at, shape));
        };
        match (&shape.plan, step) {
            (Plan::Fields(fields), Step::Field(id)) if *stamp == (0, 0) => {
                let (offset, ty) = fields.get(id).ok_or(InvalidLocation)?;
                self.locate(at + offset, ty, tail)
            }
            (Plan::Arms(tags), Step::Case(tag)) if self.words[at] == u64::from(*tag) && *stamp == (self.epochs[&at], 0) => {
                self.locate(at + 1, &tags[tag], tail)
            }
            (Plan::Large(_), _) => {
                let Heap::Large(item) = &*self.heaps[&at] else { unreachable!() };
                item.grid.locate(0, &item.shape, path)
            }
            (Plan::Array(ty), Step::Index(index)) if self.epochs[&at] == stamp.0 => {
                let index = *index as usize;
                match &*self.heaps[&at] {
                    Heap::Words(grid, serials) if serials.get(index) == Some(&stamp.1) => grid.locate(index, ty, tail),
                    Heap::Array(items) => {
                        let entry = items.get(index).filter(|entry| entry.serial == stamp.1).ok_or(InvalidLocation)?;
                        entry.item.grid.locate(0, &entry.item.shape, tail)
                    }
                    _ => Err(InvalidLocation),
                }
            }
            (Plan::Map(..), Step::Key(key)) if self.epochs[&at] == stamp.0 => {
                let Heap::Map(table) = &*self.heaps[&at] else { unreachable!() };
                let entry = table.get(key).filter(|entry| entry.serial == stamp.1).ok_or(InvalidLocation)?;
                entry.item.grid.locate(0, &entry.item.shape, tail)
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
                    (Heap::Words(grid, _), Step::Index(index)) => {
                        let Plan::Array(ty) = &shape.plan else {
                            unreachable!()
                        };
                        grid.edit(index as usize, ty, tail, edit, clock)
                    }
                    (Heap::Array(items), Step::Index(index)) => {
                        let item = &mut items[index as usize].item;
                        item.grid.edit(0, &item.shape, tail, edit, clock)
                    }
                    (Heap::Map(table), Step::Key(key)) => {
                        let item = &mut table.get_mut(&key).unwrap().item;
                        item.grid.edit(0, &item.shape, tail, edit, clock)
                    }
                    _ => unreachable!(),
                },
            };
        }
        let edit = match edit {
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
                if let Some(entry) = table.get_mut(key) {
                    entry.item.grid.assign(0, ty, value, clock)
                } else {
                    table.add(
                        key.clone(),
                        Entry {
                            serial: fresh(clock),
                            item: Packed::make(ty, value, clock),
                        },
                    )
                }
            }
            Edit::Remove(key) => {
                let Heap::Map(table) = self.unique(at) else {
                    unreachable!()
                };
                return Ok(table.remove(key).map(|entry| entry.item.value()));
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
                let Heap::Array(items) = heap else {
                    unreachable!()
                };
                let start = match edit {
                    Edit::Insert(index, value) => {
                        let index = *index as usize;
                        if index > items.len() {
                            return Err(InvalidLocation);
                        }
                        items.insert(
                            index,
                            Entry {
                                serial: 0,
                                item: Packed::make(ty, value, clock),
                            },
                        );
                        index
                    }
                    Edit::Erase(index) => {
                        let index = *index as usize;
                        if index >= items.len() {
                            return Err(InvalidLocation);
                        }
                        items.remove(index);
                        index
                    }
                    Edit::Clear => {
                        items.clear();
                        0
                    }
                    Edit::Sort => {
                        items.sort_by_key(|entry| entry.item.word(0) as i32);
                        0
                    }
                    _ => unreachable!(),
                };
                for entry in &mut items[start..] {
                    entry.serial = fresh(clock)
                }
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
            Heap::Array(items) => items.len(),
            Heap::Words(_, stamps) => stamps.len(),
            Heap::Map(table) => table.index.len(),
            Heap::Set(keys) => keys.len(),
            _ => unreachable!(),
        };
        Ok(count.try_into().expect("集合长度超过 i32"))
    }
    pub fn has_key(&self, path: &[(Step, Witness)], key: &Key) -> Result<bool> {
        Ok(match self.collection(path)?.0 {
            Heap::Map(table) => table.index.contains_key(&IndexKey::of(key)),
            Heap::Set(keys) => keys.contains(key),
            _ => unreachable!(),
        })
    }
    pub fn array_first(&self, path: &[(Step, Witness)]) -> Result<Option<Value>> {
        Ok(match self.collection(path)?.0 {
            Heap::Array(items) => items.first().map(|entry| entry.item.value()),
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
            Heap::Array(items) => items
                .iter()
                .any(|entry| equal_value(elem, &entry.item.value(), needle)),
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
        let last = match self.collection(path)?.0 {
            Heap::Array(items) => items.last().map(|entry| entry.item.value()),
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
                    .iter()
                    .map(|(slot, stamp)| (offset + slot, *stamp)),
            );
        }
        Self {
            shape: shape.clone(),
            grid,
        }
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
    #[inline]
    pub fn array_words_mut(&mut self) -> &mut [u64] {
        let Heap::Words(grid, _) = self.grid.unique(0) else {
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
        let Heap::Words(grid, _) = self.grid.unique(0) else {
            unreachable!()
        };
        grid.words.get_mut(index).ok_or(InvalidLocation)
    }
    #[inline]
    pub fn map_word(&self, key: i32) -> Result<u64> {
        let Heap::Map(table) = &*self.grid.heaps[&0] else {
            unreachable!()
        };
        let slot = table
            .index
            .get(&IndexKey::Int(key))
            .ok_or(InvalidLocation)?;
        Ok(table.slots[*slot].as_ref().unwrap().item.word(0))
    }
    pub fn map_number(&self, key: u64) -> Result<u64> {
        let Heap::Map(table) = &*self.grid.heaps[&0] else {
            unreachable!()
        };
        let slot = table
            .index
            .get(&IndexKey::Number(key))
            .ok_or(InvalidLocation)?;
        Ok(table.slots[*slot].as_ref().unwrap().item.word(0))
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
                let mut keys: Vec<_> = table.index.keys().map(IndexKey::key).collect();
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
