//! 先检查未织入的回退，再递归检查可能改变其出口的通知。
//! 包围通知可直接交回下层的值。其余出口必须直接构造更早的变体。
use crate::core::*;
use std::collections::{BTreeMap, BTreeSet};

pub fn check_fallback_exits<'a>(
    artifacts: &[Artifact],
    patches: impl IntoIterator<Item = &'a Patch>,
) -> Result<(), String> {
    let mut layers = BTreeMap::new();
    for patch in patches {
        if !matches!(patch.advice, Advice::Before | Advice::After) {
            layers
                .entry((&patch.target.decl, patch.target.key.as_str()))
                .or_insert_with(Vec::new)
                .push(patch);
        }
    }
    let mut tags = BTreeMap::new();
    let declared = artifacts
        .iter()
        .flat_map(|art| &art.decls)
        .filter(|decl| decl.kind == Kind::Variant)
        .map(|decl| (&decl.id, &decl.members));
    let extensions = artifacts
        .iter()
        .flat_map(|art| &art.extensions)
        .map(|ext| (&ext.target, &ext.members));
    for (target, members) in declared.chain(extensions) {
        let earlier = tags.entry(target).or_insert_with(BTreeSet::new);
        for member in members {
            if let Some(fallback) = &member.fallback_tree {
                exits(fallback, target, earlier, &layers).map_err(|_| {
                    format!(
                        "{}::{}.{} 回退的每个出口必须直接构造更早的变体",
                        target.pkg, target.name, member.name
                    )
                })?;
            }
            earlier.insert(member.name.as_str());
        }
    }
    Ok(())
}

fn exits<'a>(
    tree: &VariantFallback,
    target: &Id,
    earlier: &BTreeSet<&str>,
    layers: &BTreeMap<(&Id, &str), Vec<&'a Patch>>,
) -> Result<(), ()> {
    let mut bodies = vec![(&tree.decl, &tree.body, false)];
    let mut seen = BTreeSet::new();
    while let Some((owner, body, around)) = bodies.pop() {
        if !seen.insert(owner) {
            continue;
        }
        let nodes = body
            .nodes
            .iter()
            .map(|n| (n.key.as_str(), n))
            .collect::<BTreeMap<_, _>>();
        let mut visit = |key: &str| -> Result<(), ()> {
            for p in layers.get(&(owner, key)).into_iter().flatten() {
                bodies.push((
                    &p.id,
                    p.body.as_ref().ok_or(())?,
                    p.advice == Advice::Around,
                ));
            }
            Ok(())
        };
        visit("$entry")?;
        let mut pending = vec![body.root.as_str()];
        pending.extend(
            body.nodes
                .iter()
                .filter(|n| n.op == Op::Ret)
                .map(|n| n.key.as_str()),
        );
        let mut checked = BTreeSet::new();
        while let Some(key) = pending.pop() {
            if !checked.insert(key) {
                continue;
            }
            let node = nodes.get(key).ok_or(())?;
            visit(key)?;
            let mut exit = |index: usize| -> Result<(), ()> {
                pending.push(&node.edges.get(index).ok_or(())?.child);
                Ok(())
            };
            match &node.op {
                Op::Construct { form, names }
                    if form == "variant"
                        && matches!(&node.ty,Ty::Named{id} if id==target)
                        && matches!(names.as_slice(),[name] if earlier.contains(name.as_str())) =>
                {
                    ()
                }
                Op::Next { .. } if around => (),
                Op::Block | Op::Mark { .. } => exit(node.edges.len().checked_sub(1).ok_or(())?)?,
                Op::Bind { .. } | Op::Alias { .. } => exit(1)?,
                Op::Branch => {
                    exit(1)?;
                    exit(2)?
                }
                Op::Conditions { checks } => {
                    exit(checks.len())?;
                    exit(checks.len() + 1)?
                }
                Op::MatchOn { patterns } if !patterns.is_empty() => {
                    for arm in 1..=patterns.len() {
                        exit(arm)?
                    }
                }
                Op::Ret => exit(0)?,
                _ => return Err(()),
            }
        }
    }
    Ok(())
}
