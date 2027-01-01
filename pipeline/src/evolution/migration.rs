//! 迁移输入是旧执行布局。读取值和构造结果均在发布边界内的独立视图上完成。
use super::{Closures, Error, Loaded};
use faux::core::Kind;
use faux_exec::{
    abi::{Layout, Names, Ty},
    check::fits,
    ir::{Builtin, Config, Op, Site},
    model::{Fault, MigratedState, Projection},
    reference::{FrameMeter, Session},
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// 保留同源状态，为已声明的新字段取纯默认值。删除和语义变换需要明确说明。
/// 只在旧、新制品已核对来源后使用。本接口和执行器共用 JSON 执行布局。
#[derive(Default, Clone, Debug)]
pub struct Migration {
    discard: BTreeSet<String>,
    drop_fields: BTreeMap<String, BTreeSet<String>>,
    field_moves: Names<Vec<(String, String)>>,
    initialize: BTreeSet<String>,
    transforms: Vec<(String, String, Option<String>)>,
    reintroduced: std::sync::Arc<BTreeSet<String>>,
    // 只有旧实例从模块装入，且采用时没有完整发布物可查时才需保留。
    pub(super) event_conflicts: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Transfer {
    Discard(String),
    DiscardField(String, String),
    RelocateField(String, String, String),
    Initialize(String),
    Relocate(String, String),
    Convert(String, String, String),
}

impl Transfer {
    fn apply(migration: Migration, op: Self) -> Migration {
        match op {
            Self::Discard(root) => migration.discard(root),
            Self::DiscardField(target, field) => migration.discard_field(target, field),
            Self::RelocateField(layout, old, next) => migration.relocate_field(&layout, &old, &next),
            Self::Initialize(root) => migration.initialize(root),
            Self::Relocate(old, next) => migration.relocate(&old, &next),
            Self::Convert(old, next, function) => migration.convert(&old, &next, &function),
        }
    }
}

/// 命令行和程序内请求共用相同的迁移操作序列。保留全部映射以诊断重复或歧义。
impl<'de> Deserialize<'de> for Migration {
    fn deserialize<D: serde::Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        let ops = Vec::<Transfer>::deserialize(reader)?;
        Ok(ops.into_iter().fold(Self::default(), Transfer::apply))
    }
}

fn blocked(why: String) -> Error {
    Error::Blocked(vec![why])
}

fn closure_reason(path: &dyn std::fmt::Display, value: &Value) -> String {
    let name = value
        .as_object()
        .and_then(|map| map.keys().next())
        .map_or("?", String::as_str);
    format!("{path} → 旧闭包 {name}，需先解除或重建")
}

fn value_record(loaded: &Loaded, name: &str) -> bool {
    loaded.linked.decls.get(name).is_some_and(|decl| {
        matches!(decl.kind, Kind::Record | Kind::UniqueRecord)
    }) && matches!(loaded.program.config.layouts.get(name), Some(Layout::Record(_)))
}

fn unique_record(loaded: &Loaded, name: &str) -> bool {
    loaded
        .linked
        .decls
        .get(name)
        .is_some_and(|d| d.kind == Kind::UniqueRecord)
}

impl Migration {
    /// 根与声明的来源在准备时核验。登记则只核验边界时实际留存的键，
    /// 为此保留同名重建的定义集合，无需继续持有旧发布物。
    pub fn bind_origins(self, old: &super::Release, next: &super::Release) -> Result<Self, Error> {
        let mut this = self.follow_renames(old, next);
        this.validate_origins(old, next)?;
        this.reintroduced = std::sync::Arc::new(old.reintroduced(next).cloned().collect());
        Ok(this)
    }

    /// 确认丢弃一个即将卸载的持久根。
    pub fn discard(mut self, root: impl Into<String>) -> Self {
        self.discard.insert(root.into());
        self
    }

    /// 明确从目标版本给出的初值开始，不把它当成旧历史的统计结果。
    pub fn initialize(mut self, root: impl Into<String>) -> Self {
        self.initialize.insert(root.into());
        self
    }

    pub fn discard_field(mut self, layout: impl Into<String>, field: impl Into<String>) -> Self {
        self.drop_fields
            .entry(layout.into())
            .or_default()
            .insert(field.into());
        self
    }

    pub(super) fn drops_field(&self, layout: &str, field: &str) -> bool {
        self.drop_fields
            .get(layout)
            .is_some_and(|fields| fields.contains(field))
    }

    /// 同一记录或已指定对应的组件中，把一个旧字段迁到唯一的新字段。
    pub fn relocate_field(mut self, layout: &str, old: &str, next: &str) -> Self {
        self.field_moves.entry(layout.into()).or_default().push((old.into(), next.into()));
        self
    }

    /// 调用者已说明旧字段的去处或新字段的来源。
    pub(super) fn decides_field(&self, layout: &str, old: &str, next: &str) -> bool {
        self.drops_field(layout, old)
            || self.field_target(layout, old).is_some()
            || self.field_source(layout, next) != next
    }

    pub(super) fn field_target(&self, layout: &str, name: &str) -> Option<&String> {
        self.field_moves.get(layout)?.iter()
            .find(|(from, _)| from == name)
            .map(|(_, to)| to)
    }

    fn field_source<'a>(&'a self, layout: &str, name: &'a str) -> &'a str {
        self.field_moves.get(layout)
            .and_then(|moves| moves.iter().find(|(_, to)| to == name))
            .map_or(name, |(from, _)| from)
    }

    /// 参考世界按新布局和新成员名查原格子。只在迁移映射已通过验证后调用。
    pub(super) fn field_sources(&self) -> Names<(String, Names<String>)> {
        self.field_moves.iter().filter_map(|(layout, moves)| {
            let target = self.retained_target(layout)?;
            let sources = moves.iter().map(|(from, to)| (to.clone(), from.clone())).collect();
            Some((target.to_owned(), (layout.clone(), sources)))
        }).collect()
    }

    /// 同一类型既可作为组件安装，也可作为普通记录嵌套在别处。
    /// 只在当前投影的实际布局对吻合时重命名字段，容器键和变体保持原值。
    pub fn retained_path<'a>(
        &self,
        old: &Loaded,
        next: &Loaded,
        entity: Option<u64>,
        name: &str,
        path: &'a [Projection],
    ) -> Option<std::borrow::Cow<'a, [Projection]>> {
        let mut result = std::borrow::Cow::Borrowed(path);
        if !self.field_moves.is_empty() {
            let mut from = Closures::root_layout(old, entity.is_some(), name)?;
            let mut to = Closures::root_layout(next, entity.is_some(), self.retained_target(name)?)?;
            for (index, step) in path.iter().enumerate() {
                if let Projection::Field(field) = step
                    && self.retained_target(from) == Some(to)
                    && let Some(target) = self.field_target(from, field)
                {
                    result.to_mut()[index] = Projection::Field(target.clone());
                }
                from = Closures::child_layout(old, from, step)?;
                to = Closures::child_layout(next, to, &result[index])?;
            }
        }
        Some(result)
    }

    /// 容器没有独立声明，跟随已匹配的元素类型。空数组与空分支也必须核对；
    /// 不允许借记录重命名改变表键、容器种类、定长数组长度或变体。
    fn retained_layout(&self, old: &Config, next: &Config, from: &str, to: &str) -> bool {
        if from == to {
            return true;
        }
        let same = |a: &str, b: &str| self.retained_layout(old, next, a, b);
        match (&old.layouts[from], &next.layouts[to]) {
            (Layout::Array(a), Layout::Array(b)) => same(a, b),
            (Layout::FixedArray(a, n), Layout::FixedArray(b, m)) => n == m && same(a, b),
            (Layout::Map(k, a), Layout::Map(key, b)) => {
                k == key && from.split_once('<').map(|p| p.0) == to.split_once('<').map(|p| p.0)
                    && same(a, b)
            }
            (Layout::Sum(a), Layout::Sum(b))
                if from.starts_with("optional<") && to.starts_with("optional<") =>
            {
                same(&a["some"], &b["some"])
            }
            (Layout::Record(a), Layout::Record(b))
                if from.starts_with("tuple<") && to.starts_with("tuple<") =>
            {
                a.len() == b.len() && a.iter().all(|(name, ty)| b.get(name).is_some_and(|t| same(ty, t)))
            }
            (Layout::Record(_), Layout::Record(_)) => self.retained_target(from) == Some(to),
            _ => false,
        }
    }

    /// 同名记录可以随根迁移而不另列记录映射。跟随仍对应的字段和分支核对所有权，
    /// 即使集合为空、分支未激活，也不能把旧记录交给同名的唯一类型或反过来。
    fn check_ownership(
        &self,
        old: &Loaded,
        next: &Loaded,
        source: &str,
        target: &str,
    ) -> Result<(), Error> {
        let component = old.program.config.components.contains_key(source);
        let (Some(from), Some(to)) = (
            Closures::root_layout(old, component, source),
            Closures::root_layout(next, component, target),
        ) else {
            return Ok(());
        };
        let mut pending = vec![(from, to)];
        let mut seen = BTreeSet::new();
        while let Some((a, b)) = pending.pop() {
            if !seen.insert((a, b)) {
                continue;
            }
            if unique_record(old, a) != unique_record(next, b) {
                return Err(blocked(format!(
                    "迁移 {source} → {target} 时 {a} → {b} 改变了 unique struct 约定"
                )));
            }
            match (
                &old.program.config.layouts[a],
                &next.program.config.layouts[b],
            ) {
                (Layout::Record(x), Layout::Record(y)) => {
                    let mapped = self.retained_target(a) == Some(b);
                    for (name, ty) in y {
                        let prior = if mapped {
                            self.field_source(a, name)
                        } else {
                            name
                        };
                        if let Some(before) = x.get(prior) {
                            pending.push((before, ty));
                        }
                    }
                }
                (Layout::Sum(x), Layout::Sum(y)) => {
                    for (name, ty) in y {
                        if let Some(before) = x.get(name) {
                            pending.push((before, ty));
                        }
                    }
                }
                (Layout::Map(k, v), Layout::Map(key, value)) => {
                    pending.extend([(k.as_str(), key.as_str()), (v.as_str(), value.as_str())]);
                }
                (Layout::Array(x), Layout::Array(y))
                | (Layout::FixedArray(x, _), Layout::FixedArray(y, _)) => pending.push((x, y)),
                _ => {}
            }
        }
        Ok(())
    }

    fn validate_fields(&self, old: &Loaded, next: &Loaded) -> Result<(), Error> {
        let before = &old.program.config;
        let after = &next.program.config;
        let mut sources = BTreeSet::new();
        let mut targets = BTreeSet::new();
        for (source, target, conversion) in &self.transforms {
            if value_record(old, source)
                && (conversion.is_some() || !value_record(next, target)
                    || old.linked.decls[source].kind != next.linked.decls[target].kind
                    || !sources.insert(source) || !targets.insert(target))
            {
                return Err(blocked(format!("记录迁移无效或歧义：{source} → {target}")));
            }
            if conversion.is_none() {
                self.check_ownership(old, next, source, target)?;
            }
        }
        for (layout, fields) in &self.drop_fields {
            // 重命名的组件仍会保留同名成员，须对照实际目标布局。
            let target = self.retained_target(layout).unwrap_or(layout);
            for field in fields {
                if !matches!(before.layouts.get(layout), Some(Layout::Record(items)) if items.contains_key(field))
                    || matches!(after.layouts.get(target), Some(Layout::Record(items)) if items.contains_key(field))
                {
                    return Err(blocked(format!("待删除的成员无效：{layout}.{field}")));
                }
            }
        }
        // 位置见证按目标布局重新链接。同一目标不能出现两套旧字段表。
        let mut field_layouts = BTreeSet::new();
        for (layout, moves) in &self.field_moves {
            let target = self.retained_target(layout)
                .ok_or_else(|| blocked(format!("字段所在布局 {layout} 没有保留身份")))?;
            if !field_layouts.insert(target) {
                return Err(blocked(format!("字段所在布局 {target} 有多个来源")));
            }
            let (Some(Layout::Record(a)), Some(Layout::Record(b))) =
                (before.layouts.get(layout), after.layouts.get(target))
            else {
                return Err(blocked(format!("字段迁移需要记录布局：{layout} → {target}")));
            };
            if a.variants().is_some() || b.variants().is_some() {
                return Err(blocked(format!("枚举的标签不能作为记录字段迁移：{layout} → {target}")));
            }
            let mut sources = BTreeSet::new();
            let mut targets = BTreeSet::new();
            for (from, to) in moves {
                if !sources.insert(from) || !targets.insert(to)
                    || !a.contains_key(from) || a.contains_key(to) || b.contains_key(from)
                    || !b.get(to).is_some_and(|ty| self.retained_layout(before, after, &a[from], ty))
                    || self.drops_field(layout, from)
                {
                    return Err(blocked(format!("字段迁移无效或歧义：{layout}.{from} → {target}.{to}")));
                }
            }
        }
        Ok(())
    }

    /// 指定根、组件或普通记录的唯一旧身份，递归迁移其内容。
    pub fn relocate(mut self, old: &str, next: &str) -> Self {
        self.transforms.push((old.into(), next.into(), None));
        self
    }

    /// 在隔离会话中调用候选版本的一元纯 Faux 函数。形参按旧布局读，结果按新布局验。
    pub fn convert(mut self, old: &str, next: &str, entry: &str) -> Self {
        self.transforms
            .push((old.into(), next.into(), Some(entry.into())));
        self
    }

    pub(super) fn migrate_state(
        &self,
        old: &Loaded,
        next: &Loaded,
        resources: &Names<Value>,
        entities: &BTreeMap<u64, Names<Value>>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<MigratedState, Error> {
        self.migrate_state_cancellable(
            old,
            next,
            resources,
            entities,
            cancelled,
            reference_runner(next),
        )
    }

    /// 一份映射对应一个声明。组件转换对每个实际安装各运行一次，空实体仍保留出生号。
    pub fn migrate_state_with(
        &self,
        old: &Loaded,
        next: &Loaded,
        resources: &Names<Value>,
        entities: &BTreeMap<u64, Names<Value>>,
        run: impl FnMut(&str, &Value) -> Result<Value, Error>,
    ) -> Result<MigratedState, Error> {
        self.migrate_state_cancellable(old, next, resources, entities, &|| false, run)
    }

    /// 每个根、每个实体和每次纯转换前都检查取消。转换本身受候选版本的预算约束。
    pub fn migrate_state_cancellable(
        &self,
        old: &Loaded,
        next: &Loaded,
        resources: &Names<Value>,
        entities: &BTreeMap<u64, Names<Value>>,
        cancelled: &dyn Fn() -> bool,
        mut run: impl FnMut(&str, &Value) -> Result<Value, Error>,
    ) -> Result<MigratedState, Error> {
        let before = &old.program.config;
        let after = &next.program.config;
        self.validate_fields(old, next)?;
        let mut resource_plan = self.clone();
        resource_plan
            .transforms
            .retain(|(name, _, _)| !before.components.contains_key(name));
        resource_plan
            .discard
            .retain(|name| !before.components.contains_key(name));
        let mut mapped = BTreeMap::new();
        for (source, target, entry) in &self.transforms {
            let Some(from) = before.components.get(source) else {
                continue;
            };
            let Some(to) = after.components.get(target) else {
                return Err(blocked(format!("缺少目标组件 {target}")));
            };
            let converter = match entry {
                Some(entry) => Some((entry, validate_converter(old, next, entry, from, to)?)),
                None => None,
            };
            if self.discard.contains(source) || mapped.insert(source, (target, converter)).is_some()
            {
                return Err(blocked(format!("组件 {source} 的迁移映射冲突")));
            }
        }
        let mut targets = BTreeSet::new();
        let mut sources = Names::new();
        for source in before.components.keys() {
            if self.discard.contains(source) {
                if after.components.contains_key(source)
                    && !mapped.values().any(|(target, _)| *target == source)
                {
                    return Err(blocked(format!("待删除的组件仍有声明：{source}")));
                }
                continue;
            }
            let (target, entry) = mapped.get(source).copied().unwrap_or((source, None));
            if !after.components.contains_key(target) {
                if let Some((id, _)) = entities
                    .iter()
                    .find(|(_, parts)| parts.contains_key(source))
                {
                    return Err(blocked(format!(
                        "对象 {id}.{source} 仍在使用，须迁移或明确丢弃"
                    )));
                }
                continue;
            }
            if !targets.insert(target) {
                return Err(blocked(format!("组件 {target} 有多个来源")));
            }
            if entry.is_none() {
                sources.insert(target.clone(), source.clone());
            }
        }
        // 先填充无需执行 Faux 的字段，并检查实际存在的变体和容器。
        // 任意活对象的阻塞都要先于转换故障报告，只保留待转换旧值的借用。
        let mut migrated = BTreeMap::new();
        let mut conversions = Vec::new();
        for (&birth, parts) in entities {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let mut output = Names::new();
            for (source, value) in parts {
                if self.discard.contains(source) {
                    continue;
                }
                let path = format!("{birth}.{source}");
                let (target, entry) = mapped.get(source).copied().unwrap_or((source, None));
                let from = before
                    .components
                    .get(source)
                    .ok_or_else(|| Error::Failed(format!("未知旧组件 {path}")))?;
                let to = &after.components[target];
                if let Some((entry, input)) = entry {
                    self.check_converter_value(old, next, from, value, &path)?;
                    if !fits(value, input, &after.layouts) {
                        return Err(blocked(format!("迁移函数 {entry} 的输入不合旧组件 {path} 的布局 {from}")));
                    }
                    conversions.push((birth, source, target, entry, value));
                    continue;
                }
                let item = self.transfer_checked(old, next, from, to, value, &path)?;
                output.insert(target.clone(), item);
            }
            migrated.insert(birth, output);
        }
        let resources =
            resource_plan.migrate_resources(old, next, resources, self, cancelled, &mut run)?;
        for source in before.resources.keys() {
            if let Some(target) = resource_plan.retained_target(source) {
                sources.insert(target.to_owned(), source.clone());
            }
        }
        for (birth, source, target, entry, value) in conversions {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let item = run(entry, value).map_err(|error| match error {
                Error::Failed(why) => Error::Failed(format!("{birth}.{source} → {why}")),
                other => other,
            })?;
            let to = &after.components[target];
            if !fits(&item, to, &after.layouts) {
                return Err(Error::Failed(format!(
                    "新组件 {birth}.{target} 不合布局 {to}"
                )));
            }
            migrated
                .get_mut(&birth)
                .unwrap()
                .insert(target.clone(), item);
        }
        Ok(MigratedState {
            resources,
            entities: migrated,
            sources,
        })
    }

    pub fn migrate(
        &self,
        old: &Loaded,
        next: &Loaded,
        resources: &Names<Value>,
    ) -> Result<Names<Value>, Error> {
        self.migrate_with(old, next, resources, reference_runner(next))
    }

    /// 各后端只负责隔离执行已审查的函数。源布局、传递效果与结果校验由此处共享。
    pub fn migrate_with(
        &self,
        old: &Loaded,
        next: &Loaded,
        resources: &Names<Value>,
        run: impl FnMut(&str, &Value) -> Result<Value, Error>,
    ) -> Result<Names<Value>, Error> {
        self.validate_fields(old, next)?;
        self.migrate_resources(old, next, resources, self, &|| false, run)
    }

    fn migrate_resources(
        &self,
        old: &Loaded,
        next: &Loaded,
        resources: &Names<Value>,
        // 根映射只含资源，内部值仍需按包含组件对应的完整计划迁移。
        transfer: &Migration,
        cancelled: &dyn Fn() -> bool,
        mut run: impl FnMut(&str, &Value) -> Result<Value, Error>,
    ) -> Result<Names<Value>, Error> {
        let before = &old.program.config;
        let after = &next.program.config;
        if !resources.keys().eq(before.resources.keys()) {
            return Err(Error::Failed("旧状态的持久根集合不完整".into()));
        }
        for (name, value) in resources {
            if !fits(value, &before.resources[name].0, &before.layouts) {
                return Err(Error::Failed(format!("旧状态 {name} 的值不合布局")));
            }
        }
        let mut mappings = BTreeMap::new();
        for (source, target, entry) in &self.transforms {
            // 普通记录只定义类型的对应关系，不单独占据持久根。
            if value_record(old, source) {
                continue;
            }
            if !resources.contains_key(source)
                || !after.resources.contains_key(target)
                || self.initialize.contains(target)
                || self.discard.contains(source)
                || mappings.insert(target, (source, entry)).is_some()
            {
                return Err(blocked(format!("迁移映射无效或歧义：{source} → {target}")));
            }
        }
        for root in &self.discard {
            if !resources.contains_key(root)
                || (after.resources.contains_key(root) && !mappings.contains_key(root))
            {
                return Err(blocked(format!("待删除的根无效：{root}")));
            }
        }
        for root in &self.initialize {
            if !after.resources.contains_key(root) {
                return Err(blocked(format!("待初始化的根不存在：{root}")));
            }
        }
        let mut output = Names::new();
        let mut consumed = self.discard.clone();
        // 先检查所有目标和来源。字典序靠前的转换故障不能掩盖另一个根的阻塞原因。
        let mut conversions = Vec::new();
        for (target, (ty, initial)) in &after.resources {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let (source, entry) = mappings
                .get(target)
                .map_or((target, None), |(name, entry)| (*name, entry.as_deref()));
            // initialize 描述新目标，旧的同名根仍可显式移往另一处。
            let value = if self.initialize.contains(target) {
                initial.clone()
            } else if let Some(value) = resources.get(source) {
                if !consumed.insert(source.clone()) {
                    return Err(blocked(format!("根 {source} 有多个迁移目标")));
                }
                let old_ty = &before.resources[source].0;
                if let Some(entry) = entry {
                    let input = validate_converter(old, next, entry, old_ty, ty)?;
                    self.check_converter_value(old, next, old_ty, value, source)?;
                    if !fits(value, input, &after.layouts) {
                        return Err(blocked(format!(
                            "迁移函数 {entry} 的输入不合旧布局 {old_ty}"
                        )));
                    }
                    conversions.push((target, ty, entry, value));
                    continue;
                }
                transfer.transfer_checked(old, next, old_ty, ty, value, source)?
            } else {
                initial.clone()
            };
            if !fits(&value, ty, &after.layouts) {
                return Err(Error::Failed(format!("新状态 {target} 的值不合布局 {ty}")));
            }
            output.insert(target.clone(), value);
        }
        if let Some(name) = resources
            .keys()
            .find(|key| !consumed.contains(*key) && !self.initialize.contains(*key))
        {
            return Err(blocked(format!("删除 {name} 需要迁往新根或明确丢弃")));
        }
        for (target, ty, entry, old_value) in conversions {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let value = run(entry, old_value)?;
            if !fits(&value, ty, &after.layouts) {
                return Err(Error::Failed(format!("新状态 {target} 的值不合布局 {ty}")));
            }
            output.insert(target.clone(), value);
        }
        Ok(output)
    }

    /// 保留身份的映射。显式转换产生新对象，旧句柄不能再次指向这个新对象。
    pub fn retained_target<'a>(&'a self, root: &'a str) -> Option<&'a str> {
        if self.discard.contains(root) {
            return None;
        }
        match self.transforms.iter().find(|(source, _, _)| source == root) {
            Some((_, target, None)) => Some(target),
            Some((_, _, Some(_))) => None,
            None if self.initialize.contains(root) => None,
            None => Some(root),
        }
    }

    pub(super) fn replaced(&self) -> BTreeSet<String> {
        self.initialize
            .iter()
            .cloned()
            .chain(self.transforms.iter().map(|(_, target, _)| target.clone()))
            .collect()
    }

    pub fn closure_blockers(&self, old: &Loaded, resources: &Names<Value>) -> Vec<String> {
        self.stored_blockers(old, resources, &BTreeMap::new())
    }

    pub fn stored_blockers(
        &self,
        old: &Loaded,
        resources: &Names<Value>,
        entities: &BTreeMap<u64, Names<Value>>,
    ) -> Vec<String> {
        self.stored_blockers_for(old, None, resources, entities)
    }

    /// 只有跨类型迁移的丢弃操作才可能因同一类型同时用于安装和值而需要候选布局。
    pub fn requires_storage_layouts(&self) -> bool {
        self.drop_fields.keys().any(|name| self.retained_target(name) != Some(name))
    }

    /// 按迁移目标核对每一处实际存储，避免转换故障掩盖未处理的闭包。
    /// 尚未选择候选时，保守列出可能继续沿用的普通值中的闭包。
    pub fn stored_blockers_for(
        &self,
        old: &Loaded,
        next: Option<&Loaded>,
        resources: &Names<Value>,
        entities: &BTreeMap<u64, Names<Value>>,
    ) -> Vec<String> {
        let config = &old.program.config;
        if !config.layouts.keys().any(|ty| ty.starts_with("$fn:")) {
            return vec![];
        }
        let mut blockers = Vec::new();
        for (name, value) in resources {
            if self.discard.contains(name)
                || (self.initialize.contains(name)
                    && !self.transforms.iter().any(|(from, _, _)| from == name))
            {
                continue;
            }
            let Some((ty, _)) = old.program.config.resources.get(name) else {
                blockers.push(format!("未知根 {name}"));
                continue;
            };
            match self.check_stored_value(old, next, Some(name), ty, value, name) {
                Err(Error::Blocked(reasons)) => blockers.extend(reasons),
                Err(other) => blockers.push(other.to_string()),
                Ok(()) => {}
            }
        }
        for (birth, components) in entities {
            for (name, value) in components {
                if self.discard.contains(name) {
                    continue;
                }
                let path = format!("{birth}.{name}");
                let Some(ty) = config.components.get(name) else {
                    blockers.push(format!("未知组件 {path}"));
                    continue;
                };
                match self.check_stored_value(old, next, Some(name), ty, value, &path) {
                    Err(Error::Blocked(reasons)) => blockers.extend(reasons),
                    Err(other) => blockers.push(other.to_string()),
                    Ok(()) => {}
                }
            }
        }
        blockers
    }

    /// 明确丢弃字段只解绑这份存储。调用转换函数必须读完整旧值，不能夹带旧环境。
    /// 已提交事件没有根名，候选窗口仍使用原事件类型。
    pub(super) fn check_stored_value(
        &self,
        old: &Loaded,
        next: Option<&Loaded>,
        root: Option<&str>,
        ty: &str,
        value: &Value,
        path: &str,
    ) -> Result<(), Error> {
        if self.drop_fields.is_empty() || root.is_some_and(|name| self.retained_target(name).is_none()) {
            return self.check_bindings(old, None, ty, value, path, (), |_, _, _| Some(()));
        }
        let installed = root.is_some_and(|name| old.program.config.components.contains_key(name));
        let to = next.and_then(|loaded| match root {
            Some(name) => Closures::root_layout(loaded, installed, self.retained_target(name)?),
            None => Some(ty),
        });
        // 同一个组件类型的值也能出现在资源、映射值或另一安装中。
        // 只有实际迁向指定布局时，才适用该布局对上的 discardField。
        self.check_bindings(old, None, ty, value, path, (installed, to), |(installation, to), from, key| {
            let mapped = if next.is_some() {
                to.is_some() && self.retained_target(from) == to
            } else {
                installation || self.retained_target(from) == Some(from)
            };
            if mapped && key.is_some_and(|k| self.drops_field(from, k)) {
                return None;
            }
            let child = next.and_then(|loaded| {
                match loaded.program.config.layouts.get(to?)? {
                    Layout::Array(t) | Layout::FixedArray(t, _) | Layout::Map(_, t) => Some(t.as_str()),
                    Layout::Sum(arms) => arms.get(key?).map(String::as_str),
                    Layout::Record(fields) => {
                        let mut name = key?;
                        if mapped && let Some(moved) = self.field_target(from, name) {
                            name = moved;
                        }
                        fields.get(name).map(String::as_str)
                    }
                    _ => None,
                }
            });
            Some((false, child))
        })
    }

    // 迁移函数接收的是旧值的副本。即使形参和来源的布局完全一致，
    // 编号也可能在同名的新登记下指向不同条目。先核对旧值中实际用到的键。
    fn check_converter_value(
        &self,
        old: &Loaded,
        next: &Loaded,
        ty: &str,
        value: &Value,
        path: &str,
    ) -> Result<(), Error> {
        self.check_bindings(old, Some(next), ty, value, path, (), |_, _, _| Some(()))
    }

    fn check_bindings<State: Copy>(
        &self,
        old: &Loaded,
        converter: Option<&Loaded>,
        ty: &str,
        value: &Value,
        path: &str,
        state: State,
        descend: impl Fn(State, &str, Option<&str>) -> Option<State>,
    ) -> Result<(), Error> {
        if !fits(value, ty, &old.program.config.layouts) {
            return Err(Error::Failed(format!("旧位置 {path} 的值不合布局 {ty}")));
        }
        let mut scan = Bindings {
            migration: self,
            old,
            converter,
            blockers: Vec::new(),
        };
        scan.visit(ty, value, &path, state, &descend)?;
        if scan.blockers.is_empty() {
            Ok(())
        } else {
            Err(Error::Blocked(scan.blockers))
        }
    }

    // 保留值和传入显式转换的编号都必须由同一声明提供。键名不能证明来源。
    fn entry_blocker(
        &self,
        old: &Loaded,
        next: &Loaded,
        ty: &str,
        entry: &str,
        path: &dyn std::fmt::Display,
    ) -> Option<String> {
        let prior = old.linked.entry_sources.get(ty).and_then(|s| s.get(entry));
        let current = next.linked.entry_sources.get(ty).and_then(|s| s.get(entry));
        if current.is_none() {
            return Some(format!("{path} 的登记 {ty}.{entry} 已移除"));
        }
        if prior != current
            || prior.is_some_and(|sources| sources.iter().any(|id| self.reintroduced.contains(id)))
        {
            return Some(format!("{path} 的登记 {ty}.{entry} 同名异源，无法按旧布局读取"));
        }
        None
    }

    /// 迁移已匹配身份的一个对象，输入与输出均核对执行布局。
    pub fn transfer(
        &self,
        old: &Loaded,
        next: &Loaded,
        from: &str,
        to: &str,
        value: &Value,
        path: &str,
    ) -> Result<Value, Error> {
        self.validate_fields(old, next)?;
        self.transfer_checked(old, next, from, to, value, path)
    }

    /// 一批根与组件共用已经核过的字段映射。
    fn transfer_checked(
        &self,
        old: &Loaded,
        next: &Loaded,
        from: &str,
        to: &str,
        value: &Value,
        path: &str,
    ) -> Result<Value, Error> {
        let before = &old.program.config.layouts;
        let after = &next.program.config.layouts;
        if !before.contains_key(from) || !fits(value, from, before) {
            return Err(Error::Failed(format!("旧位置 {path} 的值不合布局 {from}")));
        }
        if !after.contains_key(to) {
            return Err(blocked(format!("位置 {path} 缺少目标布局 {to}")));
        }
        let result = self.transfer_inner(old, next, from, to, value, path)?;
        if !fits(&result, to, after) {
            return Err(Error::Failed(format!("新位置 {path} 的值不合布局 {to}")));
        }
        Ok(result)
    }

    /// 只沿实际存在的分支递归。None 和空集合不会因为元素类型含函数而阻塞。
    fn transfer_inner(
        &self,
        old: &Loaded,
        next: &Loaded,
        from: &str,
        to: &str,
        value: &Value,
        path: &str,
    ) -> Result<Value, Error> {
        if from.starts_with("$fn:") {
            return Err(blocked(closure_reason(&path, value)));
        }
        if !self.retained_layout(&old.program.config, &next.program.config, from, to) {
            return Err(blocked(format!("{path} 从 {from} 变为 {to} 需要显式迁移")));
        }
        let before = &old.program.config;
        let after = &next.program.config;
        let child = |a: &str, b: &str, key: &str, item: &Value| {
            self.transfer_inner(old, next, a, b, item, &format!("{path}.{key}"))
        };
        match (&before.layouts[from], &after.layouts[to]) {
            (Layout::Record(a), Layout::Record(b)) if a.variants() != b.variants() => {
                Err(blocked(format!("{path} 的枚举分支发生变化，需要显式迁移")))
            }
            (Layout::Record(a), Layout::Record(b)) => {
                let mapped = self.retained_target(from) == Some(to);
                let mut record = serde_json::Map::new();
                for name in a.keys() {
                    if !b.contains_key(name)
                        && !(mapped && (self.drops_field(from, name)
                            || self.field_target(from, name).is_some()))
                    {
                        let choices = super::field_changes::choices(from, name, a, b);
                        return Err(blocked(format!("删除 {path}.{name} 需要明确处置，{choices}")));
                    }
                }
                for (name, ty) in b.iter() {
                    let source = if mapped { self.field_source(from, name) } else { name };
                    let field = if let Some(old_ty) = a.get(source) {
                        child(old_ty, ty, source, &value[source])?
                    } else {
                        let member = next
                            .linked
                            .decls
                            .get(to)
                            .and_then(|decl| decl.members.iter().find(|m| &m.name == name))
                            .ok_or_else(|| blocked(format!("缺少成员定义 {path}.{name}")))?;
                        let initial = member
                            .initial
                            .as_ref()
                            .filter(|i| i.from.is_none())
                            .ok_or_else(|| blocked(format!("缺少纯默认值 {path}.{name}")))?;
                        crate::lower::transform(
                            &next.linked,
                            &next.tables,
                            &member.ty,
                            &initial.value,
                            None,
                        )
                        .map_err(Error::Failed)?
                    };
                    record.insert(name.clone(), field);
                }
                Ok(Value::Object(record))
            }
            (Layout::Sum(a), Layout::Sum(b)) => {
                let (name, item) = value.as_object().unwrap().iter().next().unwrap();
                let ty = b
                    .get(name)
                    .ok_or_else(|| blocked(format!("活跃分支 {path}.{name} 已删除")))?;
                let payload = child(&a[name], ty, name, item)?;
                Ok(serde_json::json!({name:payload}))
            }
            (Layout::Array(a), Layout::Array(b))
            | (Layout::FixedArray(a, _), Layout::FixedArray(b, _)) => value
                .as_array()
                .unwrap()
                .iter()
                .enumerate()
                .map(|(i, item)| child(a, b, &i.to_string(), item))
                .collect::<Result<Vec<_>, _>>()
                .map(Value::Array),
            (Layout::RegistryId(_), Layout::RegistryId(_)) => {
                if let Some(why) = self.entry_blocker(old, next, from, value.as_str().unwrap(), &path) {
                    return Err(blocked(why));
                }
                Ok(value.clone())
            }
            (Layout::Map(key, a), Layout::Map(target_key, b)) if key == target_key => {
                // 遍历顺序和编码取决于键的所有子布局。仅从登记表末尾增减条目时，
                // 共存编号的顺序不变，仍须逐个检查实际键及其来源。
                let mut registrations = false;
                for ty in crate::premises::members(&old.program, key) {
                    let same = match (before.layouts.get(&ty), after.layouts.get(&ty)) {
                        (Some(Layout::RegistryId(prior)), Some(Layout::RegistryId(current))) => {
                            registrations = true;
                            current.starts_with(prior) || prior.starts_with(current)
                        }
                        (prior, current) => prior == current,
                    };
                    if !same || before.order.get(&ty) != after.order.get(&ty) {
                        return Err(blocked(format!("{path} 的键布局已变更：{ty}")));
                    }
                }
                value
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(k, item)| {
                        if registrations {
                            let parsed = before.keys().parse(key, k)
                                .ok_or_else(|| Error::Failed(format!("旧位置 {path} 的键无效：{k}")))?;
                            child(key, target_key, k, &parsed)?;
                        }
                        Ok((k.clone(), child(a, b, k, item)?))
                    })
                    .collect::<Result<serde_json::Map<_, _>, Error>>()
                    .map(Value::Object)
            }
            (Layout::Map(..), _) => Err(blocked(format!("{path} 的键布局已变更"))),
            (a, b) if a == b => Ok(value.clone()),
            _ => Err(blocked(format!("{path} 的表示变化需要显式迁移"))),
        }
    }
}

/// 只沿实际值的分支检查。普通迁移在构造新值时核对登记，转换函数直接读取
/// 旧值，须预先核对全部编号，包括复合表键。闭包只可能位于表值中。
struct Bindings<'a> {
    migration: &'a Migration,
    old: &'a Loaded,
    converter: Option<&'a Loaded>,
    blockers: Vec<String>,
}

impl Bindings<'_> {
    fn visit<State: Copy>(
        &mut self,
        ty: &str,
        value: &Value,
        path: &dyn std::fmt::Display,
        state: State,
        descend: &impl Fn(State, &str, Option<&str>) -> Option<State>,
    ) -> Result<(), Error> {
        if ty.starts_with("$fn:") {
            self.blockers.push(closure_reason(path, value));
            return Ok(());
        }
        let config = &self.old.program.config;
        let converter = self.converter.filter(|_| !self.old.linked.entry_sources.is_empty());
        let mut child = |key: &dyn std::fmt::Display, member: Option<&str>, t: &str, item: &Value| {
            if let Some(next) = descend(state, ty, member) {
                self.visit(t, item, &format_args!("{path}.{key}"), next, descend)?;
            }
            Ok::<_, Error>(())
        };
        match (&config.layouts[ty], value) {
            (Layout::Array(t) | Layout::FixedArray(t, _), Value::Array(items)) => {
                for (i, item) in items.iter().enumerate() {
                    child(&i, None, t, item)?;
                }
            }
            (Layout::Map(k, t), Value::Object(items)) => {
                for (key, item) in items {
                    if converter.is_some() {
                        let parsed = config.keys().parse(k, key)
                            .ok_or_else(|| Error::Failed(format!("旧位置 {path} 的键无效：{key}")))?;
                        child(key, None, k, &parsed)?;
                    }
                    child(key, None, t, item)?;
                }
            }
            (Layout::Record(fields), Value::Object(items)) => {
                for (key, t) in fields {
                    child(key, Some(key), t, &items[key])?;
                }
            }
            (Layout::Sum(tags), Value::Object(items)) => {
                for (key, item) in items {
                    child(key, Some(key), &tags[key], item)?;
                }
            }
            (Layout::RegistryId(_), Value::String(entry)) => {
                if let Some(next) = converter
                    && let Some(why) = self.migration.entry_blocker(self.old, next, ty, entry, path)
                {
                    self.blockers.push(why);
                }
            }
            _ => (),
        }
        Ok(())
    }
}

/// 允许显式声明一份与旧模式同形的参数记录。仅比较布局名会漏掉嵌套的同名修订，
/// 仅校验当前值又会把空集合、非活跃分支误认作可以直接传入。
fn check_input(old: &Loaded, next: &Loaded, from: &str, input: &str) -> Result<(), String> {
    let before = &old.program.config;
    let after = &next.program.config;
    let mismatch = || format!("参数 {input} 不合旧布局 {from}");
    // 有序表按旧键序遍历。一个记录可能既是普通值又在复合键内，须分别核对。
    let mut pending = vec![(from, input, false)];
    let mut seen = BTreeSet::new();
    while let Some((a, b, in_key)) = pending.pop() {
        if !seen.insert((a, b, in_key)) {
            continue;
        }
        // 预演、分支和采用都从旧状态的副本运行。own 与普通值的执行布局相同，
        // 但不能复制旧唯一值，也不能从普通旧值造出一个唯一实参。
        for (version, ty) in [(old, a), (next, b)] {
            if unique_record(version, ty) {
                return Err(format!(
                    "不能从旧布局 {from} 向参数 {input} 复制 unique struct {ty}"
                ));
            }
        }
        // 带负载枚举的声明顺序另存在 Config。即使同名且布局表相等，也不能按新键序读取旧表。
        if in_key && before.order.get(a) != after.order.get(b) {
            return Err(mismatch());
        }
        match (&before.layouts[a], &after.layouts[b]) {
            (Layout::Record(old), Layout::Record(new))
                if old.len() == new.len()
                    && old.variants() == new.variants()
                    && (!in_key || old.keys().eq(new.keys())) =>
            {
                for (name, ty) in old {
                    let target = new.get(name).ok_or_else(mismatch)?;
                    pending.push((ty, target, in_key));
                }
            }
            (Layout::Sum(old), Layout::Sum(new)) if old.keys().eq(new.keys()) => {
                for (name, ty) in old {
                    pending.push((ty, &new[name], in_key));
                }
            }
            (Layout::Map(k, v), Layout::Map(key, value)) => {
                pending.push((k, key, true));
                pending.push((v, value, in_key));
            }
            (Layout::Array(old), Layout::Array(new)) => pending.push((old, new, in_key)),
            (Layout::FixedArray(old, n), Layout::FixedArray(new, m)) if n == m => {
                pending.push((old, new, in_key))
            }
            // 末尾增减不改变共有编号的次序。另按旧值检查删除和同名异源。
            (Layout::RegistryId(prior), Layout::RegistryId(current))
                if a == b && (current.starts_with(prior) || prior.starts_with(current)) => {}
            (old, new) if a == b && old == new => {}
            _ => return Err(mismatch()),
        }
    }
    Ok(())
}

fn validate_converter<'a>(
    old: &Loaded,
    next: &'a Loaded,
    entry: &str,
    from: &str,
    to: &str,
) -> Result<&'a str, Error> {
    let program = &next.program;
    let signature = next
        .value_entry(entry, false)
        .map(|region| &region.header.signature)
        .ok_or_else(|| blocked(format!("迁移入口 {entry} 必须是独立的按值函数")))?;
    let [(_, Ty::Value(input))] = &signature.params[..] else {
        return Err(blocked(format!("迁移函数 {entry} 需要一个按值参数")));
    };
    if signature.result != to {
        return Err(blocked(format!(
            "迁移函数 {entry} 需要旧布局 {from} → 新布局 {to}"
        )));
    }
    check_input(old, next, from, input)
        .map_err(|reason| blocked(format!("迁移函数 {entry}：{reason}")))?;
    // 按实际织入的同步调用图审查，包括包装层与函数值分派。
    let mut pending = vec![entry];
    let mut seen = BTreeSet::new();
    while let Some(target) = pending.pop() {
        if !seen.insert(target) {
            continue;
        }
        let region = &program.regions[target];
        for step in &region.steps {
            match &step.op {
                Op::Call(_, id, _) => pending.push(id),
                Op::Next(..) => pending.push(region.header.lower.as_ref().unwrap()),
                Op::ExternCall(..)
                | Op::Resource(..)
                | Op::Component(..)
                | Op::Yield
                | Op::Start(..)
                | Op::Schedule(..)
                | Op::Emit(..)
                | Op::Events(..)
                | Op::OpenInputs(..)
                | Op::Snapshot(..)
                | Op::Spawn(..)
                | Op::Destroy(..)
                | Op::Attach(..)
                | Op::Install(..)
                | Op::Detach(..)
                | Op::DetachEntity(..)
                | Op::EntityComponent(..)
                | Op::Open(..)
                | Op::OpenQuery(..)
                | Op::OpenEntities(..)
                | Op::ProbeComponent(..)
                | Op::ProbeComponentPlace(..)
                | Op::Builtin(
                    _,
                    Builtin::Print
                    | Builtin::SaveSlot
                    | Builtin::IssueTicket
                    | Builtin::WriteSave
                    | Builtin::FillCell
                    | Builtin::PanelText,
                    ..,
                ) => {
                    return Err(blocked(format!(
                        "迁移禁止执行 {target}@{} 的外部或状态操作",
                        step.site
                    )));
                }
                _ => {}
            }
        }
    }
    Ok(input)
}

impl Loaded {
    /// 转换在候选的隔离会话中执行。采用失败时线上程序和工程可能都与故障位置不同。
    pub fn migration_fault(&self, entry: &str, site: &Site, kind: Fault) -> Error {
        let mut message = format!("迁移 {entry} 在 {site} 故障：{kind:?}");
        if let Some(project) = &self.diagnostic_sources {
            message.push_str(&format!(
                "，候选程序 {}，工程修订 {}",
                project.version(),
                project.revision()
            ));
            if let Some((loc, _, _)) = project.fault_site(&site.node) {
                message.push_str(&format!("，{}:{}:{}", loc.file, loc.line, loc.col));
            }
        }
        Error::Failed(message)
    }
}

/// 首次实际转换时才检查并装载程序。纯函数在批内复用隔离会话，每次独立计量。
fn reference_runner(next: &Loaded) -> impl FnMut(&str, &Value) -> Result<Value, Error> + '_ {
    let program = &next.program;
    let mut isolated = None;
    move |entry, value| {
        let session = match &mut isolated {
            Some(session) => session,
            None => isolated.insert(Session::new(program).map_err(Error::Failed)?),
        };
        let meter = FrameMeter {
            budget: program.config.budget,
            fuel: program.config.fuel,
        };
        session
            .root_values(entry, std::slice::from_ref(value), 0, false, meter)
            .map_err(Error::Failed)?
            .map_err(|fault| next.migration_fault(entry, &fault.site, fault.kind))?
            .ok_or_else(|| Error::Failed(format!("迁移 {entry} 挂起")))
    }
}
