//! 新写的行列或节点号先在整批原文中选中一次，再通过两棵语法树的对应
//! 送入候选。原文中的坐标可以重合，不能把坐标表反查当成词法绑定。
use super::super::{Input, correspondence, positions::Ids};
use crate::link::{Check, key};
use crate::release::{Release, Syntax};
use faux::{
    ast::{DeclKind::Patch, NodeId, Site},
    core::Id,
    lexer::Pos,
};
use std::collections::{BTreeMap, BTreeSet};

pub(in crate::release) struct Draft<'a> {
    pub(in crate::release) order: &'a [String],
    pub(in crate::release) hosts: usize,
    pub(super) files: &'a [Input],
    pub(super) fresh: BTreeSet<Id>,
}

type Targets = BTreeMap<Id, (usize, NodeId)>;

struct Projection {
    nodes: Ids,
    positions: BTreeMap<NodeId, Pos>,
}

impl Projection {
    fn apply(&self, site: &mut Site, from: NodeId) -> Option<NodeId> {
        let to = *self.nodes.get(&from)?;
        match site {
            Site::Node { id, .. } => *id = to,
            Site::Position(pos) => *pos = *self.positions.get(&to)?,
            _ => return None,
        }
        Some(to)
    }
}

impl Draft<'_> {
    pub(in crate::release) fn bind(&self, base: &Release, files: &mut [Syntax]) -> Check<Targets> {
        if self.fresh.is_empty() {
            return Ok(Targets::new());
        }
        // 清单后的模块是派生时补入的依赖和显式追加项，没有待解析的草稿。
        let mut raw = self
            .files
            .iter()
            .map(|input| (input.path.clone(), input.parsed.0.clone()))
            .chain(files[self.files.len()..].iter().cloned())
            .collect::<Vec<_>>();
        let resolve = |files| {
            faux::resolve_explicit_syntax(files)
                .map(|(program, _)| program)
                .map_err(|errors| errors.join("\n"))
        };
        // 登记和声明形式展开所得的节点也可能是目标。
        let physical = resolve(raw.clone())?;
        let logical = resolve(files.to_vec())?;
        let mut maps = BTreeMap::new();
        let mapping = |host: usize| -> Check<_> {
            let physical = &physical.files[host].1;
            let logical = &logical.files[host].1;
            let nodes = correspondence(physical, logical)?;
            let inverse = nodes.iter().map(|(&a, &b)| (b, a)).collect();
            Ok((
                Projection {
                    nodes: inverse,
                    positions: faux::selector_positions(physical),
                },
                Projection {
                    nodes,
                    positions: faux::selector_positions(logical),
                },
            ))
        };
        // 宿主在这一批也发生编辑时，先把仍有对应的旧位置换到当前原文，
        // 避免拿已经过期的行列号去检查无关的新补丁。旧绑定仍由派生复核。
        for (_, file) in &mut raw {
            for decl in &mut file.decls {
                let Patch(p) = &mut decl.kind else { continue };
                let id = Id::named(file.module.join("."), p.name.clone());
                if !self.fresh.contains(&id)
                    && let Some(&(at, old)) = base.position_sites.get(&id)
                    && let Some(host) = self
                        .order
                        .iter()
                        .position(|name| *name == base.modules()[at].pkg)
                    && let Ok((to_raw, _)) = maps.entry(host).or_insert_with(|| mapping(host))
                {
                    to_raw.apply(&mut p.site, old);
                }
            }
        }
        let (_, checked) = faux::emit_release_bindings(raw).map_err(|errors| errors.join("\n"))?;
        let mut expected = Targets::new();
        for (_, file) in files {
            for decl in &mut file.decls {
                let Patch(p) = &mut decl.kind else { continue };
                let id = Id::named(file.module.join("."), p.name.clone());
                if !self.fresh.contains(&id) {
                    continue;
                }
                let missing = || format!("补丁 {} 的草稿位置与候选语法不对应", key(&id));
                let &(host, selected) = checked.position_sites.get(&id).ok_or_else(missing)?;
                let (_, to_logical) = maps
                    .entry(host)
                    .or_insert_with(|| mapping(host))
                    .as_ref()
                    .map_err(|why| format!("{}：{why}", missing()))?;
                let node = to_logical
                    .apply(&mut p.site, selected)
                    .ok_or_else(missing)?;
                expected.insert(id, (host, node));
            }
        }
        Ok(expected)
    }
}
