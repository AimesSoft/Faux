//! 新写的行列或节点号只在已对应的声明内换算。单独的草稿还可能缺少同批
//! 的结构化修改，真正的选择和类型检查只在整批候选上执行。
use super::super::{
    Input,
    positions::{Ids, application_nodes, declaration_nodes},
    uses::position,
};
use crate::link::{Check, key};
use crate::release::{
    Release, Syntax,
    revision::{Function, Reshaped},
};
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
    // 模块的次序、范围或其中的声明有没有变化。没有变化时这批编辑不依赖草稿，草稿只用来给出行列。
    pub(in crate::release) changed: bool,
    pub(super) files: Vec<Input>,
    pub(super) fresh: BTreeSet<Id>,
    // 各模块草稿中新写的普通函数、方法和类型，按原文先后排列。
    pub(in crate::release) functions: BTreeMap<String, Vec<Function>>,
    // 各模块草稿中增删过字段的声明。
    pub(in crate::release) fields: BTreeMap<String, Vec<Reshaped>>,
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
    /// 候选 next 中的节点在草稿原文里的行列。
    pub(in crate::release) fn written_node(
        &self,
        next: &Release,
        module: &str,
        node: NodeId,
    ) -> Option<String> {
        let at = next.modules().iter().position(|m| m.pkg == module)?;
        let input = self.files.get(at)?;
        // 同批的结构化编辑可能改了别的声明，只对应节点所在的这一条声明或登记。
        let (syntax, parsed) = (&next.syntax()[at].1, &input.parsed);
        let decls = 0..syntax.decls.len().min(parsed.0.decls.len());
        let decls = decls.filter_map(|i| declaration_nodes(syntax, i, &parsed.0, i).ok());
        let applications = 0..syntax.applications.len();
        let applications =
            applications.filter_map(|i| application_nodes(syntax, &parsed.0, i).ok());
        let ids = decls
            .chain(applications)
            .find(|ids| ids.contains_key(&node))?;
        let range = parsed.1.nodes.get(ids.get(&node)?)?;
        Some(format!(
            "{}:{}",
            input.path,
            position(&input.text, range.start)
        ))
    }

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
        let from = (physical.files.as_slice(), &raw_bindings);
        let to = (logical.files.as_slice(), &new_bindings);
        carry(files, from, to, |id| self.fresh.contains(id))
    }
}

/// files 中 wanted 选中的行列和节点号按 from 写成，换算到 to 中的同一条声明。
fn carry(
    files: &mut [Syntax],
    from: (&[Syntax], &Resolution),
    to: (&[Syntax], &Resolution),
    wanted: impl Fn(&Id) -> bool,
) -> Check<Targets> {
    let right = targets(to.1);
    let mut owners = BTreeMap::new();
    let mut positions = BTreeMap::new();
    for (patch, a) in targets(from.1) {
        if wanted(&patch)
            && let Some(b) = right.get(&patch)
            && a.module == b.module
            && a.name == b.name
            && a.kind == b.kind
        {
            positions.entry(a.file).or_insert_with(|| {
                (
                    faux::selector_positions(&from.0[a.file].1),
                    faux::selector_positions(&to.0[b.file].1),
                )
            });
            owners.insert(patch, ((a.file, a.decl), (b.file, b.decl)));
        }
    }
    let mut maps = BTreeMap::new();
    let mut expected = Targets::new();
    for (_, file) in files {
        for decl in &mut file.decls {
            let Patch(p) = &mut decl.kind else { continue };
            let id = Id::named(file.module.join("."), p.name.clone());
            if !wanted(&id) {
                continue;
            }
            let missing = || format!("补丁 {} 的草稿位置与候选语法不对应", key(&id));
            let &(before, after) = owners.get(&id).ok_or_else(missing)?;
            let nodes = maps
                .entry((before, after))
                .or_insert_with(|| {
                    let (old, new) = (&from.0[before.0].1, &to.0[after.0].1);
                    declaration_nodes(old, before.1, new, after.1)
                })
                .as_ref()
                .map_err(|why| format!("{}：{why}", missing()))?;
            let selected =
                project(&mut p.site, nodes, &positions[&before.0]).ok_or_else(missing)?;
            expected.insert(id, (after.0, selected));
        }
    }
    Ok(expected)
}

/// 草稿没有改写的行列和节点号沿用归档选中的位置，不按草稿中的数字解释。单独编译草稿
/// 之前先换成那一处现在的行列或节点号。
pub(super) fn settle(base: &Release, raw: &mut [Syntax], fresh: &BTreeSet<Id>) -> Check<()> {
    let mut kept = BTreeMap::new();
    for (_, file) in base.syntax() {
        for decl in &file.decls {
            if let Patch(p) = &decl.kind {
                kept.insert(Id::named(file.module.join("."), p.name.clone()), &p.site);
            }
        }
    }
    let mut pending = BTreeSet::new();
    for (_, file) in raw.iter_mut() {
        for decl in &mut file.decls {
            let Patch(p) = &mut decl.kind else { continue };
            let id = Id::named(file.module.join("."), p.name.clone());
            if matches!(p.site, Site::Position(_) | Site::Node { .. }) && !fresh.contains(&id) {
                p.site = (*kept.get(&id).ok_or("沿用的选择器不在基础版中")?).clone();
                pending.insert(id);
            }
        }
    }
    if pending.is_empty() {
        return Ok(());
    }
    let (old, before) = faux::resolve_explicit_syntax(base.syntax().to_vec())
        .map_err(|errors| errors.join("\n"))?;
    let new = faux::expand_explicit_syntax(raw.to_vec()).map_err(|errors| errors.join("\n"))?;
    let after = faux::resolve::resolve(&new);
    let from = (old.files.as_slice(), &before);
    let to = (new.files.as_slice(), &after);
    carry(raw, from, to, |id| pending.contains(id)).map(|_| ())
}
