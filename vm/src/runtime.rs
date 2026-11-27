use faux_exec::{abi::*, ir::Config, model::*};
use serde_json::{Value, json};
use std::collections::BTreeMap;
#[derive(Clone, Debug, PartialEq)]
enum Body {
    Scalar(Value),
    Record(Names<Cell>),
    Sum(Id, Box<Cell>),
    Array(Vec<Cell>),
    Map(BTreeMap<i32, Cell>),
}
#[derive(Clone, Debug, PartialEq)]
struct Cell {
    stamp: u64,
    body: Body,
}
impl Cell {
    fn make(value: &Value, ty: &str, layouts: &Names<Layout>, clock: &mut u64) -> Self {
        *clock = clock.checked_add(1).expect("存在序号空间用尽");
        let stamp = *clock;
        let body = match &layouts[ty] {
            Layout::I32 | Layout::Bool => Body::Scalar(value.clone()),
            Layout::Record(fields) => Body::Record(
                fields
                    .iter()
                    .map(|(key, ty)| (key.clone(), Self::make(&value[key], ty, layouts, clock)))
                    .collect(),
            ),
            Layout::Array(ty) => Body::Array(
                value
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|value| Self::make(value, ty, layouts, clock))
                    .collect(),
            ),
            Layout::Map(ty) => Body::Map(
                value
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(key, value)| {
                        (key.parse().unwrap(), Self::make(value, ty, layouts, clock))
                    })
                    .collect(),
            ),
            Layout::Sum(tags) => {
                let (tag, data) = value.as_object().unwrap().iter().next().unwrap();
                Body::Sum(
                    tag.clone(),
                    Box::new(Self::make(data, &tags[tag], layouts, clock)),
                )
            }
        };
        Self { stamp, body }
    }
    fn value(&self) -> Value {
        match &self.body {
            Body::Scalar(value) => value.clone(),
            Body::Record(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(key, cell)| (key.clone(), cell.value()))
                    .collect(),
            ),
            Body::Sum(tag, cell) => json!({tag:cell.value()}),
            Body::Array(items) => Value::Array(items.iter().map(Self::value).collect()),
            Body::Map(items) => Value::Object(
                items
                    .iter()
                    .map(|(key, cell)| (key.to_string(), cell.value()))
                    .collect(),
            ),
        }
    }
    fn assign(&mut self, new: Cell) {
        match (&mut self.body, new.body) {
            (Body::Record(fields), Body::Record(rhs)) => {
                for (key, value) in rhs {
                    fields.get_mut(&key).unwrap().assign(value)
                }
            }
            (Body::Sum(tag, cell), Body::Sum(other, value)) if *tag == other => cell.assign(*value),
            (body, new) => *body = new,
        }
    }
    fn child(&mut self, step: &Projection) -> Option<&mut Cell> {
        match (&mut self.body, step) {
            (Body::Record(fields), Projection::Field(key)) => fields.get_mut(key),
            (Body::Sum(tag, cell), Projection::Case(key)) if tag == key => Some(cell),
            (Body::Array(items), Projection::Index(index)) => {
                items.get_mut(usize::try_from(*index).ok()?)
            }
            (Body::Map(items), Projection::Key(key)) => items.get_mut(key),
            _ => None,
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct World {
    roots: BTreeMap<Root, Cell>,
    clock: u64,
    undo: BTreeMap<Root, Option<Cell>>,
    checkpoint: Option<u64>,
    pub(crate) witnesses: u64,
    candidates: BTreeMap<String, std::rc::Rc<[Root]>>,
    pub(crate) copied: u64,
}
pub(crate) fn payload(value: &Value) -> u64 {
    match value {
        Value::Array(items) => items.iter().map(payload).sum(),
        Value::Object(fields) => fields.values().map(payload).sum(),
        Value::Null => 0,
        _ => 8,
    }
}
impl Cell {
    fn payload(&self) -> u64 {
        match &self.body {
            Body::Scalar(value) => payload(value),
            Body::Record(items) => items.values().map(Cell::payload).sum(),
            Body::Map(items) => items.values().map(Cell::payload).sum(),
            Body::Array(items) => items.iter().map(Cell::payload).sum(),
            Body::Sum(_, cell) => cell.payload(),
        }
    }
}
impl World {
    pub(crate) fn begin(&mut self) {
        self.checkpoint = Some(self.clock);
    }
    pub(crate) fn commit(&mut self) {
        self.checkpoint = None;
        self.undo.clear();
    }
    pub(crate) fn rollback(&mut self) {
        self.candidates.clear();
        self.clock = self.checkpoint.take().unwrap();
        for (key, old) in std::mem::take(&mut self.undo) {
            if let Some(cell) = old {
                self.roots.insert(key, cell);
            } else {
                self.roots.remove(&key);
            }
        }
    }
    fn touch(&mut self, root: &Root) {
        if self.checkpoint.is_some() && !self.undo.contains_key(root) {
            self.copied += self.roots.get(root).map_or(0, Cell::payload);
            self.undo
                .insert(root.clone(), self.roots.get(root).cloned());
        }
    }
    pub fn new(config: &Config) -> Self {
        let mut world = Self::default();
        for (key, (ty, value)) in &config.resources {
            world.create(Root::Resource(key.clone()), ty, value, config);
        }
        for (born, key, value) in &config.installed {
            world.install(*born, key, value, config).unwrap();
        }
        world
    }
    fn create(&mut self, root: Root, ty: &str, value: &Value, config: &Config) -> Place {
        if self.checkpoint.is_some() {
            self.copied += payload(value);
        }
        self.touch(&root);
        let cell = Cell::make(value, ty, &config.layouts, &mut self.clock);
        self.roots.insert(root.clone(), cell);
        Place { root, path: vec![] }
    }
    pub fn local(&mut self, activation: u64, ty: &str, value: &Value, config: &Config) -> Place {
        self.create(Root::Local(activation, self.clock), ty, value, config)
    }
    pub fn leave(&mut self, activation: u64) {
        let removed: Vec<_> = self
            .roots
            .keys()
            .filter(|root| {
                matches!(root,Root::Local(id,_) if *id==activation)
                    && !self.undo.contains_key(*root)
            })
            .cloned()
            .collect();
        for root in removed {
            self.touch(&root);
        }
        self.roots
            .retain(|root, _| !matches!(root,Root::Local(id,_) if *id==activation))
    }
    pub fn candidates(&mut self, key: &str) -> std::rc::Rc<[Root]> {
        if let Some(rows) = self.candidates.get(key) {
            return rows.clone();
        }
        let rows: std::rc::Rc<[Root]> = self
            .roots
            .keys()
            .filter(|root| matches!(root,Root::Component(_,kind,_) if kind==key))
            .cloned()
            .collect();
        self.candidates.insert(key.to_owned(), rows.clone());
        rows
    }
    pub fn component(&self, born: u64, key: &str) -> Outcome<Root> {
        self.roots
            .keys()
            .find(|root| matches!(root,Root::Component(id,kind,_) if *id==born&&kind==key))
            .cloned()
            .ok_or(Fault::InvalidLocation)
    }
    pub fn installed(&mut self, root: &Root) -> bool {
        self.witnesses += 1;
        self.roots.contains_key(root)
    }
    pub fn install(&mut self, born: u64, key: &str, value: &Value, config: &Config) -> Outcome<()> {
        if self.component(born, key).is_ok() {
            return Err(Fault::AlreadyInstalled);
        }
        self.candidates.remove(key);
        self.create(
            Root::Component(born, key.into(), self.clock),
            &config.components[key],
            value,
            config,
        );
        Ok(())
    }
    pub fn detach(&mut self, born: u64, key: &str) -> Outcome<()> {
        let root = self.component(born, key)?;
        self.candidates.remove(key);
        self.touch(&root);
        self.roots.remove(&root);
        Ok(())
    }
    fn resolve(&mut self, place: &Place) -> Outcome<&mut Cell> {
        self.witnesses += matches!(place.root, Root::Component(..)) as u64;
        let mut cell = self
            .roots
            .get_mut(&place.root)
            .ok_or(Fault::InvalidLocation)?;
        for (step, stamp) in &place.path {
            self.witnesses += 1;
            cell = cell
                .child(step)
                .filter(|cell| cell.stamp == *stamp)
                .ok_or(Fault::InvalidLocation)?;
        }
        Ok(cell)
    }
    pub fn project(&mut self, mut parent: Place, step: Projection) -> Outcome<Place> {
        let stamp = self
            .resolve(&parent)?
            .child(&step)
            .ok_or(Fault::InvalidLocation)?
            .stamp;
        parent.path.push((step, stamp));
        Ok(parent)
    }
    pub fn read(&mut self, place: &Place) -> Outcome<Value> {
        let value = self.resolve(place)?.value();
        self.copied += payload(&value);
        Ok(value)
    }
    pub fn write(
        &mut self,
        place: &Place,
        ty: &str,
        value: &Value,
        config: &Config,
    ) -> Outcome<()> {
        self.resolve(place)?;
        self.touch(&place.root);
        self.copied += payload(value);
        let new = Cell::make(value, ty, &config.layouts, &mut self.clock);
        self.resolve(place)?.assign(new);
        Ok(())
    }
    pub fn put(
        &mut self,
        place: &Place,
        key: i32,
        ty: &str,
        value: &Value,
        config: &Config,
    ) -> Outcome<()> {
        self.resolve(place)?;
        self.touch(&place.root);
        self.copied += payload(value);
        let new = Cell::make(value, ty, &config.layouts, &mut self.clock);
        let Body::Map(items) = &mut self.resolve(place)?.body else {
            unreachable!()
        };
        match items.entry(key) {
            std::collections::btree_map::Entry::Occupied(mut entry) => entry.get_mut().assign(new),
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(new);
            }
        }
        Ok(())
    }
    pub fn remove(&mut self, place: &Place, key: i32) -> Outcome<()> {
        self.touch(&place.root);
        let Body::Map(items) = &mut self.resolve(place)?.body else {
            unreachable!()
        };
        items.remove(&key);
        Ok(())
    }
    pub fn resize(
        &mut self,
        place: &Place,
        index: i32,
        new: Option<(&str, &Value)>,
        config: &Config,
    ) -> Outcome<()> {
        let index = usize::try_from(index).map_err(|_| Fault::InvalidLocation)?;
        self.touch(&place.root);
        let Body::Array(items) = &self.resolve(place)?.body else {
            unreachable!()
        };
        if index > items.len() || (new.is_none() && index == items.len()) {
            return Err(Fault::InvalidLocation);
        }
        let mut clock = self.clock;
        let added = new.map(|(ty, value)| Cell::make(value, ty, &config.layouts, &mut clock));
        let Body::Array(items) = &mut self.resolve(place)?.body else {
            unreachable!()
        };
        if let Some(cell) = added {
            items.insert(index, cell);
        } else {
            items.remove(index);
        }
        for cell in &mut items[index..] {
            clock = clock.checked_add(1).expect("存在序号空间用尽");
            cell.stamp = clock;
        }
        self.clock = clock;
        Ok(())
    }
    pub fn reorder(&mut self, place: &Place, clear: bool) -> Outcome<()> {
        self.touch(&place.root);
        let mut clock = self.clock;
        let Body::Array(items) = &mut self.resolve(place)?.body else {
            unreachable!()
        };
        if clear {
            items.clear()
        } else {
            items.sort_by_key(|cell| cell.value().as_i64().unwrap());
            for cell in items {
                clock = clock.checked_add(1).expect("存在序号空间用尽");
                cell.stamp = clock;
            }
        }
        self.clock = clock;
        Ok(())
    }
}
