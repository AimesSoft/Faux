use crate::code::{Code, Ins};
use faux_exec::{
    abi::{Layout, Names},
    ir::Config,
    model::{Fault, Outcome},
    number::Number,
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
enum Decoder {
    Signed32, Signed64, Unsigned, Bool, Text, Ticket,
    Array(u32), Map(u32), Record(Vec<(String, u32)>), Sum(Vec<(u32, String, u32)>),
}
impl Decoder {
    fn new(layout: &Layout, symbols: &Symbols) -> Self {
        match layout {
            Layout::I32 => Self::Signed32,
            Layout::I64 | Layout::Number(Number::Fix | Number::Integer { signed: true, .. }) => Self::Signed64,
            Layout::Entity | Layout::Snapshot | Layout::Number(_) => Self::Unsigned,
            Layout::Bool => Self::Bool,
            Layout::Text | Layout::RegistryId(_) => Self::Text,
            Layout::SaveTicket => Self::Ticket,
            Layout::Array(item) | Layout::FixedArray(item, _) => Self::Array(symbols.id(item)),
            Layout::Map(item) | Layout::RegistryMap(_, item) => Self::Map(symbols.id(item)),
            Layout::Record(fields) => Self::Record(fields.iter().map(|(name, item)| (name.clone(), symbols.id(item))).collect()),
            Layout::Sum(cases) => Self::Sum(cases.iter().map(|(name, item)| (symbols.id(name), name.clone(), symbols.id(item))).collect()),
        }
    }
    fn decode(table: &[Option<Self>], layout: u32, value: rt::Value) -> Value {
        use rt::Value as R;
        match (table[layout as usize].as_ref().unwrap(), value) {
            (Self::Signed32, R::Word(bits)) => Value::from(bits as i32),
            (Self::Signed64, R::Word(bits)) => Value::from(bits as i64),
            (Self::Unsigned, R::Word(bits)) => Value::from(bits),
            (Self::Bool, R::Word(bits)) => Value::Bool(bits != 0),
            (Self::Text, R::Text(text)) => Value::String(text),
            (Self::Ticket, R::Text(text)) => serde_json::from_str(&text).unwrap(),
            (Self::Array(item), R::Array(items)) => Value::Array(items.into_iter().map(|value| Self::decode(table, *item, value)).collect()),
            (Self::Map(item), R::Map(items)) => Value::Object(items.into_iter().map(|(key, value)| {
                let name = match key { rt::Key::Int(num) => num.to_string(), rt::Key::Bytes(bytes) => String::from_utf8(bytes.to_vec()).unwrap() };
                (name, Self::decode(table, *item, value))
            }).collect()),
            (Self::Record(fields), R::Record(values)) => Value::Object(fields.iter().zip(values.into_values()).map(|((key, item), value)| (key.clone(), Self::decode(table, *item, value))).collect()),
            (Self::Sum(cases), R::Case(tag, value)) => {
                let index = cases.binary_search_by_key(&tag, |case| case.0).unwrap();
                let (_, key, item) = &cases[index];
                Value::Object([(key.clone(), Self::decode(table, *item, *value))].into_iter().collect())
            }
            _ => unreachable!(),
        }
    }
}
impl Symbols {
    fn id(&self, key: &str) -> u32 {
        self.0[key]
    }
    fn shape(&self, cfg: &Config, ty: &str) -> rt::Layout {
        use rt::Layout as R;
        match &cfg.layouts[ty] {
            Layout::I32 => R::Scalar(rt::Scalar::I32),
            Layout::I64 => R::Scalar(rt::Scalar::I64),
            Layout::Entity => R::Scalar(rt::Scalar::Entity),
            Layout::Snapshot => R::Scalar(rt::Scalar::U64),
            Layout::Number(number) => R::Scalar(match number {
                Number::Fix => rt::Scalar::Fix,
                Number::F32 => rt::Scalar::F32,
                Number::F64 => rt::Scalar::F64,
                Number::Integer { signed: true, .. } => rt::Scalar::I64,
                Number::Integer { signed: false, .. } => rt::Scalar::U64,
            }),
            Layout::Bool => R::Scalar(rt::Scalar::Bool),
            Layout::Array(item) | Layout::FixedArray(item, _) => {
                R::Array(Box::new(self.shape(cfg, item)))
            }
            Layout::Map(item) | Layout::RegistryMap(_, item) => {
                R::Map(Box::new(self.shape(cfg, item)))
            }
            Layout::Text | Layout::RegistryId(_) | Layout::SaveTicket => R::Text,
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
            Layout::I32
            | Layout::I64
            | Layout::Number(Number::Fix | Number::Integer { signed: true, .. }) => {
                R::Word(value.as_i64().unwrap() as u64)
            }
            Layout::Entity | Layout::Snapshot | Layout::Number(_) => {
                R::Word(value.as_u64().unwrap())
            }
            Layout::Text | Layout::RegistryId(_) => R::Text(value.as_str().unwrap().to_owned()),
            Layout::SaveTicket => R::Text(value.to_string()),
            Layout::Bool => R::Word(value.as_bool().unwrap() as u64),
            Layout::Array(item) | Layout::FixedArray(item, _) => R::Array(
                value
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|value| self.pack(value, cfg, item))
                    .collect(),
            ),
            Layout::Map(item) | Layout::RegistryMap(_, item) => R::Map(
                value
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(key, value)| {
                        (
                            if matches!(cfg.layouts[ty], Layout::Map(_)) {
                                rt::Key::Int(key.parse().unwrap())
                            } else {
                                rt::Key::text(key)
                            },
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
            (
                Layout::I64 | Layout::Number(Number::Fix | Number::Integer { signed: true, .. }),
                R::Word(num),
            ) => json!(*num as i64),
            (Layout::Entity | Layout::Snapshot | Layout::Number(_), R::Word(num)) => json!(*num),
            (Layout::Text | Layout::RegistryId(_), R::Text(text)) => json!(text),
            (Layout::SaveTicket, R::Text(text)) => serde_json::from_str(text).unwrap(),
            (Layout::Bool, R::Word(num)) => json!(*num != 0),
            (Layout::Array(item) | Layout::FixedArray(item, _), R::Array(values)) => Value::Array(
                values
                    .iter()
                    .map(|val| self.unpack(val, cfg, item))
                    .collect(),
            ),
            (Layout::Map(item) | Layout::RegistryMap(_, item), R::Map(values)) => Value::Object(
                values
                    .iter()
                    .map(|(key, val)| {
                        let key = match key {
                            rt::Key::Int(num) => num.to_string(),
                            rt::Key::Bytes(bytes) => std::str::from_utf8(bytes).unwrap().to_owned(),
                        };
                        (key, self.unpack(val, cfg, item))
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
type EntityIds = Rc<BTreeMap<u64, u64>>;
type WorldCheckpoint = (u64, u64, EntityIds);
type Candidates = Rc<[(u64, u64, Vec<rt::Root>)]>;
#[derive(Clone)]
pub(crate) struct Entities {
    candidates: Candidates,
    without: Rc<[u32]>,
    revision: u64,
    first: usize,
    second: usize,
}
pub struct World {
    data: rt::Fast,
    decoders: Vec<Option<Decoder>>,
    symbols: Symbols,
    fixed: BTreeMap<u64, u64>,
    names: BTreeMap<u64, u64>,
    ordered: bool,
    serial: u64,
    checkpoint: Option<WorldCheckpoint>,
    born: u64,
    entities: EntityIds,
    topology: u64,
    candidates: BTreeMap<rt::Query, Candidates>,
    inserted: Vec<u64>,
    pub(crate) copied: u64,
    pub(crate) witnesses: u64,
}
impl World {
    pub(crate) fn native_read(&self) -> &rt::Fast { &self.data }
    pub(crate) fn native_data(&mut self) -> &mut rt::Fast { &mut self.data }

    pub(crate) fn native_shape(&self, cfg: &Config, layout: &str) -> Rc<rt::AbiShape> {
        self.symbols.shape(cfg, layout).compile()
    }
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
        let decoders = symbols.0.keys().map(|key| cfg.layouts.get(key).map(|layout| Decoder::new(layout, &symbols))).collect();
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
            born: cfg
                .installed
                .iter()
                .map(|(born, ..)| *born)
                .max()
                .unwrap_or(0),
            entities: Rc::new(
                cfg.installed
                    .iter()
                    .map(|(born, ..)| (*born, fixed[born]))
                    .collect(),
            ),
            topology: 0,
            candidates: BTreeMap::new(),
            data,
            decoders,
            symbols,
            fixed,
            names,
            ordered,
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
        self.checkpoint = Some((
            self.serial,
            self.born,
            self.entities.clone(),
        ))
    }
    pub(crate) fn expire_events(&mut self) {
        let current = self.data.frame();
        let expired: Vec<_> = self
            .data
            .packets()
            .filter_map(|(id, packet)| {
                (matches!(packet.packet, rt::Packet::Event(..))
                    && current.saturating_sub(packet.frame) > 1)
                    .then_some(id)
            })
            .collect();
        for id in expired {
            self.data.take(id);
        }
    }
    pub(crate) fn emit(&mut self, segment: u64, ty: &str, value: &Value, cfg: &Config) {
        self.data.enqueue(
            segment,
            rt::Packet::Event(self.id(ty), self.symbols.pack(value, cfg, ty)),
        );
    }
    pub(crate) fn publish(&mut self, segment: u64) {
        self.data.publish(segment);
    }
    pub(crate) fn events(&self, segment: u64, ty: &str, cfg: &Config) -> Value {
        self.data
            .events(segment, self.id(ty))
            .map(|item| self.symbols.unpack(item, cfg, ty))
            .collect()
    }
    pub(crate) fn frame_events(&self, cfg: &Config) -> Vec<faux_exec::reference::Event> {
        self.collect_events(cfg, |packet| {
            packet.published && packet.frame.checked_add(1) == Some(self.data.frame())
        })
    }
    pub(crate) fn pending_events(&self, cfg: &Config) -> Vec<faux_exec::reference::Event> {
        self.collect_events(cfg, |packet| !packet.published && packet.frame == self.data.frame())
    }
    fn collect_events(
        &self,
        cfg: &Config,
        visible: impl Fn(&rt::Envelope) -> bool,
    ) -> Vec<faux_exec::reference::Event> {
        self.data
            .packets()
            .filter_map(|(_, packet)| {
                let rt::Packet::Event(id, item) = &packet.packet else {
                    return None;
                };
                if !visible(packet) {
                    return None;
                }
                let (layout, _) = cfg
                    .layouts
                    .iter()
                    .find(|(layout, _)| self.id(layout) == *id)
                    .unwrap();
                Some(faux_exec::reference::Event {
                    layout: layout.clone(),
                    value: self.symbols.unpack(item, cfg, layout),
                })
            })
            .collect()
    }
    pub(crate) fn resource_snapshot(&self, cfg: &Config) -> Names<Value> {
        cfg.resources
            .iter()
            .map(|(resource, (ty, _))| {
                let place = rt::Place {
                    root: rt::Root::Resource(self.id(resource)),
                    path: vec![],
                };
                let data = self.data.read(&place).unwrap();
                (resource.clone(), self.symbols.unpack(&data, cfg, ty))
            })
            .collect()
    }
    pub fn commit(&mut self) {
        self.data.finish(false);
        self.checkpoint.take();
        self.inserted.clear()
    }
    pub fn rollback(&mut self) {
        self.data.finish(true);
        self.invalidate_entities();
        (self.serial, self.born, self.entities) = self.checkpoint.take().unwrap();
        for id in self.inserted.drain(..) {
            self.names.remove(&id);
        }
    }
    pub fn local(&mut self, activation: u64, ty: &str, value: &Value, cfg: &Config) -> rt::Place {
        self.serial += 1;
        self.copied += payload(value);
        self.data
            .scoped_local(activation, self.serial, self.id(ty), &self.symbols.pack(value, cfg, ty))
    }
    pub fn leave(&mut self, activation: u64) {
        self.data.leave(activation);
    }
    pub(crate) fn take_local(
        &mut self,
        activation: u64,
        place: &rt::Place,
        cfg: &Config,
        ty: &str,
    ) -> Outcome<Value> {
        let value = self.read(place, cfg, ty)?;
        self.data.consume_local(activation, place).map_err(fault)?;
        Ok(value)
    }
    pub fn component(&self, born: u64, key: &str) -> Outcome<rt::Root> {
        self.data
            .component(self.fixed[&born], self.id(key))
            .map_err(fault)
    }
    pub(crate) fn spawn_entity(&mut self) -> Outcome<u64> {
        self.born = self.born.checked_add(1).ok_or(Fault::Overflow)?;
        self.invalidate_entities();
        Rc::make_mut(&mut self.entities).insert(self.born, self.data.spawn());
        Ok(self.born)
    }
    pub(crate) fn destroy_entity(&mut self, entity: u64) {
        if let Some(id) = self.entities.get(&entity).copied() {
            self.invalidate_entities();
            self.data.destroy(id).unwrap();
            Rc::make_mut(&mut self.entities).remove(&entity);
        }
    }
    fn entity_id(&self, entity: u64) -> Outcome<u64> {
        self.entities
            .get(&entity)
            .copied()
            .ok_or(Fault::InvalidLocation)
    }
    pub(crate) fn entity_place(&self, entity: u64, component: u32) -> Outcome<rt::Place> {
        let root = self
            .data
            .component(self.entity_id(entity)?, component)
            .map_err(fault)?;
        Ok(rt::Place { root, path: vec![] })
    }
    pub(crate) fn attach(
        &mut self,
        entity: u64,
        key: &str,
        value: &Value,
        cfg: &Config,
    ) -> Outcome<()> {
        let entity = self.entity_id(entity)?;
        self.invalidate_entities();
        let id = self.id(key);
        if self.data.component(entity, id).is_ok() {
            self.data.detach(entity, id).map_err(fault)?;
        }
        self.data
            .install(
                entity,
                id,
                &self.symbols.pack(value, cfg, &cfg.components[key]),
            )
            .map_err(fault)?;
        self.copied += payload(value);
        Ok(())
    }
    pub(crate) fn detach_entity(&mut self, entity: u64, key: &str) -> Outcome<()> {
        let entity = self.entity_id(entity)?;
        let id = self.id(key);
        if self.data.component(entity, id).is_ok() {
            self.invalidate_entities();
            self.data.detach(entity, id).map_err(fault)?;
        }
        Ok(())
    }
    pub(crate) fn entities(&mut self, required: &[u32], without: &[u32]) -> Entities {
        let query = rt::Query {
            required: required.to_vec(),
            without: without.to_vec(),
            optional: vec![],
        };
        let candidates = self.candidates.entry(query).or_insert_with_key(|query| {
            let mut cursor = self.data.open(query);
            let by_runtime: BTreeMap<_, _> = self.entities.iter().map(|(born, id)| (*id, *born)).collect();
            let mut rows = vec![];
            while let Some(id) = self.data.next_born(&mut cursor) {
                if let Some(&entity) = by_runtime.get(&id) {
                    rows.push((entity, id, required.iter().map(|key| self.data.component(id, *key).unwrap()).collect()));
                }
            }
            rows.sort_unstable_by_key(|(entity, _, _)| *entity);
            rows.into()
        });
        Entities {
            candidates: candidates.clone(),
            without: without.into(),
            revision: self.topology,
            first: 0,
            second: 1,
        }
    }
    fn invalidate_entities(&mut self) {
        self.topology = self.topology.checked_add(1).expect("查询拓扑版本耗尽");
        self.candidates.clear();
    }
    pub(crate) fn entity_snapshot(&self, cfg: &Config) -> BTreeMap<u64, Names<Value>> {
        self.entities
            .iter()
            .map(|(&entity, &id)| {
                let components = cfg
                    .components
                    .iter()
                    .filter_map(|(key, ty)| {
                        let root = self.data.component(id, self.id(key)).ok()?;
                        let data = self.data.read(&rt::Place { root, path: vec![] }).unwrap();
                        Some((key.clone(), self.symbols.unpack(&data, cfg, ty)))
                    })
                    .collect();
                (entity, components)
            })
            .collect()
    }
    pub(crate) fn advance_entities(
        &mut self,
        rows: &mut Entities,
        pairs: bool,
    ) -> Option<[Option<u64>; 2]> {
        let mut valid = |(entity, id, roots): &(u64, u64, Vec<_>)| {
            rows.revision == self.topology || (self.entities.get(entity) == Some(id)
                && roots.iter().all(|root| self.installed(*root))
                && rows.without.iter().all(|key| self.data.component(*id, *key).is_err()))
        };
        loop {
            if pairs && rows.second == rows.candidates.len() {
                rows.first += 1;
                rows.second = rows.first + 1;
            }
            let left = rows.candidates.get(rows.first)?;
            if pairs {
                let right = rows.candidates.get(rows.second)?;
                rows.second += 1;
                if valid(left) && valid(right) {
                    return Some([Some(left.0), Some(right.0)]);
                }
            } else {
                rows.first += 1;
                if valid(left) {
                    return Some([Some(left.0), None]);
                }
            }
        }
    }
    pub fn install(&mut self, born: u64, key: &str, value: &Value, cfg: &Config) -> Outcome<()> {
        let packed = self.symbols.pack(value, cfg, &cfg.components[key]);
        self.install_runtime(born, self.id(key), &packed)?;
        self.copied += payload(value);
        Ok(())
    }
    pub(crate) fn install_runtime(&mut self, born: u64, key: u32, value: &rt::Value) -> Outcome<()> {
        self.invalidate_entities();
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
        self.data.install(id, key, value).map(|_| ()).map_err(fault)
    }
    pub fn detach(&mut self, born: u64, key: &str) -> Outcome<()> {
        self.invalidate_entities();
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
        self.invalidate_entities();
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
    pub(crate) fn check_place(&mut self, place: &rt::Place) -> Outcome<()> {
        self.check(place);
        self.data.check_place(place).map_err(fault)
    }
    pub(crate) fn collection_len(&mut self, place: &rt::Place) -> Outcome<i32> {
        self.check(place);
        self.data.collection_len(place).map_err(fault)
    }
    pub(crate) fn array_first(
        &mut self,
        place: &rt::Place,
        cfg: &Config,
        ty: &str,
    ) -> Outcome<Option<Value>> {
        self.check(place);
        let value = self.data.array_first(place).map_err(fault)?;
        Ok(value.map(|value| self.symbols.unpack(&value, cfg, ty)))
    }
    pub(crate) fn array_push(
        &mut self,
        place: &rt::Place,
        value: &Value,
        cfg: &Config,
        ty: &str,
    ) -> Outcome<()> {
        self.check(place);
        self.data
            .array_push(place, self.symbols.pack(value, cfg, ty))
            .map_err(fault)
    }
    pub(crate) fn array_pop(
        &mut self,
        place: &rt::Place,
        cfg: &Config,
        ty: &str,
    ) -> Outcome<Option<Value>> {
        self.check(place);
        let value = self.data.array_pop(place).map_err(fault)?;
        Ok(value.map(|value| self.symbols.unpack(&value, cfg, ty)))
    }
    pub(crate) fn remove_value(
        &mut self,
        place: &rt::Place,
        key: rt::Key,
        cfg: &Config,
        ty: &str,
    ) -> Outcome<Option<Value>> {
        self.check(place);
        let value = self
            .data
            .edit(place, &rt::Edit::Remove(key))
            .map_err(fault)?;
        Ok(value.map(|value| self.symbols.unpack(&value, cfg, ty)))
    }
    pub fn read(&mut self, place: &rt::Place, cfg: &Config, ty: &str) -> Outcome<Value> {
        self.check(place);
        let val = self
            .symbols
            .unpack(&self.data.read(place).map_err(fault)?, cfg, ty);
        self.copied += payload(&val);
        Ok(val)
    }
    pub(crate) fn read_typed(&mut self, place: &rt::Place, layout: u32) -> Outcome<Value> {
        self.check(place);
        let value = Decoder::decode(&self.decoders, layout, self.data.read(place).map_err(fault)?);
        self.copied += payload(&value);
        Ok(value)
    }
    pub(crate) fn read_pair_i32(&mut self, place: &rt::Place) -> Outcome<u64> {
        self.check(place);
        let bits = self.data.read_pair_i32(place).map_err(fault)?;
        self.copied += 8;
        Ok(bits)
    }
    pub(crate) fn read_field_word(&mut self, place: &rt::Place, id: u32) -> Outcome<u64> {
        self.check(place);
        let word = self.data.read_field_word(place, id).map_err(fault)?;
        self.copied += 8;
        Ok(word)
    }
    pub(crate) fn link_field_span(&self, component: u32, field: u32) -> Option<rt::FieldSpan> {
        self.data.link_field_span(component, &[field]).ok()
    }
    pub(crate) fn read_linked_word(&mut self, root: rt::Root, span: &rt::FieldSpan) -> Outcome<u64> {
        self.witnesses += 1;
        let words = self.data.row_words(root, span).map_err(fault)?;
        self.copied += 8;
        Ok(words[0])
    }
    pub(crate) fn linked_words(&mut self, root: rt::Root, span: &rt::FieldSpan) -> Outcome<&[u64]> {
        self.witnesses += 1;
        self.data.row_words(root, span).map_err(fault)
    }
    pub(crate) fn store_linked_pair(&mut self, root: rt::Root, span: &rt::FieldSpan, words: [u64; 2]) -> Outcome<()> {
        self.witnesses += 1;
        self.data.row_words_mut(root, span).map_err(fault)?.copy_from_slice(&words);
        self.copied += 16;
        Ok(())
    }
    pub(crate) fn store_linked_word(&mut self, root: rt::Root, span: &rt::FieldSpan, word: u64) -> Outcome<()> {
        self.witnesses += 1;
        self.data.row_words_mut(root, span).map_err(fault)?[0] = word;
        self.copied += 8;
        Ok(())
    }
    pub(crate) fn read_signed_pair(&mut self, place: &rt::Place) -> Outcome<[i64; 2]> {
        self.check(place);
        let words = self.data.read_signed_pair(place).map_err(fault)?;
        self.copied += 16;
        Ok(words)
    }
    pub(crate) fn read_word(&mut self, place: &rt::Place) -> Outcome<u64> {
        self.check(place);
        let rt::Value::Word(word) = self.data.read(place).map_err(fault)? else {
            unreachable!()
        };
        self.copied += 8;
        Ok(word)
    }
    fn edit(&mut self, place: &rt::Place, edit: rt::Edit) -> Outcome<()> {
        self.check(place);
        self.data.edit(place, &edit).map(|_| ()).map_err(fault)
    }
    pub fn write(&mut self, place: &rt::Place, ty: &str, val: &Value, cfg: &Config) -> Outcome<()> {
        self.copied += payload(val);
        self.edit(place, rt::Edit::Write(self.symbols.pack(val, cfg, ty)))
    }
    pub(crate) fn write_word(&mut self, place: &rt::Place, word: u64) -> Outcome<()> {
        self.copied += 8;
        self.edit(place, rt::Edit::Write(rt::Value::Word(word)))
    }
    pub(crate) fn store_signed_pair(&mut self, place: &rt::Place, words: [i64; 2]) -> Outcome<bool> {
        if !self.data.store_signed_pair(place, words).map_err(fault)? { return Ok(false) }
        self.check(place);
        self.copied += 16;
        Ok(true)
    }
    pub fn put(
        &mut self,
        place: &rt::Place,
        key: rt::Key,
        ty: &str,
        val: &Value,
        cfg: &Config,
    ) -> Outcome<()> {
        self.copied += payload(val);
        self.edit(place, rt::Edit::Put(key, self.symbols.pack(val, cfg, ty)))
    }
    pub fn remove(&mut self, place: &rt::Place, key: rt::Key) -> Outcome<()> {
        self.edit(place, rt::Edit::Remove(key))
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
