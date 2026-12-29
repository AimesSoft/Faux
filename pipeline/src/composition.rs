use crate::link::{Check, Linked, key};
use faux::core::*;
use std::collections::BTreeSet;

fn binding(name: &str) -> Check<()> {
    if name.is_empty() || name.starts_with('$') || name.contains('.') {
        Err(format!("槽身份不合法：{name}"))
    } else { Ok(()) }
}

fn valid_type(ty: &Ty) -> Check<()> {
    match ty {
        Ty::Prim { name } if name == "args" => Err("实参包必须列出各项".into()),
        Ty::App { head, arg } => { valid_type(head)?; valid_type(arg) }
        Ty::Assoc { of, .. } => valid_type(of),
        Ty::Const { ty, .. } => valid_type(ty),
        Ty::Args { slots } => slots.iter().try_for_each(|slot| { binding(&slot.key)?; valid_type(&slot.ty) }),
        Ty::Fn(function) => {
            if function.effects.suspend { return Err("函数值不能让出".into()); }
            function.params.iter().try_for_each(|param| valid_type(&param.ty))?;
            valid_type(&function.result)
        }
        _ => Ok(()),
    }
}

fn slot(item: &Slot) -> Check<()> { binding(&item.key)?; valid_type(&item.ty) }

pub(crate) fn interface(api: &Interface) -> Check<()> {
    patch_interface(api, None)
}

fn patch_interface(api: &Interface, owner: Option<&Patch>) -> Check<()> {
    valid_type(&api.result)?;
    api.params.iter().try_for_each(slot)?;
    for capture in &api.captures {
        // 后置通知和映射的结果是其体内唯一可捕获的合成槽。
        if capture.key == "$result" && owner.is_some_and(|patch| {
            matches!(patch.advice, Advice::After | Advice::Map) && capture.ty == patch.api.result
                && capture.mode == Mode::Ref && capture.default_root.is_none()
        }) {
            valid_type(&capture.ty)?;
        } else {
            slot(capture)?;
        }
    }
    Ok(())
}

fn pack(linked: &Linked, plan: &Plan) -> Check<Ty> {
    if let PlanTarget::Method { method } = &plan.target {
        let mut api = linked.method_api(method)?;
        if !plan.types.is_empty() || !api.params.iter().map(|slot| &slot.key).eq(plan.slots.iter().map(|(name, _)| name)) {
            return Err("接口实参包的参数顺序或类型实参不符".into());
        }
        for slot in &mut api.params { linked.project(&mut slot.ty)?; }
        return Ok(Ty::Args { slots: api.params.into_iter().map(|slot| ArgSlot { key: slot.key, ty: slot.ty, mode: slot.mode }).collect() });
    }
    let (decl, actuals) = linked.call_target(plan)?;
    if decl.generics.len() != actuals.len() || !decl.api.params.iter().map(|slot| &slot.key).eq(plan.slots.iter().map(|(name, _)| name)) {
        return Err("实参包的参数顺序或类型实参不符".into());
    }
    let types = decl.generics.iter().map(|generic| generic.name().to_owned()).zip(actuals).collect();
    Ok(Ty::Args { slots: decl.api.params.iter().map(|slot| {
        let mut ty = slot.ty.clone();
        crate::lower::instantiate(&mut ty, &types);
        linked.project(&mut ty)?;
        Ok(ArgSlot { key: slot.key.clone(), mode: slot.mode.clone(), ty })
    }).collect::<Check<_>>()? })
}

pub(crate) fn names(pattern: &Pattern, bound: &mut BTreeSet<String>) -> Check<()> {
    match pattern {
        Pattern::Bind { slot } => {
            binding(slot)?;
            if !bound.insert(slot.clone()) { return Err("模式绑定重复".into()); }
        }
        Pattern::Tag { payload, .. } | Pattern::Tuple { items: payload } => {
            for item in payload { names(item, bound)?; }
        }
        _ => (),
    }
    Ok(())
}

fn case(linked: &Linked, pattern: &Pattern, ty: &Ty) -> Check<()> {
    let nested = |patterns: &[Pattern], types: Vec<&Ty>| -> Check<()> {
        if patterns.len() != types.len() { return Err("模式负载项数不符".into()); }
        for (item, ty) in patterns.iter().zip(types) { case(linked, item, ty)?; }
        Ok(())
    };
    match pattern {
        Pattern::Bind { .. } | Pattern::Any => Ok(()),
        Pattern::Tuple { items } => nested(items, crate::lower::tuple_items(ty).ok_or("模式要求元组")?),
        Pattern::Tag { name, payload } => {
            let Ty::Named { id } = ty else { return Err("变体模式要求枚举".into()); };
            let member = linked.decls.get(&key(id)).filter(|decl| decl.kind == Kind::Variant)
                .and_then(|decl| decl.members.iter().find(|member| member.name == *name)).ok_or_else(|| format!("变体不存在：{name}"))?;
            if payload.len() == 1 { return case(linked, &payload[0], &member.ty); }
            if payload.is_empty() && matches!(&member.ty, Ty::Prim { name } if name == "unit") { return Ok(()); }
            nested(payload, crate::lower::tuple_items(&member.ty).ok_or("模式负载项数不符")?)
        }
        Pattern::Literal { value } => {
            let matches = match ty {
                Ty::Prim { name } => match name.as_str() {
                    "bool" => value.is_boolean(), "Text" | "text" => value.is_string(),
                    "f32" | "f64" | "fix" => value.is_number(),
                    "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" => value.is_i64() || value.is_u64(),
                    _ => false,
                },
                Ty::App { head, .. } => value.is_null() && matches!(&**head, Ty::Prim {name} if name == "optional"),
                _ => false,
            };
            if matches { Ok(()) } else { Err("字面模式与被匹配值的类型不符".into()) }
        }
    }
}

fn static_place(nodes: &[Node], root: &str) -> Check<Option<Vec<String>>> {
    let mut current = crate::stage::node(nodes, root)?;
    let mut fields = vec![];
    let mut visited = BTreeSet::new();
    let mut path = loop {
        if !visited.insert(&current.key) { return Err("位置投影有环".into()); }
        match &current.op {
            Op::LocalPos { slot } => break vec!["slot".into(), slot.clone()],
            Op::Resource { id, .. } => break vec!["resource".into(), key(id)],
            Op::Field { name } => {
                fields.push(name.clone());
                let [parent] = current.edges.as_slice() else { return Err("字段投影缺唯一来源".into()); };
                current = crate::stage::node(nodes, &parent.child)?;
            }
            _ => return Ok(None),
        }
    };
    path.extend(fields.into_iter().rev());
    Ok(Some(path))
}

fn disjoint(nodes: &[Node], node: &Node, children: impl IntoIterator<Item=usize>) -> Check<()> {
    let mut paths = Vec::<Vec<String>>::new();
    for index in children {
        let edge = node.edges.get(index).ok_or("可写实参缺少来源")?;
        let Some(path) = static_place(nodes, &edge.child)? else { continue };
        if paths.iter().any(|other| path.starts_with(other) || other.starts_with(&path)) {
            return Err(format!("{}#{}：可写实参位置重叠", node.site.pkg, node.key));
        }
        paths.push(path);
    }
    Ok(())
}

fn signature<'a>(nodes: &'a [Node], call: &Node) -> Check<&'a FunctionType> {
    let callee = &call.edges.first().ok_or("函数值调用缺目标")?.child;
    let Ty::Fn(signature) = &crate::stage::node(nodes, callee)?.ty else { return Err("调用目标不是函数值".into()) };
    if signature.params.len() + 1 != call.edges.len() || *signature.result != call.ty {
        return Err("函数值调用签名不符".into());
    }
    Ok(signature)
}

fn tree(linked: &Linked, nodes: &[Node]) -> Check<()> {
    for node in nodes {
        valid_type(&node.ty)?;
        match &node.op {
            Op::Arguments { plan } if node.ty != pack(linked, plan)? => return Err("实参包类型不符".into()),
            Op::Arguments { plan } => {
                let Ty::Args { slots } = &node.ty else { unreachable!("实参包类型已经检查") };
                let mut positions = vec![];
                for (slot, (_, origin)) in slots.iter().zip(&plan.slots) {
                    if slot.mode != Mode::Inout { continue; }
                    match origin {
                        Origin::Receiver => positions.push(0),
                        Origin::Arg { index } => positions.push(usize::try_from(*index).ok().and_then(|index| index.checked_add(usize::from(plan.receiver))).ok_or("实参序号越界")?),
                        Origin::DefaultValue => (),
                    }
                }
                disjoint(nodes, node, positions)?;
            }
            Op::Apply { plan } | Op::Start { plan } | Op::Schedule { plan } => {
                let edge = match (&node.op, node.edges.as_slice()) {
                    (Op::Schedule { .. }, [_, edge]) | (Op::Apply { .. } | Op::Start { .. }, [edge]) => edge,
                    _ => return Err("施用的子节点数量不符".into()),
                };
                if crate::stage::node(nodes, &edge.child)?.ty != pack(linked, plan)? { return Err("施用的实参包类型不符".into()); }
            }
            Op::CallFn => {
                let signature = signature(nodes, node)?;
                disjoint(nodes, node, signature.params.iter().enumerate()
                    .filter_map(|(i, param)| (param.mode == Mode::Inout).then_some(i + 1)))?;
            }
            Op::Bind { slot: item } | Op::Alias { slot: item } => slot(item)?,
            Op::AdvanceRow { pattern, slots } => { names(pattern, &mut BTreeSet::new())?; slots.iter().try_for_each(slot)?; }
            Op::MatchOn { patterns } => { for pattern in patterns { names(pattern, &mut BTreeSet::new())?; } }
            Op::Conditions { checks } => for check in checks { match check {
                Condition::Probe { slot: item } => slot(item)?, Condition::Present { pattern } => names(pattern, &mut BTreeSet::new())?, _ => (),
            } },
            _ => (),
        }
    }
    Ok(())
}

fn linear_binding(body: &Body) -> Check<bool> {
    const ZERO: u8 = 1;
    const ONE: u8 = 2;
    const MANY: u8 = 4;
    fn flow(body: &Body, key: &str, incoming: u8, exits: &mut u8, loops: &mut Vec<(u8, u8)>) -> Check<u8> {
        if incoming == 0 { return Ok(0); }
        let node = crate::stage::node(&body.nodes, key)?;
        let edges = &node.edges;
        let child = |index: usize| -> Check<&Node> {
            crate::stage::node(&body.nodes, &edges.get(index).ok_or("通知节点缺子节点")?.child)
        };
        match &node.op {
            Op::Branch => {
                let test = child(0)?;
                let counts = flow(body, &test.key, incoming, exits, loops)?;
                let yes = if test.op == (Op::Lit { v: false.into() }) { 0 } else { flow(body, &child(1)?.key, counts, exits, loops)? };
                let no = if test.op == (Op::Lit { v: true.into() }) { 0 } else { flow(body, &child(2)?.key, counts, exits, loops)? };
                return Ok(yes | no);
            }
            Op::Conditions { checks } => {
                let mut counts = incoming;
                let mut missed = 0;
                for index in 0..checks.len() {
                    let test = child(index)?;
                    counts = flow(body, &test.key, counts, exits, loops)?;
                    if test.op != (Op::Lit { v: true.into() }) { missed |= counts; }
                    if test.op == (Op::Lit { v: false.into() }) { counts = 0; }
                }
                return Ok(flow(body, &child(checks.len())?.key, counts, exits, loops)?
                    | flow(body, &child(checks.len() + 1)?.key, missed, exits, loops)?);
            }
            Op::MatchOn { .. } => {
                let counts = flow(body, &child(0)?.key, incoming, exits, loops)?;
                let mut branches = 0;
                for edge in &edges[1..] { branches |= flow(body, &edge.child, counts, exits, loops)?; }
                return Ok(branches);
            }
            Op::Loop => {
                let mut pending = incoming;
                let mut seen = 0;
                let mut result = 0;
                let inner = child(0)?;
                while pending != 0 {
                    seen |= pending;
                    loops.push((0, 0));
                    let normal = flow(body, &inner.key, pending, exits, loops)?;
                    let (broken, continued) = loops.pop().unwrap();
                    result |= broken;
                    pending = (normal | continued) & !seen;
                }
                return Ok(result);
            }
            Op::Brk { depth } | Op::Cont { depth } => {
                let index = loops.len().checked_sub(1 + *depth as usize).ok_or("循环出口越界")?;
                let (broken, continued) = &mut loops[index];
                if matches!(node.op, Op::Brk { .. }) { *broken |= incoming; } else { *continued |= incoming; }
                return Ok(0);
            }
            Op::AdvanceRow { pattern, .. } => {
                let counts = flow(body, &child(0)?.key, incoming, exits, loops)?;
                return Ok(flow(body, &child(1)?.key, counts, exits, loops)?
                    | flow(body, &child(2)?.key, counts, exits, loops)?
                    | if matches!(pattern, Pattern::Any | Pattern::Bind { .. }) { 0 } else { counts });
            }
            Op::DeferScope { .. } => {
                let mut pending = vec![child(1)?.key.as_str()];
                while let Some(key) = pending.pop() {
                    let nested = crate::stage::node(&body.nodes, key)?;
                    if matches!(nested.op, Op::Next { .. }) { *exits |= MANY; }
                    pending.extend(nested.edges.iter().map(|edge| edge.child.as_str()));
                }
                return flow(body, &child(0)?.key, incoming, exits, loops);
            }
            Op::Miss => return Ok(0),
            _ => {}
        }
        let mut counts = incoming;
        for edge in edges { counts = flow(body, &edge.child, counts, exits, loops)?; }
        if matches!(node.op, Op::Next { .. }) {
            if counts & (ONE | MANY) != 0 { *exits |= MANY; }
            counts = ((counts & ZERO) << 1) | (*exits & MANY);
        } else if node.op == Op::Ret {
            *exits |= counts;
            counts = 0;
        }
        Ok(counts)
    }
    let mut exits = 0;
    let fallthrough = flow(body, &body.root, ZERO, &mut exits, &mut Vec::new())?;
    Ok((exits | fallthrough) & (ZERO | MANY) == 0)
}

pub fn check(linked: &Linked, artifacts: &[Artifact]) -> Check<()> {
    for import in artifacts.iter().flat_map(|artifact| &artifact.imports) {
        let owner = linked.patches.iter().find(|patch| patch.id == import.target);
        patch_interface(&import.api, owner)?;
    }
    for decl in linked.decls.values() {
        interface(&decl.api)?;
        tree(linked, &decl.default_nodes)?;
        if let Some(body) = &decl.body { tree(linked, &body.nodes)?; }
        for member in &decl.members {
            if let Some(api) = &member.api { interface(api)?; }
            valid_type(&member.ty)?;
            if let Some(fallback) = &member.fallback_tree {
                fallback.payload.iter().flatten().try_for_each(slot)?;
                tree(linked, &fallback.body.nodes)?;
            }
        }
    }
    for patch in &linked.patches {
        let clause = linked.patches.iter().find(|other| other.id == patch.target.decl);
        patch_interface(&patch.api, clause)?;
        if matches!(patch.advice, Advice::Add { .. } | Advice::Scale { .. } | Advice::AtLeast { .. } | Advice::AtMost { .. }) {
            if let Some(body) = &patch.body && (Some(&body.root) != patch.when.as_ref()
                || crate::link::guard_nodes(patch)?.len() != body.nodes.len()) {
                return Err("调整通知不能带函数体".into());
            }
            crate::lower::adjustments(&[patch]).map_err(|error| format!("{}：{error}", key(&patch.id)))?;
        }
        if matches!(patch.advice, Advice::Computed { .. }) {
            let body = patch.body.as_ref().ok_or("调整通知缺少常量表达式")?;
            let guard = crate::link::guard_nodes(patch)?;
            if linked.patches.iter().any(|other| other.target.decl == patch.id && !guard.contains(other.target.key.as_str())) {
                return Err("调整量只能修订为常量表达式，不能织入运行时通知".into());
            }
            let mut seen = BTreeSet::new();
            let mut pending = vec![body.root.as_str()];
            while let Some(id) = pending.pop() {
                if !seen.insert(id) { return Err("调整量不是独立的表达式树".into()); }
                let node = crate::stage::node(&body.nodes, id)?;
                let number = crate::lower::number(&node.ty).ok_or("调整量要求数值类型")?;
                if node.ty != patch.api.result { return Err("调整量类型不符".into()); }
                match (&node.op, node.edges.len()) {
                    (Op::Lit { v }, 0) if number.from_literal(v).is_some() => (),
                    (Op::Constant { id }, 0) if id == &patch.target.decl =>
                        return Err(format!("{} 的调整量依赖其自身调整的常量", key(&patch.id))),
                    (Op::Constant { id }, 0) if linked.decls.get(&key(id))
                        .is_some_and(|d| d.kind == Kind::Constant && d.api.result == node.ty) => (),
                    (Op::Binary { name }, 2) if matches!(name.as_str(), "add" | "sub" | "mul" | "div") => (),
                    _ => return Err(format!("{} 的调整量不是常量表达式", key(&patch.id))),
                }
                pending.extend(node.edges.iter().map(|edge| edge.child.as_str()));
            }
            if !seen.is_disjoint(&guard) || seen.len() + guard.len() != body.nodes.len() {
                return Err("调整量与条件重叠或有多余节点".into());
            }
        }
        if let Some(body) = &patch.body {
            tree(linked, &body.nodes)?;
            for node in &body.nodes {
                if let Op::Next { replace } = &node.op {
                    let mut seen = BTreeSet::new();
                    let mut positions = vec![];
                    if replace.len() != node.edges.len() { return Err("下层替换数量不符".into()); }
                    for (index, (name, edge)) in replace.iter().zip(&node.edges).enumerate() {
                        let param = patch.api.params.iter().find(|slot| &slot.key == name).ok_or("下层替换参数不存在")?;
                        let source = crate::stage::node(&body.nodes, &edge.child)?;
                        if !seen.insert(name) || source.ty != param.ty { return Err("下层替换重复或类型不符".into()); }
                        if param.mode == Mode::Inout { positions.push(index); }
                        if param.mode == Mode::Own && (edge.r#use != Use::Consume || source.access != Access::Write ||
                            !matches!(&source.op, Op::LocalPos { slot } if !slot.starts_with("host."))) {
                            return Err(format!("{}#{}：移交 {name} 需要消耗整个拥有槽", key(&patch.id), node.key));
                        }
                        if edge.r#use == Use::Consume && param.mode != Mode::Own { return Err("下层非拥有参数不能消耗槽".into()); }
                    }
                    disjoint(&body.nodes, node, positions)?;
                }
            }
            for param in patch.api.params.iter().filter(|param| param.mode == Mode::Own) { crate::ownership::check(patch, body, param)?; }
            crate::ownership::check_locals(patch, body)?;
        }
        if patch.target.key == "$entry" { continue; }
        let host = linked.decls.get(&key(&patch.target.decl));
        let (nodes, anchor) = host.into_iter().flat_map(|decl| {
                std::iter::once(decl.default_nodes.as_slice())
                    .chain(decl.body.iter().map(|body| body.nodes.as_slice()))
            }).chain(clause.and_then(|p| p.body.as_ref()).map(|body| body.nodes.as_slice()))
            .find_map(|nodes| nodes.iter().find(|node| node.key == patch.target.key)
                .map(|node| (nodes, node)))
            .ok_or("锚点不存在")?;
        if matches!(anchor.op, Op::Bind { .. } | Op::Alias { .. }) {
            if patch.api.result != (Ty::Prim { name: "unit".into() }) || !patch.api.params.is_empty() {
                return Err("绑定整句锚点没有参数或结果".into());
            }
            if patch.advice == Advice::Around {
                let body = patch.body.as_ref().ok_or("绑定整句的包围通知缺少通知体")?;
                if !linear_binding(body)? {
                    return Err("绑定整句的包围通知必须恰好执行一次 `next()`".into());
                }
            } else if !matches!(patch.advice, Advice::Before | Advice::After) {
                return Err("绑定整句锚点只接受前后通知或恰好执行一次 `next()` 的包围通知".into());
            }
        } else if matches!(anchor.op, Op::Mark { .. }) {
            // Mark 的内部值可能是 return 交给函数的值。整句本身只交出 unit。
            if patch.api.result != (Ty::Prim { name: "unit".into() }) || !patch.api.params.is_empty()
                || !matches!(patch.advice, Advice::Before | Advice::After | Advice::Around | Advice::Replace) {
                return Err("语句锚点没有参数或结果".into());
            }
        } else if patch.api.result != anchor.ty { return Err("补丁结果与锚点类型不同".into()); }
        if anchor.op == Op::CallFn && patch.api.params != signature(nodes, anchor)?.call_slots() {
            return Err("补丁参数与函数值调用签名不同".into());
        }
        if let Advice::Replace = patch.advice {
            let body = patch.body.as_ref().ok_or("替换缺少补丁体")?;
            if crate::stage::node(&body.nodes, &body.root)?.ty != patch.api.result { return Err("替换体与锚点类型不同".into()); }
        }
        if let Advice::ExtraCase { pattern } = &patch.advice {
            if !matches!(anchor.op, Op::MatchOn { .. }) { return Err("新增分支的目标不是匹配".into()); }
            let subject = anchor.edges.first().ok_or("匹配缺被检查值")?;
            names(pattern, &mut BTreeSet::new())?;
            case(linked, pattern, &crate::stage::node(nodes, &subject.child)?.ty)?;
        }
    }
    Ok(())
}
