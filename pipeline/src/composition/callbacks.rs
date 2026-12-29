//! 函数值的运行布局不区分逃逸性。在降级之前检查每次读取的去向，
//! 包括由旧编译器单独发出的模块和调用点插入的通知。
use super::*;

fn borrowed(ty: &Ty) -> bool {
    matches!(ty, Ty::Fn(f) if !f.escaping)
}

fn local(node: &Node) -> Option<&str> {
    match &node.op {
        Op::Local { slot } | Op::LocalPos { slot } => Some(slot),
        _ => None,
    }
}

fn error(node: &Node, why: &str) -> String {
    format!(
        "{}:{}:{} #{}：不逃逸的函数值{why}",
        node.site.file, node.site.line, node.site.column, node.key
    )
}

fn forwarding(parent: &Node, input: usize) -> bool {
    let (Op::Arguments { plan }, Ty::Args { slots }) = (&parent.op, &parent.ty) else {
        return false;
    };
    let mut forwarded = false;
    for ((_, origin), slot) in plan.slots.iter().zip(slots) {
        let matches = match origin {
            Origin::Receiver => input == 0,
            Origin::Arg { index } => input
                .checked_sub(usize::from(plan.receiver))
                .is_some_and(|n| n as u64 == *index),
            Origin::DefaultValue => false,
        };
        if matches {
            if slot.mode != Mode::Val || !borrowed(&slot.ty) {
                return false;
            }
            forwarded = true;
        }
    }
    forwarded
}

pub(super) fn check(nodes: &[Node], api: Option<&Interface>, root: Option<&str>) -> Check<()> {
    let mut reads = std::collections::BTreeMap::new();
    for node in nodes {
        let Some(name) = local(node) else { continue };
        if !matches!(node.ty, Ty::Fn(_)) {
            continue;
        }
        if let Some(api) = api {
            let declaration = if let Some(field) = name.strip_prefix("host.") {
                Some(
                    api.captures
                        .iter()
                        .find(|s| s.key == field)
                        .ok_or_else(|| {
                            format!("{}#{}：未声明函数捕获 {name}", node.site.pkg, node.key)
                        })?,
                )
            } else {
                api.params.iter().find(|s| s.key == name)
            };
            if declaration.is_some_and(|s| s.ty != node.ty) {
                return Err(error(node, "读取时不能改变逃逸性"));
            }
        }
        if !borrowed(&node.ty) {
            continue;
        }
        if root == Some(&node.key)
            || root.is_none()
                && api.is_some_and(|api| {
                    api.params
                        .iter()
                        .any(|s| s.default_root.as_ref() == Some(&node.key))
                })
        {
            return Err(error(node, "不能作为结果返回"));
        }
        reads.insert(&node.key, node);
    }
    if reads.is_empty() {
        return Ok(());
    }

    let mut packs = BTreeSet::new();
    for node in nodes {
        for (input, edge) in node.edges.iter().enumerate() {
            let Some(read) = reads.get(&edge.child) else {
                continue;
            };
            match &node.op {
                Op::CallFn if input == 0 => (),
                Op::CallFn
                    if signature(nodes, node)?
                        .params
                        .get(input - 1)
                        .is_some_and(|p| p.mode == Mode::Val && borrowed(&p.ty)) =>
                {
                    ()
                }
                Op::Arguments { .. } if forwarding(node, input) => {
                    packs.insert(&node.key);
                }
                Op::Next { replace }
                    if replace.get(input).is_some_and(|name| {
                        api.is_some_and(|api| {
                            api.params
                                .iter()
                                .any(|p| &p.key == name && p.mode == Mode::Val && borrowed(&p.ty))
                        })
                    }) =>
                {
                    ()
                }
                _ => return Err(error(read, "只能调用或同步传给不逃逸的形参")),
            }
        }
    }
    if !packs.is_empty() {
        for node in nodes {
            if node.edges.iter().any(|edge| packs.contains(&edge.child))
                && !matches!(node.op, Op::Apply { .. })
            {
                return Err(error(node, "不能交给排队工作或保留实参包"));
            }
        }
    }
    Ok(())
}

// 此处的 next 继续入队，只有已在同一次入队中核验过的参数能照原样转发。
// 包住任务本身的入口则在工作开始后运行，不会再次入队。
fn queued_next(patch: &Patch) -> Check<()> {
    let Some(body) = &patch.body else {
        return Ok(());
    };
    for node in &body.nodes {
        if let Op::Next { .. } = node.op {
            for edge in &node.edges {
                let read = crate::stage::node(&body.nodes, &edge.child)?;
                if let Some(name) = local(read)
                    && borrowed(&read.ty)
                    && !patch.api.params.iter().any(|slot| slot.key == name)
                {
                    return Err(error(read, "不能通过 next 交给排队工作"));
                }
            }
        }
    }
    Ok(())
}

pub(super) fn accepts(param: &Slot, source: &Ty) -> bool {
    // 只有最外层的按值函数参数可以缩短寿命，嵌套的回调契约保持不变。
    param.ty == *source
        || matches!((&param.ty, source), (Ty::Fn(to), Ty::Fn(from))
        if param.mode == Mode::Val && !to.escaping && from.escaping
        && to.params == from.params && to.result == from.result && to.effects == from.effects)
}

// 旧模块与同一个基础版本号仍可由不同作者独立编译。对照当前宿主的声明和
// 具体调用所用的实参包，以免只按旧通知自己的接口判断回调的寿命。
pub(super) fn captures(patch: &Patch, owner: faux::lineage::Scope<'_>) -> Check<()> {
    for captured in &patch.api.captures {
        if matches!(captured.ty, Ty::Fn(_))
            && let Some(slot) = owner
                .api
                .params
                .iter()
                .chain(&owner.api.captures)
                .chain(owner.nodes().filter_map(|node| match &node.op {
                    Op::Bind { slot } | Op::Alias { slot } => Some(slot),
                    _ => None,
                }))
                .find(|s| s.key == captured.key)
            && slot.ty != captured.ty
        {
            return Err(format!(
                "{}：捕获 {} 的函数签名改变，不能沿用原有不逃逸约定",
                key(&patch.id),
                slot.key
            ));
        }
    }
    Ok(())
}

pub(super) fn call(patch: &Patch, nodes: &[Node], anchor: &Node) -> Check<()> {
    if matches!(anchor.op, Op::Start { .. } | Op::Schedule { .. }) {
        queued_next(patch)?;
    }
    if !matches!(
        anchor.op,
        Op::Apply { .. } | Op::Start { .. } | Op::Schedule { .. }
    ) {
        return Ok(());
    }
    let Some(edge) = anchor.edges.last() else {
        return Err("调用缺少实参".into());
    };
    let Ty::Args { slots } = &crate::stage::node(nodes, &edge.child)?.ty else {
        return Err("调用缺少实参包".into());
    };
    for param in &patch.api.params {
        if matches!(param.ty, Ty::Fn(_))
            && !slots
                .iter()
                .any(|s| s.key == param.key && s.ty == param.ty && s.mode == param.mode)
        {
            return Err(error(anchor, "的调用通知签名与实参包不符"));
        }
    }
    Ok(())
}
