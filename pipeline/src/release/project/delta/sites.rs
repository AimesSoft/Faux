//! 新写的行列或节点号只在已对应的声明内换算。单独的草稿还可能缺少同批
//! 的结构化修改，真正的选择和类型检查只在整批候选上执行。
use super::super::{
    Input,
    positions::{Ids, declaration_nodes},
};
use crate::link::{Check, key};
use crate::release::{Syntax, revision::Function};
use faux::{
    ast::{DeclKind::Patch, NodeId, Site},
    core::Id,
    lexer::Pos,
    resolve::{Resolution, Symbol},
};
use std::collections::{BTreeMap, BTreeSet};

pub(in crate::release) struct Draft<'a> {
    pub(in crate::release) order: &'a [String],
    pub(in crate::release) hosts: usize,
    pub(super) files: Vec<Input>,
    pub(super) fresh: BTreeSet<Id>,
    // 各模块草稿中新写的普通函数，按原文先后排列。
    pub(in crate::release) functions: BTreeMap<String, Vec<Function>>,
}

type Targets = BTreeMap<Id, (usize, BTreeSet<NodeId>)>;
type Positions = BTreeMap<NodeId, Pos>;

// 调用与被调者等多个语法节点可以共享起点。仅投影坐标和完整候选集，
// 不从中任挑一个。类型检查器须唯一命中，且结果必须属于投影前的请求。
fn project(
    site: &mut Site,
    nodes: &Ids,
    positions: &(Positions, Positions),
) -> Option<BTreeSet<NodeId>> {
    match site {
        Site::Node { id, .. } => {
            *id = *nodes.get(id)?;
            Some(BTreeSet::from([*id]))
        }
        Site::Position(pos) => {
            let mut candidates = BTreeSet::new();
            let mut target = None;
            for (old, &new) in nodes {
                if positions.0.get(old) == Some(pos) {
                    let &at = positions.1.get(&new)?;
                    if target.replace(at).is_some_and(|prior| prior != at) {
                        return None;
                    }
                    candidates.insert(new);
                }
            }
            *pos = target?;
            Some(candidates)
        }
        _ => None,
    }
}

fn targets(resolution: &Resolution) -> BTreeMap<Id, &Symbol> {
    resolution
        .patch_targets
        .iter()
        .map(|(location, target)| {
            let patch = &resolution.symbols[resolution.decl_syms[location].0];
            let owner = &resolution.symbols[target.0];
            (Id::named(patch.module.clone(), patch.name.clone()), owner)
        })
        .collect()
}

impl Draft<'_> {
    pub(in crate::release) fn bind(&self, files: &mut [Syntax]) -> Check<Targets> {
        if self.fresh.is_empty() {
            return Ok(Targets::new());
        }
        // 清单后的模块是派生时补入的依赖和显式追加项，没有待解析的草稿。
        let raw = self
            .files
            .iter()
            .map(|input| (input.path.clone(), input.parsed.0.clone()))
            .chain(files[self.files.len()..].iter().cloned())
            .collect::<Vec<_>>();
        // 原文只需能找到新选择器对应的声明。无关代码中暂时失效的名字
        // 可能由同批修订修复，候选仍完整重查所有名字和绑定。
        let physical = faux::expand_explicit_syntax(raw).map_err(|errors| errors.join("\n"))?;
        let raw_bindings = faux::resolve::resolve(&physical);
        let (logical, new_bindings) =
            faux::resolve_explicit_syntax(files.to_vec()).map_err(|errors| errors.join("\n"))?;
        let right = targets(&new_bindings);
        let mut owners = BTreeMap::new();
        let mut positions = BTreeMap::new();
        for (patch, a) in targets(&raw_bindings) {
            if self.fresh.contains(&patch)
                && let Some(b) = right.get(&patch)
                && a.file == b.file
                && a.module == b.module
                && a.name == b.name
                && a.kind == b.kind
            {
                positions.entry(a.file).or_insert_with(|| {
                    (
                        faux::selector_positions(&physical.files[a.file].1),
                        faux::selector_positions(&logical.files[b.file].1),
                    )
                });
                owners.insert(patch, (a.file, a.decl, b.decl));
            }
        }
        let mut maps = BTreeMap::new();
        let mut expected = Targets::new();
        for (_, file) in files {
            for decl in &mut file.decls {
                let Patch(p) = &mut decl.kind else { continue };
                let id = Id::named(file.module.join("."), p.name.clone());
                if !self.fresh.contains(&id) {
                    continue;
                }
                let missing = || format!("补丁 {} 的草稿位置与候选语法不对应", key(&id));
                let &(host, before, after) = owners.get(&id).ok_or_else(missing)?;
                let nodes = maps
                    .entry((host, before, after))
                    .or_insert_with(|| {
                        declaration_nodes(
                            &physical.files[host].1,
                            before,
                            &logical.files[host].1,
                            after,
                        )
                    })
                    .as_ref()
                    .map_err(|why| format!("{}：{why}", missing()))?;
                let selected =
                    project(&mut p.site, nodes, &positions[&host]).ok_or_else(missing)?;
                expected.insert(id, (host, selected));
            }
        }
        Ok(expected)
    }
}
