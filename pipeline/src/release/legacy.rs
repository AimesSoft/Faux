//! 格式 1 曾将顺序通知的条件写成体末两个合成节点。
//! 从重新检查后的语法和类型图重建旧编码，只用于完整比较。
use super::*;
use faux::core::{Access, Advice, Edge, Source, Tick, Use};

pub(super) fn matches_guard_graph(release: &Release, stored: &[Artifact]) -> bool {
    if !release.modules().iter().any(|module| {
        module.patches.iter().any(|patch| {
            patch.when.is_some()
                && !matches!(patch.advice, Advice::ExtraCase { .. })
                && !patch.advice.is_adjustment()
        })
    }) {
        return false;
    }
    let mut prior = release.modules().to_vec();
    for (module, (path, file)) in prior.iter_mut().zip(release.syntax()) {
        let guards = file
            .decls
            .iter()
            .filter_map(|decl| {
                let ast::DeclKind::Patch(patch) = &decl.kind else {
                    return None;
                };
                Some((patch.name.as_str(), patch.when.as_ref()?.pos))
            })
            .collect::<BTreeMap<_, _>>();
        for patch in &mut module.patches {
            if matches!(patch.advice, Advice::ExtraCase { .. }) || patch.advice.is_adjustment() {
                continue;
            }
            let Some(test) = patch.when.take() else {
                continue;
            };
            let name = revision::clause(&patch.id.name).0;
            let Some(pos) = guards.get(name) else {
                return false;
            };
            let Some(body) = &mut patch.body else {
                return false;
            };
            let (op, tick) = match patch.advice {
                Advice::Replace | Advice::Around => {
                    patch.advice = Advice::Around;
                    (Op::Next { replace: vec![] }, Some(Tick::Next))
                }
                Advice::Map => (
                    Op::Local {
                        slot: "$result".into(),
                    },
                    None,
                ),
                Advice::Before | Advice::After => (Op::Block, None),
                _ => return false,
            };
            let Some(root) = body.nodes.iter().find(|n| n.key == body.root) else {
                return false;
            };
            let skip = Node {
                key: (body.nodes.len() + 1).to_string(),
                named: false,
                op,
                tick,
                ty: root.ty.clone(),
                access: Access::Value,
                edges: vec![],
                site: Source {
                    pkg: module.pkg.clone(),
                    file: path.clone(),
                    line: pos.line.into(),
                    column: pos.col.into(),
                },
            };
            let branch = Node {
                key: (body.nodes.len() + 2).to_string(),
                op: Op::Branch,
                tick: None,
                edges: [test, body.root.clone(), skip.key.clone()]
                    .map(|child| Edge {
                        child,
                        r#use: Use::Read,
                    })
                    .to_vec(),
                ..skip.clone()
            };
            body.root.clone_from(&branch.key);
            body.nodes.extend([skip, branch]);
        }
    }
    prior == stored
}
