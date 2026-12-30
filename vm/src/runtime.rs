use crate::{code::{Code, Ins}, key};
use faux_exec::{
    abi::{Layout, Names, QueryAccess},
    ir::Config,
    key::name,
    model::{Fault, Outcome, Place as CanonicalPlace, Projection as CanonicalProjection, Root as CanonicalRoot},
    number::Number,
};
use faux_runtime as rt;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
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

fn cell_count(value: &Value, ty: &str, layouts: &Names<Layout>) -> u64 {
    match &layouts[ty] {
        Layout::Record(fields) => 1 + fields.iter().map(|(field, ty)| cell_count(&value[field], ty, layouts)).sum::<u64>(),
        Layout::Sum(cases) => {
            let (tag, value) = value.as_object().unwrap().iter().next().unwrap();
            1 + cell_count(value, &cases[tag], layouts)
        }
        Layout::Array(item) | Layout::FixedArray(item, _) => {
            1 + value.as_array().unwrap().iter().map(|value| cell_count(value, item, layouts)).sum::<u64>()
        }
        Layout::Map(_, item) => 1 + value.as_object().unwrap().values().map(|value| cell_count(value, item, layouts)).sum::<u64>(),
        _ => 1,
    }
}
fn fault(error: rt::Fault) -> Fault {
    match error {
        rt::Fault::InvalidLocation => Fault::InvalidLocation,
        rt::Fault::AlreadyInstalled => Fault::AlreadyInstalled,
        rt::Fault::ResumeMismatch => unreachable!(),
    }
}
fn child_layout<'a>(layout: &'a Layout, step: &CanonicalProjection) -> &'a str {
    match (layout, step) {
        (Layout::Record(fields), CanonicalProjection::Field(field)) => &fields[field],
        (Layout::Sum(cases), CanonicalProjection::Case(tag)) => &cases[tag],
        (Layout::Array(item) | Layout::FixedArray(item, _), CanonicalProjection::Index(_)) => item,
        (Layout::Map(_, item), CanonicalProjection::Key(_)) => item,
        _ => unreachable!(),
    }
}
/// 平铺记录与世界里连续各格的对应。
pub(crate) struct Span {
    cells: usize,
    /// 按叶的次序：格的位置，以及取回窄整数时先左后右移的位数。
    leaves: Vec<(usize, u8)>,
    /// 记录和叶的总数，写入时推进序号用。
    nodes: u64,
}
struct Symbols(Names<u32>, rt::RuntimeIds);
enum Decoder {
    Signed32, Signed64, Unsigned, Bool, Text, Ticket, Registry,
    Array(u32), Map(u32, String), Record(Vec<(String, u32)>), Sum(Vec<(u32, String, u32)>),
}
impl Decoder {
    fn new(layout: &Layout, symbols: &Symbols) -> Self {
        match layout {
            Layout::I32 => Self::Signed32,
            Layout::I64 | Layout::Number(Number::Fix | Number::Integer { signed: true, .. }) => Self::Signed64,
            Layout::Entity | Layout::Snapshot | Layout::Number(_) => Self::Unsigned,
            Layout::Bool => Self::Bool,
            Layout::Text => Self::Text,
            Layout::RegistryId(_) => Self::Registry,
            Layout::SaveTicket => Self::Ticket,
            Layout::Array(item) | Layout::FixedArray(item, _) => Self::Array(symbols.id(item)),
            Layout::Map(key, item) => Self::Map(symbols.id(item), key.clone()),
            // 运行时记录值按字段编号排序；分段编号下编号序不一定是名字序，这里按编号排好再与值对齐。
            Layout::Record(fields) => {
                let mut fields: Vec<_> = fields.iter().map(|(name, item)| (name.clone(), symbols.id(item))).collect();
                fields.sort_by_key(|(name, _)| symbols.1.fields.resolve(name).unwrap());
                Self::Record(fields)
            }
            Layout::Sum(cases) => {
                let mut cases: Vec<_> = cases.iter().map(|(name, item)| (symbols.1.variants.resolve(name).unwrap(), name.clone(), symbols.id(item))).collect();
                cases.sort_by_key(|case| case.0);
                Self::Sum(cases)
            }
        }
    }
    fn decode(table: &[Option<Self>], ids: &rt::RuntimeIds, cfg: &Config, layout: u32, value: rt::Value) -> Value {
        use rt::Value as R;
        match (table[layout as usize].as_ref().unwrap(), value) {
            (Self::Signed32, R::Word(bits)) => Value::from(bits as i32),
            (Self::Signed64, R::Word(bits)) => Value::from(bits as i64),
            (Self::Unsigned, R::Word(bits)) => Value::from(bits),
            (Self::Bool, R::Word(bits)) => Value::Bool(bits != 0),
            (Self::Text, R::Text(text)) => Value::String(text),
            (Self::Registry, R::Word(bits)) => Value::from(ids.entries.identity(bits as u32).unwrap()),
            (Self::Ticket, R::Text(text)) => serde_json::from_str(&text).unwrap(),
            (Self::Array(item), R::Array(items)) => Value::Array(items.into_iter().map(|value| Self::decode(table, ids, cfg, *item, value)).collect()),
            (Self::Map(item, ty), R::Map(items)) => Value::Object(items.into_iter().map(|(key, value)| {
                (name(&key::load(cfg.keys(), ids, ty, &key).unwrap()), Self::decode(table, ids, cfg, *item, value))
            }).collect()),
            (Self::Record(fields), R::Record(values)) => Value::Object(fields.iter().zip(values.into_values()).map(|((key, item), value)| (key.clone(), Self::decode(table, ids, cfg, *item, value))).collect()),
            (Self::Sum(cases), R::Case(tag, value)) => {
                let index = cases.binary_search_by_key(&tag, |case| case.0).unwrap();
                let (_, key, item) = &cases[index];
                Value::Object([(key.clone(), Self::decode(table, ids, cfg, *item, *value))].into_iter().collect())
            }
            _ => unreachable!(),
        }
    }
}
pub(crate) fn pack(ids: &rt::RuntimeIds, value: &Value, cfg: &Config, ty: &str) -> rt::Value {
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
        Layout::Text => R::Text(value.as_str().unwrap().to_owned()),
        Layout::RegistryId(_) => R::Word(ids.entries.resolve(value.as_str().unwrap()).unwrap().into()),
        Layout::SaveTicket => R::Text(value.to_string()),
        Layout::Bool => R::Word(value.as_bool().unwrap() as u64),
        Layout::Array(item) | Layout::FixedArray(item, _) => {
            let items = value.as_array().unwrap().iter();
            // 数值数组可能很长：布局只查一次。
            R::Array(match &cfg.layouts[item] {
                Layout::I32
                | Layout::I64
                | Layout::Number(Number::Fix | Number::Integer { signed: true, .. }) => {
                    items.map(|value| R::Word(value.as_i64().unwrap() as u64)).collect()
                }
                Layout::Number(_) => items.map(|value| R::Word(value.as_u64().unwrap())).collect(),
                _ => items.map(|value| pack(ids, value, cfg, item)).collect(),
            })
        }
        Layout::Map(key_ty, item) => R::Map(
            value
                .as_object()
                .unwrap()
                .iter()
                .map(|(key, value)| {
                    (
                        key::store(cfg.keys(), ids, key_ty, &cfg.keys().parse(key_ty, key).unwrap()),
                        pack(ids, value, cfg, item),
                    )
                })
                .collect(),
        ),
        Layout::Record(fields) => R::Record(
            fields
                .iter()
                .map(|(key, item)| (ids.fields.resolve(key).unwrap(), pack(ids, &value[key], cfg, item)))
                .collect(),
        ),
        Layout::Sum(fields) => {
            let (key, value) = value.as_object().unwrap().iter().next().unwrap();
            R::Case(ids.variants.resolve(key).unwrap(), Box::new(pack(ids, value, cfg, &fields[key])))
        }
    }
}
pub(crate) fn unpack(ids: &rt::RuntimeIds, value: &rt::Value, cfg: &Config, ty: &str) -> Value {
    use rt::Value as R;
    match (&cfg.layouts[ty], value) {
        (Layout::I32, R::Word(num)) => json!(*num as i32),
        (
            Layout::I64 | Layout::Number(Number::Fix),
            R::Word(num),
        ) => json!(*num as i64),
        (
            Layout::Number(Number::Integer { bits, signed: true, .. }),
            R::Word(num),
        ) => {
            let shift = 64 - bits;
            json!(((*num << shift) as i64) >> shift)
        }
        (Layout::Entity | Layout::Snapshot | Layout::Number(_), R::Word(num)) => json!(*num),
        (Layout::Text, R::Text(text)) => json!(text),
        (Layout::RegistryId(_), R::Word(bits)) => json!(ids.entries.identity(*bits as u32).unwrap()),
        (Layout::SaveTicket, R::Text(text)) => serde_json::from_str(text).unwrap(),
        (Layout::Bool, R::Word(num)) => json!(*num != 0),
        (Layout::Array(item) | Layout::FixedArray(item, _), R::Array(values)) => Value::Array(
            values
                .iter()
                .map(|val| unpack(ids, val, cfg, item))
                .collect(),
        ),
        (Layout::Map(key_ty, item), R::Map(values)) => Value::Object(
            values
                .iter()
                .map(|(key, val)| {
                    let key = name(&key::load(cfg.keys(), ids, key_ty, key).unwrap());
                    (key, unpack(ids, val, cfg, item))
                })
                .collect(),
        ),
        (Layout::Record(fields), R::Unit) if fields.is_empty() => json!({}),
        (Layout::Record(fields), R::Record(values)) => Value::Object(
            fields
                .iter()
                .map(|(key, item)| {
                    (key.clone(), unpack(ids, &values[&ids.fields.resolve(key).unwrap()], cfg, item))
                })
                .collect(),
        ),
        (Layout::Sum(fields), R::Case(tag, val)) => {
            let (key, item) = fields.get_key_value(ids.variants.identity(*tag).unwrap()).unwrap();
            json!({key:unpack(ids, val,cfg,item)})
        }
        _ => unreachable!(),
    }
}

impl Symbols {
    fn id(&self, key: &str) -> u32 {
        self.0[key]
    }
    fn shape(&self, cfg: &Config, ty: &str) -> rt::Layout {
        use rt::Layout as R;
        if let Some(fields) = faux_exec::abi::closure_environment(&cfg.layouts, ty) {
            let ids = fields.iter().map(|(key, _)| self.1.fields.resolve(key).unwrap()).collect();
            return R::Array(Box::new(R::Captures(ids)));
        }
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
            Layout::Map(_, item) => {
                R::Map(Box::new(self.shape(cfg, item)))
            }
            Layout::Text | Layout::SaveTicket => R::Text,
            Layout::RegistryId(_) => R::Scalar(rt::Scalar::Registry),
            Layout::Record(fields) => R::Record(
                fields
                    .iter()
                    .map(|(key, item)| (self.1.fields.resolve(key).unwrap(), self.shape(cfg, item)))
                    .collect(),
            ),
            Layout::Sum(arms) => R::Sum(
                arms.iter()
                    .map(|(key, item)| (self.1.variants.resolve(key).unwrap(), self.shape(cfg, item)))
                    .collect(),
            ),
        }
    }
    fn pack(&self, value: &Value, cfg: &Config, ty: &str) -> rt::Value {
        pack(&self.1, value, cfg, ty)
    }
    fn unpack(&self, value: &rt::Value, cfg: &Config, ty: &str) -> Value {
        unpack(&self.1, value, cfg, ty)
    }
    fn value_fits(&self, value: &rt::Value, cfg: &Config, ty: &str) -> bool {
        use rt::Value as R;
        let Some(layout) = cfg.layouts.get(ty) else {
            return false;
        };
        match (layout, value) {
            (Layout::I32, R::Word(bits)) => {
                i32::try_from(*bits as i64).is_ok() || *bits <= u32::MAX as u64
            }
            (Layout::I64 | Layout::Entity | Layout::Snapshot, R::Word(_)) => true,
            (Layout::Number(Number::Fix | Number::F64), R::Word(_)) => true,
            (Layout::Number(Number::F32), R::Word(bits)) => *bits <= u32::MAX as u64,
            (Layout::Number(Number::Integer { bits, signed: false, .. }), R::Word(raw)) => {
                *bits == 64 || *raw < (1u64 << *bits)
            }
            (Layout::Number(Number::Integer { bits, signed: true, .. }), R::Word(raw)) => {
                if *bits == 64 {
                    true
                } else {
                    let signed = *raw as i64;
                    let min = -(1i64 << (*bits - 1));
                    let max = (1i64 << (*bits - 1)) - 1;
                    (signed >= min && signed <= max) || *raw < (1u64 << *bits)
                }
            }
            (Layout::Bool, R::Word(bits)) => *bits <= 1,
            (Layout::Text, R::Text(_)) => true,
            (Layout::RegistryId(entries), R::Word(bits)) => u32::try_from(*bits)
                .ok()
                .and_then(|id| self.1.entries.identity(id))
                .is_some_and(|name| entries.iter().any(|entry| entry == name)),
            (Layout::SaveTicket, _) => false,
            (Layout::Array(item), R::Array(items)) => {
                items.iter().all(|v| self.value_fits(v, cfg, item))
            }
            (Layout::FixedArray(item, len), R::Array(items)) => {
                items.len() == *len && items.iter().all(|v| self.value_fits(v, cfg, item))
            }
            (Layout::Record(fields), R::Unit) if fields.is_empty() => true,
            (Layout::Record(fields), R::Record(values)) => {
                values.len() == fields.len()
                    && fields.variants().is_none_or(|tags| {
                        let value = self.1.fields.resolve("$tag").and_then(|id| values.get(&id));
                        matches!(value, Some(R::Word(tag)) if *tag < tags.len() as u64)
                    })
                    && fields.iter().all(|(key, item)| {
                        self.1.fields.resolve(key).is_some_and(|id| {
                            values
                                .get(&id)
                                .is_some_and(|cell| self.value_fits(cell, cfg, item))
                        })
                    })
            }
            (Layout::Map(key_ty, item), R::Map(values)) => values.iter().all(|(key, value)| {
                key::load(cfg.keys(), &self.1, key_ty, key).is_some() && self.value_fits(value, cfg, item)
            }),
            (Layout::Sum(cases), R::Case(tag, payload)) => {
                self.1.variants.identity(*tag).is_some_and(|name| {
                    cases
                        .get(name)
                        .is_some_and(|item| {
                            (faux_exec::abi::closure_environment(&cfg.layouts, item).is_none()
                                || matches!(&**payload, R::Array(items) if items.len() == 1))
                                && self.value_fits(payload, cfg, item)
                        })
                })
            }
            _ => false,
        }
    }
}
#[derive(Clone)]
pub(crate) struct Rows {
    roots: Rc<Vec<rt::BoundComponent>>,
    pub(crate) next: usize,
    pub(crate) revision: u64,
}

impl Rows {
    pub(crate) fn candidates(&self) -> Vec<rt::Root> {
        self.roots.iter().map(|root| root.root()).collect()
    }
}
/// 无实体时，创建会话和保存工作检查点都不分配编号表。
/// 出生计数另存，最后一个实体被销毁也不能让旧编号重新有效。
#[derive(Clone, Default)]
struct EntityIds(Option<Rc<BTreeMap<u64, u64>>>);

impl std::ops::Deref for EntityIds {
    type Target = BTreeMap<u64, u64>;
    fn deref(&self) -> &Self::Target {
        static EMPTY: BTreeMap<u64, u64> = BTreeMap::new();
        self.0.as_deref().unwrap_or(&EMPTY)
    }
}

impl FromIterator<(u64, u64)> for EntityIds {
    fn from_iter<I: IntoIterator<Item = (u64, u64)>>(iter: I) -> Self {
        let ids: BTreeMap<_, _> = iter.into_iter().collect();
        Self((!ids.is_empty()).then(|| Rc::new(ids)))
    }
}

impl EntityIds {
    fn insert(&mut self, logical: u64, id: u64) {
        Rc::make_mut(self.0.get_or_insert_with(Rc::default)).insert(logical, id);
    }
    fn remove(&mut self, logical: u64) {
        let Some(ids) = self.0.as_mut() else { return };
        if ids.len() == 1 && ids.contains_key(&logical) {
            self.0 = None;
        } else {
            Rc::make_mut(ids).remove(&logical);
        }
    }
}
type WorldCheckpoint = (u64, u64, EntityIds, bool, usize);

/// 实体目录：逻辑实体号到世界数据出生号的对照、出生计数和查询拓扑版本。
/// `World` 的结构修改都经它做；原生区域借走 `data` 时，用 `World::split_native` 拿到它，
/// 把区域回调交来的同一个世界作为 `fast` 传进来。
pub(crate) struct EntityDirectory<'a> {
    born: &'a mut u64,
    entities: &'a mut EntityIds,
    direct_entities: &'a mut bool,
    topology: &'a mut u64,
    symbols: &'a Symbols,
    copied: &'a mut u64,
    serial: &'a mut u64,
    names: &'a mut BTreeMap<u64, u64>,
    inserted: &'a mut Vec<u64>,
    retired: &'a mut Vec<u64>,
}

impl EntityDirectory<'_> {
    pub(crate) fn events(&self, fast: &rt::Fast, segment: u64, layout: &str) -> Vec<rt::Value> {
        fast.events(segment, self.symbols.id(layout)).cloned().collect()
    }
    pub(crate) fn emit(&self, fast: &mut rt::Fast, segment: u64, layout: &str, value: rt::Value) {
        fast.enqueue(segment, rt::Packet::Event(self.symbols.id(layout), value));
    }
    pub(crate) fn invalidate(&mut self) {
        *self.topology = self.topology.checked_add(1).expect("查询拓扑版本耗尽");
    }
    /// 逻辑实体号是否仍与世界数据的出生号一一相同。
    pub(crate) fn direct(&self) -> bool { *self.direct_entities }
    pub(crate) fn spawn(&mut self, fast: &mut rt::Fast) -> Outcome<u64> {
        *self.born = self.born.checked_add(1).ok_or(Fault::Overflow)?;
        self.invalidate();
        let id = fast.spawn();
        *self.direct_entities &= *self.born == id;
        self.entities.insert(*self.born, id);
        if !*self.direct_entities {
            self.names.insert(id, *self.born);
            self.inserted.push(id);
        }
        Ok(*self.born)
    }
    pub(crate) fn destroy(&mut self, fast: &mut rt::Fast, entity: u64) {
        if let Some(id) = self.entities.get(&entity).copied() {
            self.invalidate();
            fast.destroy(id).unwrap();
            if !*self.direct_entities { self.retired.push(id); }
            self.entities.remove(entity);
        }
    }
    /// 安装或整体替换组件；替换后先前的安装见证失效。
    pub(crate) fn attach(&mut self, fast: &mut rt::Fast, entity: u64, key: &str, value: &Value, cfg: &Config) -> Outcome<()> {
        let entity = self.entities.get(&entity).copied().ok_or(Fault::InvalidLocation)?;
        self.invalidate();
        let id = self.symbols.1.components.resolve(key).unwrap();
        if fast.component(entity, id).is_ok() {
            fast.detach(entity, id).map_err(fault)?;
        }
        let install = *self.serial;
        *self.serial += cell_count(value, &cfg.components[key], &cfg.layouts);
        fast.install_with_clock(entity, id, &self.symbols.pack(value, cfg, &cfg.components[key]), install + 1).map_err(fault)?;
        *self.copied += payload(value);
        Ok(())
    }
}
#[derive(Default)]
struct Candidates {
    rows: Vec<(u64, u64, usize)>,
    roots: Vec<rt::BoundComponent>,
    width: usize,
}
struct ScalarPaths<T> {
    root: Option<T>,
    fields: Vec<(u32, T)>,
}
impl<T> ScalarPaths<T> {
    fn link(cfg: &Config, symbols: &Symbols, ty: &str, mut link: impl FnMut(&[u32]) -> Option<T>) -> Self {
        match &cfg.layouts[ty] {
            Layout::Record(fields) => {
                // `get` 按字段编号二分查找；分段编号下编号序不一定是名字序。
                let mut fields: Vec<_> = fields.keys().filter_map(|key| {
                    let field = symbols.1.fields.resolve(key).unwrap();
                    Some((field, link(&[field])?))
                }).collect();
                fields.sort_by_key(|(field, _)| *field);
                Self { root: None, fields }
            }
            _ => Self { root: link(&[]), fields: vec![] },
        }
    }
    #[inline]
    fn get(&self, path: &[(rt::Step, rt::Witness)]) -> Option<&T> {
        match path {
            [] => self.root.as_ref(),
            [(rt::Step::Field(field), (0, 0))] => {
                let index = self.fields.binary_search_by_key(field, |(id, _)| *id).ok()?;
                Some(&self.fields[index].1)
            }
            _ => None,
        }
    }
}
struct AccessTable<T>(Vec<Option<T>>);
impl<T> AccessTable<T> {
    fn link(ids: &rt::DenseIds, mut build: impl FnMut(u32, &str) -> Option<T>) -> Self {
        Self(ids.iter().map(|(id, key)| build(id, key)).collect())
    }
    #[inline]
    fn get(&self, id: u32) -> Option<&T> {
        self.0.get(id as usize)?.as_ref()
    }
}
struct ResourceAccess {
    scalar: ScalarPaths<rt::ResourceWordPlan>,
    fields: Option<rt::RootFieldPlan>,
}
struct ComponentAccess {
    column: rt::ComponentColumn,
    scalar: ScalarPaths<rt::FieldSpan>,
    fields: Option<rt::RootFieldPlan>,
}

/// 在装载时解析的组件标量访问计划；仅供同一会话的原读写操作使用。
pub struct BoundWordPlan(rt::FieldSpan);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_work_and_rollback_do_not_retain_an_entity_table() {
        let code = crate::compile_text(include_str!("../../exec/samples/default.exec")).unwrap();
        let mut world = World::new(&code);
        assert!(world.entities.0.is_none());
        world.begin();
        assert!(world.entity_snapshot(&code.cfg).is_empty());
        world.commit(false);
        assert!(world.entities.0.is_none());
        world.begin();
        let one = world.spawn_entity().unwrap();
        assert!(world.entities.contains_key(&one));
        world.rollback();
        assert!(world.entities.0.is_none());
        world.begin();
        let stable = world.spawn_entity().unwrap();
        world.commit(false);
        world.begin();
        world.destroy_entity(stable);
        assert!(world.entities.0.is_none());
        world.rollback();
        assert!(world.entities.contains_key(&stable));
        world.begin();
        world.destroy_entity(stable);
        world.commit(false);
        assert!(world.entities.0.is_none());
        world.begin();
        assert!(world.spawn_entity().unwrap() > stable);
        world.commit(false);
    }

    #[test]
    fn entity_churn_releases_names_and_keeps_stale_roots_invalid() {
        let code = crate::compile_text(include_str!("../loads/query.exec")).unwrap();
        let mut world = World::new(&code);
        let key = world.component_id("Motion");
        let motion = json!({"pos": 3, "speed": 1});
        for _ in 0..2048 {
            world.begin();
            let born = world.spawn_entity().unwrap();
            world.attach(born, "Motion", &motion, &code.cfg).unwrap();
            let old = world.entity_place(born, key).unwrap();
            world.destroy_entity(born);
            let canonical = world.canonical_root(old.root);
            world.commit(false);
            assert_eq!(world.runtime_root(&canonical), old.root);
            assert!(world.names.is_empty());
            assert!(world.data.entity_slot(born).is_err());
        }
    }

    #[test]
    fn legacy_private_row_rollback_and_retirement() {
        let code = crate::compile_text(include_str!("../loads/query.exec")).unwrap();
        let mut world = World::new(&code);
        let key = world.component_id("Motion");
        world.begin();
        world.install(71, "Motion", &json!({"pos": 7, "speed": 1}), &code.cfg).unwrap();
        let id = world.runtime_entity(71);
        let row = rt::Place { root: world.data.component(id, key).unwrap(), path: vec![] };
        world.commit(false);
        world.begin();
        world.destroy_row(&row).unwrap();
        world.rollback();
        assert_eq!(world.data.component(id, key).unwrap(), row.root);
        world.begin();
        world.destroy_row(&row).unwrap();
        world.commit(true);
        assert_eq!(world.logical_entity(id), 71);
        world.begin();
        world.commit(false);
        assert!(world.names.is_empty() && world.data.live_entities().is_empty());
    }

    #[test]
    fn first_component_install_keeps_canonical_zero() {
        let code = crate::compile_text(include_str!("../../exec/samples/add.exec")).unwrap();
        let world = World::new(&code);
        let root = world.component(7, "HP").unwrap();
        assert_eq!(
            world.canonical_root(root),
            CanonicalRoot::Component(7, "HP".into(), 0)
        );
    }

    #[test]
    fn linked_scalars_keep_old_roots_and_rollback() {
        let code = crate::compile_text(include_str!("../loads/query.exec")).unwrap();
        let mut world = World::new(&code);
        let component = world.component_id("Motion");
        let field = rt::Step::Field(world.field_id("pos"));
        let resource = rt::Place { root: rt::Root::Resource(world.resource_id("turn")), path: vec![] };
        let born = world.spawn_entity().unwrap();
        let motion = json!({"pos": -7, "speed": 3});
        world.attach(born, "Motion", &motion, &code.cfg).unwrap();
        let mut query = world.entities(&[component], &[]);
        let root = world.entity_place(born, component).unwrap();
        let mut pos = root.clone();
        world.project_into(&root, field.clone(), &mut pos).unwrap();
        assert_eq!(world.read_typed(&pos, &code.cfg, world.id("i32")).unwrap(), json!(-7));

        world.begin();
        world.write_word(&resource, 41).unwrap();
        world.write_word(&pos, 42).unwrap();
        assert_eq!(world.read_word(&pos).unwrap(), 42);
        world.attach(born, "Motion", &motion, &code.cfg).unwrap();
        assert!(matches!(world.project_into(&root, field, &mut pos), Err(Fault::InvalidLocation)));
        assert!(matches!(world.read_word(&pos), Err(Fault::InvalidLocation)));
        assert!(matches!(world.write_word(&pos, 43), Err(Fault::InvalidLocation)));
        assert!(world.advance_entity_rows(&mut query.clone(), false).is_none());
        world.rollback();
        assert_eq!(world.read_word(&resource).unwrap(), 0);
        assert_eq!(world.read_word(&pos).unwrap() as i64, -7);
        assert!(world.advance_entity_rows(&mut query, false).is_some());
    }

    #[test]
    fn query_bound_word_checks_each_operation_and_shares_undo() {
        let code = crate::compile_text(include_str!("../loads/query.exec")).unwrap();
        let mut world = World::new(&code);
        let component = world.component_id("Motion");
        let field = world.field_id("pos");
        let plan = world.link_bound_word(component, &[field]).unwrap();
        let check = world.link_bound_field_check(component, field).unwrap();
        assert!(world.link_bound_field_check(component, u32::MAX).is_none());
        assert!(world.link_bound_word(component, &[]).is_none());
        let entity = world.spawn_entity().unwrap();
        let motion = json!({"pos": -7, "speed": 3});
        world.attach(entity, "Motion", &motion, &code.cfg).unwrap();
        let mut query = world.entities(&[component], &[]);
        let [Some(row), None] = world.advance_entity_rows(&mut query, false).unwrap() else { unreachable!() };
        let bound = query.bound(row, 0);
        let positions = world.data.counts().2;
        let witnesses = world.witnesses;
        assert_eq!(world.check_bound_field(bound, &check), Ok(()));
        assert_eq!(world.data.counts().2, positions);
        assert_eq!(world.witnesses, witnesses + 1);
        let mut place = rt::Place { root: bound.root(), path: vec![] };
        world.project_bound_field_into(bound, field, &mut place).unwrap();
        assert_eq!(world.read_bound_word(bound, &plan), world.read_word(&place));

        world.begin();
        world.write_bound_word(bound, &plan, 42).unwrap();
        world.write_word(&place, 43).unwrap();
        assert_eq!(world.read_bound_word(bound, &plan), Ok(43));
        world.attach(entity, "Motion", &motion, &code.cfg).unwrap();
        assert_eq!(world.check_bound_field(bound, &check), Err(Fault::InvalidLocation));
        assert_eq!(world.project_bound_field_into(bound, field, &mut place), Err(Fault::InvalidLocation));
        assert_eq!(place.root, bound.root());
        assert_eq!(place.path, [(rt::Step::Field(field), (0, 0))]);
        assert_eq!(world.read_bound_word(bound, &plan), Err(Fault::InvalidLocation));
        assert_eq!(world.write_bound_word(bound, &plan, 44), Err(Fault::InvalidLocation));
        world.rollback();
        assert_eq!(world.check_bound_field(bound, &check), Ok(()));
        assert_eq!(world.read_bound_word(bound, &plan), Ok((-7_i64) as u64));

        let slot = world.data.entity_slot(world.entity_id(entity).unwrap()).unwrap();
        world.begin();
        world.destroy_entity(entity);
        let replacement = world.spawn_entity().unwrap();
        let reused = world.data.entity_slot(world.entity_id(replacement).unwrap()).unwrap();
        assert_eq!(reused.slot, slot.slot);
        assert_ne!(reused.generation, slot.generation);
        world.attach(replacement, "Motion", &motion, &code.cfg).unwrap();
        assert_eq!(world.check_bound_field(bound, &check), Err(Fault::InvalidLocation));
        assert_eq!(world.project_bound_field_into(bound, field, &mut place), Err(Fault::InvalidLocation));
        assert_eq!(world.read_bound_word(bound, &plan), Err(Fault::InvalidLocation));
        assert_eq!(world.write_bound_word(bound, &plan, 45), Err(Fault::InvalidLocation));
        world.rollback();
        assert_eq!(world.read_bound_word(bound, &plan), Ok((-7_i64) as u64));
    }
}
#[derive(Clone)]
pub(crate) struct LinkedQuery {
    index: usize,
    query: Rc<rt::Query>,
}
#[derive(Clone, Copy)]
pub(crate) struct EntityRow {
    pub entity: u64,
    offset: usize,
}
#[derive(Clone)]
pub(crate) struct Entities {
    candidates: Rc<Candidates>,
    query: Rc<rt::Query>,
    revision: u64,
    pub(crate) first: usize,
    pub(crate) second: usize,
}
impl Entities {
    pub(crate) fn candidates(&self) -> Vec<(u64, Vec<rt::Root>)> {
        self.candidates
            .rows
            .iter()
            .map(|&(entity, _, offset)| {
                (
                    entity,
                    self.candidates.roots[offset..offset + self.candidates.width]
                        .iter()
                        .map(|root| root.root())
                        .collect(),
                )
            })
            .collect()
    }

    pub(crate) fn root(&self, row: EntityRow, field: usize) -> rt::Root {
        self.bound(row, field).root()
    }

    /// 取冻结候选的必需组件见证；不重新获取当前安装号，不写入续体。
    pub(crate) fn bound(&self, row: EntityRow, field: usize) -> rt::BoundComponent {
        debug_assert!(field < self.candidates.width);
        self.candidates.roots[row.offset + field]
    }
}
/// 活着的局部根：身份 → （所属激活，规范时钟，布局）。另按激活编排，函数返回时只碰它自己的
/// 局部；循环里建的局部要到外层返回才离场，逐个返回都扫全表会变成平方级。
#[derive(Default)]
struct LocalRoots {
    roots: BTreeMap<u64, (u64, u64, u32)>,
    owned: std::collections::BTreeSet<(u64, u64)>,
}

impl LocalRoots {
    fn insert(&mut self, identity: u64, root: (u64, u64, u32)) -> Option<(u64, u64, u32)> {
        let previous = self.remove(identity);
        self.roots.insert(identity, root);
        self.owned.insert((root.0, identity));
        previous
    }

    fn remove(&mut self, identity: u64) -> Option<(u64, u64, u32)> {
        let previous = self.roots.remove(&identity);
        if let Some((owner, ..)) = previous {
            self.owned.remove(&(owner, identity));
        }
        previous
    }

    /// 某个激活名下的局部，身份从小到大。
    fn of(&self, activation: u64) -> impl Iterator<Item = u64> + '_ {
        self.owned.range((activation, 0)..=(activation, u64::MAX)).map(|&(_, identity)| identity)
    }

    fn first_of(&self, activation: u64) -> Option<u64> {
        self.of(activation).next()
    }

    fn clear(&mut self) {
        self.roots.clear();
        self.owned.clear();
    }
}

/// 执行形里写死的常量行（注册表遍历等）。遍历它们时，每行的值、为只读借用建的局部和从中整读出的
/// 子值都只造一次。行内容不变，局部只读；回滚把局部撤掉的话，下次用到时重建。
#[derive(Default)]
struct Frozen {
    /// 行表的地址和行号 → 行的值；行表一并留着，地址不会被别的表用上。
    rows: HashMap<(usize, usize), (Rc<[Value]>, Rc<Value>)>,
    /// 值的地址 → 值、建好的局部。
    places: HashMap<usize, (Rc<Value>, Option<rt::Place>)>,
    /// 局部的编号和字段路径 → 整读出的子值。
    reads: BTreeMap<(u64, Vec<(rt::Step, rt::Witness)>), Rc<Value>>,
}

/// 常量行局部的编号从这里起，不与按时钟编号的普通局部相撞；归在不会离开的激活名下。
const FROZEN_LOCALS: u64 = 1 << 63;

pub struct World {
    data: rt::Fast,
    frozen: Frozen,
    /// 本帧里放进和型载荷字的文本，字里是下标；开帧时清空。
    texts: Vec<Rc<Value>>,
    component_access: AccessTable<ComponentAccess>,
    resource_access: AccessTable<ResourceAccess>,
    decoders: Vec<Option<Decoder>>,
    symbols: Symbols,
    fixed: BTreeMap<u64, u64>,
    names: BTreeMap<u64, u64>,
    ordered: bool,
    direct_entities: bool,
    serial: u64,
    local_roots: LocalRoots,
    local_root_undo: Vec<(u64, Option<(u64, u64, u32)>)>,
    checkpoint: Option<WorldCheckpoint>,
    born: u64,
    entities: EntityIds,
    topology: u64,
    queries: BTreeMap<Rc<rt::Query>, usize>,
    candidates: Vec<(Option<u64>, Rc<Candidates>)>,
    rows: Vec<(Option<u64>, Rc<Vec<rt::BoundComponent>>)>,
    query_entities: Vec<(u64, u64)>,
    inserted: Vec<u64>,
    // 旧行指令和预装实体可能有不同的逻辑编号。帧内仍有游标借用映射，提交后再回收。
    retired: Vec<u64>,
    pending_retired: Vec<u64>,
    pub(crate) copied: u64,
    /// 整条写记录时排格用的缓冲。
    cells: Vec<u64>,
    pub(crate) witnesses: u64,
}
impl World {
    pub(crate) fn native_read(&self) -> &rt::Fast { &self.data }
    pub(crate) fn direct_entities(&self) -> bool { self.direct_entities }
    /// 原生区域借走 `data` 时用：另一半是只含实体目录相关字段的视图。
    pub(crate) fn split_native(&mut self) -> (&mut rt::Fast, EntityDirectory<'_>) {
        (&mut self.data, EntityDirectory {
            born: &mut self.born, entities: &mut self.entities, direct_entities: &mut self.direct_entities,
            topology: &mut self.topology, symbols: &self.symbols, copied: &mut self.copied,
            serial: &mut self.serial,
            names: &mut self.names,
            inserted: &mut self.inserted,
            retired: &mut self.retired,
        })
    }
    pub(crate) fn native_data(&mut self) -> &mut rt::Fast { &mut self.data }

    pub(crate) fn native_shape(&self, cfg: &Config, layout: &str) -> Rc<rt::AbiShape> {
        self.symbols.shape(cfg, layout).compile()
    }
    pub(crate) fn column_order(&self) -> bool {
        !self.ordered
    }
    pub(crate) fn link_pair(&self, component: u32, left: u32, right: u32) -> Option<(usize, usize)> {
        let kind = rt::Kind::Component(component);
        let (left_side, left, _) = self.data.field_access(kind, left);
        let (right_side, right, _) = self.data.field_access(kind, right);
        (left_side.is_none() && right_side.is_none()).then_some((left, right))
    }
    pub(crate) fn visit_pair(
        &mut self,
        query: &rt::Query,
        (left, right): (usize, usize),
        mut update: impl FnMut(u64, u64) -> u64,
    ) {
        self.data.update_column_word(
            query,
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
        self.serial += 1;
        self.edit(place, rt::Edit::Put(key.into(), rt::Value::Word(value)))
    }
    pub(crate) fn with_word_map_mut<T>(
        &mut self, place: &rt::Place, plan: &rt::WordMapPlan,
        run: impl FnOnce(rt::WordMap<'_>, &mut u64, &mut u64) -> T,
    ) -> Outcome<T> {
        debug_assert!(place.path.is_empty());
        self.check(place);
        self.data.with_word_map_plan_mut(place.root, plan, |window| run(window, &mut self.copied, &mut self.serial))
            .map_err(fault)
    }
    pub(crate) fn advance_clock(&mut self, count: u64) {
        self.serial += count;
    }
    pub(crate) fn new(code: &Code) -> Self {
        let cfg = &code.cfg;
        let ids = rt::RuntimeIds {
            components: cfg.components.keys().cloned().collect(),
            resources: cfg.resources.keys().cloned().collect(),
            fields: cfg.layouts.values().filter_map(|layout| match layout {
                Layout::Record(fields) => Some(fields.keys().cloned()),
                _ => None,
            }).flatten().collect(),
            variants: cfg.layouts.values().filter_map(|layout| match layout {
                Layout::Sum(cases) => Some(cases.keys().cloned()),
                _ => None,
            }).flatten().collect(),
            entries: cfg.layouts.values().filter_map(|layout| match layout {
                Layout::RegistryId(entries) => Some(entries.iter().cloned()),
                _ => None,
            }).flatten().collect(),
        };
        let ids = match &code.base_ids {
            Some(base) => ids.layered(base),
            None => ids,
        };
        let symbols = Symbols(cfg.layouts.keys().cloned().zip(0..).collect(), ids);
        let decoders = symbols.0.keys().map(|key| cfg.layouts.get(key).map(|layout| Decoder::new(layout, &symbols))).collect();
        let mut data = rt::Fast::default();
        for (kind, ty) in cfg
            .layouts
            .keys()
            .map(|key| (rt::Kind::Local(symbols.id(key)), key))
            .chain(
                cfg.components
                    .iter()
                    .map(|(key, ty)| (rt::Kind::Component(symbols.1.components.resolve(key).unwrap()), ty)),
            )
            .chain(
                cfg.resources
                    .iter()
                    .map(|(key, (ty, _))| (rt::Kind::Resource(symbols.1.resources.resolve(key).unwrap()), ty)),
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
        if !cfg.components.is_empty() {
            for func in &code.funcs {
                for op in &func.ops {
                    if let Ins::Install(born, ..) | Ins::Component(_, born, _) | Ins::Detach(born, _) = op {
                        ids.insert(*born);
                    }
                }
            }
        }
        ids.extend(&code.fixed);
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
        let installed: BTreeSet<_> = cfg.installed.iter().map(|(born, ..)| *born).collect();
        let direct_entities = fixed.len() == installed.len() && fixed.iter().all(|(born, id)| born == id);
        let mut serial = 0;
        for (key, (ty, value)) in &cfg.resources {
            serial += cell_count(value, ty, &cfg.layouts);
            data.resource(symbols.1.resources.resolve(key).unwrap(), &symbols.pack(value, cfg, ty));
        }
        for (born, key, value) in &cfg.installed {
            let install = serial;
            serial += cell_count(value, &cfg.components[key], &cfg.layouts);
            data.install_with_clock(
                fixed[born],
                symbols.1.components.resolve(key).unwrap(),
                &symbols.pack(value, cfg, &cfg.components[key]),
                install + 1,
            )
            .unwrap();
        }
        // 本体中撤下的身份仍占原编号，计划表须保留空位，不能将后面的编号前移。
        let component_access = AccessTable::link(&symbols.1.components, |id, key| {
            let ty = cfg.components.get(key)?;
            Some(ComponentAccess {
                column: data.link_component_column(id).unwrap(),
                scalar: ScalarPaths::link(cfg, &symbols, ty, |path| data.link_component_word(id, path).ok()),
                fields: data.link_root_fields(rt::Kind::Component(id)),
            })
        });
        let resource_access = AccessTable::link(&symbols.1.resources, |id, key| {
            let (ty, _) = cfg.resources.get(key)?;
            Some(ResourceAccess {
                scalar: ScalarPaths::link(cfg, &symbols, ty, |path| data.link_resource_word(id, path).ok()),
                fields: data.link_root_fields(rt::Kind::Resource(id)),
            })
        });
        Self {
            born: cfg
                .installed
                .iter()
                .map(|(born, ..)| *born)
                .max()
                .unwrap_or(0),
            entities: cfg.installed.iter().map(|(born, ..)| (*born, fixed[born])).collect(),
            topology: 0,
            queries: BTreeMap::new(),
            candidates: vec![],
            rows: vec![],
            query_entities: vec![],
            data,
            frozen: Frozen::default(),
            texts: vec![],
            component_access,
            resource_access,
            decoders,
            symbols,
            fixed,
            names,
            ordered,
            direct_entities,
            serial,
            local_roots: LocalRoots::default(),
            local_root_undo: vec![],
            checkpoint: None,
            inserted: vec![],
            retired: vec![],
            pending_retired: vec![],
            copied: 0,
            cells: vec![],
            witnesses: 0,
        }
    }
    pub fn id(&self, key: &str) -> u32 {
        self.symbols.id(key)
    }
    pub(crate) fn runtime_ids(&self) -> &rt::RuntimeIds { &self.symbols.1 }
    fn witness_offset(&self) -> u64 {
        self.serial.checked_sub(self.data.witness_clock()).expect("规范时钟落后于运行时时钟")
    }
    pub(crate) fn canonical_root(&self, root: rt::Root) -> CanonicalRoot {
        match root {
            rt::Root::Local(identity, _) => {
                let (activation, clock, _) = self.local_roots.roots[&identity];
                CanonicalRoot::Local(activation, clock)
            }
            rt::Root::Resource(id) => CanonicalRoot::Resource(
                self.runtime_ids().resources.identity(id).expect("资源根身份不存在").into(),
            ),
            rt::Root::Component(born, id, install) => CanonicalRoot::Component(
                self.logical_entity(born),
                self.runtime_ids().components.identity(id).expect("组件根身份不存在").into(),
                // 运行时页以 0 表示未安装；规范模型的第一个安装号是 0。
                install - 1,
            ),
        }
    }

    pub(crate) fn runtime_root(&self, root: &CanonicalRoot) -> rt::Root {
        match root {
            CanonicalRoot::Local(activation, clock) => {
                let (identity, layout) = self.local_roots.of(*activation).find_map(|identity| {
                    let (_, stamp, layout) = self.local_roots.roots[&identity];
                    (stamp == *clock).then_some((identity, layout))
                }).expect("规范局部根不存在");
                rt::Root::Local(identity, layout)
            }
            CanonicalRoot::Resource(name) => rt::Root::Resource(self.resource_id(name)),
            CanonicalRoot::Component(born, name, install) => {
                rt::Root::Component(
                    self.runtime_entity(*born),
                    self.component_id(name),
                    install + 1,
                )
            }
        }
    }

    fn logical_entity(&self, runtime: u64) -> u64 {
        self.names.get(&runtime).copied().unwrap_or(runtime)
    }

    fn runtime_entity(&self, logical: u64) -> u64 {
        if self.direct_entities && logical <= self.born { return logical; }
        self.fixed
            .get(&logical)
            .or_else(|| self.entities.get(&logical))
            .copied()
            .or_else(|| self.names.iter().find_map(|(&runtime, &entity)| (entity == logical).then_some(runtime)))
            .unwrap_or(u64::MAX)
    }

    fn root_layout<'a>(&'a self, root: rt::Root, cfg: &'a Config) -> &'a str {
        match root {
            rt::Root::Resource(id) => &cfg.resources[self.runtime_ids().resources.identity(id).expect("资源根身份不存在")].0,
            rt::Root::Component(_, id, _) => &cfg.components[self.runtime_ids().components.identity(id).expect("组件根身份不存在")],
            rt::Root::Local(_, layout) => {
                self.symbols.0.iter().find_map(|(name, id)| (*id == layout).then_some(name)).expect("局部根布局不存在")
            }
        }
    }

    pub(crate) fn canonical_place(&self, place: &rt::Place, cfg: &Config) -> CanonicalPlace {
        let mut current = self.root_layout(place.root, cfg);
        let path = place.path.iter().map(|(step, witness)| {
            let projection = match step {
                rt::Step::Field(id) => CanonicalProjection::Field(
                    self.runtime_ids().fields.identity(*id).expect("字段身份不存在").into(),
                ),
                rt::Step::Case(id) => CanonicalProjection::Case(
                    self.runtime_ids().variants.identity(*id).expect("分支身份不存在").into(),
                ),
                rt::Step::Index(index) => CanonicalProjection::Index(*index),
                rt::Step::Key(key) => {
                    let Layout::Map(ty, _) = &cfg.layouts[current] else { unreachable!() };
                    CanonicalProjection::Key(name(&key::load(cfg.keys(), self.runtime_ids(), ty, key).expect("表键与布局不符")))
                }
            };
            current = child_layout(&cfg.layouts[current], &projection);
            let stamp = match step {
                rt::Step::Case(_) => witness.0 + self.witness_offset() + 1,
                rt::Step::Field(_) => 0,
                // 遍历得到的失效行没有见证。
                rt::Step::Key(_) if witness.1 == 0 => 0,
                rt::Step::Index(_) | rt::Step::Key(_) => witness.1 + self.witness_offset() + 1,
            };
            (projection, stamp)
        }).collect();
        CanonicalPlace { root: self.canonical_root(place.root), path }
    }

    pub(crate) fn runtime_place(&self, place: &CanonicalPlace, cfg: &Config) -> rt::Place {
        let root = self.runtime_root(&place.root);
        let mut current = self.root_layout(root, cfg);
        let path = place.path.iter().map(|(projection, stamp)| {
            let (step, witness) = match projection {
                CanonicalProjection::Field(field) => (rt::Step::Field(self.runtime_ids().fields.resolve(field).unwrap()), (0, 0)),
                CanonicalProjection::Case(tag) => (
                    rt::Step::Case(self.runtime_ids().variants.resolve(tag).unwrap()),
                    (stamp.checked_sub(self.witness_offset() + 1).expect("规范分支见证小于时钟偏移"), 0),
                ),
                CanonicalProjection::Index(index) => (
                    rt::Step::Index(*index),
                    (0, stamp.checked_sub(self.witness_offset() + 1).expect("规范下标见证小于时钟偏移")),
                ),
                CanonicalProjection::Key(key) => {
                    let Layout::Map(ty, _) = &cfg.layouts[current] else { unreachable!() };
                    let key = key::store(cfg.keys(), self.runtime_ids(), ty, &cfg.keys().parse(ty, key).expect("表键与布局不符"));
                    let entry = match stamp { 0 => 0, _ => stamp.checked_sub(self.witness_offset() + 1).expect("规范键见证小于时钟偏移") };
                    (rt::Step::Key(key), (0, entry))
                }
            };
            current = child_layout(&cfg.layouts[current], projection);
            (step, witness)
        }).collect();
        rt::Place { root, path }
    }

    pub(crate) fn component_id(&self, key: &str) -> u32 { self.runtime_ids().components.resolve(key).unwrap() }
    pub(crate) fn resource_id(&self, key: &str) -> u32 { self.runtime_ids().resources.resolve(key).unwrap() }
    pub(crate) fn field_id(&self, key: &str) -> u32 { self.runtime_ids().fields.resolve(key).unwrap() }
    pub(crate) fn variant_id(&self, key: &str) -> u32 { self.runtime_ids().variants.resolve(key).unwrap() }
    pub(crate) fn key(&self, key: &Value, cfg: &Config, ty: &str) -> rt::Key {
        key::store(cfg.keys(), self.runtime_ids(), ty, key)
    }
    /// 表里的键，按键序。
    pub(crate) fn map_keys(&mut self, place: &rt::Place, cfg: &Config, ty: &str) -> Outcome<Value> {
        self.check(place);
        let stored = self.data.map_keys(place).map_err(fault)?;
        Ok(key::sorted(cfg.keys(), self.runtime_ids(), ty, stored))
    }
    /// 遍历的一行：键还在时是它的位置，不在时是一个失效的位置。
    pub(crate) fn key_place(&mut self, place: &rt::Place, key: rt::Key) -> Outcome<rt::Place> {
        self.check(place);
        self.data.key_place(place, key).map_err(fault)
    }
    /// 登记一个文本，返回放进载荷字的编号；只在本帧内有效。
    pub(crate) fn text_word(&mut self, text: Rc<Value>) -> u64 {
        self.texts.push(text);
        self.texts.len() as u64 - 1
    }
    pub(crate) fn text(&self, word: u64) -> &Rc<Value> {
        &self.texts[word as usize]
    }
    pub fn begin(&mut self) {
        self.texts.clear();
        self.data.begin();
        self.checkpoint = Some((
            self.serial,
            self.born,
            self.entities.clone(),
            self.direct_entities,
            self.local_root_undo.len(),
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
        self.frame_packets(cfg).map(|(_, _, event)| event).collect()
    }
    pub(crate) fn pending_events(&self, cfg: &Config) -> Vec<faux_exec::reference::Event> {
        self.pending_packets(cfg).map(|(_, _, event)| event).collect()
    }
    pub(crate) fn has_frame_events(&self) -> bool {
        self.data.packets().any(|(_, packet)| {
            matches!(packet.packet, rt::Packet::Event(..)) && self.in_frame(packet)
        })
    }
    fn in_frame(&self, packet: &rt::Envelope) -> bool {
        packet.published && packet.frame.checked_add(1) == Some(self.data.frame())
    }
    fn frame_packets<'a>(&'a self, cfg: &'a Config)
        -> impl Iterator<Item = (rt::Serial, u64, faux_exec::reference::Event)> + 'a
    {
        self.event_packets(cfg, |packet| self.in_frame(packet))
    }
    fn pending_packets<'a>(&'a self, cfg: &'a Config)
        -> impl Iterator<Item = (rt::Serial, u64, faux_exec::reference::Event)> + 'a
    {
        self.event_packets(cfg, |packet| !packet.published && packet.frame == self.data.frame())
    }
    fn event_packets<'a>(
        &'a self,
        cfg: &'a Config,
        visible: impl Fn(&rt::Envelope) -> bool + 'a,
    ) -> impl Iterator<Item = (rt::Serial, u64, faux_exec::reference::Event)> + 'a {
        self.data
            .packets()
            .filter_map(move |(serial, packet)| {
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
                Some((serial, packet.segment, faux_exec::reference::Event {
                    layout: layout.clone(),
                    value: self.symbols.unpack(item, cfg, layout),
                }))
            })
    }
    pub(crate) fn resource_snapshot(&self, cfg: &Config) -> Names<Value> {
        cfg.resources
            .iter()
            .map(|(resource, (ty, _))| {
                let place = rt::Place {
                    root: rt::Root::Resource(self.resource_id(resource)),
                    path: vec![],
                };
                let data = self.data.read(&place).unwrap();
                (resource.clone(), self.symbols.unpack(&data, cfg, ty))
            })
            .collect()
    }
    pub fn commit(&mut self, suspended: bool) {
        self.data.finish(false);
        self.finish_commit(suspended);
    }
    /// 根调用的事件只交给宿主，不混入后续模拟段。提交根不推进模拟时钟。
    pub(crate) fn commit_root(&mut self, suspended: bool, cfg: &Config) -> Vec<faux_exec::reference::Event> {
        let (ids, events): (Vec<_>, Vec<_>) = self.pending_packets(cfg)
            .map(|(serial, _, event)| (serial, event)).unzip();
        for id in ids { self.data.take(id); }
        self.data.commit_root();
        self.finish_commit(suspended);
        events
    }
    fn finish_commit(&mut self, suspended: bool) {
        // 挂起帧中的旧位置仍须能按原逻辑编号编解码。无挂起帧后再丢弃异号映射。
        if suspended {
            self.pending_retired.append(&mut self.retired);
        } else {
            for id in self.pending_retired.drain(..).chain(self.retired.drain(..)) {
                if self.names.get(&id).is_some_and(|logical| self.fixed.get(logical) != Some(&id)) {
                    self.names.remove(&id);
                }
            }
        }
        self.checkpoint.take();
        self.local_root_undo.clear();
        self.inserted.clear()
    }
    pub fn rollback(&mut self) {
        self.data.finish(true);
        self.invalidate_entities();
        let (serial, born, entities, direct_entities, local_checkpoint) = self.checkpoint.take().unwrap();
        while self.local_root_undo.len() > local_checkpoint {
            let (identity, previous) = self.local_root_undo.pop().unwrap();
            if let Some(previous) = previous {
                self.local_roots.insert(identity, previous);
            } else {
                self.local_roots.remove(identity);
            }
        }
        (self.serial, self.born, self.entities, self.direct_entities) = (serial, born, entities, direct_entities);
        self.retired.clear();
        for id in self.inserted.drain(..) {
            self.names.remove(&id);
        }
    }
    pub fn local(&mut self, activation: u64, ty: &str, value: &Value, cfg: &Config) -> rt::Place {
        let identity = self.serial;
        self.serial += cell_count(value, ty, &cfg.layouts);
        self.copied += payload(value);
        let place = self.data.scoped_local(
            activation,
            identity,
            self.id(ty),
            &self.symbols.pack(value, cfg, ty),
        );
        let rt::Root::Local(identity, layout) = place.root else { unreachable!() };
        let previous = self.local_roots.insert(identity, (activation, identity, layout));
        self.local_root_undo.push((identity, previous));
        place
    }
    /// 常量行表的一行。
    pub(crate) fn frozen_row(&mut self, rows: &Rc<[Value]>, index: usize) -> Rc<Value> {
        let Self { frozen: Frozen { rows: known, places, .. }, .. } = self;
        known.entry((rows.as_ptr() as usize, index)).or_insert_with(|| {
            let value = Rc::new(rows[index].clone());
            places.insert(Rc::as_ptr(&value) as usize, (value.clone(), None));
            (rows.clone(), value)
        }).1.clone()
    }
    /// 常量行（或其子值）的只读局部；不是常量行时没有。
    pub(crate) fn frozen_local(&mut self, value: &Rc<Value>, ty: &str, cfg: &Config) -> Option<rt::Place> {
        let (_, place) = self.frozen.places.get(&(Rc::as_ptr(value) as usize))?;
        if let Some(place) = place {
            if self.data.check_place(place).is_ok() { return Some(place.clone()); }
        }
        let identity = match place {
            Some(rt::Place { root: rt::Root::Local(identity, _), .. }) => *identity,
            _ => FROZEN_LOCALS + self.frozen.places.values().filter(|(_, place)| place.is_some()).count() as u64,
        };
        let place = self.data.scoped_local(u64::MAX, identity, self.id(ty), &self.symbols.pack(value, cfg, ty));
        self.frozen.places.get_mut(&(Rc::as_ptr(value) as usize)).unwrap().1 = Some(place.clone());
        Some(place)
    }
    /// 整读常量行局部里的子值，同一处总是同一份；别的位置没有。
    pub(crate) fn frozen_read(&mut self, place: &rt::Place, cfg: &Config, layout: u32) -> Option<Outcome<Rc<Value>>> {
        let rt::Root::Local(identity @ FROZEN_LOCALS.., _) = place.root else { return None };
        if !place.path.iter().all(|(step, _)| matches!(step, rt::Step::Field(_))) { return None; }
        let key = (identity, place.path.clone());
        if let Some(value) = self.frozen.reads.get(&key) { return Some(Ok(value.clone())); }
        Some(self.read_typed(place, cfg, layout).map(|value| {
            let value = Rc::new(value);
            self.frozen.places.insert(Rc::as_ptr(&value) as usize, (value.clone(), None));
            self.frozen.reads.insert(key, value.clone());
            value
        }))
    }
    pub fn leave(&mut self, activation: u64) {
        self.data.leave(activation);
        while let Some(identity) = self.local_roots.first_of(activation) {
            let previous = self.local_roots.remove(identity);
            self.local_root_undo.push((identity, previous));
        }
    }
    #[cfg(test)]
    pub(crate) fn local_count(&self) -> usize { self.local_roots.roots.len() }
    /// 激活挂起时只留下 `live` 里的局部：别的都已不在续体里，再也取不到。
    /// 循环里每轮新建的局部要到激活返回才离场，常驻任务不收的话会一直攒着。
    pub(crate) fn retain_locals(&mut self, activation: u64, live: &[u64]) {
        let dead: Vec<(u64, u32)> = self.local_roots.of(activation).filter(|identity| !live.contains(identity))
            .map(|identity| (identity, self.local_roots.roots[&identity].2)).collect();
        if dead.is_empty() { return; }
        self.data.release_locals(activation, &dead);
        for (identity, _) in dead {
            let previous = self.local_roots.remove(identity);
            self.local_root_undo.push((identity, previous));
        }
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
        if let rt::Root::Local(identity, _) = place.root {
            let previous = self.local_roots.remove(identity);
            self.local_root_undo.push((identity, previous));
        }
        Ok(value)
    }
    pub fn component(&self, born: u64, key: &str) -> Outcome<rt::Root> {
        self.data
            .component(*self.fixed.get(&born).ok_or(Fault::InvalidLocation)?, self.component_id(key))
            .map_err(fault)
    }
    pub(crate) fn spawn_entity(&mut self) -> Outcome<u64> {
        let (fast, mut directory) = self.split_native();
        directory.spawn(fast)
    }
    pub(crate) fn destroy_entity(&mut self, entity: u64) {
        let (fast, mut directory) = self.split_native();
        directory.destroy(fast, entity)
    }
    fn entity_id(&self, entity: u64) -> Outcome<u64> {
        self.entities
            .get(&entity)
            .copied()
            .ok_or(Fault::InvalidLocation)
    }
    pub(crate) fn entity_slot(&self, entity: u64) -> Outcome<rt::EntitySlot> {
        self.data.entity_slot(self.entity_id(entity)?).map_err(fault)
    }
    pub(crate) fn entity_place(&self, entity: u64, component: u32) -> Outcome<rt::Place> {
        let column = &self.component_access.get(component).ok_or(Fault::InvalidLocation)?.column;
        let root = self.bind_component(entity, column)?.root();
        Ok(rt::Place { root, path: vec![] })
    }
    /// 组件根列；装载映像时取一次。
    pub(crate) fn component_column(&self, component: u32) -> Option<rt::ComponentColumn> {
        self.component_access.get(component).map(|access| access.column.clone())
    }
    /// 实体上当前安装的组件。实体号与运行时出生号相同的世界不必查映射。
    #[inline]
    pub(crate) fn bind_component(&self, entity: u64, column: &rt::ComponentColumn) -> Outcome<rt::BoundComponent> {
        let id = if self.direct_entities { entity } else { self.entity_id(entity)? };
        self.data.bind_component(id, column).map_err(fault)
    }
    /// 同 [`Self::bind_component`]，实体正是游标刚取出的那一行时直接用查询已经找到的组件。
    /// 打开查询之后结构变过的，核对安装号，不符就重新找。
    #[inline]
    pub(crate) fn bind_row(&self, rows: &Entities, field: usize, entity: u64, column: &rt::ComponentColumn, component: u32)
        -> Outcome<rt::BoundComponent>
    {
        if let Some(&(current, _, offset)) = rows.first.checked_sub(1).and_then(|index| rows.candidates.rows.get(index))
            && current == entity && field < rows.candidates.width
        {
            let bound = rows.candidates.roots[offset + field];
            if bound.component() == component
                && (rows.revision == self.topology || self.data.check_bound_component(bound, column).is_ok())
            {
                return Ok(bound);
            }
        }
        self.bind_component(entity, column)
    }
    /// 推进单实体游标。
    #[inline]
    pub(crate) fn next_entity(&mut self, rows: &mut Entities) -> Option<u64> {
        if rows.revision == self.topology {
            let &(entity, ..) = rows.candidates.rows.get(rows.first)?;
            rows.first += 1;
            return Some(entity);
        }
        self.advance_entities(rows, false).and_then(|row| row[0])
    }
    #[inline]
    pub(crate) fn write_bound_word_span(&mut self, bound: rt::BoundComponent, span: &rt::FieldSpan, word: u64) -> Outcome<()> {
        self.serial += 1;
        self.data.bound_row_words_mut(bound, span).map_err(fault)?[0] = word;
        Ok(())
    }
    /// 整写绑定组件上两个字的记录。
    #[inline]
    pub(crate) fn write_bound_pair(&mut self, bound: rt::BoundComponent, span: &rt::FieldSpan, words: [u64; 2]) -> Outcome<()> {
        self.serial += 3;
        self.data.bound_row_words_mut(bound, span).map_err(fault)?.copy_from_slice(&words);
        Ok(())
    }
    /// 写资源数组元素里的字。
    #[inline]
    pub(crate) fn write_element(&mut self, plan: &rt::ResourceArrayPlan, index: i64, words: &[u64]) -> Outcome<()> {
        // 规范时钟：一个字一格，两个字段的记录连同记录自己三格。
        self.serial += if words.len() == 1 { 1 } else { 3 };
        if self.data.store_resource_element(plan, index, words).map_err(fault)? { Ok(()) } else { Err(Fault::OutOfBounds) }
    }
    pub(crate) fn attach(
        &mut self,
        entity: u64,
        key: &str,
        value: &Value,
        cfg: &Config,
    ) -> Outcome<()> {
        let (fast, mut directory) = self.split_native();
        directory.attach(fast, entity, key, value, cfg)
    }
    pub(crate) fn detach_entity(&mut self, entity: u64, key: &str) -> Outcome<()> {
        let entity = self.entity_id(entity)?;
        let id = self.component_id(key);
        if self.data.component(entity, id).is_ok() {
            self.invalidate_entities();
            self.data.detach(entity, id).map_err(fault)?;
        }
        Ok(())
    }
    pub(crate) fn entities(&mut self, required: &[u32], without: &[u32]) -> Entities {
        let query = self.link_query(rt::Query {
            required: required.to_vec(),
            without: without.to_vec(),
            optional: vec![],
        });
        self.linked_entities(&query)
    }
    pub(crate) fn link_query(&mut self, query: rt::Query) -> LinkedQuery {
        if let Some((query, &index)) = self.queries.get_key_value(&query) {
            return LinkedQuery { index, query: query.clone() };
        }
        let query = Rc::new(query);
        let index = self.candidates.len();
        self.queries.insert(query.clone(), index);
        self.candidates.push((None, Rc::new(Candidates::default())));
        self.rows.push((None, Rc::new(Vec::new())));
        LinkedQuery { index, query }
    }
    pub(crate) fn linked_entities(&mut self, linked: &LinkedQuery) -> Entities {
        let query = &linked.query;
        let (revision, candidates) = &mut self.candidates[linked.index];
        if *revision != Some(self.topology) {
            if Rc::get_mut(candidates).is_none() {
                *candidates = Rc::new(Candidates::default());
            }
            let output = Rc::get_mut(candidates).unwrap();
            output.rows.clear();
            output.roots.clear();
            output.width = query.required.len();
            // 实体号就是出生号的世界不必建对照表。
            let direct = self.direct_entities;
            if !direct {
                self.query_entities.clear();
                self.query_entities.extend(self.entities.iter().map(|(&entity, &id)| (id, entity)));
                self.query_entities.sort_unstable_by_key(|&(id, _)| id);
            }
            self.data.visit_query_bound(query, |slot, roots| {
                let id = slot.generation;
                if direct {
                    output.rows.push((id, id, output.roots.len()));
                    output.roots.extend_from_slice(roots);
                    return;
                }
                if let Ok(index) = self.query_entities.binary_search_by_key(&id, |&(runtime, _)| runtime) {
                    output.rows.push((self.query_entities[index].1, id, output.roots.len()));
                    output.roots.extend_from_slice(roots);
                }
            });
            output.rows.sort_unstable_by_key(|(entity, _, _)| *entity);
            *revision = Some(self.topology);
        }
        Entities {
            candidates: candidates.clone(),
            query: query.clone(),
            revision: self.topology,
            first: 0,
            second: 1,
        }
    }
    fn invalidate_entities(&mut self) {
        self.split_native().1.invalidate();
    }
    pub(crate) fn entity_snapshot(&self, cfg: &Config) -> BTreeMap<u64, Names<Value>> {
        self.map_components(cfg, |root, ty| {
            let data = self.data.read(&rt::Place { root, path: vec![] }).unwrap();
            self.symbols.unpack(&data, cfg, ty)
        })
    }
    pub(crate) fn entity_layouts(&self, cfg: &Config) -> BTreeMap<u64, Names<String>> {
        self.map_components(cfg, |_, ty| ty.to_owned())
    }
    fn map_components<T>(
        &self, cfg: &Config, map: impl Fn(rt::Root, &str) -> T,
    ) -> BTreeMap<u64, Names<T>> {
        self.entities
            .iter()
            .map(|(&entity, &id)| {
                let components = cfg
                    .components
                    .iter()
                    .filter_map(|(key, ty)| {
                        let root = self.data.component(id, self.component_id(key)).ok()?;
                        Some((key.clone(), map(root, ty)))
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
        self.advance_entity_rows(rows, pairs).map(|items| items.map(|item| item.map(|row| row.entity)))
    }
    pub(crate) fn advance_entity_rows(&mut self, rows: &mut Entities, pairs: bool) -> Option<[Option<EntityRow>; 2]> {
        let mut valid = |&(entity, id, offset): &(u64, u64, usize)| {
            // 实体号就是出生号时，下面核对组件已经核对了实体的代数。
            (rows.revision == self.topology || ((self.direct_entities && rows.candidates.width != 0 || self.entities.get(&entity) == Some(&id))
                && rows.candidates.roots[offset..offset + rows.candidates.width].iter().all(|root| self.installed(*root))
                && rows.query.without.iter().all(|key| self.data.component(id, *key).is_err())))
                .then_some(EntityRow { entity, offset })
        };
        loop {
            if pairs && rows.second == rows.candidates.rows.len() {
                rows.first += 1;
                rows.second = rows.first + 1;
            }
            let left = rows.candidates.rows.get(rows.first)?;
            if pairs {
                let right = rows.candidates.rows.get(rows.second)?;
                rows.second += 1;
                if let Some(left) = valid(left) && let Some(right) = valid(right) {
                    return Some([Some(left), Some(right)]);
                }
            } else {
                rows.first += 1;
                if let Some(left) = valid(left) {
                    return Some([Some(left), None]);
                }
            }
        }
    }
    pub fn install(&mut self, born: u64, key: &str, value: &Value, cfg: &Config) -> Outcome<()> {
        let install = self.serial;
        self.serial += cell_count(value, &cfg.components[key], &cfg.layouts);
        let packed = self.symbols.pack(value, cfg, &cfg.components[key]);
        self.install_runtime(born, self.component_id(key), &packed, install)?;
        self.copied += payload(value);
        Ok(())
    }
    pub(crate) fn install_runtime(&mut self, born: u64, key: u32, value: &rt::Value, install: u64) -> Outcome<()> {
        let id = self.install_entity(born);
        self.data.install_with_clock(id, key, value, install + 1).map(|_| ()).map_err(fault)
    }
    pub(crate) fn link_install(&self, key: u32) -> Option<rt::InstallPlan> {
        self.data.link_install(key).ok()
    }
    pub(crate) fn install_words_with(&mut self, born: u64, plan: &rt::InstallPlan, fill: impl FnOnce(&mut [u64])) -> Outcome<()> {
        let id = self.install_entity(born);
        let install = self.serial;
        // 规范模型给记录根也发一个见证；平铺安装计划只包含字段字槽。
        self.serial += plan.width() as u64 + 1;
        self.data.install_words_with_clock(id, plan, install + 1, fill).map(|_| ()).map_err(fault)
    }
    fn install_entity(&mut self, born: u64) -> u64 {
        self.invalidate_entities();
        if let Some(id) = self.fixed.get(&born) {
            *id
        } else {
            self.direct_entities = false;
            let id = self.data.spawn();
            self.names.insert(id, born);
            self.inserted.push(id);
            id
        }
    }
    pub fn detach(&mut self, born: u64, key: &str) -> Outcome<()> {
        self.invalidate_entities();
        self.data
            .detach(*self.fixed.get(&born).ok_or(Fault::InvalidLocation)?, self.component_id(key))
            .map_err(fault)
    }
    pub fn destroy_row(&mut self, place: &rt::Place) -> Outcome<()> {
        let rt::Root::Component(born, _, _) = place.root else {
            return Err(Fault::InvalidLocation);
        };
        if !place.path.is_empty() {
            return Err(Fault::InvalidLocation);
        }
        self.witnesses += 1;
        let logical = self.logical_entity(born);
        if self.fixed.get(&logical) == Some(&born) || self.entities.get(&logical) == Some(&born) {
            // 预装行或显式实体还有独立的生命周期，DestroyRow 只能卸载指定组件。
            self.data.detach_root(place.root).map_err(fault)?;
        } else {
            // 旧 Spawn 为单个组件分配的私有行没有独立的实体身份。
            self.data.destroy_root(place.root).map_err(fault)?;
            self.retired.push(born);
        }
        self.invalidate_entities();
        Ok(())
    }
    fn installed(&mut self, root: rt::BoundComponent) -> bool {
        let rt::Root::Component(_, id, _) = root.root() else {
            unreachable!()
        };
        self.witnesses += 1;
        self.component_access.get(id).is_some_and(|access| self.data.check_bound_component(root, &access.column).is_ok())
    }
    pub(crate) fn open(&mut self, linked: &LinkedQuery) -> Rows {
        let (revision, roots) = &mut self.rows[linked.index];
        if *revision != Some(self.topology) {
            if Rc::get_mut(roots).is_none() { *roots = Rc::new(Vec::new()); }
            let output = Rc::get_mut(roots).unwrap();
            output.clear();
            self.data.visit_query_bound(&linked.query, |_, roots| output.push(roots[0]));
            if self.ordered {
                output.sort_unstable_by_key(|bound| match bound.root() {
                    root @ rt::Root::Component(born, _, _) => (self.names[&born], root),
                    _ => unreachable!(),
                });
            }
            *revision = Some(self.topology);
        }
        Rows { roots: roots.clone(), next: 0, revision: self.topology }
    }

    pub(crate) fn restore_cursor(&self, candidates: Vec<CanonicalRoot>, index: usize) -> Rows {
        let roots = candidates
            .into_iter()
            .map(|root| {
                let root = self.runtime_root(&root);
                self.data
                    .restore_component(root)
                    .expect("规范游标必须包含组件根")
            })
            .collect();
        Rows { roots: Rc::new(roots), next: index, revision: u64::MAX }
    }

    pub(crate) fn restore_entities(
        &mut self,
        terms: &[(String, QueryAccess)],
        candidates: Vec<(u64, Vec<CanonicalRoot>)>,
        first: usize,
        second: usize,
    ) -> Entities {
        let required = terms
            .iter()
            .filter(|(_, access)| matches!(access, QueryAccess::Read | QueryAccess::Write))
            .map(|(key, _)| self.component_id(key))
            .collect();
        let without = terms
            .iter()
            .filter(|(_, access)| matches!(access, QueryAccess::Without))
            .map(|(key, _)| self.component_id(key))
            .collect();
        let query = self
            .link_query(rt::Query { required, without, optional: vec![] })
            .query;
        let width = query.required.len();
        let mut rows = Vec::with_capacity(candidates.len());
        let mut roots = Vec::new();
        for (entity, candidates) in candidates {
            assert_eq!(candidates.len(), width, "规范查询候选的组件根数量不符");
            let id = self.runtime_entity(entity);
            let offset = roots.len();
            for root in candidates {
                let root = self.runtime_root(&root);
                roots.push(
                    self.data
                        .restore_component(root)
                        .expect("规范查询必须包含组件根"),
                );
            }
            rows.push((entity, id, offset));
        }
        Entities {
            candidates: Rc::new(Candidates { rows, roots, width }),
            query,
            revision: u64::MAX,
            first,
            second,
        }
    }

    pub(crate) fn row(&mut self, rows: &mut Rows) -> Option<rt::Place> {
        loop {
            let root = *rows.roots.get(rows.next)?;
            rows.next += 1;
            if rows.revision == self.topology || self.installed(root) {
                return Some(rt::Place { root: root.root(), path: vec![] });
            }
        }
    }
    fn check(&mut self, place: &rt::Place) {
        self.witnesses +=
            place.path.len() as u64 + u64::from(matches!(place.root, rt::Root::Component(..)))
    }
    pub fn project(&mut self, place: &rt::Place, step: rt::Step) -> Outcome<rt::Place> {
        self.check(place);
        let mut result = rt::Place { root: place.root, path: vec![] };
        self.project_path_into(place, step, &mut result).map_err(fault)?;
        Ok(result)
    }
    pub(crate) fn project_into(&mut self, place: &rt::Place, step: rt::Step, target: &mut rt::Place) -> Outcome<()> {
        self.check(place);
        // 父位置有效而子项缺失时，数组报 `OutOfBounds`、映射报 `MissingKey`，与参考执行器一致。
        let missing = match step {
            rt::Step::Index(_) => Some(Fault::OutOfBounds),
            rt::Step::Key(_) => Some(Fault::MissingKey),
            _ => None,
        };
        match self.project_path_into(place, step, target) {
            Err(rt::Fault::InvalidLocation) if missing.is_some() => {
                self.data.check_place(place).map_err(fault)?;
                Err(missing.unwrap())
            }
            result => result.map_err(fault),
        }
    }

    /// 在原 `Field` 位点投影查询捕获的记录根；不替代后续目标读写的见证校验。
    pub fn project_bound_field_into(&mut self, bound: rt::BoundComponent, field: u32, target: &mut rt::Place) -> Outcome<()> {
        self.witnesses += 1;
        let rt::Root::Component(_, id, _) = bound.root() else { unreachable!() };
        let plan = self.component_access.get(id).and_then(|access| access.fields.as_ref()).ok_or(Fault::InvalidLocation)?;
        self.data.project_bound_field_into(bound, plan, field, target).map_err(fault)
    }

    /// 在执行形装载阶段解析不需要实体化的一级 `Field`。无计划时用原投影。
    pub fn link_bound_field_check(&self, component: u32, field: u32) -> Option<rt::BoundFieldCheck> {
        self.data.link_bound_field_check(component, field)
    }

    /// 在原 `Field` 位点只检查父根见证，后续定长读写仍独立验证。
    /// 位置若要转发、传参或保存到续体，调用方仍须使用原逻辑位置。
    #[inline]
    pub fn check_bound_field(&mut self, bound: rt::BoundComponent, plan: &rt::BoundFieldCheck) -> Outcome<()> {
        self.witnesses += 1;
        self.data.check_bound_field(bound, plan).map_err(fault)
    }
    #[inline]
    fn project_path_into(&self, place: &rt::Place, step: rt::Step, target: &mut rt::Place) -> rt::Result<()> {
        if place.path.is_empty() && let rt::Step::Field(field) = step {
            let plan = match place.root {
                rt::Root::Component(_, id, _) => self.component_access.get(id).and_then(|access| access.fields.as_ref()),
                rt::Root::Resource(id) => self.resource_access.get(id).and_then(|access| access.fields.as_ref()),
                rt::Root::Local(..) => None,
            };
            if let Some(plan) = plan {
                return self.data.project_root_field_into(place.root, plan, field, target);
            }
        }
        self.data.project_into(place, step, target)
    }
    pub(crate) fn project_index(&mut self, place: &rt::Place, index: i32) -> Outcome<rt::Place> {
        self.check(place);
        match self.data.project(place, rt::Step::Index(index)) {
            Err(rt::Fault::InvalidLocation) => {
                self.data.check_place(place).map_err(fault)?;
                Err(Fault::OutOfBounds)
            }
            result => result.map_err(fault),
        }
    }
    /// 映射键投影：父位置有效而键缺失时报 `MissingKey`，父位置失效仍报 `InvalidLocation`。
    pub(crate) fn project_key(&mut self, place: &rt::Place, step: rt::Step) -> Outcome<rt::Place> {
        self.check(place);
        match self.data.project(place, step) {
            Err(rt::Fault::InvalidLocation) => {
                self.data.check_place(place).map_err(fault)?;
                Err(Fault::MissingKey)
            }
            result => result.map_err(fault),
        }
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
            .map_err(fault)?;
        self.serial += cell_count(value, ty, &cfg.layouts);
        Ok(())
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
    pub(crate) fn read_typed(&mut self, place: &rt::Place, cfg: &Config, layout: u32) -> Outcome<Value> {
        self.check(place);
        let raw = match self.load_linked_scalar(place) {
            Some(result) => rt::Value::Word(result.map_err(fault)?),
            None => self.data.read(place).map_err(fault)?,
        };
        let value = Decoder::decode(&self.decoders, self.runtime_ids(), cfg, layout, raw);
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

    /// 装载时链接静态标量路径，空路径表示标量根。动态路径和单字记录不生成计划。
    pub fn link_bound_word(&self, component: u32, fields: &[u32]) -> Option<BoundWordPlan> {
        self.data.link_component_word(component, fields).ok().map(BoundWordPlan)
    }

    /// 在原读位点校验槽代数和目标安装号；调用方须先完成所有独立投影操作。
    pub fn read_bound_word(&mut self, bound: rt::BoundComponent, plan: &BoundWordPlan) -> Outcome<u64> {
        self.witnesses += 1;
        let word = self.data.bound_row_words(bound, &plan.0).map_err(fault)?[0];
        self.copied += 8;
        Ok(word)
    }

    /// 在原写位点校验槽代数和目标安装号，再走共享页屏障；不刷新旧见证。
    pub fn write_bound_word(&mut self, bound: rt::BoundComponent, plan: &BoundWordPlan, word: u64) -> Outcome<()> {
        self.copied += 8;
        self.witnesses += 1;
        self.serial += 1;
        self.data.bound_row_words_mut(bound, &plan.0).map_err(fault)?[0] = word;
        Ok(())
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
        self.serial += 3;
        self.data.row_words_mut(root, span).map_err(fault)?.copy_from_slice(&words);
        self.copied += 16;
        Ok(())
    }
    pub(crate) fn store_linked_word(&mut self, root: rt::Root, span: &rt::FieldSpan, word: u64) -> Outcome<()> {
        self.witnesses += 1;
        self.serial += 1;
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
    /// 平铺记录各叶在格里的位置；含文本、容器或和型的布局没有。
    pub(crate) fn link_span(&self, shape: &crate::opt::Shape, layout: &str, cfg: &Config) -> Option<Span> {
        use crate::opt::{Leaf, Shape};
        fn walk(world: &World, shape: &Shape, abi: &rt::AbiShape, at: usize, span: &mut Span) -> Option<()> {
            span.nodes += 1;
            match (shape, &abi.plan) {
                (Shape::Record(fields), rt::Plan::Fields(cells)) => {
                    for (field, shape) in fields {
                        let (offset, abi) = cells.get(&world.field_id(field))?;
                        walk(world, shape, abi, at + offset, span)?;
                    }
                }
                (Shape::Leaf(leaf), rt::Plan::Word) if *leaf != Leaf::Text => {
                    let shift = match leaf {
                        Leaf::Number(Number::Integer { bits, signed: true, .. }) => 64 - bits,
                        _ => 0,
                    };
                    span.leaves.push((at, shift));
                }
                _ => return None,
            }
            Some(())
        }
        if !matches!(shape, Shape::Record(_)) { return None; }
        let abi = self.native_shape(cfg, layout);
        let mut span = Span { cells: abi.cells, leaves: vec![], nodes: 0 };
        walk(self, shape, &abi, 0, &mut span)?;
        (span.leaves.len() == span.cells && span.cells != 0).then_some(span)
    }
    /// 平铺记录按叶的次序逐字交出；要分列读时返回假。
    pub(crate) fn read_span(&mut self, place: &rt::Place, span: &Span, mut each: impl FnMut(usize, u64)) -> Outcome<bool> {
        self.check(place);
        let read = self.data.with_cells(place, span.cells, |cells| {
            for (index, &(at, shift)) in span.leaves.iter().enumerate() {
                each(index, ((cells[at] << shift) as i64 >> shift) as u64);
            }
        }).map_err(fault)?;
        if read.is_none() { return Ok(false); }
        self.copied += 8 * span.cells as u64;
        Ok(true)
    }
    pub(crate) fn write_span(&mut self, place: &rt::Place, span: &Span, word: impl Fn(usize) -> u64) -> Outcome<bool> {
        self.check(place);
        let mut cells = std::mem::take(&mut self.cells);
        cells.resize(span.cells, 0);
        for (index, &(at, _)) in span.leaves.iter().enumerate() { cells[at] = word(index); }
        let stored = self.data.store_cells(place, &cells[..span.cells]).map_err(fault);
        self.cells = cells;
        if stored? {
            self.serial += span.nodes;
            self.copied += 8 * span.cells as u64;
            return Ok(true);
        }
        Ok(false)
    }
    pub(crate) fn read_word(&mut self, place: &rt::Place) -> Outcome<u64> {
        self.check(place);
        let word = self.load_linked_scalar(place).unwrap_or_else(|| self.data.load_place_word(place)).map_err(fault)?;
        self.copied += 8;
        Ok(word)
    }
    fn edit(&mut self, place: &rt::Place, edit: rt::Edit) -> Outcome<()> {
        self.check(place);
        self.data.edit(place, &edit).map(|_| ()).map_err(fault)
    }
    pub fn write(&mut self, place: &rt::Place, ty: &str, val: &Value, cfg: &Config) -> Outcome<()> {
        self.copied += payload(val);
        self.serial += cell_count(val, ty, &cfg.layouts);
        self.edit(place, rt::Edit::Write(self.symbols.pack(val, cfg, ty)))
    }
    pub(crate) fn write_word(&mut self, place: &rt::Place, word: u64) -> Outcome<()> {
        self.copied += 8;
        self.serial += 1;
        self.check(place);
        match place.root {
            rt::Root::Component(_, id, _) => {
                if let Some(plan) = self.component_access.get(id).and_then(|access| access.scalar.get(&place.path)) {
                    self.data.row_words_mut(place.root, plan).map_err(fault)?[0] = word;
                    return Ok(());
                }
            }
            rt::Root::Resource(id) => {
                if let Some(plan) = self.resource_access.get(id).and_then(|access| access.scalar.get(&place.path)) {
                    return self.data.store_resource_word(plan, word).map_err(fault);
                }
            }
            rt::Root::Local(..) => {}
        }
        self.data.edit(place, &rt::Edit::Write(rt::Value::Word(word))).map(|_| ()).map_err(fault)
    }
    #[inline]
    fn load_linked_scalar(&self, place: &rt::Place) -> Option<rt::Result<u64>> {
        match place.root {
            rt::Root::Component(_, id, _) => {
                let plan = self.component_access.get(id)?.scalar.get(&place.path)?;
                Some(self.data.row_words(place.root, plan).map(|words| words[0]))
            }
            rt::Root::Resource(id) => {
                let plan = self.resource_access.get(id)?.scalar.get(&place.path)?;
                Some(self.data.load_resource_word(plan))
            }
            rt::Root::Local(..) => None,
        }
    }
    pub(crate) fn store_resource_word(&mut self, plan: &rt::ResourceWordPlan, witnesses: u64, word: u64) -> Outcome<()> {
        self.copied += 8;
        self.witnesses += witnesses;
        self.serial += 1;
        self.data.store_resource_word(plan, word).map_err(fault)
    }
    pub(crate) fn store_signed_pair(&mut self, place: &rt::Place, words: [i64; 2]) -> Outcome<bool> {
        if !self.data.store_signed_pair(place, words).map_err(fault)? { return Ok(false) }
        self.serial += 3;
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
        self.serial += cell_count(val, ty, &cfg.layouts);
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
        let len = self.collection_len(place)? as usize;
        let offset = usize::try_from(index).map_err(|_| Fault::InvalidLocation)?;
        let edit = if let Some((ty, val)) = new {
            self.copied += payload(val);
            rt::Edit::Insert(index, self.symbols.pack(val, cfg, ty))
        } else {
            rt::Edit::Erase(index)
        };
        self.edit(place, edit)?;
        self.serial += match new {
            Some((ty, val)) => cell_count(val, ty, &cfg.layouts) + (len - offset) as u64,
            None => (len - offset - 1) as u64,
        };
        Ok(())
    }
    pub fn reorder(&mut self, place: &rt::Place, clear: bool) -> Outcome<()> {
        if !clear {
            self.serial += self.collection_len(place)? as u64;
        }
        self.edit(
            place,
            if clear {
                rt::Edit::Clear
            } else {
                rt::Edit::Sort
            },
        )
    }
    pub(crate) fn pack_value(&self, value: &Value, cfg: &Config, ty: &str) -> rt::Value {
        self.symbols.pack(value, cfg, ty)
    }
    pub(crate) fn unpack_value(&self, value: &rt::Value, cfg: &Config, ty: &str) -> Value {
        self.symbols.unpack(value, cfg, ty)
    }
    pub(crate) fn value_fits(&self, value: &rt::Value, cfg: &Config, ty: &str) -> bool {
        self.symbols.value_fits(value, cfg, ty)
    }
    pub(crate) fn live_entity_pairs(&self) -> Vec<(u64, u64)> {
        self.entities.iter().map(|(&logical, &data)| (logical, data)).collect()
    }
    pub(crate) fn born_counter(&self) -> u64 {
        self.born
    }
    /// 在未发布的目标世界中重建根与实体。运行中的旧世界只读，逻辑出生号与
    /// 物理槽分开保留。没有活位置跨过此边界，所有字段按新布局重新编码。
    pub(crate) fn inherit(
        &mut self, old: &World, before: &Config, after: &Config,
        state: &faux_exec::model::MigratedState,
        mut convert: impl FnMut(&str, &str, &Value, &str) -> Result<Value, String>,
    ) -> Result<(), String> {
        if !state.resources.keys().eq(after.resources.keys()) || !state.entities.keys().eq(old.entities.keys()) {
            return Err("候选状态根或实体身份不全".into());
        }
        let mut resources = Vec::new();
        for (key, value) in &state.resources {
            let ty = &after.resources[key].0;
            if !crate::verify::fits(value, ty, &after.layouts) { return Err(format!("资源 {key} 布局不符")); }
            resources.push((self.resource_id(key), self.pack_value(value, after, ty)));
        }
        let (frame, born, mut installs, witness) = old.data.counters();
        let mut entities = Vec::new();
        for id in old.data.live_entities() {
            let mut parts = Vec::new();
            let birth = old.logical_entity(id);
            if old.entities.get(&birth) == Some(&id) {
                // 同一个出生号可有多种组件。保留身份时用旧安装号；显式转换生成新安装。
                for (name, value) in &state.entities[&birth] {
                    let to = after.components.get(name).ok_or_else(|| format!("未知目标组件 {name}"))?;
                    let install = if let Some(source) = state.sources.get(name) {
                        let key = old.runtime_ids().components.resolve(source).ok_or("未知旧组件")?;
                        let rt::Root::Component(_, _, stamp) = old.data.component(id, key)
                            .map_err(|_| format!("缺少旧组件 {birth}.{source}"))? else { unreachable!() };
                        stamp
                    } else {
                        installs = installs.max(old.serial).checked_add(1).ok_or("组件安装序号耗尽")?;
                        installs
                    };
                    if !crate::verify::fits(value, to, &after.layouts) { return Err(format!("组件 {name} 布局不符")); }
                    parts.push((self.component_id(name), install, self.pack_value(value, after, to)));
                }
            } else {
                // 旧执行形的私有列行没有可供应用引用的实体，不参与用户声明的对象映射。
                for (key, install, value) in old.data.entity_components(id).map_err(|e| format!("{e:?}"))? {
                    let name = old.runtime_ids().components.identity(key).ok_or("旧组件没有身份")?;
                    let from = &before.components[name];
                    let to = after.components.get(name).ok_or_else(|| format!("对象 {id} 仍有组件 {name}"))?;
                    let data = old.unpack_value(&value, before, from);
                    let migrated = convert(from, to, &data, &format!("对象 {id} → {name}"))?;
                    if !crate::verify::fits(&migrated, to, &after.layouts) { return Err(format!("组件 {name} 布局不符")); }
                    parts.push((self.component_id(name), install, self.pack_value(&migrated, after, to)));
                }
            }
            entities.push((id, parts));
        }
        let events = old.frame_packets(before).map(|(_, segment, event)| {
            let ty = event.layout;
            let data = convert(&ty, &ty, &event.value, &format!("已提交事件 {ty}"))?;
            if !crate::verify::fits(&data, &ty, &after.layouts) { return Err(format!("事件 {ty} 布局不符")); }
            Ok((segment, ty, data))
        }).collect::<Result<Vec<_>, String>>()?;
        // 恢复上一帧每个事件的发布段。下一帧各段只能看到尚未过期的事件。
        self.data.restore_snapshot(frame.saturating_sub(1), born, installs, witness, resources, entities)
            .map_err(|e| format!("候选状态布局不匹配：{e:?}"))?;
        self.born = old.born;
        self.entities = old.entities.clone();
        self.direct_entities = old.direct_entities;
        self.names = old.names.clone();
        self.ordered |= old.ordered;
        self.serial = old.serial.max(self.serial).max(self.data.witness_clock()).max(installs);
        let requested = std::mem::replace(&mut self.fixed, old.fixed.clone());
        for logical in requested.into_keys().filter(|key| !old.fixed.contains_key(key)) {
            if old.entities.contains_key(&logical) {
                return Err(format!("新固定位置 {logical} 与活动对象身份冲突"));
            }
            let id = self.data.spawn();
            self.fixed.insert(logical, id);
            self.names.insert(id, logical);
            self.direct_entities = false;
        }
        self.invalidate_entities();
        if frame > 0 {
            self.data.begin();
            let mut previous = None;
            for (segment, ty, data) in events {
                if let Some(prior) = previous && prior != segment { self.publish(prior); }
                self.emit(segment, &ty, &data, after);
                previous = Some(segment);
            }
            if let Some(last) = previous { self.publish(last); }
            self.data.finish(false);
        }
        Ok(())
    }

    /// 从完整校验并解码的存档载荷原子恢复运行时世界状态。
    pub fn restore_from_decoded(
        &mut self,
        frame: u64,
        born: u64,
        installs: u64,
        witness: u64,
        resources: Vec<(rt::Id, rt::Value)>,
        entities: Vec<(u64, Vec<(rt::Id, rt::Serial, rt::Value)>)>,
    ) -> Result<(), String> {
        let entity_ids: Vec<u64> = entities.iter().map(|(id, _)| *id).collect();
        self.data
            .restore_snapshot(
                frame.saturating_add(1),
                born,
                installs,
                witness,
                resources,
                entities,
            )
            .map_err(|err| format!("恢复运行时世界状态失败：{err:?}"))?;
        self.born = born;
        self.entities = entity_ids.into_iter().map(|id| (id, id)).collect();
        self.direct_entities = true;
        self.fixed.clear();
        self.names.clear();
        self.ordered = false;
        self.serial = witness.max(installs);
        self.local_roots.clear();
        self.local_root_undo.clear();
        self.checkpoint = None;
        self.inserted.clear();
        self.retired.clear();
        self.pending_retired.clear();
        self.invalidate_entities();
        Ok(())
    }
}
