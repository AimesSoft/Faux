use super::*;
use Fault::{AlreadyInstalled, InvalidLocation};
use std::cell::Cell;
mod oracle;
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
type PageKey = (Kind, Option<Id>, u64);
#[derive(Clone)]
struct RowData<S> {
    install: Serial,
    data: S,
}
type Page<S> = Vec<Option<RowData<S>>>;
#[derive(Clone, Default, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Query {
    pub required: Vec<Id>,
    pub without: Vec<Id>,
    pub optional: Vec<Id>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Candidates(Vec<Serial>);
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    query: Rc<Query>,
    candidates: Rc<Candidates>,
    next: usize,
}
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
    word_undo: rustc_hash::FxHashMap<(PageKey, usize), WordUndo<S>>,
    columns: BTreeMap<Kind, Columns>,
    pages: Bank<PageKey, Page<S>>,
    alive: Bank<u64, ()>,
    locals: Bank<u64, Vec<(u64, Id)>>,
    mail: Bank<Serial, Envelope>,
    numbers: Counters,
    start: Option<Counters>,
    cache: QueryCache,
    old_cache: Option<QueryCache>,
    builds: u64,
    places: Cell<u64>,
}
struct WordUndo<S> {
    saved: [u64; 64],
    restore: fn(&mut S, usize, u64),
}
pub type Fast = World<Packed>;
type QueryCache = BTreeMap<Query, (Cursor, Rc<Vec<(u64, u64)>>)>;
pub struct Direct<'a>(&'a mut Packed);
impl Direct<'_> {
    #[inline]
    pub fn word(&self, offset: usize) -> u64 {
        self.0.word(offset)
    }
    #[inline]
    pub fn set_word(&mut self, offset: usize, value: u64) {
        self.0.set_word(offset, value)
    }
    pub(crate) fn words_mut(&mut self) -> *mut u64 {
        self.0.words_mut()
    }
    #[inline]
    pub fn array_words_mut(&mut self) -> &mut [u64] {
        self.0.array_words_mut()
    }
}
pub type Reference = World<Simple>;
impl<S: Storage> Default for World<S> {
    fn default() -> Self {
        Self {
            word_undo: Default::default(),
            columns: BTreeMap::new(),
            pages: Bank::default(),
            alive: Bank::default(),
            locals: Bank::default(),
            mail: Bank::default(),
            numbers: Counters {
                frame: 1,
                ..Default::default()
            },
            start: None,
            cache: BTreeMap::new(),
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
        assert!(self.columns.insert(kind, columns).is_none(), "声明重复");
    }
    pub fn begin(&mut self) {
        assert!(self.start.is_none(), "帧已打开");
        self.start = Some(self.numbers);
        self.pages.active = true;
        self.alive.active = true;
        self.locals.active = true;
        self.mail.active = true;
    }
    pub fn finish(&mut self, rollback: bool) {
        let old = self.start.take().expect("没有打开帧");
        self.pages.finish(rollback);
        for ((key, offset), undo) in self.word_undo.drain() {
            if rollback {
                for (cell, &value) in self
                    .pages
                    .now
                    .get_mut(&key)
                    .unwrap()
                    .iter_mut()
                    .zip(&undo.saved)
                {
                    if let Some(cell) = cell {
                        (undo.restore)(&mut cell.data, offset, value)
                    }
                }
            }
        }
        self.alive.finish(rollback);
        self.locals.finish(rollback);
        self.mail.finish(rollback);
        if rollback {
            self.numbers = old;
            if let Some(cache) = self.old_cache.take() {
                self.cache = cache;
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
            self.old_cache = Some(std::mem::take(&mut self.cache));
        } else {
            self.cache.clear()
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
        self.alive.insert(born, ());
        self.invalidate();
        born
    }
    fn raw(&self, kind: Kind, row: u64, side: Option<Id>) -> Option<&RowData<S>> {
        self.pages
            .now
            .get(&(kind, side, row / S::PAGE_ROWS))?
            .get((row % S::PAGE_ROWS) as usize)?
            .as_ref()
    }
    fn cell(&self, root: Root, side: Option<Id>) -> Result<&S> {
        let (kind, row, stamp) = root.address();
        Ok(&self
            .raw(kind, row, side)
            .filter(|cell| cell.install == stamp)
            .ok_or(InvalidLocation)?
            .data)
    }
    fn slot(&mut self, root: Root, side: Option<Id>) -> &mut Option<RowData<S>> {
        let (kind, row, _) = root.address();
        let key = (kind, side, row / S::PAGE_ROWS);
        self.pages.barrier(&key);
        let page = self.pages.now.entry(key).or_default();
        let slot = (row % S::PAGE_ROWS) as usize;
        if slot >= page.len() {
            page.resize_with(slot + 1, || None)
        }
        &mut page[slot]
    }
    fn create(&mut self, root: Root, value: &Value) {
        let (kind, _, install) = root.address();
        let cols = &self.columns[&kind];
        if cols.sides.is_empty() {
            let data = S::make(&cols.base, value, &mut self.numbers.witness);
            *self.slot(root, None) = Some(RowData { install, data });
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
        *self.slot(root, None) = Some(RowData { install, data });
        for (id, data) in extras {
            *self.slot(root, Some(id)) = Some(RowData { install, data });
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
        if !self.alive.now.contains_key(&born) {
            return Err(InvalidLocation);
        }
        if self.raw(Kind::Component(id), born, None).is_some() {
            return Err(AlreadyInstalled);
        }
        let root = Root::Component(born, id, fresh(&mut self.numbers.install));
        self.create(root, value);
        self.invalidate();
        Ok(root)
    }
    pub fn component(&self, born: u64, id: Id) -> Result<Root> {
        let stamp = self
            .raw(Kind::Component(id), born, None)
            .ok_or(InvalidLocation)?
            .install;
        Ok(Root::Component(born, id, stamp))
    }
    fn drop_cell(&mut self, root: Root, side: Option<Id>) {
        *self.slot(root, side) = None;
        let (kind, row, _) = root.address();
        let key = (kind, side, row / S::PAGE_ROWS);
        if self.pages.now[&key].iter().all(Option::is_none) {
            self.pages.remove(&key);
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
        self.alive.remove(&born).ok_or(InvalidLocation)?;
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
        self.cell(root, None)?;
        self.places.set(self.places.get() + 1);
        Ok(Place { root, path: vec![] })
    }
    fn route<'a>(&self, place: &'a Place) -> (Option<Id>, &'a [(Step, Witness)]) {
        if let Some((&(Step::Field(id), (0, 0)), tail)) = place.path.split_first()
            && self.columns[&place.root.address().0]
                .sides
                .contains_key(&id)
        {
            return (Some(id), tail);
        }
        (None, &place.path)
    }
    pub fn project(&self, place: &Place, step: Step) -> Result<Place> {
        let (side, tail) = self.route(place);
        let data = self.cell(place.root, side)?;
        let stamp = if place.path.is_empty()
            && matches!(step,Step::Field(id) if self.columns[&place.root.address().0].sides.contains_key(&id))
        {
            (0, 0)
        } else {
            data.witness(tail, step.clone())?
        };
        let mut result = place.clone();
        result.path.push((step, stamp));
        self.places.set(self.places.get() + 1);
        Ok(result)
    }
    pub fn read(&self, place: &Place) -> Result<Value> {
        let (side, tail) = self.route(place);
        let mut value = self.cell(place.root, side)?.read(tail)?;
        if place.path.is_empty() {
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
        self.cell(root, side)?;
        let mut clock = self.numbers.witness;
        let result = self
            .slot(root, side)
            .as_mut()
            .unwrap()
            .data
            .edit(tail, edit, &mut clock)?;
        self.numbers.witness = clock;
        Ok(result)
    }
    pub fn edit(&mut self, place: &Place, edit: &Edit) -> Result<Option<Value>> {
        let (side, tail) = self.route(place);
        if place.path.is_empty()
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
        for &born in self.alive.now.keys() {
            let page = born / S::PAGE_ROWS;
            let slot = (born % S::PAGE_ROWS) as usize;
            if last_page != Some(page) {
                let column = |id: &Id| self.pages.now.get(&(Kind::Component(*id), None, page));
                required.clear();
                required.extend(query.required.iter().map(column));
                without.clear();
                without.extend(query.without.iter().filter_map(column));
                last_page = Some(page);
            }
            if without
                .iter()
                .any(|col| col.get(slot).is_some_and(Option::is_some))
            {
                continue;
            }
            let start = candidates.len();
            candidates.push(born);
            for col in &required {
                if let Some(cell) = col.and_then(|rows| rows.get(slot)).and_then(Option::as_ref) {
                    candidates.push(cell.install)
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
        };
        self.cache
            .insert(query.clone(), (cursor.clone(), Rc::new(masks)));
        self.builds += 1;
        cursor
    }
    pub fn next_born(&self, cursor: &mut Cursor) -> Option<u64> {
        if self
            .cache
            .get(cursor.query.as_ref())
            .is_some_and(|(cached, _)| Rc::ptr_eq(&cached.candidates, &cursor.candidates))
        {
            let born = *cursor.candidates.0.get(cursor.next)?;
            cursor.next += 1 + cursor.query.required.len();
            return Some(born);
        }
        while let Some(&born) = cursor.candidates.0.get(cursor.next) {
            let start = cursor.next + 1;
            cursor.next = start + cursor.query.required.len();
            if self.alive.now.contains_key(&born)
                && cursor
                    .query
                    .required
                    .iter()
                    .zip(&cursor.candidates.0[start..cursor.next])
                    .all(|(&id, &stamp)| {
                        self.raw(Kind::Component(id), born, None)
                            .is_some_and(|cell| cell.install == stamp)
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
    pub fn read_field_word(&self, place: &Place, id: Id) -> Result<u64> {
        let (side, path) = self.route(place);
        let cell = self.cell(place.root, side)?;
        if place.path.is_empty() && let Some((shape, _)) = self.columns[&place.root.address().0].sides.get(&id) {
            if !matches!(shape.plan, Plan::Word) {return Err(InvalidLocation);}
            return Ok(self.cell(place.root, Some(id))?.word(0));
        }
        cell.field_word(path, id)
    }
    pub fn read_signed_pair(&self, place: &Place) -> Result<[i64; 2]> {
        let (side, path) = self.route(place);
        if place.path.is_empty() && !self.columns.get(&place.root.address().0).ok_or(InvalidLocation)?.sides.is_empty() {
            return Err(InvalidLocation);
        }
        self.cell(place.root, side)?.signed_pair(path)
    }
    pub fn read_pair_i32(&self, place: &Place) -> Result<u64> {
        let (side, path) = self.route(place);
        if place.path.is_empty() && !self.columns.get(&place.root.address().0).ok_or(InvalidLocation)?.sides.is_empty() {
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
        self.cell(place.root, side)?.text(path)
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
        mut update: impl FnMut(u64, &Packed) -> u64,
    ) {
        let kind = Kind::Component(query.required[required]);
        if !self.cache.contains_key(query) {
            self.open(query);
        }
        for &(number, mut mask) in self.cache[query].1.iter() {
            let key = (kind, side, number);
            let page = self.pages.now.get_mut(&key).unwrap();
            if self.pages.active
                && !self.pages.undo.contains_key(&key)
                && let std::collections::hash_map::Entry::Vacant(entry) =
                    self.word_undo.entry((key, offset))
            {
                let mut saved = [0; 64];
                for (dst, cell) in saved.iter_mut().zip(page.iter()) {
                    if let Some(cell) = cell {
                        *dst = cell.data.word(offset)
                    }
                }
                entry.insert(WordUndo {
                    saved,
                    restore: Packed::set_word,
                });
                self.pages.copies += 1;
            }
            while mask != 0 {
                let slot = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                let row = &mut page[slot].as_mut().unwrap().data;
                let value = update(number * 64 + slot as u64, row);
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
            let key = (kind, side, number);
            self.pages.barrier(&key);
            let page = self.pages.now.get_mut(&key).unwrap();
            while mask != 0 {
                let slot = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                visit(
                    number * 64 + slot as u64,
                    Direct(&mut page[slot].as_mut().unwrap().data),
                );
            }
        }
    }
    pub fn root_data(&self, root: Root, side: Option<Id>) -> Result<&Packed> {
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
            return Ok(Packed::merge(
                &cols.merged,
                base,
                cols.sides.keys().map(|&id| {
                    (
                        cols.merged.field(id).0,
                        self.cell(place.root, Some(id)).unwrap(),
                    )
                }),
            ));
        }
        self.cell(place.root, side)?.snapshot(path)
    }
    pub fn direct(&mut self, root: Root, side: Option<Id>) -> Result<Direct<'_>> {
        self.edit_cell(root, side).map(Direct)
    }
    fn edit_cell(&mut self, root: Root, side: Option<Id>) -> Result<&mut Packed> {
        self.cell(root, side)?;
        Ok(&mut self.slot(root, side).as_mut().unwrap().data)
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
            self.edit_cell(place.root, None)?
                .assign_snapshot(&base, &mut clock);
            for (id, value) in sides {
                self.edit_cell(place.root, Some(id))?
                    .assign_snapshot(&value, &mut clock)
            }
        } else {
            self.edit_cell(place.root, side)?
                .write_copy(path, source, &mut clock)?
        }
        self.numbers.witness = clock;
        Ok(())
    }
}
