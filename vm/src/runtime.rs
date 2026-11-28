use crate::code::{Code, Ins};
use faux_exec::{
    abi::{Layout, Names},
    ir::Config,
    model::{Fault, Outcome},
};
use faux_runtime as rt;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

pub(crate) fn payload(value: &Value) -> u64 {
    match value {
        Value::Array(items) => items.iter().map(payload).sum(),
        Value::Object(items) => items.values().map(payload).sum(),
        Value::Null => 0,
        _ => 8,
    }
}
fn fault(error: rt::Fault) -> Fault {
    match error {
        rt::Fault::InvalidLocation => Fault::InvalidLocation,
        rt::Fault::AlreadyInstalled => Fault::AlreadyInstalled,
        rt::Fault::ResumeMismatch => unreachable!(),
    }
}
struct Symbols(Names<u32>);
impl Symbols {
    fn id(&self, key: &str) -> u32 {
        self.0[key]
    }
    fn shape(&self, cfg: &Config, ty: &str) -> rt::Layout {
        use rt::Layout as R;
        match &cfg.layouts[ty] {
            Layout::I32 => R::Scalar(rt::Scalar::I32),
            Layout::Bool => R::Scalar(rt::Scalar::Bool),
            Layout::Array(item) => R::Array(Box::new(self.shape(cfg, item))),
            Layout::Map(item) => R::Map(Box::new(self.shape(cfg, item))),
            Layout::Record(fields) | Layout::Sum(fields) => {
                let parts = fields
                    .iter()
                    .map(|(key, item)| (self.id(key), self.shape(cfg, item)))
                    .collect();
                if matches!(cfg.layouts[ty], Layout::Record(_)) {
                    R::Record(parts)
                } else {
                    R::Sum(parts)
                }
            }
        }
    }
    fn pack(&self, value: &Value, cfg: &Config, ty: &str) -> rt::Value {
        use rt::Value as R;
        match &cfg.layouts[ty] {
            Layout::I32 => R::Word(value.as_i64().unwrap() as u64),
            Layout::Bool => R::Word(value.as_bool().unwrap() as u64),
            Layout::Array(item) => R::Array(
                value
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|value| self.pack(value, cfg, item))
                    .collect(),
            ),
            Layout::Map(item) => R::Map(
                value
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(key, value)| {
                        (
                            rt::Key::Int(key.parse().unwrap()),
                            self.pack(value, cfg, item),
                        )
                    })
                    .collect(),
            ),
            Layout::Record(fields) => R::Record(
                fields
                    .iter()
                    .map(|(key, item)| (self.id(key), self.pack(&value[key], cfg, item)))
                    .collect(),
            ),
            Layout::Sum(fields) => {
                let (key, value) = value.as_object().unwrap().iter().next().unwrap();
                R::Case(self.id(key), Box::new(self.pack(value, cfg, &fields[key])))
            }
        }
    }
    fn unpack(&self, value: &rt::Value, cfg: &Config, ty: &str) -> Value {
        use rt::Value as R;
        match (&cfg.layouts[ty], value) {
            (Layout::I32, R::Word(num)) => json!(*num as i32),
            (Layout::Bool, R::Word(num)) => json!(*num != 0),
            (Layout::Array(item), R::Array(values)) => Value::Array(
                values
                    .iter()
                    .map(|val| self.unpack(val, cfg, item))
                    .collect(),
            ),
            (Layout::Map(item), R::Map(values)) => Value::Object(
                values
                    .iter()
                    .map(|(key, val)| {
                        let rt::Key::Int(num) = key else {
                            unreachable!()
                        };
                        (num.to_string(), self.unpack(val, cfg, item))
                    })
                    .collect(),
            ),
            (Layout::Record(fields), R::Record(values)) => Value::Object(
                fields
                    .iter()
                    .map(|(key, item)| {
                        (key.clone(), self.unpack(&values[&self.id(key)], cfg, item))
                    })
                    .collect(),
            ),
            (Layout::Sum(fields), R::Case(tag, val)) => {
                let (key, item) = fields.iter().find(|(key, _)| self.id(key) == *tag).unwrap();
                json!({key:self.unpack(val,cfg,item)})
            }
            _ => unreachable!(),
        }
    }
}
#[derive(Clone)]
pub(crate) enum Rows {
    Native(rt::Cursor, u32),
    Ordered(Rc<[rt::Root]>, usize),
}
type LocalOwners = Rc<Vec<(u64, u64)>>;
pub struct World {
    data: rt::Fast,
    symbols: Symbols,
    fixed: BTreeMap<u64, u64>,
    names: BTreeMap<u64, u64>,
    ordered: bool,
    locals: LocalOwners,
    serial: u64,
    checkpoint: Option<(u64, LocalOwners)>,
    inserted: Vec<u64>,
    pub(crate) copied: u64,
    pub(crate) witnesses: u64,
}
impl World {
    pub(crate) fn column_order(&self) -> bool {
        !self.ordered
    }
    pub(crate) fn visit_pair(
        &mut self,
        component: &str,
        left: &str,
        right: &str,
        mut update: impl FnMut(u64, u64) -> u64,
    ) {
        let id = self.id(component);
        let kind = rt::Kind::Component(id);
        let (_, left, _) = self.data.field_access(kind, self.id(left));
        let (_, right, _) = self.data.field_access(kind, self.id(right));
        self.data.update_column_word(
            &rt::Query {
                required: vec![id],
                ..Default::default()
            },
            0,
            None,
            left,
            |_, record| update(record.word(left), record.word(right)),
        )
    }
    pub(crate) fn map_snapshot(&self, place: &rt::Place) -> Outcome<rt::Packed> {
        self.data.snapshot(place).map_err(fault)
    }
    pub(crate) fn put_word(&mut self, place: &rt::Place, key: i32, value: u64) -> Outcome<()> {
        self.copied += 8;
        self.edit(place, rt::Edit::Put(key.into(), rt::Value::Word(value)))
    }
    pub(crate) fn new(code: &Code) -> Self {
        let cfg = &code.cfg;
        let mut keys: BTreeSet<_> = cfg
            .layouts
            .keys()
            .chain(cfg.components.keys())
            .chain(cfg.resources.keys())
            .cloned()
            .collect();
        for layout in cfg.layouts.values() {
            if let Layout::Record(fields) | Layout::Sum(fields) = layout {
                keys.extend(fields.keys().cloned())
            }
        }
        let symbols = Symbols(keys.into_iter().zip(0..).collect());
        let mut data = rt::Fast::default();
        for (kind, ty) in cfg
            .layouts
            .keys()
            .map(|key| (rt::Kind::Local(symbols.id(key)), key))
            .chain(
                cfg.components
                    .iter()
                    .map(|(key, ty)| (rt::Kind::Component(symbols.id(key)), ty)),
            )
            .chain(
                cfg.resources
                    .iter()
                    .map(|(key, (ty, _))| (rt::Kind::Resource(symbols.id(key)), ty)),
            )
        {
            data.declare(
                kind,
                &rt::Declaration {
                    base: symbols.shape(cfg, ty),
                    extensions: vec![],
                },
            )
        }
        let mut ids: BTreeSet<_> = cfg.installed.iter().map(|(born, ..)| *born).collect();
        for func in &code.funcs {
            for op in &func.ops {
                if let Ins::Install(born, ..) | Ins::Component(_, born, _) | Ins::Detach(born, _) =
                    op
                {
                    ids.insert(*born);
                }
            }
        }
        let ordered = ids.last().is_some_and(|max| {
            *max > cfg
                .installed
                .iter()
                .map(|(born, ..)| *born)
                .max()
                .unwrap_or(1)
                .max(1)
        });
        let fixed: BTreeMap<_, _> = ids.into_iter().map(|born| (born, data.spawn())).collect();
        let names = fixed.iter().map(|(born, id)| (*id, *born)).collect();
        for (key, (ty, value)) in &cfg.resources {
            data.resource(symbols.id(key), &symbols.pack(value, cfg, ty));
        }
        for (born, key, value) in &cfg.installed {
            data.install(
                fixed[born],
                symbols.id(key),
                &symbols.pack(value, cfg, &cfg.components[key]),
            )
            .unwrap();
        }
        Self {
            data,
            symbols,
            fixed,
            names,
            ordered,
            locals: Rc::default(),
            serial: 0,
            checkpoint: None,
            inserted: vec![],
            copied: 0,
            witnesses: 0,
        }
    }
    pub fn id(&self, key: &str) -> u32 {
        self.symbols.id(key)
    }
    pub fn begin(&mut self) {
        self.data.begin();
        self.checkpoint = Some((self.serial, self.locals.clone()))
    }
    pub fn commit(&mut self) {
        self.data.finish(false);
        self.checkpoint.take();
        self.inserted.clear()
    }
    pub fn rollback(&mut self) {
        self.data.finish(true);
        (self.serial, self.locals) = self.checkpoint.take().unwrap();
        for id in self.inserted.drain(..) {
            self.names.remove(&id);
        }
    }
    pub fn local(&mut self, activation: u64, ty: &str, value: &Value, cfg: &Config) -> rt::Place {
        self.serial += 1;
        Rc::make_mut(&mut self.locals).push((activation, self.serial));
        self.copied += payload(value);
        self.data
            .local(self.serial, self.id(ty), &self.symbols.pack(value, cfg, ty))
    }
    pub fn leave(&mut self, activation: u64) {
        if self.locals.iter().any(|(owner, _)| *owner == activation) {
            Rc::make_mut(&mut self.locals).retain(|(owner, id)| {
                if *owner == activation {
                    self.data.leave(*id);
                    false
                } else {
                    true
                }
            })
        }
    }
    pub fn component(&self, born: u64, key: &str) -> Outcome<rt::Root> {
        self.data
            .component(self.fixed[&born], self.id(key))
            .map_err(fault)
    }
    pub fn install(&mut self, born: u64, key: &str, value: &Value, cfg: &Config) -> Outcome<()> {
        let id = if let Some(id) = self.fixed.get(&born) {
            *id
        } else {
            let id = self.data.spawn();
            if self.ordered {
                self.names.insert(id, born);
                self.inserted.push(id)
            }
            id
        };
        self.data
            .install(
                id,
                self.id(key),
                &self.symbols.pack(value, cfg, &cfg.components[key]),
            )
            .map_err(fault)?;
        self.copied += payload(value);
        Ok(())
    }
    pub fn detach(&mut self, born: u64, key: &str) -> Outcome<()> {
        self.data
            .detach(self.fixed[&born], self.id(key))
            .map_err(fault)
    }
    pub fn destroy_row(&mut self, place: &rt::Place) -> Outcome<()> {
        let rt::Root::Component(born, id, _) = place.root else {
            return Err(Fault::InvalidLocation);
        };
        if !place.path.is_empty() || !self.installed(place.root) {
            return Err(Fault::InvalidLocation);
        }
        if self.names.contains_key(&born) {
            self.data.detach(born, id)
        } else {
            self.data.destroy(born)
        }
        .map_err(fault)
    }
    fn installed(&mut self, root: rt::Root) -> bool {
        let rt::Root::Component(born, id, _) = root else {
            unreachable!()
        };
        self.witnesses += 1;
        self.data.component(born, id) == Ok(root)
    }
    pub(crate) fn open(&mut self, key: &str) -> Rows {
        let id = self.id(key);
        let mut cursor = self.data.open(&rt::Query {
            required: vec![id],
            ..Default::default()
        });
        if self.ordered {
            let mut entries = vec![];
            while let Some(born) = self.data.next_born(&mut cursor) {
                entries.push((self.names[&born], self.data.component(born, id).unwrap()))
            }
            entries.sort_unstable();
            Rows::Ordered(entries.into_iter().map(|(_, root)| root).collect(), 0)
        } else {
            Rows::Native(cursor, id)
        }
    }
    pub(crate) fn row(&mut self, rows: &mut Rows) -> Option<rt::Place> {
        let root = match rows {
            Rows::Native(cursor, id) => {
                let born = self.data.next_born(cursor)?;
                self.data.component(born, *id).unwrap()
            }
            Rows::Ordered(items, index) => loop {
                let root = *items.get(*index)?;
                *index += 1;
                if self.installed(root) {
                    break root;
                }
            },
        };
        Some(rt::Place { root, path: vec![] })
    }
    fn check(&mut self, place: &rt::Place) {
        self.witnesses +=
            place.path.len() as u64 + u64::from(matches!(place.root, rt::Root::Component(..)))
    }
    pub fn project(&mut self, place: &rt::Place, step: rt::Step) -> Outcome<rt::Place> {
        self.check(place);
        self.data.project(place, step).map_err(fault)
    }
    pub fn read(&mut self, place: &rt::Place, cfg: &Config, ty: &str) -> Outcome<Value> {
        self.check(place);
        let val = self
            .symbols
            .unpack(&self.data.read(place).map_err(fault)?, cfg, ty);
        self.copied += payload(&val);
        Ok(val)
    }
    fn edit(&mut self, place: &rt::Place, edit: rt::Edit) -> Outcome<()> {
        self.check(place);
        self.data.edit(place, &edit).map(|_| ()).map_err(fault)
    }
    pub fn write(&mut self, place: &rt::Place, ty: &str, val: &Value, cfg: &Config) -> Outcome<()> {
        self.copied += payload(val);
        self.edit(place, rt::Edit::Write(self.symbols.pack(val, cfg, ty)))
    }
    pub fn put(
        &mut self,
        place: &rt::Place,
        key: i32,
        ty: &str,
        val: &Value,
        cfg: &Config,
    ) -> Outcome<()> {
        self.copied += payload(val);
        self.edit(
            place,
            rt::Edit::Put(key.into(), self.symbols.pack(val, cfg, ty)),
        )
    }
    pub fn remove(&mut self, place: &rt::Place, key: i32) -> Outcome<()> {
        self.edit(place, rt::Edit::Remove(key.into()))
    }
    pub fn resize(
        &mut self,
        place: &rt::Place,
        index: i32,
        new: Option<(&str, &Value)>,
        cfg: &Config,
    ) -> Outcome<()> {
        let edit = if let Some((ty, val)) = new {
            self.copied += payload(val);
            rt::Edit::Insert(index, self.symbols.pack(val, cfg, ty))
        } else {
            rt::Edit::Erase(index)
        };
        self.edit(place, edit)
    }
    pub fn reorder(&mut self, place: &rt::Place, clear: bool) -> Outcome<()> {
        self.edit(
            place,
            if clear {
                rt::Edit::Clear
            } else {
                rt::Edit::Sort
            },
        )
    }
}
