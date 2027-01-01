//! 删除并同名重建模块不能把旧根或同名扩展字段隐式交给新声明。
use super::{Error, Instance, Loaded, Migration, Plan, Revision};
use crate::{
    link::key,
    release::{Change, Release},
};
use faux::core::{Kind, Ty};
use faux_exec::reference::Event;
use std::collections::{BTreeMap, BTreeSet};

fn dependencies(ty: &Ty, names: &mut Vec<String>) {
    match ty {
        Ty::Named { id } => names.push(key(id)),
        Ty::App { head, arg } => {
            dependencies(head, names);
            dependencies(arg, names);
        }
        Ty::Args { slots } => {
            for slot in slots {
                dependencies(&slot.ty, names);
            }
        }
        Ty::Assoc { of, iface, .. } => {
            names.push(key(iface));
            dependencies(of, names);
        }
        Ty::Fn(signature) => {
            for param in &signature.params {
                dependencies(&param.ty, names);
            }
            dependencies(&signature.result, names);
        }
        _ => {}
    }
}

struct Origins {
    roots: BTreeSet<String>,
    // 字段地址 → 所属布局和字段名。
    fields: BTreeMap<String, (String, String)>,
    edges: BTreeMap<String, Vec<String>>,
}

impl Origins {
    fn new(release: &Release) -> Self {
        let mut roots = BTreeSet::new();
        let mut edges = BTreeMap::<String, Vec<String>>::new();
        let mut members = BTreeMap::new();
        for module in release.modules() {
            for decl in &module.decls {
                if !matches!(
                    decl.kind,
                    Kind::Resource
                        | Kind::Component
                        | Kind::Record
                        | Kind::UniqueRecord
                        | Kind::Variant
                        | Kind::Registry
                ) {
                    continue;
                }
                let name = key(&decl.id);
                if decl.kind == Kind::Component
                    || (decl.kind == Kind::Resource && decl.generics.is_empty())
                {
                    roots.insert(name.clone());
                }
                let fields = matches!(
                    decl.kind,
                    Kind::Record | Kind::UniqueRecord | Kind::Component
                );
                dependencies(&decl.api.result, edges.entry(name.clone()).or_default());
                for member in &decl.members {
                    // 字段可以单独增删，各有来源。
                    let owner = if fields {
                        let field = release.member_key(&name, &member.name);
                        edges.entry(name.clone()).or_default().push(field.clone());
                        members.insert(field.clone(), (name.clone(), member.name.clone()));
                        field
                    } else {
                        name.clone()
                    };
                    dependencies(&member.ty, edges.entry(owner).or_default());
                }
            }
            for extension in &module.extensions {
                let target = key(&extension.target);
                for member in &extension.members {
                    let field = release.member_key(&target, &member.name);
                    edges.entry(target.clone()).or_default().push(field.clone());
                    members.insert(field.clone(), (target.clone(), member.name.clone()));
                    dependencies(&member.ty, edges.entry(field).or_default());
                }
            }
        }
        // 模板本身没有存储。迁移操作按具体根寻址，根的身份同时依赖模板和
        // 实参声明。即使实参没有出现在值布局中，也决定这一份状态归谁所有。
        for (name, template) in release.root_templates.iter() {
            roots.insert(name.clone());
            let children = edges.entry(name.clone()).or_default();
            children.push(key(&template.declaration));
            dependencies(&template.argument, children);
            // T.Out 的具体声明可能既不在模板内也不在 T 内。
            dependencies(&template.result, children);
        }
        Self { roots, fields: members, edges }
    }

    /// 复用发布物已固定的引入身份。发射次序会受匿名函数和生成默认值影响。
    fn conflict(
        &self,
        migration: &Migration,
        old: &Release,
        next: &Release,
        root: &str,
    ) -> Option<String> {
        let mut pending = vec![root];
        let mut visited = BTreeSet::new();
        while let Some(name) = pending.pop() {
            if !visited.insert(name) {
                continue;
            }
            if let Some(before) = old.definition_origin(name) {
                // 删除成员后不再沿这条边传递身份。旧值是否允许丢弃由实际迁移检查，
                // 仍从其他成员可达的同名类型会沿对应路径单独核对。
                // 新增的同名方法会占用字段原来的地址，不是对字段的替换。
                let after = old
                    .address_in(next, name)
                    .and_then(|name| next.definition_origin(&name));
                if after.is_none() && !self.moved(migration, next, name) {
                    continue;
                }
                if after.is_some_and(|after| before != after) {
                    return Some(format!("{root} → {name} 同名异源"));
                }
            }
            if let Some(children) = self.edges.get(name) {
                pending.extend(children.iter().map(String::as_str));
            }
        }
        None
    }

    // 改名的字段和迁往别的类型的值仍沿用旧数据，要继续核对其中含有的类型。
    fn moved(&self, migration: &Migration, next: &Release, name: &str) -> bool {
        let relocated = |layout| {
            let target = migration.retained_target(layout);
            target.filter(|target| *target != layout)
        };
        let Some((layout, field)) = self.fields.get(name) else {
            return relocated(name).is_some();
        };
        if migration.drops_field(layout, field) {
            return false;
        }
        migration.field_target(layout, field).is_some()
            || relocated(layout).is_some_and(|target| {
                let field = next.member_key(target, field);
                next.definition_origin(&field).is_some()
            })
    }

    fn reachable<'a>(&'a self, root: &'a str) -> BTreeSet<&'a str> {
        let mut pending = vec![root];
        let mut visited = BTreeSet::new();
        while let Some(name) = pending.pop() {
            if visited.insert(name) {
                let children = self.edges.get(name).into_iter().flatten();
                pending.extend(children.map(String::as_str));
            }
        }
        visited
    }

    fn event_conflict(
        &self,
        migration: &Migration,
        old: &Release,
        next: &Release,
        ty: &str,
    ) -> Option<String> {
        if old.definition_origin(ty).is_some() && next.definition_origin(ty).is_none() {
            return Some(format!("已提交事件 {ty} 的声明已移除"));
        }
        self.conflict(migration, old, next, ty)
            .map(|why| format!("已提交事件 {why}"))
    }
}

impl Migration {
    /// 当目标不是简单追加时，按未织入定义的引入来源检查根以及全部可达成员。
    pub fn validate_origins(&self, old: &Release, next: &Release) -> Result<(), Error> {
        let before = Origins::new(old);
        let after = Origins::new(next);
        let replaced = self.replaced();
        for root in before.roots.intersection(&after.roots) {
            if !replaced.contains(root)
                && let Some(why) = before.conflict(self, old, next, root)
            {
                let changes =
                    super::field_changes::describe(old, next, &before.reachable(root));
                return Err(Error::Blocked(vec![format!(
                    "{why}，需要显式迁移或重建{changes}"
                )]));
            }
        }
        Ok(())
    }

    /// 活动事件只有一段可见窗口。保留同源值，其他事件等旧程序按正常规则令其过期。
    pub fn event_blockers(
        &self,
        old: &Loaded,
        next: &Loaded,
        versions: Option<(&Release, &Release)>,
        events: &[Event],
    ) -> Vec<String> {
        if events.is_empty() {
            return vec![];
        }
        let mut blockers = vec![];
        let origins = versions.map(|(a, b)| (Origins::new(a), a, b));
        let mut checked = BTreeSet::new();
        for event in events {
            let ty = &event.layout;
            if !checked.insert(ty) {
                continue;
            }
            let conflict = match &origins {
                Some((graph, before, after)) => graph.event_conflict(self, before, after, ty),
                None => self.event_conflicts.get(ty).cloned(),
            };
            if let Some(why) = conflict {
                blockers.push(why);
            }
        }
        // 已经发布的事件即使没有旧闭包，也可能使用了即将撤下的扩展字段。
        // 先按候选布局检查，确保排空能推进，且根或组件转换故障不会掩盖阻塞者。
        let functions = old
            .program
            .config
            .layouts
            .keys()
            .any(|ty| ty.starts_with("$fn:"));
        for (i, event) in events.iter().enumerate() {
            let ty = &event.layout;
            let path = format!("已提交事件[{i}] {ty}");
            if functions
                && let Err(Error::Blocked(paths)) =
                    self.check_stored_value(old, Some(next), None, ty, &event.value, &path)
            {
                blockers.extend(paths);
                continue;
            }
            if let Err(Error::Blocked(paths)) =
                self.transfer(old, next, ty, ty, &event.value, &path)
            {
                blockers.extend(paths);
            }
        }
        blockers
    }
}

impl Revision {
    pub fn from_release(release: &Release) -> Result<Self, Error> {
        Self::load(
            super::Definition {
                modules: release.modules().to_vec(),
                hosts: release.hosts(),
            },
            Some(std::sync::Arc::new(release.clone())),
        )
    }
}

impl Release {
    /// 工程批次必须来自当前发布记录。即使执行语义相同，也不能重用另一份文件的偏移。
    pub fn check_project_target(&self, base: &Release, next: &Release) -> Result<(), Error> {
        let source = self
            .project_revision()
            .ok_or_else(|| Error::Conflict("实例没有源码工程".into()))?;
        if base.version() != self.version() || base.project_revision() != Some(source) {
            return Err(Error::Stale);
        }
        next.check_project_base(base).map_err(Error::Conflict)
    }
}

impl Instance<'_> {
    /// 由已核验的工程快照准备采用。正常的迁移与排空检查在预演和采用时仍会执行。
    pub fn prepare_project(
        &self,
        base: &Release,
        next: &Release,
        migration: Migration,
    ) -> Result<Plan<'static>, Error> {
        let current = self
            .current_release()
            .ok_or_else(|| Error::Conflict("实例没有完整发布物".into()))?;
        current.check_project_target(base, next)?;
        self.prepare_release(next, migration)
    }

    /// 显式选择完整归档，包括历史版本。按当前实例重新检查迁移并绑定采用计划。
    pub fn prepare_release(
        &self,
        next: &Release,
        migration: Migration,
    ) -> Result<Plan<'static>, Error> {
        let current = self
            .current_release()
            .ok_or_else(|| Error::Conflict("实例没有完整发布物".into()))?;
        let revision = Revision::from_release(next)?;
        let migration = migration.bind_origins(current, next)?;
        Ok(self.plan(&revision, migration).into_owned())
    }

    /// 用已固定的发布物和变更重新派生完整候选。允许同批撤销和引入多个模块。
    pub fn prepare_change<'r>(
        &self,
        base: &Release,
        change: &Change,
        next: &'r Revision,
        migration: Migration,
    ) -> Result<Plan<'r>, Error> {
        if self.current_release().and_then(Release::project_revision) != base.project_revision()
            || self
                .current_release()
                .is_some_and(|r| r.version() != base.version())
            || self.revision.definition.hosts != base.hosts()
            || self.revision.modules() != base.modules()
        {
            return Err(Error::Conflict("实例的基础发布物不符".into()));
        }
        let target = base.derive(change).map_err(Error::Conflict)?;
        if (self.current_release().is_some() && next.release.is_none())
            || next.release().and_then(Release::project_revision) != target.project_revision()
            || next
                .release()
                .is_some_and(|r| r.version() != target.version())
            || target.modules() != next.modules()
            || target.hosts() != next.definition.hosts
        {
            return Err(Error::Conflict("目标版本与变更结果不符".into()));
        }
        let mut migration = migration.bind_origins(base, &target)?;
        if self.current_release().is_none() {
            // 从模块装入的实例仅在此处拿到两版的来源。准备后旧工作仍能提交事件，
            // 需覆盖所有可能发出的类型。计划和分支只保留冲突，不固定完整历史。
            let mut emitted = BTreeSet::new();
            for region in self.revision.loaded.program.regions.values() {
                for step in &region.steps {
                    if let faux_exec::ir::Op::Emit(ty, _) = &step.op {
                        emitted.insert(ty);
                    }
                }
            }
            if !emitted.is_empty() {
                let origins = Origins::new(base);
                for ty in emitted {
                    let why = origins.event_conflict(&migration, base, &target, ty);
                    if let Some(why) = why {
                        migration.event_conflicts.insert(ty.clone(), why);
                    }
                }
            }
        }
        Ok(self.plan(next, migration))
    }
}
