//! 删除并同名重建模块不能把旧根或同名扩展字段隐式交给新声明。
use super::{Error, Instance, Migration, Plan, Revision};
use crate::{
    link::key,
    release::{Change, Release},
};
use faux::core::{Kind, Ty};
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
        Ty::Assoc { of, .. } => dependencies(of, names),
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
    owner: BTreeMap<String, String>,
    edges: BTreeMap<String, Vec<String>>,
}

impl Origins {
    fn new(release: &Release) -> Result<Self, Error> {
        let mut roots = BTreeSet::new();
        let mut owner = BTreeMap::new();
        let mut edges = BTreeMap::<String, Vec<String>>::new();
        let identities = release.source_identities().map_err(Error::Failed)?;
        for (module, origin) in release.modules().iter().zip(identities) {
            for (ordinal, decl) in module.decls.iter().enumerate() {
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
                owner.insert(name.clone(), format!("{origin}/{ordinal}"));
                if matches!(decl.kind, Kind::Resource | Kind::Component) {
                    roots.insert(name.clone());
                }
                let children = edges.entry(name).or_default();
                dependencies(&decl.api.result, children);
                for member in &decl.members {
                    dependencies(&member.ty, children);
                }
            }
            for (ordinal, extension) in module.extensions.iter().enumerate() {
                let target = key(&extension.target);
                for (i, member) in extension.members.iter().enumerate() {
                    let field = format!("{target}.{}", member.name);
                    edges.entry(target.clone()).or_default().push(field.clone());
                    owner.insert(field.clone(), format!("{origin}/ext{ordinal}/{i}"));
                    dependencies(&member.ty, edges.entry(field).or_default());
                }
            }
        }
        Ok(Self {
            roots,
            owner,
            edges,
        })
    }
}

impl Migration {
    /// 当目标不是简单追加时，按未织入定义的引入来源检查根以及全部可达成员。
    pub fn validate_origins(&self, old: &Release, next: &Release) -> Result<(), Error> {
        let before = Origins::new(old)?;
        let after = Origins::new(next)?;
        let replaced = self.replaced();
        for root in before.roots.intersection(&after.roots) {
            if replaced.contains(root) {
                continue;
            }
            let mut pending = vec![root];
            let mut visited = BTreeSet::new();
            while let Some(name) = pending.pop() {
                if !visited.insert(name) {
                    continue;
                }
                if let Some(origin) = before.owner.get(name)
                    && after.owner.get(name).is_some_and(|target| target != origin)
                {
                    return Err(Error::Blocked(vec![format!(
                        "{root} → {name} 同名异源，需要显式迁移或重建"
                    )]));
                }
                if let Some(children) = before.edges.get(name) {
                    pending.extend(children);
                }
            }
        }
        Ok(())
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

impl Instance<'_> {
    /// 用已固定的发布物和变更重新派生完整候选。允许同批撤销和引入多个模块。
    pub fn prepare_change<'r>(
        &self,
        base: &Release,
        change: &Change,
        next: &'r Revision,
        migration: Migration,
    ) -> Result<Plan<'r>, Error> {
        if self
            .current_release()
            .is_some_and(|r| r.version() != base.version())
            || self.revision.definition.hosts != base.hosts()
            || self.revision.modules() != base.modules()
        {
            return Err(Error::Conflict("实例的基础发布物不符".into()));
        }
        let target = base.derive(change).map_err(Error::Conflict)?;
        if (self.current_release().is_some() && next.release.is_none())
            || next
                .release
                .as_ref()
                .is_some_and(|r| r.version() != target.version())
            || target.modules() != next.modules()
            || target.hosts() != next.definition.hosts
        {
            return Err(Error::Conflict("目标版本与变更结果不符".into()));
        }
        migration.validate_origins(base, &target)?;
        Ok(self.plan(next, migration))
    }
}
