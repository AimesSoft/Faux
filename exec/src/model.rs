use crate::{abi::*, ir::Config};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Root {
    Local(u64, u64),
    Resource(Id),
    Component(u64, Id, u64),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Projection {
    Field(Id),
    Case(Id),
    Index(i32),
    /// 键在 JSON 对象里的名字，见 [`crate::key::name`]。
    Key(Id),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub root: Root,
    pub path: Vec<(Projection, u64)>,
}
impl Place {
    pub fn overlaps(&self, other: &Self) -> bool {
        self.root == other.root
            && (self.path.starts_with(&other.path) || other.path.starts_with(&self.path))
    }

    /// 是否是该激活的整个局部位置。
    pub fn is_whole_local(&self, activation: u64) -> bool {
        matches!(self.root, Root::Local(owner, _) if owner == activation) && self.path.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fault {
    InvalidLocation,
    OutOfBounds,
    MissingKey,
    OverlappingInout,
    Overflow,
    DivideZero,
    AlreadyInstalled,
    FuelExhausted,
    Abandoned,
    Todo,
    HostError,
}
pub type Outcome<T> = Result<T, Fault>;
/// 格子的内容。
#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    Scalar(Value),
    Record(Names<Cell>),
    Sum(Id, Box<Cell>),
    Array(Vec<Cell>),
    /// 按键的名字存放；键序另由 [`crate::key`] 给出。
    Map(Names<Cell>),
}
/// 世界里的一个格子：见证号与内容。
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    stamp: u64,
    body: Body,
}
impl Cell {
    /// 见证号：格子每次创建或被整体替换时取一个新的。
    pub fn stamp(&self) -> u64 {
        self.stamp
    }
    pub fn body(&self) -> &Body {
        &self.body
    }
    fn make(value: &Value, ty: &str, layouts: &Names<Layout>, clock: &mut u64) -> Self {
        *clock = clock.checked_add(1).expect("存在序号空间用尽");
        let stamp = *clock;
        let body = match &layouts[ty] {
            Layout::I32
            | Layout::I64
            | Layout::Bool
            | Layout::Entity
            | Layout::Number(_)
            | Layout::Text
            | Layout::RegistryId(_)
            | Layout::SaveTicket
            | Layout::Snapshot => Body::Scalar(value.clone()),
            // 见证号按字段名顺序发放，与成员的声明序无关。
            Layout::Record(fields) => Body::Record(
                fields
                    .iter()
                    .collect::<BTreeMap<_, _>>()
                    .into_iter()
                    .map(|(key, ty)| (key.clone(), Self::make(&value[key], ty, layouts, clock)))
                    .collect(),
            ),
            Layout::Array(ty) | Layout::FixedArray(ty, _) => Body::Array(
                value
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|value| Self::make(value, ty, layouts, clock))
                    .collect(),
            ),
            Layout::Map(_, ty) => Body::Map(
                value
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(key, value)| (key.clone(), Self::make(value, ty, layouts, clock)))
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
                    .map(|(key, cell)| (key.clone(), cell.value()))
                    .collect(),
            ),
        }
    }
    // 同源且沿用身份的格子沿用其见证。选择映射时须核对实际的两侧布局。
    fn preserve_stamps(
        &mut self,
        prior: &Cell,
        (before, from): (&Config, &str),
        (after, to): (&Config, &str),
        moves: &Names<(Id, Names<Id>)>,
    ) {
        self.stamp = prior.stamp;
        let layouts = (&before.layouts[from], &after.layouts[to]);
        match (&mut self.body, &prior.body, layouts) {
            (Body::Record(items), Body::Record(old), (Layout::Record(a), Layout::Record(b))) => {
                let mapping = moves.get(to).filter(|(source, _)| source == from);
                for (k, child) in items {
                    let source = mapping.and_then(|(_, fields)| fields.get(k)).unwrap_or(k);
                    if let Some(item) = old.get(source) {
                        child.preserve_stamps(item, (before, &a[source]), (after, &b[k]), moves);
                    }
                }
            }
            (Body::Map(items), Body::Map(old), (Layout::Map(_, a), Layout::Map(_, b))) => {
                for (k, child) in items {
                    if let Some(item) = old.get(k) {
                        child.preserve_stamps(item, (before, a), (after, b), moves);
                    }
                }
            }
            (Body::Sum(tag, payload), Body::Sum(old_tag, old), (Layout::Sum(a), Layout::Sum(b)))
                if tag == old_tag => {
                payload.preserve_stamps(old, (before, &a[tag]), (after, &b[tag]), moves);
            }
            (Body::Array(items), Body::Array(old),
                (Layout::Array(a) | Layout::FixedArray(a, _),
                 Layout::Array(b) | Layout::FixedArray(b, _))) => {
                for (child, item) in items.iter_mut().zip(old) {
                    child.preserve_stamps(item, (before, a), (after, b), moves);
                }
            }
            _ => {}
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

    /// 写入位置的旧 body 必须与调用者布局同形，否则长度、分支等事实会被漏杀。
    fn matches_layout(body: &Body, ty: &Layout, layouts: &Names<Layout>) -> bool {
        match (body, ty) {
            (Body::Scalar(_), Layout::I32 | Layout::I64 | Layout::Bool | Layout::Entity
                | Layout::Number(_) | Layout::Text | Layout::RegistryId(_)
                | Layout::SaveTicket | Layout::Snapshot) => true,
            (Body::Record(fields), Layout::Record(expected)) =>
                fields.iter().all(|(name, cell)| expected.get(name)
                    .is_some_and(|ty| Self::matches_layout(cell.body(), &layouts[ty], layouts))),
            (Body::Sum(tag, data), Layout::Sum(arms)) => arms.get(tag)
                .is_some_and(|ty| Self::matches_layout(data.body(), &layouts[ty], layouts)),
            (Body::Array(items), Layout::Array(ty) | Layout::FixedArray(ty, _)) => {
                let ty = &layouts[ty];
                items.iter().all(|cell| Self::matches_layout(cell.body(), ty, layouts))
            }
            (Body::Map(items), Layout::Map(_, ty)) => {
                let ty = &layouts[ty];
                items.values().all(|cell| Self::matches_layout(cell.body(), ty, layouts))
            }
            _ => false,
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
/// 候选值按目标声明和逻辑出生号索引。仅沿用身份的根记录目标名到旧名的对应。
/// 重新构造的值没有来源见证，即使新旧值恰好相同。
pub struct MigratedState {
    pub resources: Names<Value>,
    pub entities: BTreeMap<u64, Names<Value>>,
    pub sources: Names<Id>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct World {
    roots: BTreeMap<Root, Cell>,
    clock: u64,
    // 普通位置和状态根不要求实体目录。快照、迁移候选和试验分支共享未改动的目录。
    directory: Option<Arc<EntityDirectory>>,
}
#[derive(Clone, Debug, Default, PartialEq)]
struct EntityDirectory {
    live: BTreeSet<u64>,
    born: u64,
}
impl World {
    /// 只读：所有根及其格子，按根排序。
    pub fn roots(&self) -> impl Iterator<Item = (&Root, &Cell)> {
        self.roots.iter()
    }
    /// 只读：活着的实体。
    pub fn entities(&self) -> &BTreeSet<u64> {
        static EMPTY: BTreeSet<u64> = BTreeSet::new();
        self.directory.as_ref().map_or(&EMPTY, |directory| &directory.live)
    }
    fn directory_mut(&mut self) -> &mut EntityDirectory {
        Arc::make_mut(self.directory.get_or_insert_with(Arc::default))
    }
    pub fn new(config: &Config) -> Self {
        let mut world = Self::default();
        for (key, (ty, value)) in &config.resources {
            world.create(Root::Resource(key.clone()), ty, value, config);
        }
        for (born, key, value) in &config.installed {
            let directory = world.directory_mut();
            directory.born = directory.born.max(*born);
            directory.live.insert(*born);
            world.install(*born, key, value, config).unwrap();
        }
        world
    }
    /// 仅在静止边界构造候选。先固定对象身份，再为每个根建立新布局。
    /// 调用者已按声明身份匹配成员。sources 从保留身份的目标名映到旧根名。
    pub fn migrated(
        &self,
        config: &Config,
        state: &MigratedState,
    ) -> Result<Self, String> {
        self.migrated_with_fields(config, config, state, &Names::new())
    }

    /// 字段映射按目标布局指定源布局和目标字段对应的旧名。普通表的字符串键不参与重命名。
    pub fn migrated_with_fields(
        &self,
        before: &Config,
        config: &Config,
        state: &MigratedState,
        fields: &Names<(Id, Names<Id>)>,
    ) -> Result<Self, String> {
        let MigratedState { resources, entities: components, sources } = state;
        if !resources.keys().eq(config.resources.keys()) || !components.keys().eq(self.entities().iter()) {
            return Err("迁移后的根集合不一致".into());
        }
        // 一格的见证不得同时出现在同名保留字段和重命名字段，或多个新字段。
        for (ty, (prior, sources)) in fields {
            let (Some(Layout::Record(old)), Some(Layout::Record(layout))) =
                (before.layouts.get(prior), config.layouts.get(ty))
            else {
                return Err(format!("字段迁移缺少记录布局 {prior} → {ty}"));
            };
            let mut seen = BTreeSet::new();
            for (new, old_name) in sources {
                if !old.contains_key(old_name) || old.contains_key(new)
                    || !layout.contains_key(new) || layout.contains_key(old_name) || !seen.insert(old_name) {
                    return Err(format!("字段迁移不唯一 {prior}.{old_name} → {ty}.{new}"));
                }
            }
        }
        let mut next = Self {
            roots: BTreeMap::new(),
            clock: self.clock,
            directory: self.directory.clone(),
        };
        let mut used = BTreeSet::new();
        let mut fill = |root: Root, ty: &str, value: &Value, source: Option<Root>| -> Result<(), String> {
            if !crate::check::fits(value, ty, &config.layouts) {
                return Err(format!("迁移值不合布局：{root:?} → {ty}"));
            }
            let old = if let Some(source) = &source {
                if !used.insert(source.clone()) {
                    return Err(format!("根 {source:?} 已经迁移"));
                }
                Some(self.roots.get(source).ok_or_else(|| format!("根 {source:?} 不存在"))?)
            } else {
                None
            };
            let installation = next.clock;
            let cell = if let Some(old) = old && old.value() == *value {
                old.clone()
            } else {
                let mut fresh = Cell::make(value, ty, &config.layouts, &mut next.clock);
                if let Some(prior) = old {
                    let from = match source.as_ref().unwrap() {
                        _ if fields.is_empty() => (config, ty),
                        Root::Resource(name) => (before, before.resources[name].0.as_str()),
                        Root::Component(_, name, _) => (before, before.components[name].as_str()),
                        Root::Local(..) => return Err("活跃局部位置不可迁移".into()),
                    };
                    fresh.preserve_stamps(prior, from, (config, ty), fields);
                }
                fresh
            };
            // 新组件的安装序号和新根见证使用同一时钟，校验层分别保存两者。
            let root = match root {
                Root::Component(id, name, _) if old.is_none() => Root::Component(id, name, installation),
                other => other,
            };
            next.roots.insert(root, cell);
            Ok(())
        };
        for (name, value) in resources {
            let source = sources.get(name).cloned().map(Root::Resource);
            fill(Root::Resource(name.clone()), &config.resources[name].0, value, source)?;
        }
        let mut installed = BTreeMap::new();
        for root in self.roots.keys() {
            match root {
                Root::Component(id, name, install) => { installed.insert((*id, name.as_str()), (*install, root)); }
                Root::Local(..) => return Err("活跃局部位置不可迁移".into()),
                Root::Resource(_) => {}
            }
        }
        for (&id, parts) in components {
            for (name, value) in parts {
                let layout = config.components.get(name).ok_or_else(|| format!("缺少布局 {name}"))?;
                let (install, prior) = if let Some(source) = sources.get(name) {
                    let &(install, root) = installed.get(&(id, source.as_str()))
                        .ok_or_else(|| format!("缺少旧对象 {id}.{source}"))?;
                    (install, Some(root.clone()))
                } else {
                    (0, None)
                };
                fill(Root::Component(id, name.clone(), install), layout, value, prior)?;
            }
        }
        if next.roots.len() != resources.len() + components.values().map(Names::len).sum::<usize>() {
            return Err("未匹配的对象身份".into());
        }
        Ok(next)
    }

    pub fn spawn(&mut self) -> Outcome<u64> {
        let born = self.born().checked_add(1).ok_or(Fault::Overflow)?;
        let directory = self.directory_mut();
        directory.born = born;
        directory.live.insert(born);
        Ok(born)
    }
    pub fn destroy(&mut self, entity: u64) {
        if let Some(directory) = &mut self.directory {
            Arc::make_mut(directory).live.remove(&entity);
        }
        self.roots
            .retain(|root, _| !matches!(root, Root::Component(id, _, _) if *id == entity));
    }
    pub fn attach(&mut self, entity: u64, key: &str, value: &Value, cfg: &Config) -> Outcome<()> {
        if !self.entities().contains(&entity) {
            return Err(Fault::InvalidLocation);
        }
        self.replace_component(entity, key, value, cfg);
        Ok(())
    }
    pub fn detach_entity(&mut self, entity: u64, key: &str) -> Outcome<()> {
        if !self.entities().contains(&entity) {
            return Err(Fault::InvalidLocation);
        }
        self.remove_component(entity, key);
        Ok(())
    }
    pub fn born(&self) -> u64 {
        self.directory.as_ref().map_or(0, |directory| directory.born)
    }
    /// 资源的值转储。
    pub fn resource_snapshot(&self) -> Names<Value> {
        self.roots
            .iter()
            .filter_map(|(root, cell)| match root {
                Root::Resource(name) => Some((name.clone(), cell.value())),
                _ => None,
            })
            .collect()
    }
    pub fn entity_candidates(&self, required: &[Id]) -> Vec<(u64, Vec<Root>)> {
        self.entities()
            .iter()
            .filter_map(|entity| {
                let roots = required
                    .iter()
                    .map(|key| self.component(*entity, key))
                    .collect::<Outcome<Vec<_>>>()
                    .ok()?;
                Some((*entity, roots))
            })
            .collect()
    }
    pub fn entity_snapshot(&self) -> BTreeMap<u64, Names<Value>> {
        if self.entities().is_empty() { return BTreeMap::new(); }
        let mut result: BTreeMap<_, _> =
            self.entities().iter().map(|id| (*id, Names::new())).collect();
        for (root, cell) in &self.roots {
            if let Root::Component(entity, key, _) = root
                && let Some(components) = result.get_mut(entity)
            {
                components.insert(key.clone(), cell.value());
            }
        }
        result
    }
    pub fn current_candidate(&self, entity: u64, roots: &[Root]) -> bool {
        self.entities().contains(&entity) && roots.iter().all(|root| self.installed(root))
    }
    pub fn query_matches(&self, entity: u64, terms: &[(Id, QueryAccess)]) -> bool {
        terms.iter().all(|(component, access)| {
            let present = self.component(entity, component).is_ok();
            match access {
                QueryAccess::Read | QueryAccess::Write => present,
                QueryAccess::Optional => true,
                QueryAccess::Without => !present,
            }
        })
    }
    fn create(&mut self, root: Root, ty: &str, value: &Value, config: &Config) -> Place {
        let cell = Cell::make(value, ty, &config.layouts, &mut self.clock);
        self.roots.insert(root.clone(), cell);
        Place { root, path: vec![] }
    }
    pub fn local(&mut self, activation: u64, ty: &str, value: &Value, config: &Config) -> Place {
        self.create(Root::Local(activation, self.clock), ty, value, config)
    }
    pub fn leave(&mut self, activation: u64) {
        // 同一激活的局部按创建时钟连续排列。逐层返回时只访问本层，
        // 避免深递归反复扫描所有尚未返回的局部和世界根。
        let locals = Root::Local(activation, 0)..=Root::Local(activation, u64::MAX);
        self.roots.extract_if(locals, |_, _| true).for_each(drop);
    }
    pub fn candidates(&self, key: &str) -> Vec<Root> {
        self.roots
            .keys()
            .filter(|root| matches!(root,Root::Component(_,kind,_) if kind==key))
            .cloned()
            .collect()
    }
    pub fn component(&self, born: u64, key: &str) -> Outcome<Root> {
        self.roots
            .keys()
            .find(|root| matches!(root,Root::Component(id,kind,_) if *id==born&&kind==key))
            .cloned()
            .ok_or(Fault::InvalidLocation)
    }
    pub fn installed(&self, root: &Root) -> bool {
        self.roots.contains_key(root)
    }
    pub fn install(&mut self, born: u64, key: &str, value: &Value, config: &Config) -> Outcome<()> {
        if self.component(born, key).is_ok() {
            return Err(Fault::AlreadyInstalled);
        }
        self.create_component(born, key, value, config);
        Ok(())
    }
    fn create_component(&mut self, born: u64, key: &str, value: &Value, config: &Config) {
        self.create(
            Root::Component(born, key.into(), self.clock),
            &config.components[key],
            value,
            config,
        );
    }
    /// 装上组件并发出新见证；已装的同类组件先移除。调用者已完成安装检查。
    pub fn replace_component(&mut self, born: u64, key: &str, value: &Value, config: &Config) {
        self.remove_component(born, key);
        self.create_component(born, key, value, config);
    }
    /// 移除当前安装（如果有），返回是否存在过。调用者负责所需的检查。
    pub fn remove_component(&mut self, born: u64, key: &str) -> bool {
        if let Ok(root) = self.component(born, key) {
            self.roots.remove(&root);
            true
        } else {
            false
        }
    }
    pub fn detach(&mut self, born: u64, key: &str) -> Outcome<()> {
        self.remove_component(born, key)
            .then_some(())
            .ok_or(Fault::InvalidLocation)
    }
    fn resolve(&mut self, place: &Place) -> Outcome<&mut Cell> {
        let mut cell = self
            .roots
            .get_mut(&place.root)
            .ok_or(Fault::InvalidLocation)?;
        for (step, stamp) in &place.path {
            cell = cell
                .child(step)
                .filter(|cell| {
                    matches!(step, Projection::Field(_) if *stamp == 0) || cell.stamp == *stamp
                })
                .ok_or(Fault::InvalidLocation)?;
        }
        Ok(cell)
    }
    pub fn project(&mut self, mut parent: Place, step: Projection) -> Outcome<Place> {
        let missing = match &step {
            Projection::Index(_) => Fault::OutOfBounds,
            Projection::Key(_) => Fault::MissingKey,
            _ => Fault::InvalidLocation,
        };
        let stamp = self
            .resolve(&parent)?
            .child(&step)
            .ok_or(missing)?
            .stamp;
        parent.path.push((step, stamp));
        Ok(parent)
    }
    pub fn read(&mut self, place: &Place) -> Outcome<Value> {
        Ok(self.resolve(place)?.value())
    }
    /// 核对全路径的见证后查看格子，无需复制内容。
    pub fn cell(&mut self, place: &Place) -> Outcome<&Cell> {
        Ok(self.resolve(place)?)
    }
    /// 宿主持有的字段名称可能来自较早版本，只能在同一父格内按已有见证找回。
    pub fn follow_fields(&mut self, place: &mut Place) -> Outcome<()> {
        let mut cell = self.roots.get_mut(&place.root).ok_or(Fault::InvalidLocation)?;
        for (step, stamp) in &mut place.path {
            if let (Projection::Field(name), Body::Record(fields)) = (&mut *step, &cell.body)
                && fields.get(name).is_none_or(|child| child.stamp != *stamp)
            {
                *name = fields.iter().find(|(_, c)| c.stamp == *stamp)
                    .ok_or(Fault::InvalidLocation)?.0.clone();
            }
            cell = cell.child(step).filter(|c| c.stamp == *stamp).ok_or(Fault::InvalidLocation)?;
        }
        Ok(())
    }
    /// 核对父位置后，查询成员是否存在。
    pub fn has_child(&mut self, place: &Place, step: &Projection) -> Outcome<bool> {
        Ok(self.resolve(place)?.child(step).is_some())
    }
    pub(crate) fn check_place(&mut self, place: &Place) -> Outcome<()> {
        self.resolve(place).map(|_| ())
    }
    pub(crate) fn array_size(&mut self, place: &Place) -> Outcome<usize> {
        let Body::Array(items) = &self.resolve(place)?.body else {
            unreachable!()
        };
        Ok(items.len())
    }
    pub fn take_local(&mut self, activation: u64, place: &Place) -> Outcome<Value> {
        if !place.is_whole_local(activation) {
            return Err(Fault::InvalidLocation);
        }
        self.roots
            .remove(&place.root)
            .map(|cell| cell.value())
            .ok_or(Fault::InvalidLocation)
    }
    pub fn write(
        &mut self,
        place: &Place,
        ty: &str,
        value: &Value,
        config: &Config,
    ) -> Outcome<()> {
        self.resolve(place)?;
        // 布局不一致意味着调用者把一种形状冒充成另一种，按位置无效拒绝。
        if !Cell::matches_layout(self.resolve(place)?.body(), &config.layouts[ty], &config.layouts) {
            return Err(Fault::InvalidLocation);
        }
        let new = Cell::make(value, ty, &config.layouts, &mut self.clock);
        self.resolve(place)?.assign(new);
        Ok(())
    }
    pub fn put(
        &mut self,
        place: &Place,
        key: Id,
        ty: &str,
        value: &Value,
        config: &Config,
    ) -> Outcome<()> {
        self.resolve(place)?;
        let Body::Map(items) = &self.resolve(place)?.body else {
            unreachable!()
        };
        // 已有键只能同形赋值；布局不符属于无效位置，且不能推进分配时钟。
        if items.get(&key).is_some_and(|cell|
            !Cell::matches_layout(cell.body(), &config.layouts[ty], &config.layouts)) {
            return Err(Fault::InvalidLocation);
        }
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
    pub fn remove(&mut self, place: &Place, key: &str) -> Outcome<()> {
        self.take_key(place, key).map(|_| ())
    }
    pub fn take_key(&mut self, place: &Place, key: &str) -> Outcome<Option<Value>> {
        let Body::Map(items) = &mut self.resolve(place)?.body else {
            unreachable!()
        };
        Ok(items.remove(key).map(|cell| cell.value()))
    }
    /// 表里这个键的位置；键不在时位置带一个不会发出的见证号 0，读写它都是位置无效。
    pub fn key_place(&mut self, mut parent: Place, key: Id) -> Outcome<Place> {
        let step = Projection::Key(key);
        let stamp = self.resolve(&parent)?.child(&step).map_or(0, |cell| cell.stamp);
        parent.path.push((step, stamp));
        Ok(parent)
    }
    pub fn pop(&mut self, place: &Place) -> Outcome<Option<Value>> {
        let Body::Array(items) = &mut self.resolve(place)?.body else {
            unreachable!()
        };
        Ok(items.pop().map(|cell| cell.value()))
    }
    pub fn push(&mut self, place: &Place, ty: &str, value: &Value, config: &Config) -> Outcome<()> {
        self.resolve(place)?;
        let cell = Cell::make(value, ty, &config.layouts, &mut self.clock);
        let Body::Array(items) = &mut self.resolve(place)?.body else {
            unreachable!()
        };
        items.push(cell);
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

#[cfg(test)]
mod directory_tests {
    use super::*;

    fn config() -> Config {
        serde_json::from_value(json!({
            "session":"ordinary", "entry":"run",
            "layouts":{"i32":"I32"}, "resources":{"value":["i32",17]},
            "components":{}, "installed":[], "before_resume":null, "budget":10, "fuel":10
        })).unwrap()
    }

    fn migration(world: &World) -> MigratedState {
        MigratedState {
            resources: world.resource_snapshot(),
            entities: world.entity_snapshot(),
            sources: [("value".into(), "value".into())].into(),
        }
    }

    #[test]
    fn leaving_an_activation_removes_only_its_remaining_locals() {
        let mut cfg = config();
        cfg.components.insert("count".into(), "i32".into());
        cfg.installed.push((42, "count".into(), json!(8)));
        let mut world = World::new(&cfg);
        let component = world.component(42, "count").unwrap();
        let first = world.local(42, "i32", &json!(1), &cfg);
        let below = world.local(0, "i32", &json!(2), &cfg);
        let taken = world.local(42, "i32", &json!(3), &cfg);
        let above = world.local(u64::MAX, "i32", &json!(4), &cfg);
        let last = world.local(42, "i32", &json!(5), &cfg);
        assert_eq!(world.take_local(42, &taken), Ok(json!(3)));

        world.leave(42);
        world.leave(42);
        for place in [first, taken, last] {
            assert_eq!(world.read(&place), Err(Fault::InvalidLocation));
        }
        assert_eq!(world.read(&below), Ok(json!(2)));
        assert_eq!(world.read(&above), Ok(json!(4)));
        world.leave(u64::MAX);
        world.leave(0);
        assert_eq!(world.roots().count(), 2);
        assert!(world.installed(&component));
        assert_eq!(world.resource_snapshot()["value"], 17);
    }

    #[test]
    fn plain_roots_and_empty_observations_never_create_a_directory() {
        let cfg = config();
        let mut plain = World::new(&cfg);
        assert_eq!(plain.resource_snapshot()["value"], 17);
        assert!(plain.entities().is_empty());
        assert!(plain.entity_candidates(&[]).is_empty());
        assert_eq!(plain.born(), 0);
        assert_eq!(plain.detach_entity(1, "unused"), Err(Fault::InvalidLocation));
        plain.destroy(99);
        let next = plain.migrated(&cfg, &migration(&plain)).unwrap();
        assert_eq!(plain, next);
        assert!(plain.directory.is_none() && next.directory.is_none());
    }

    #[test]
    fn migration_shares_the_directory_until_one_branch_changes_it() {
        let mut cfg = config();
        cfg.components.insert("count".into(), "i32".into());
        cfg.installed.push((42, "count".into(), json!(8)));
        let world = World::new(&cfg);
        let mut state = migration(&world);
        state.sources.insert("count".into(), "count".into());
        let mut branch = world.migrated(&cfg, &state).unwrap();
        assert!(Arc::ptr_eq(world.directory.as_ref().unwrap(), branch.directory.as_ref().unwrap()));
        let before = world.entity_snapshot();
        let old = world.component(42, "count").unwrap();
        branch.destroy(42);
        assert!(branch.entities().is_empty());
        assert_eq!(branch.spawn(), Ok(43));
        assert!(!branch.current_candidate(42, std::slice::from_ref(&old)));
        assert!(world.current_candidate(42, &[old]));
        assert_eq!(world.entity_snapshot(), before);
        assert_eq!(world.born(), 42);
    }
}
