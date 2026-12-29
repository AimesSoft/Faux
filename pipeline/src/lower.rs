use crate::{
    link::*,
    stage::{Tables, node},
};
use faux::core as c;
use faux_exec::number::{Number, NumericOp, Overflow};
use faux_exec::{abi::*, ir::*, key::{self as table_key, Keys}};
use faux_exec::{exact::Exact, number::Coefficient};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) type FallbackUse = (String, String, String, String);

fn erase_escaping(ty: &mut c::Ty) {
    match ty {
        c::Ty::Fn(function) => {
            function.escaping = true;
            function.params.iter_mut().for_each(|param| erase_escaping(&mut param.ty));
            erase_escaping(&mut function.result);
        }
        c::Ty::App { head, arg } => { erase_escaping(head); erase_escaping(arg); }
        _ => (),
    }
}
pub fn layout(ty: &c::Ty) -> Check<String> {
    if let Some((kind, key, item)) = map_parts(ty) {
        // 整数键是省略写法，名字里不写。
        return Ok(match key_layout(key)?.as_str() {
            "i32" => format!("{kind}<{}>", layout(item)?),
            key => format!("{kind}<{key},{}>", layout(item)?),
        });
    }
    if let Some(key) = set_item(ty) {
        return Ok(format!("set<{}>", key_layout(key)?));
    }
    if let Some(items) = tuple_items(ty) {
        return Ok(format!(
            "tuple<{}>",
            items
                .into_iter()
                .map(layout)
                .collect::<Check<Vec<_>>>()?
                .join(",")
        ));
    }
    if let Some((item, size)) = fixed_array(ty) {
        return Ok(format!("fixedArray<{},{}>", layout(item)?, size));
    }
    if number(ty).is_some() {
        return match ty {
            c::Ty::Prim { name } => Ok(name.clone()),
            c::Ty::App { head, arg } => {
                let c::Ty::Prim { name } = &**head else {
                    unreachable!()
                };
                Ok(format!("{name}<{}>", layout(arg)?))
            }
            _ => unreachable!(),
        };
    }
    match ty {
        c::Ty::Fn(_) => {
            // 能不能活过这次调用只在编译时查，运行时是同一种值。
            let mut ty = ty.clone();
            erase_escaping(&mut ty);
            Ok(format!("$fn:{}", serde_json::to_string(&ty).unwrap()))
        }
        c::Ty::Prim { name }
            if matches!(
                name.as_str(),
                "i32" | "i64" | "bool" | "unit" | "entity" | "text"
            ) =>
        {
            Ok(name.clone())
        }
        c::Ty::Named { id } => Ok(key(id)),
        c::Ty::App { head, arg } if matches!(&**head,c::Ty::Prim{name} if name=="Id") => {
            Ok(format!("Id<{}>", layout(arg)?))
        }
        c::Ty::App { head, arg } if matches!(&**head,c::Ty::Prim{name} if name=="optional") => {
            Ok(format!("optional<{}>", layout(arg)?))
        }
        c::Ty::App { head, arg } if matches!(&**head,c::Ty::Prim{name} if name=="array") => {
            Ok(format!("array<{}>", layout(arg)?))
        }
        _ => Err(format!("未支持布局：{ty:?}")),
    }
}
/// 表键的布局。函数值没有稳定的次序，不能作键；票据和世界快照由执行形检查器拒绝。
fn key_layout(ty: &c::Ty) -> Check<String> {
    if let c::Ty::Fn(_) = ty { return Err("函数类型不能作表或集合的键".into()); }
    layout(ty)
}
fn map_parts(ty: &c::Ty) -> Option<(&str, &c::Ty, &c::Ty)> {
    let c::Ty::App { head, arg: item } = ty else {
        return None;
    };
    let c::Ty::App { head, arg: key } = &**head else {
        return None;
    };
    let c::Ty::Prim { name } = &**head else {
        return None;
    };
    matches!(name.as_str(), "map" | "orderedMap").then_some((name, key, item))
}
fn set_item(ty: &c::Ty) -> Option<&c::Ty> {
    let c::Ty::App { head, arg } = ty else {
        return None;
    };
    matches!(&**head, c::Ty::Prim { name } if name == "set").then_some(arg)
}
fn registry_type(ty: &c::Ty) -> Option<&c::Id> {
    let c::Ty::App { head, arg } = ty else {
        return None;
    };
    let c::Ty::Named { id } = &**arg else {
        return None;
    };
    matches!(&**head, c::Ty::Prim { name } if name == "Id").then_some(id)
}
fn registry_row_type(registry: &c::Id, item: &c::Ty) -> c::Ty {
    let prim = |name: &str| c::Ty::Prim { name: name.into() };
    let app = |head, arg| c::Ty::App {
        head: Box::new(head),
        arg: Box::new(arg),
    };
    app(
        app(
            prim("tuple"),
            app(
                prim("Id"),
                c::Ty::Named {
                    id: registry.clone(),
                },
            ),
        ),
        item.clone(),
    )
}
fn fixed_array(ty: &c::Ty) -> Option<(&c::Ty, usize)> {
    let c::Ty::App { head, arg: size } = ty else {
        return None;
    };
    let c::Ty::App { head, arg } = &**head else {
        return None;
    };
    if !matches!(&**head, c::Ty::Prim { name } if name == "fixedArray") {
        return None;
    }
    let count = match &**size {
        c::Ty::Const { v, .. } => usize::try_from(v.as_u64()?).ok()?,
        c::Ty::Prim { name } => name.parse().ok()?,
        _ => return None,
    };
    Some((arg, count))
}
pub(crate) fn tuple_items(ty: &c::Ty) -> Option<Vec<&c::Ty>> {
    match ty {
        c::Ty::Prim { name } if name == "tuple" => Some(vec![]),
        c::Ty::App { head, arg } => {
            let mut items = tuple_items(head)?;
            items.push(arg);
            Some(items)
        }
        _ => None,
    }
}
pub(crate) fn number(ty: &c::Ty) -> Option<Number> {
    match ty {
        c::Ty::Prim { name } => match name.as_str() {
            "fix" => Some(Number::Fix),
            "f32" => Some(Number::F32),
            "f64" => Some(Number::F64),
            name if matches!(
                name,
                "i8" | "u8" | "i16" | "u16" | "i32" | "u32" | "i64" | "u64"
            ) =>
            {
                Some(Number::integer(
                    name[1..].parse().unwrap(),
                    name.starts_with('i'),
                    Overflow::Check,
                ))
            }
            _ => None,
        },
        c::Ty::App { head, arg } => {
            let c::Ty::Prim { name } = &**head else {
                return None;
            };
            let Number::Integer { bits, signed, .. } = number(arg)? else {
                return None;
            };
            Some(Number::integer(
                bits,
                signed,
                match name.as_str() {
                    "Sat" => Overflow::Saturate,
                    "Wrap" => Overflow::Wrap,
                    _ => return None,
                },
            ))
        }
        _ => None,
    }
}
fn port(slot: &c::Slot) -> Check<Ty> {
    let ty = layout(&slot.ty)?;
    Ok(match slot.mode {
        c::Mode::Val | c::Mode::Own => Ty::Value(ty),
        c::Mode::Inout => Ty::Inout(ty),
        c::Mode::Ref => Ty::ReadOnly(ty),
    })
}
fn ensure_prim_layout(name: &str, layouts: &mut Names<Layout>) {
    if layouts.contains_key(name) {
        return;
    }
    if name == "entity" {
        layouts.insert(name.into(), Layout::Entity);
    } else if let Some(num) = number(&c::Ty::Prim { name: name.into() }) {
        layouts.insert(name.into(), Layout::Number(num));
    }
}

fn ensure_extern_layout_deps(shape: &Layout, layouts: &mut Names<Layout>) {
    match shape {
        Layout::Record(_) | Layout::Sum(_) => {
            for ty in shape.member_types() {
                ensure_prim_layout(ty, layouts);
            }
        }
        Layout::Array(ty) | Layout::FixedArray(ty, _) => {
            ensure_prim_layout(ty, layouts);
        }
        Layout::Map(key, ty) => {
            ensure_prim_layout(key, layouts);
            ensure_prim_layout(ty, layouts);
        }
        _ => {}
    }
}

/// 有不会执行到的调用（[`Op::Todo`]）时，删掉它之后到不了的指令。
fn remove_unreachable(steps: &mut Vec<Step>) {
    if !steps.iter().any(|step| matches!(step.op, Op::Todo)) { return; }
    let at: std::collections::BTreeMap<String, usize> = steps.iter().enumerate().map(|(index, step)| (step.site.to_string(), index)).collect();
    let mut reached = vec![false; steps.len()];
    let mut pending = vec![0];
    while let Some(index) = pending.pop() {
        if index >= steps.len() || std::mem::replace(&mut reached[index], true) { continue; }
        let op = &steps[index].op;
        pending.extend(op.targets().into_iter().map(|target| at[target]));
        if op.falls() { pending.push(index + 1); }
    }
    let mut reached = reached.into_iter();
    steps.retain(|_| reached.next().unwrap());
}

// 带回退表达式的无负载枚举仍须使用和类型布局。初值解码和快照导出也遵循同一规则。
fn tag_only(decl: &c::Decl) -> bool {
    decl.members.iter().all(|member| {
        member.fallback_tree.is_none()
            && matches!(&member.ty, c::Ty::Prim { name } if name == "unit")
    })
}

pub fn config(
    linked: &Linked,
    tables: &Tables,
    budget: u64,
    fuel: u64,
    extern_layouts: &std::collections::BTreeMap<String, Layout>,
) -> Check<Config> {
    let mut layouts = Names::from([
        ("i32".into(), Layout::I32),
        ("i64".into(), Layout::I64),
        ("bool".into(), Layout::Bool),
        ("text".into(), Layout::Text),
        ("unit".into(), Layout::Record(Fields::new())),
    ]);
    let mut order = Names::new();
    let mut resources = Names::new();
    let mut transient = std::collections::BTreeSet::new();
    let mut components = Names::new();
    for (id, rows) in tables {
        layouts.insert(
            format!("Id<{id}>"),
            Layout::RegistryId(rows.iter().map(|(name, _)| name.clone()).collect()),
        );
    }
    let add = add_layout;
    for (id, d) in &linked.decls {
        if let Some(shape) = extern_layouts.get(id) {
            ensure_extern_layout_deps(shape, &mut layouts);
            layouts.insert(id.clone(), shape.clone());
            continue;
        }
        if let Some(handle) = faux::save::protocol::Handle::from_decl(d) {
            layouts.insert(id.clone(), save_layout(handle));
            continue;
        }
        if d.kind == c::Kind::Variant {
            let shape = if tag_only(d) {
                Layout::Record(Fields::unit_enum(d.members.iter().map(|member| member.name.clone())))
            } else {
                if !d.members.is_sorted_by(|left, right| left.name < right.name) {
                    order.insert(id.clone(), d.members.iter().map(|member| member.name.clone()).collect());
                }
                Layout::Sum(
                    d.members
                        .iter()
                        .map(|member| Ok((member.name.clone(), add(&member.ty, &mut layouts)?)))
                        .collect::<Check<_>>()?,
                )
            };
            layouts.insert(id.clone(), shape);
        }
        if matches!(
            d.kind,
            c::Kind::Record | c::Kind::Component | c::Kind::UniqueRecord
        ) {
            let fields = d
                .members
                .iter()
                .map(|m| Ok((m.name.clone(), add(&m.ty, &mut layouts)?)))
                .collect::<Check<_>>()?;
            layouts.insert(id.clone(), Layout::Record(fields));
        }
        if d.kind == c::Kind::Resource && d.generics.is_empty() {
            if d.transient { transient.insert(id.clone()); }
            let mut initial = d.initial.as_ref().ok_or("资源缺初值")?.value.clone();
            for member in &d.members {
                let object = initial.as_object_mut().ok_or("记录初值需要字段表")?;
                if !object.contains_key(&member.name) {
                    object.insert(
                        member.name.clone(),
                        member.initial.as_ref().ok_or("缺字段初值")?.value.clone(),
                    );
                }
            }
            resources.insert(
                id.clone(),
                (
                    add(&d.api.result, &mut layouts)?,
                    transform(linked, tables, &d.api.result, &initial, None)?,
                ),
            );
        }
        if d.kind == c::Kind::Component {
            components.insert(id.clone(), id.clone());
        }
    }
    Ok(Config {
        session: "N4.1".into(),
        entry: "$idle".into(),
        layouts,
        order,
        resources,
        transient,
        components,
        installed: vec![],
        before_resume: None,
        budget,
        fuel,
    })
}
fn add_layout(ty: &c::Ty, layouts: &mut Names<Layout>) -> Check<String> {
    let id = layout(ty)?;
    if id == "entity" {
        ensure_prim_layout(&id, layouts);
    } else if matches!(ty, c::Ty::Fn(_)) {
        layouts.entry(id.clone()).or_insert_with(|| Layout::Sum(Names::new()));
    } else if registry_type(ty).is_some() {
        if !layouts.contains_key(&id) {
            return Err(format!("注册表不存在：{id}"));
        }
    } else if let Some((_, key, item)) = map_parts(ty) {
        let item = add_layout(item, layouts)?;
        let key = add_layout(key, layouts)?;
        layouts.insert(id.clone(), Layout::Map(key, item));
    } else if let Some(key) = set_item(ty) {
        let key = add_layout(key, layouts)?;
        layouts.insert(id.clone(), Layout::Map(key, "unit".into()));
    } else if let Some((item, size)) = fixed_array(ty) {
        let item = add_layout(item, layouts)?;
        layouts.insert(id.clone(), Layout::FixedArray(item, size));
    } else if let Some(number) = number(ty) {
        layouts.entry(id.clone()).or_insert(Layout::Number(number));
    } else if let Some(items) = tuple_items(ty) {
        let fields = items
            .into_iter()
            .enumerate()
            .map(|(index, item)| Ok((index.to_string(), add_layout(item, layouts)?)))
            .collect::<Check<_>>()?;
        layouts.insert(id.clone(), Layout::Record(fields));
    } else if let c::Ty::App { arg, .. } = ty {
        let elem = add_layout(arg, layouts)?;
        let kind = if id.starts_with("optional<") {
            Layout::Sum(Names::from([
                ("some".into(), elem),
                ("none".into(), "unit".into()),
            ]))
        } else {
            Layout::Array(elem)
        };
        layouts.insert(id.clone(), kind);
    }
    Ok(id)
}

fn closure_matches(decl: &c::Decl, api: &c::Interface, signature: &c::FunctionType) -> bool {
    decl.kind == c::Kind::Function && decl.body.is_some()
        && api.result == *signature.result && !decl.effects.suspend
        && (!decl.effects.read || signature.effects.read) && (!decl.effects.write || signature.effects.write)
        && (!decl.external_effect() || signature.permits_external())
        && api.params.iter().map(|slot| (&slot.ty, &slot.mode))
            .eq(signature.params.iter().map(|param| (&param.ty, &param.mode)))
}

// 函数值是目标和捕获记录构成的和型。捕获另一个函数时，两份环境可能
// 直接或间接属于同一个和型。用一个长度为一的动态数组保存这份只读记录，
// 字布局只含句柄，数据仍跟随闭包值。普通标量捕获保持原来的平铺布局。
fn indirect_environment(linked: &Linked, api: &c::Interface) -> bool {
    let mut pending: Vec<_> = api.captures.iter().map(|slot| &slot.ty).collect();
    let mut seen = BTreeSet::new();
    while let Some(ty) = pending.pop() {
        match ty {
            c::Ty::Fn(_) => return true,
            c::Ty::Named { id } if seen.insert(id) => {
                if let Some(decl) = linked.decls.get(&key(id)) {
                    pending.extend(decl.members.iter().map(|m| &m.ty));
                }
            }
            c::Ty::App { head, .. } if matches!(&**head, c::Ty::Prim { name } if name == "Id") => (),
            c::Ty::App { head, arg } => {
                pending.push(head);
                pending.push(arg);
            }
            _ => (),
        }
    }
    false
}

fn capture_layout(
    linked: &Linked,
    target: &str,
    api: &c::Interface,
    layouts: &mut Names<Layout>,
) -> Check<String> {
    let id = format!("$captures:{target}");
    let fields = api.captures.iter().map(|slot| Ok((slot.key.clone(), add_layout(&slot.ty, layouts)?)))
        .collect::<Check<Fields>>()?;
    layouts.insert(id.clone(), Layout::Record(fields));
    if indirect_environment(linked, api) {
        let boxed = format!("$environment:{target}");
        layouts.insert(boxed.clone(), Layout::Array(id));
        return Ok(boxed);
    }
    Ok(id)
}

type Env = Names<(String, Ty)>;
pub(crate) fn instantiate(ty: &mut c::Ty, types: &Names<c::Ty>) {
    match ty {
        c::Ty::Assoc { of, .. } => instantiate(of, types),
        c::Ty::Args { slots } => slots.iter_mut().for_each(|slot| instantiate(&mut slot.ty, types)),
        c::Ty::Fn(function) => {
            for param in &mut function.params { instantiate(&mut param.ty, types); }
            instantiate(&mut function.result, types);
        }
        c::Ty::Var { name } if types.contains_key(name) => *ty = types[name].clone(),
        c::Ty::App { head, arg } => {
            instantiate(head, types);
            instantiate(arg, types);
        }
        _ => (),
    }
}
fn instantiate_nodes(linked: &Linked, nodes: &mut [c::Node], types: &Names<c::Ty>) -> Check<()> {
    let subst = |ty: &mut c::Ty| { instantiate(ty, types); linked.project(ty) };
    for node in nodes {
        subst(&mut node.ty)?;
        match &mut node.op {
            c::Op::Resource { id, argument } => {
                if let Some(mut ty) = argument.take() {
                    subst(&mut ty)?;
                    *id = id.specialized(&ty);
                }
            }
            c::Op::MakeFn { target } => {
                let decl = linked.decls.get(&key(target)).ok_or("函数值目标不存在")?;
                let actuals = decl.generics.iter().map(|param| {
                    types.get(param.name()).cloned().ok_or_else(|| format!("函数值缺少泛型实参 `{}`", param.name()))
                }).collect::<Check<Vec<_>>>()?;
                node.op = c::Op::MakeFnInstance { target: target.clone(), types: actuals };
            }
            c::Op::ConstParam { name } => {
                let Some(c::Ty::Const { ty, v }) = types.get(name) else {
                    return Err(format!("找不到常量形参 `{name}` 的实参"));
                };
                if node.ty != **ty || !node.edges.is_empty() {
                    return Err(format!("常量形参 `{name}` 的读取节点无效"));
                }
                node.op = c::Op::Lit { v: v.clone() };
            }
            c::Op::Apply { plan }
            | c::Op::Arguments { plan }
            | c::Op::Start { plan }
            | c::Op::Schedule { plan } => {
                if let c::PlanTarget::Method { method } = &mut plan.target {
                    subst(&mut method.self_type)?;
                }
                for ty in &mut plan.types {
                    subst(ty)?;
                }
            }
            c::Op::Bind { slot } | c::Op::Alias { slot } => subst(&mut slot.ty)?,
            c::Op::AdvanceRow { slots, .. } => {
                for slot in slots {
                    subst(&mut slot.ty)?;
                }
            }
            c::Op::Conditions { checks } => {
                for condition in checks {
                    if let c::Condition::Probe { slot } = condition {
                        subst(&mut slot.ty)?;
                    }
                }
            }
            _ => (),
        }
    }
    Ok(())
}
pub(crate) fn region_key(id: &c::Id, types: &[c::Ty]) -> String {
    if types.is_empty() {
        key(id)
    } else {
        format!("{}#{}", key(id), json!(types))
    }
}
fn closure_api(linked: &Linked, decl: &c::Decl, actuals: &[c::Ty]) -> Check<c::Interface> {
    let types = substitution(linked, decl, actuals)?;
    let mut api = decl.api.clone();
    instantiate(&mut api.result, &types);
    linked.project(&mut api.result)?;
    for slot in api.params.iter_mut().chain(api.captures.iter_mut()) {
        instantiate(&mut slot.ty, &types);
        linked.project(&mut slot.ty)?;
    }
    Ok(api)
}
fn save_layout(handle: faux::save::protocol::Handle) -> Layout {
    use faux::save::protocol::Handle;
    match handle {
        Handle::Slot => Layout::Text,
        Handle::Ticket => Layout::SaveTicket,
        Handle::Snapshot => Layout::Snapshot,
    }
}

fn runtime_builtin(decl: &c::Decl, linked: &Linked, layouts: &Names<Layout>) -> Option<Builtin> {
    use faux::save::protocol::{Action, Handle, action};
    if decl.id.pkg != "std.shell" { return builtin(linked, decl); }
    if !decl.generics.is_empty() || !faux::standard::compatible_effects(decl) { return None; }
    action(&decl.id.name, &decl.api, |handle| {
        let key = format!("std.shell::{}", handle.name());
        linked.decls.get(&key).and_then(Handle::from_decl) == Some(handle)
            && layouts.get(&key) == Some(&save_layout(handle))
    }).map(|op| match op {
        Action::Custom => Builtin::SaveSlot,
        Action::Issue => Builtin::IssueTicket,
        Action::Write => Builtin::WriteSave,
    })
}

pub(crate) fn builtin(linked: &Linked, decl: &c::Decl) -> Option<Builtin> {
    if !faux::standard::provides(decl, |id| linked.decls.get(&key(id))) { return None; }
    let id = &decl.id;
    if id.pkg == "std.bits" {
        return Some(match id.name.as_str() {
            "bit_and" => Builtin::BitAnd,
            "bit_or" => Builtin::BitOr,
            "bit_xor" => Builtin::BitXor,
            "fix_to_bits" => Builtin::FixBits,
            "fix_from_bits" => Builtin::FixFromBits,
            _ => return None,
        });
    }
    if id.pkg == "std.text" {
        return Some(match id.name.as_str() {
            "Text.codes" => Builtin::TextCodes,
            "text_from_codes" => Builtin::TextFromCodes,
            _ => return None,
        });
    }
    if id.pkg != "std.core" {
        return None;
    }
    Some(match id.name.as_str() {
        "abs" => Builtin::Abs,
        "floor" => Builtin::Floor,
        "text_len" => Builtin::TextLength,
        "text_take" => Builtin::TextTake,
        "text_drop" => Builtin::TextDrop,
        "text_contains" => Builtin::TextContains,
        "format" => Builtin::Format,
        "min" => Builtin::Min,
        "max" => Builtin::Max,
        "clamp" => Builtin::Clamp,
        "sin_turns" => Builtin::SinTurns,
        "cos_turns" => Builtin::CosTurns,
        "print" => Builtin::Print,
        "Array.pop" => Builtin::ArrayPop,
        "Array.push" => Builtin::ArrayPush,
        "Array.len" => Builtin::ArrayLength,
        "Array.first" => Builtin::ArrayFirst,
        "Array.contains" => Builtin::ArrayContains,
        "Array.clear" => Builtin::ArrayClear,
        "Map.remove" | "OrderedMap.remove" => Builtin::MapRemove,
        "Map.len" | "OrderedMap.len" | "Set.len" => Builtin::MapLength,
        _ => return None,
    })
}
/// 装载期缓存同一类型实参下的声明和子句，子句仍按各自的词法身份寻址。
pub(crate) struct StageInstance {
    pub decl: c::Decl,
    pub clauses: BTreeMap<c::Id, c::Body>,
}
pub(crate) fn specialized(linked: &Linked, decl: &c::Decl, types: &[c::Ty]) -> Check<StageInstance> {
    let types = substitution(linked, decl, types)?;
    let mut decl = decl.clone();
    for ty in decl.api.params.iter_mut().map(|slot| &mut slot.ty).chain([&mut decl.api.result]) {
        instantiate(ty, &types);
        linked.project(ty)?;
    }
    instantiate_nodes(linked, &mut decl.default_nodes, &types)?;
    if let Some(body) = &mut decl.body { instantiate_nodes(linked, &mut body.nodes, &types)?; }
    decl.generics.clear();
    let mut clauses = BTreeMap::new();
    if linked.patches.iter().any(|patch| patch.target.decl == decl.id) {
        let roots = c::patch_roots(&linked.patches)?;
        for patch in linked.patches.iter().filter(|p| *roots[&p.id] == decl.id) {
            if let Some(mut body) = patch.body.clone() {
                instantiate_nodes(linked, &mut body.nodes, &types)?;
                clauses.insert(patch.id.clone(), body);
            }
        }
    }
    Ok(StageInstance { decl, clauses })
}
/// 某种布局的一个合法的值，内容马上会被盖掉。
fn blank(layouts: &Names<Layout>, ty: &str) -> Check<Value> {
    Ok(match &layouts[ty] {
        Layout::I32 | Layout::I64 | Layout::Entity | Layout::Number(_) => json!(0),
        Layout::Bool => json!(false),
        Layout::Text => json!(""),
        Layout::Array(_) => json!([]),
        Layout::Map(..) => json!({}),
        Layout::FixedArray(item, size) => json!(vec![blank(layouts, item)?; *size]),
        Layout::Record(fields) => Value::Object(fields.iter().map(|(name, ty)| Ok((name.clone(), blank(layouts, ty)?))).collect::<Check<_>>()?),
        Layout::Sum(arms) => {
            // 递归的和型总有不再往里递归的分支。
            let (name, ty) = arms.iter().find(|(_, ty)| matches!(&layouts[*ty], Layout::Record(fields) if fields.is_empty()))
                .or_else(|| arms.iter().next()).ok_or("空的和型没有值")?;
            json!({name: blank(layouts, ty)?})
        }
        Layout::RegistryId(entries) => json!(entries.first().ok_or("空的注册表没有条目")?),
        Layout::SaveTicket | Layout::Snapshot => return Err("一次性的值不能放进定长数组".into()),
    })
}
fn substitution(linked: &Linked, decl: &c::Decl, types: &[c::Ty]) -> Check<Names<c::Ty>> {
    if decl.generics.len() != types.len() {
        return Err("泛型实参数量不符".into());
    }
    for (generic, actual) in decl.generics.iter().zip(types) {
        let valid = match (generic, actual) {
            (c::Generic::Declared { kind: c::GenericKind::Const { ty }, .. }, c::Ty::Const { ty: actual_ty, v }) => {
                ty == &**actual_ty && matches!(ty, c::Ty::Prim { .. }) && number(ty).is_some_and(|number| {
                    let Some(value) = number.from_literal(v) else { return false; };
                    match number {
                        Number::F32 => f32::from_bits(value.as_u64().unwrap() as u32).is_finite(),
                        Number::F64 => f64::from_bits(value.as_u64().unwrap()).is_finite(),
                        _ => true,
                    }
                })
            }
            (c::Generic::Declared { kind: c::GenericKind::Const { .. }, .. }, _) | (_, c::Ty::Const { .. }) => false,
            _ => true,
        };
        if !valid {
            return Err(format!("{}：泛型形参 `{}` 的实参种类或类型不符", key(&decl.id), generic.name()));
        }
        if let c::Generic::Declared { kind: c::GenericKind::Type { bounds }, .. } = generic {
            for iface in bounds {
                if !faux::instances::satisfies(iface, actual, &[], &linked.rules) {
                    return Err(format!("{}：泛型形参 `{}` 的实参不满足接口约束 `{}`", key(&decl.id), generic.name(), key(iface)));
                }
            }
        }
    }
    Ok(decl
        .generics
        .iter()
        .map(|generic| generic.name().to_owned())
        .zip(types.iter().cloned())
        .collect())
}
pub fn transform(
    linked: &Linked,
    tables: &Tables,
    ty: &c::Ty,
    value: &Value,
    dump: Option<Keys>,
) -> Check<Value> {
    if let c::Ty::Fn(signature) = ty {
        let (target, captures) = if dump.is_some() {
            let object = value.as_object().filter(|object| object.len() == 1).ok_or("函数值布局错误")?;
            let (target, captures) = object.iter().next().unwrap();
            (target.clone(), captures)
        } else {
            let target = linked.closures.iter().find(|(_, (id, actuals))| id.function_target(actuals) == value["target"])
                .ok_or("函数值目标不存在")?.0;
            (target.clone(), &value["captures"])
        };
        let (id, actuals) = linked.closures.get(&target).ok_or("函数值目标不存在")?;
        let decl = &linked.decls[&key(id)];
        let api = closure_api(linked, decl, actuals)?;
        if !closure_matches(decl, &api, signature) { return Err("函数值签名不符".into()); }
        let boxed = indirect_environment(linked, &api);
        let captures = if boxed && dump.is_some() {
            let Some([record]) = captures.as_array().map(Vec::as_slice) else {
                return Err("函数值捕获环境不符".into());
            };
            record
        } else { captures };
        let captures = captures.as_object().filter(|captures| captures.len() == api.captures.len()).ok_or("函数值捕获记录不符")?;
        let record = api.captures.iter().map(|slot| {
            let value = captures.get(&slot.key).ok_or("函数值缺捕获槽")?;
            Ok((slot.key.clone(), transform(linked, tables, &slot.ty, value, dump)?))
        }).collect::<Check<serde_json::Map<_, _>>>()?;
        return Ok(if dump.is_some() {
            json!({"target":id.function_target(actuals),"captures":record})
        } else if boxed {
            json!({target:[record]})
        } else {
            json!({target:record})
        });
    }
    let table = map_parts(ty).map(|(_, key, item)| (key, Some(item))).or_else(|| set_item(ty).map(|key| (key, None)));
    if let Some((key_ty, item)) = table {
        let key_layout = key_layout(key_ty)?;
        if let Some(keys) = dump {
            let rows = value.as_object().ok_or("表布局错误")?;
            return Ok(Value::Array(keys.sorted(&key_layout, rows).iter().map(|key| {
                let shown = transform(linked, tables, key_ty, key, dump)?;
                Ok(match item {
                    Some(item) => json!([shown, transform(linked, tables, item, &rows[&table_key::name(key)], dump)?]),
                    None => shown,
                })
            }).collect::<Check<_>>()?));
        }
        let mut rows = serde_json::Map::new();
        for row in value.as_array().ok_or("表初值格式错误")? {
            let (key, value) = match item {
                Some(item) => {
                    let [key, value] = row.as_array().ok_or("表项不是键值对")?.as_slice() else {
                        return Err("表项不是键值对".into());
                    };
                    (key, transform(linked, tables, item, value, None)?)
                }
                None => (row, json!({})),
            };
            let key = transform(linked, tables, key_ty, key, None)?;
            if rows.insert(table_key::name(&key), value).is_some() { return Err("表初值键重复".into()); }
        }
        return Ok(Value::Object(rows));
    }
    if let Some((item, size)) = fixed_array(ty) {
        let values = value
            .as_array()
            .filter(|values| values.len() == size)
            .ok_or("定长数组初值长度不符")?;
        return Ok(Value::Array(
            values
                .iter()
                .map(|value| transform(linked, tables, item, value, dump))
                .collect::<Check<_>>()?,
        ));
    }
    if let Some(registry) = registry_type(ty) && dump.is_none() {
        let rows = tables.get(&key(registry)).ok_or("编号的注册表不存在")?;
        let Some(index) = value.as_u64() else {
            return value.as_str().filter(|name| rows.get(name).is_some()).map(|name| json!(name)).ok_or("编号不是已登记的标识".into());
        };
        // 没写初值的编号指向第一项。
        return rows.iter().nth(index as usize).map(|(name, _)| json!(name)).ok_or("注册表是空的，编号没有初值".into());
    }
    if let Some(number) = number(ty) {
        return if dump.is_some() {
            Ok(number.to_dump(value))
        } else {
            number.from_literal(value).ok_or("数值初值超出布局".into())
        };
    }
    if let Some(items) = tuple_items(ty) {
        return if dump.is_some() {
            Ok(json!(
                items
                    .into_iter()
                    .enumerate()
                    .map(|(index, ty)| transform(
                        linked,
                        tables,
                        ty,
                        &value[index.to_string()],
                        dump
                    ))
                    .collect::<Check<Vec<_>>>()?
            ))
        } else {
            let values = value
                .as_array()
                .filter(|values| values.len() == items.len())
                .ok_or("元组初值宽度不符")?;
            Ok(Value::Object(
                items
                    .into_iter()
                    .zip(values)
                    .enumerate()
                    .map(|(index, (ty, val))| {
                        Ok((
                            index.to_string(),
                            transform(linked, tables, ty, val, None)?,
                        ))
                    })
                    .collect::<Check<_>>()?,
            ))
        };
    }
    match ty {
        c::Ty::Named { id } => {
            let decl = linked.decls.get(&key(id)).ok_or("类型不存在")?;
            if decl.kind == c::Kind::Variant {
                if !tag_only(decl) {
                    let (tag, payload) = if dump.is_some() {
                        value
                            .as_object()
                            .and_then(|map| map.iter().next())
                            .map(|(tag, payload)| (tag.as_str(), payload))
                            .ok_or("变体缺标签")?
                    } else {
                        (
                            value["tag"].as_str().ok_or("初值缺变体标签")?,
                            &value["args"],
                        )
                    };
                    let member = decl
                        .members
                        .iter()
                        .find(|member| member.name == tag)
                        .ok_or("未知变体")?;
                    let unit = matches!(&member.ty, c::Ty::Prim { name } if name == "unit");
                    let tuple = tuple_items(&member.ty).is_some();
                    if dump.is_some() {
                        let args = if unit {
                            json!([])
                        } else if tuple {
                            transform(linked, tables, &member.ty, payload, dump)?
                        } else {
                            json!([transform(linked, tables, &member.ty, payload, dump)?])
                        };
                        return Ok(json!({tag:args}));
                    }
                    let args = payload.as_array().ok_or("变体负载不是数组")?;
                    let data = if unit && args.is_empty() {
                        json!({})
                    } else if tuple {
                        transform(linked, tables, &member.ty, payload, None)?
                    } else if args.len() == 1 {
                        transform(linked, tables, &member.ty, &args[0], None)?
                    } else {
                        return Err("变体负载宽度不符".into());
                    };
                    return Ok(json!({tag:data}));
                }
                if dump.is_some() {
                    let tag = value["$tag"]
                        .as_u64()
                        .and_then(|index| decl.members.get(index as usize))
                        .ok_or("标签不在变体集中")?;
                    return Ok(json!({tag.name.clone():[]}));
                }
                let tag = value["tag"].as_str().ok_or("初值缺变体标签")?;
                return Ok(
                    json!({"$tag":decl.members.iter().position(|member|member.name==tag).ok_or("未知变体")?}),
                );
            }
            let mut object = serde_json::Map::new();
            for member in &decl.members {
                let field = value
                    .get(&member.name)
                    .or_else(|| member.initial.as_ref().map(|v| &v.value))
                    .ok_or("记录缺字段初值")?;
                object.insert(
                    member.name.clone(),
                    transform(linked, tables, &member.ty, field, dump)?,
                );
            }
            Ok(Value::Object(object))
        }
        c::Ty::App { head, arg } if matches!(&**head,c::Ty::Prim{name} if name=="optional") => {
            if let Some(inner) = value.get("some") {
                let data = transform(linked, tables, arg, inner, dump)?;
                Ok(if dump.is_some() { data } else { json!({"some":data}) })
            } else if (dump.is_none() && value.is_null()) || (dump.is_some() && value.get("none").is_some()) {
                Ok(if dump.is_some() {
                    Value::Null
                } else {
                    json!({"none":{}})
                })
            } else if dump.is_none() {
                // 声明里的初值直接写着里面的值。
                Ok(json!({"some":transform(linked, tables, arg, value, None)?}))
            } else {
                Err("可选值初值格式错误".into())
            }
        }
        c::Ty::App { head, arg } if matches!(&**head,c::Ty::Prim{name} if name=="array") => {
            Ok(Value::Array(
                value
                    .as_array()
                    .ok_or("数组初值格式错误")?
                    .iter()
                    .map(|item| transform(linked, tables, arg, item, dump))
                    .collect::<Check<_>>()?,
            ))
        }
        _ => Ok(value.clone()),
    }
}
struct Builder<'a> {
    loops: Vec<LoopExit>,
    cleanups: Vec<Cleanup>,
    return_adjustments: Vec<&'a c::Patch>,
    linked: &'a Linked,
    pool: &'a mut Config,
    /// 走表键名单的游标，和它对应的表的位置。
    tables_open: Names<String>,
    tables: &'a Tables,
    region: Region,
    source: String,
    ord: Names<u32>,
    path: Vec<Value>,
    instances: &'a mut Names<(c::Id, Vec<c::Ty>)>,
    types: &'a Names<c::Ty>,
    downstream: Vec<NodeAdvice>,
    windows: Vec<Names<String>>,
    fallbacks: &'a mut BTreeSet<FallbackUse>,
    node_exits: Vec<NodeExit>,
}
struct NodeExit {
    owner: String,
    result: String,
    cleanups: usize,
    jumps: Vec<usize>,
}
struct LoopExit {
    entry: usize,
    header: String,
    breaks: Vec<usize>,
    cleanup_depth: usize,
}
/// 序列游标的打开和取行在循环语句的位置上出故障，锚点以循环节点的键开头。
fn cursor_site(nodes: &[c::Node], id: &str) -> String {
    let child = |node: &c::Node, index: usize| node.edges.get(index).map(|edge| edge.child.clone());
    nodes.iter().find_map(|node| match node.op {
        c::Op::Loop if child(node, 0).as_deref() == Some(id) => Some(node.key.clone()),
        c::Op::Bind { .. } if child(node, 0).as_deref() == Some(id) => child(node, 1),
        _ => None,
    }).map_or_else(|| id.to_owned(), |source| format!("{source}$cursor:{id}"))
}
/// 复合赋值先把目标存进 `dst$语句号`，经它的读写都在这条语句的位置上出故障。
fn target_site(slot: &str, id: &str) -> String {
    slot.strip_prefix("dst$").map_or_else(|| id.to_owned(), |stmt| format!("s{stmt}$target:{id}"))
}
#[derive(Clone)]
struct Cleanup {
    source: String,
    path: Vec<Value>,
    nodes: Vec<c::Node>,
    root: String,
    env: Env,
    exits: Vec<c::Exit>,
}
fn irrefutable(pattern: &c::Pattern) -> bool {
    match pattern {
        c::Pattern::Any | c::Pattern::Bind { .. } => true,
        c::Pattern::Tuple { items } => items.iter().all(irrefutable),
        _ => false,
    }
}
struct NodeAdvice {
    source: String,
    path: Vec<Value>,
    nodes: Vec<c::Node>,
    node: String,
    scope: Env,
    layers: Vec<c::Id>,
    call: Option<CallWindow>,
    binding: Option<String>,
}

// next 只能换实参。被调函数值和捕获在进入通知之前已经确定。
#[derive(Clone)]
enum CallTarget {
    Direct(c::Plan),
    Queued { called: String, delay: Option<String> },
    Closure { value: String, place: String, cases: Names<String> },
}

#[derive(Clone)]
struct CallWindow {
    target: CallTarget,
    args: Names<String>,
    inouts: Vec<String>,
}
impl CallWindow {
    fn exclusive(&self) -> Vec<String> {
        self.inouts.iter().map(|name| self.args[name].clone()).collect()
    }
}
impl Builder<'_> {
    fn closure_cases(&mut self, ty: &c::Ty) -> Check<(String, Names<String>)> {
        let c::Ty::Fn(signature) = ty else { return Err("需要函数类型".into()); };
        let layout = layout(ty)?;
        let mut cases = Names::new();
        for (target, (id, actuals)) in &self.linked.closures {
            let decl = &self.linked.decls[&key(id)];
            let api = closure_api(self.linked, decl, actuals)?;
            if closure_matches(decl, &api, signature) {
                cases.insert(target.clone(), capture_layout(self.linked, target, &api, &mut self.pool.layouts)?);
            }
        }
        self.pool.layouts.insert(layout.clone(), Layout::Sum(cases.clone()));
        Ok((layout, cases))
    }

    fn call_closure(&mut self, nodes: &[c::Node], call: &c::Node, env: &Env) -> Check<String> {
        let id = &call.key;
        let callee = node(nodes, &call.edges.first().ok_or("函数值调用缺目标")?.child)?;
        let c::Ty::Fn(signature) = &callee.ty else { return Err("调用目标不是函数值".into()); };
        if *signature.result != call.ty || signature.params.len() + 1 != call.edges.len() {
            return Err("函数值调用签名不符".into());
        }
        let (fn_layout, cases) = self.closure_cases(&callee.ty)?;
        if cases.is_empty() {
            // 整个程序里没有这种签名的函数值，所以这次调用不会执行到。库里没被用上的高阶函数就是这样。
            // 它后面到不了的指令在整个函数降级完后一起删掉。
            let layout = add_layout(&call.ty, &mut self.pool.layouts)?;
            let result = self.temp(Ty::Value(layout));
            self.emit(id, Op::Todo);
            return Ok(result);
        }
        let value = self.expr(nodes, &callee.key, env)?;
        let place = self.temp(Ty::ReadOnly(fn_layout));
        self.emit(id, Op::ReadOnlyLocal(place.clone(), value.clone()));
        let mut args = Names::new();
        let params = signature.call_slots();
        for (edge, param) in call.edges[1..].iter().zip(&params) {
            let arg = self.expr(nodes, &edge.child, env)?;
            let layout = layout(&param.ty)?;
            let arg = if param.mode == c::Mode::Ref && self.slot(&arg)? == Ty::Inout(layout.clone()) {
                let read = self.temp(Ty::ReadOnly(layout));
                self.emit(id, Op::BorrowRead(read.clone(), arg));
                read
            } else { arg };
            args.insert(param.key.clone(), arg);
        }
        self.call_layers(nodes, id, env, CallTarget::Closure { value, place, cases }, args, &params)
    }
    fn call_layers(&mut self, nodes: &[c::Node], id: &str, env: &Env, target: CallTarget, args: Names<String>, params: &[c::Slot]) -> Check<String> {
        let patches = self.linked.patches.iter()
            .filter(|patch| key(&patch.target.decl) == self.source && patch.target.key == id)
            .collect::<Vec<_>>();
        let inouts = params.iter().filter(|slot| slot.mode == c::Mode::Inout)
            .map(|slot| slot.key.clone()).collect();
        let call = CallWindow { target, args, inouts };
        if call.inouts.len() > 1 && patches.iter().any(|patch| !patch.advice.is_adjustment()) {
            self.emit(id, Op::GuardInout(call.exclusive(), false));
        }
        self.woven(nodes, id, env, &patches, Some(&call), None)
    }
    fn invoke_closure(&mut self, call: &c::Node, value: &str, place: &str, cases: &Names<String>, args: &Names<String>) -> Check<String> {
        let id = &call.key;
        let result_kind = Ty::Value(add_layout(&call.ty, &mut self.pool.layouts)?);
        let result = self.temp(result_kind.clone());
        let mut jumps = Vec::new();
        let count = cases.len();
        for (index, (target, captures_layout)) in cases.iter().enumerate() {
            let branch = if index + 1 < count {
                let flag = self.temp(Ty::Value("bool".into()));
                self.emit(id, Op::IsCase(flag.clone(), value.into(), target.clone()));
                let branch = self.region.steps.len();
                self.emit(id, Op::Branch(flag.clone(), String::new(), String::new()));
                Some((branch, flag))
            } else { None };
            let (decl, actuals) = &self.linked.closures[target];
            let api = closure_api(self.linked, &self.linked.decls[&key(decl)], actuals)?;
            let mut window = api.params.iter().enumerate()
                .map(|(index, slot)| (slot.key.clone(), args[&c::FunctionType::argument(index)].clone())).collect::<Names<_>>();
            if !api.captures.is_empty() {
                let captures = self.temp(Ty::ReadOnly(captures_layout.clone()));
                self.emit(id, Op::Case(captures.clone(), place.into(), target.clone()));
                let captures = if let Layout::Array(record) = &self.pool.layouts[captures_layout] {
                    // 递归环境必须先整体读回，再对本地记录按具体布局投影。
                    let record = record.clone();
                    let item = self.temp(Ty::ReadOnly(record.clone()));
                    let zero = self.literal(id, "i32", json!(0))?;
                    self.emit(id, Op::Index(item.clone(), captures, zero));
                    let value = self.temp(Ty::Value(record.clone()));
                    self.emit(id, Op::Read(value.clone(), item));
                    let root = self.temp(Ty::ReadOnly(record));
                    self.emit(id, Op::ReadOnlyLocal(root.clone(), value));
                    root
                } else { captures };
                for slot in &api.captures {
                    let layout = layout(&slot.ty)?;
                    let field = self.temp(Ty::ReadOnly(layout.clone()));
                    self.emit(id, Op::Field(field.clone(), captures.clone(), slot.key.clone()));
                    let read = self.temp(Ty::Value(layout));
                    self.emit(id, Op::Read(read.clone(), field));
                    window.insert(slot.key.clone(), read);
                }
            }
            self.emit(&format!("{id}$callFn:{index}"), Op::Call(result.clone(), target.clone(), window));
            if let Some((branch, flag)) = branch {
                jumps.push(self.region.steps.len());
                self.emit(id, Op::Jump(String::new()));
                let next = self.region.steps.len();
                self.emit(id, Op::Mark);
                self.region.steps[branch].op = Op::Branch(flag, self.label(branch + 1), self.label(next));
            }
        }
        let join = self.region.steps.len();
        self.emit(id, Op::Mark);
        for branch in jumps { self.region.steps[branch].op = Op::Jump(self.label(join)); }
        Ok(result)
    }

    fn returned(&self) -> bool {
        self.region
            .steps
            .last()
            .is_some_and(|step| matches!(step.op, Op::Return(_) | Op::Jump(_) | Op::Back(_) | Op::Todo))
    }
    fn label(&self, index: usize) -> String {
        self.region.steps[index].site.to_string()
    }
    fn finish_return(&mut self, value: String) -> Check<String> {
        let group = self.return_adjustments.clone();
        if group.is_empty() {
            return Ok(value);
        }
        self.adjusted("$entry", value, &group)
    }
    fn run_cleanups(&mut self, depth: usize, exit: c::Exit, anchor: &str) -> Check<()> {
        let origin = json!([self.source, anchor, self.path]);
        let mut pending = self.cleanups.split_off(depth);
        let result = (|| {
            for cleanup in pending.iter_mut().rev() {
                if !cleanup.exits.contains(&exit) {
                    continue;
                }
                std::mem::swap(&mut self.source, &mut cleanup.source);
                std::mem::swap(&mut self.path, &mut cleanup.path);
                if exit != c::Exit::Normal {
                    self.path.push(json!({"cleanupExit": origin}));
                }
                let result = self.expr(&cleanup.nodes, &cleanup.root, &cleanup.env);
                if exit != c::Exit::Normal {
                    self.path.pop();
                }
                std::mem::swap(&mut self.path, &mut cleanup.path);
                std::mem::swap(&mut self.source, &mut cleanup.source);
                result?;
            }
            Ok(())
        })();
        self.cleanups.append(&mut pending);
        result
    }
    fn temp(&mut self, ty: Ty) -> String {
        let name = format!("%{}", self.region.header.slots.len());
        self.region.header.slots.insert(name.clone(), ty);
        name
    }
    fn emit(&mut self, anchor: &str, op: Op) {
        self.emit_at(json!([self.source, anchor, self.path]).to_string(), |_| op);
    }
    fn emit_at(&mut self, name: String, operation: impl FnOnce(&Site) -> Op) {
        let ordinal = self.ord.entry(name.clone()).or_default();
        let site = Site { node: name, ordinal: *ordinal };
        let op = operation(&site);
        *ordinal += op.phases().len() as u32;
        self.region.steps.push(Step { site, failure: op.can_fail(), op });
    }
    fn literal(&mut self, id: &str, ty: &str, v: Value) -> Check<String> {
        let dst = self.temp(Ty::Value(ty.into()));
        if ty == "i32" {
            self.emit(
                id,
                Op::Int(
                    dst.clone(),
                    v.as_i64()
                        .and_then(|v| v.try_into().ok())
                        .ok_or("字面量超出 i32")?,
                ),
            );
        } else {
            self.emit(id, Op::Const(dst.clone(), v));
        }
        Ok(dst)
    }
    fn unit(&mut self, id: &str) -> Check<String> {
        self.literal(id, "unit", json!({}))
    }
    /// 从定义到这里，`base` 指的位置有没有可能已经不在了。
    fn may_be_stale(&self, base: &str) -> bool {
        let looping = self.loops.last().map_or(0, |looping| looping.entry);
        let mut base = base;
        let mut disturbed = false;
        for (at, step) in self.region.steps.iter().enumerate().rev() {
            match &step.op {
                Op::Resource(dst, _) | Op::Local(dst, _) | Op::ReadOnlyLocal(dst, _) if dst == base => return false,
                Op::BorrowRead(dst, src) if dst == base => base = src,
                Op::Component(dst, ..) | Op::Field(dst, ..) | Op::Case(dst, ..) | Op::Index(dst, ..) | Op::Key(dst, ..) if dst == base =>
                    return disturbed || at < looping,
                op => disturbed |= !op.keeps_places(),
            }
        }
        // 参数传进来时是在的。
        disturbed || !self.loops.is_empty()
    }
    /// 带 `?` 的下标和 `has` 只放过最后一步没有的情形；被查的容器自己不在了仍是故障。
    fn require_base(&mut self, anchor: &str, base: &str, charge: bool) -> Check<()> {
        if !self.may_be_stale(base) {
            if charge {
                self.emit_at(json!([self.source, anchor, self.path]).to_string(), |site| Op::Charge(site.clone()));
            }
            return Ok(());
        }
        let (Ty::Inout(ty) | Ty::ReadOnly(ty)) = self.slot(base)? else { return Err("探测需要位置".into()); };
        let (kind, op): (String, fn(String, String, bool) -> Op) = match &self.pool.layouts[&ty] {
            Layout::Map(..) => ("i32".into(), |dst, base, charge| Op::Builtin(dst, Builtin::MapLength, vec![base], charge)),
            Layout::Array(_) => ("i32".into(), |dst, base, charge| Op::Builtin(dst, Builtin::ArrayLength, vec![base], charge)),
            _ => (ty, |dst, base, _| Op::Read(dst, base)),
        };
        let dst = self.temp(Ty::Value(kind));
        self.emit(anchor, op(dst, base.into(), charge));
        Ok(())
    }
    fn emit_collection_intrinsic(
        &mut self,
        id: &str,
        target: &c::Decl,
        dst: &str,
        args: &[String],
        charge: bool,
    ) -> Check<bool> {
        if target.id.pkg != "std.core" || !faux::standard::provides(target, |id| self.linked.decls.get(&key(id))) {
            return Ok(false);
        }
        match (target.id.name.as_str(), args) {
            ("Map.has" | "OrderedMap.has" | "Set.has", [table, key]) => {
                let table_layout = match self.slot(table)? {
                    Ty::Inout(name) | Ty::ReadOnly(name) => name,
                    _ => return Err("成员查询需要表位置".into()),
                };
                let item = match self.pool.layouts.get(&table_layout) {
                    Some(Layout::Map(_, elem)) => elem.clone(),
                    _ => return Err("成员查询需要表或集合布局".into()),
                };
                // 只探测位置。命中后也不读表项，否则嵌套集合会被整份复制。
                self.require_base(id, table, charge)?;
                let place = self.temp(Ty::ReadOnly(item));
                self.emit(id, Op::Const(dst.into(), json!(false)));
                let probe = self.region.steps.len();
                self.emit(id, Op::ProbePlace(place, table.clone(), PlaceProjection::Key(key.clone()), String::new()));
                self.emit(id, Op::Const(dst.into(), json!(true)));
                let join = self.region.steps.len();
                self.emit(id, Op::Mark);
                self.patch_probe_misses(vec![probe], join);
                Ok(true)
            }
            ("Set.insert", [table, item]) => {
                let optional = "optional<unit>".to_owned();
                self.pool.layouts.entry(optional.clone()).or_insert_with(|| {
                    Layout::Sum(Names::from([
                        ("some".into(), "unit".into()),
                        ("none".into(), "unit".into()),
                    ]))
                });
                let probe = format!("{id}$setInsert");
                let found = self.temp(Ty::Value(optional));
                self.require_base(id, table, charge)?;
                self.emit(&probe, Op::ProbeIndex(found.clone(), table.clone(), item.clone()));
                let present = self.temp(Ty::Value("bool".into()));
                self.emit(&probe, Op::IsCase(present.clone(), found, "some".into()));
                let result = self.choose(
                    &probe,
                    present,
                    Ty::Value("bool".into()),
                    |builder| builder.literal(&probe, "bool", json!(false)),
                    |builder| {
                        let unit = builder.unit(&probe)?;
                        builder.emit(id, Op::Put(table.clone(), item.clone(), unit));
                        builder.literal(&probe, "bool", json!(true))
                    },
                )?;
                self.emit(&probe, Op::Copy(dst.into(), result));
                Ok(true)
            }
            ("Set.remove", [_, _]) => {
                let optional = "optional<unit>".to_owned();
                self.pool.layouts.entry(optional.clone()).or_insert_with(|| {
                    Layout::Sum(Names::from([
                        ("some".into(), "unit".into()),
                        ("none".into(), "unit".into()),
                    ]))
                });
                let removed = self.temp(Ty::Value(optional));
                self.emit(
                    id,
                    Op::Builtin(removed.clone(), Builtin::MapRemove, args.to_vec(), charge),
                );
                self.emit(id, Op::IsCase(dst.into(), removed, "some".into()));
                Ok(true)
            }
            _ => Ok(false),
        }
    }
    fn probe_place(
        &mut self,
        nodes: &[c::Node],
        id: &str,
        anchor: &str,
        env: &Env,
        kind: Ty,
        misses: &mut Vec<usize>,
    ) -> Check<String> {
        use c::Op as C;
        let projected = node(nodes, id)?;
        let child = |index: usize| {
            projected.edges.get(index).map(|edge| edge.child.as_str()).ok_or("探测位置缺子节点")
        };
        let writable = matches!(kind, Ty::Inout(_));
        let dst = self.temp(kind);
        let op = match &projected.op {
            C::Component { id } => {
                let entity = self.expr(nodes, child(0)?, env)?;
                Op::ProbeComponentPlace(dst.clone(), entity, key(id), writable, String::new())
            }
            C::Field { .. } | C::Inside | C::Index => {
                let base_node = node(nodes, child(0)?)?;
                let layout = add_layout(&base_node.ty, &mut self.pool.layouts)?;
                let indexed_map = matches!(self.pool.layouts[&layout], Layout::Map(..));
                let base = self.expr(nodes, &base_node.key, env)?;
                let projection = match &projected.op {
                    C::Field { name } => PlaceProjection::Field(name.clone()),
                    C::Inside => PlaceProjection::Case("some".into()),
                    C::Index => {
                        let index = self.expr(nodes, child(1)?, env)?;
                        if indexed_map { PlaceProjection::Key(index) } else { PlaceProjection::Index(index) }
                    }
                    _ => unreachable!(),
                };
                match projection {
                    // 记录在，字段就在：先照常取字段，记录不在时由它报故障。
                    PlaceProjection::Field(name) if self.may_be_stale(&base) => {
                        let field = self.temp(self.slot(&dst)?);
                        self.emit(id, Op::Field(field.clone(), base, name));
                        Op::ProbePlace(dst.clone(), field, PlaceProjection::Identity, String::new())
                    }
                    projection => {
                        self.require_base(id, &base, false)?;
                        Op::ProbePlace(dst.clone(), base, projection, String::new())
                    }
                }
            }
            _ => {
                let base = self.expr(nodes, id, env)?;
                Op::ProbePlace(dst.clone(), base, PlaceProjection::Identity, String::new())
            }
        };
        misses.push(self.region.steps.len());
        self.emit(anchor, op);
        Ok(dst)
    }
    fn patch_probe_misses(&mut self, misses: Vec<usize>, failure: usize) {
        let failure = self.label(failure);
        for branch in misses {
            match &mut self.region.steps[branch].op {
                Op::ProbePlace(_, _, _, end) | Op::ProbeComponentPlace(_, _, _, _, end) => {
                    *end = failure.clone();
                }
                _ => unreachable!(),
            }
        }
    }
    fn probe_value(&mut self, nodes: &[c::Node], child: &c::Node, load: &c::Node, env: &Env) -> Check<String> {
        let optional = add_layout(&load.ty, &mut self.pool.layouts)?;
        let payload = add_layout(&child.ty, &mut self.pool.layouts)?;
        let anchor = &load.key;
        let mut misses = vec![];
        let position = self.probe_place(nodes, &child.key, anchor, env, Ty::ReadOnly(payload.clone()), &mut misses)?;
        let value = self.temp(Ty::Value(payload));
        self.emit(anchor, Op::Read(value.clone(), position));
        let result = self.temp(Ty::Value(optional));
        self.emit(anchor, Op::PackSum(result.clone(), "some".into(), value));
        let jump = self.region.steps.len();
        self.emit(anchor, Op::Jump(String::new()));
        let failure = self.region.steps.len();
        let unit = self.unit(anchor)?;
        self.emit(anchor, Op::PackSum(result.clone(), "none".into(), unit));
        let join = self.region.steps.len();
        self.emit(anchor, Op::Mark);
        self.region.steps[jump].op = Op::Jump(self.label(join));
        self.patch_probe_misses(misses, failure);
        Ok(result)
    }
    fn choose(
        &mut self,
        id: &str,
        test: String,
        kind: Ty,
        yes: impl FnOnce(&mut Self) -> Check<String>,
        no: impl FnOnce(&mut Self) -> Check<String>,
    ) -> Check<String> {
        let branch = self.region.steps.len();
        self.emit(id, Op::Branch(test.clone(), String::new(), String::new()));
        let dst = self.temp(kind);
        let start_yes = self.region.steps.len();
        let first = yes(self)?;
        let jump = if self.returned() {
            None
        } else {
            self.emit(id, Op::Copy(dst.clone(), first));
            let jump = self.region.steps.len();
            self.emit(id, Op::Jump(String::new()));
            Some(jump)
        };
        let start_no = self.region.steps.len();
        let second = no(self)?;
        // 这一支可以一条指令都没有（直接用已有的槽），那时最后一条是上一支的跳转。
        if self.region.steps.len() == start_no || !self.returned() {
            self.emit(id, Op::Copy(dst.clone(), second));
        }
        if let Some(jump) = jump {
            let join = self.region.steps.len();
            self.emit(id, Op::Mark);
            self.region.steps[jump].op = Op::Jump(self.label(join));
        }
        self.region.steps[branch].op =
            Op::Branch(test, self.label(start_yes), self.label(start_no));
        Ok(dst)
    }
    fn numeric_layout(&mut self, ty: &c::Ty) -> Check<String> {
        let id = layout(ty)?;
        if let Some(number) = number(ty) {
            self.pool
                .layouts
                .entry(id.clone())
                .or_insert(Layout::Number(number));
        }
        Ok(id)
    }
    fn adjusted(&mut self, id: &str, src: String, patches: &[&c::Patch]) -> Check<String> {
        use faux_exec::number::Adjustment;
        let fixed = patches.iter().filter(|p| p.when.is_none()).copied().collect::<Vec<_>>();
        let (delta, scale, floor, cap) = adjustments(&fixed)?;
        let kind = self.slot(&src)?;
        let Ty::Value(layout) = &kind else { return Err("调整目标不是数值".into()); };
        let number = Number::of(&self.pool.layouts[layout]).ok_or("调整目标不是数值")?;
        // 没有通知命中时，要保留浮点原值的负零、非有限值和 NaN 负载。
        let any = if fixed.is_empty() && matches!(number, Number::F32 | Number::F64) {
            Some(self.literal(id, "bool", json!(false))?)
        } else { None };
        let mut conditional = vec![];
        for patch in patches {
            // 原值求出后，按声明顺序逐项判断和计费，最终只执行一次精确调整。
            let guard = if let Some(root) = &patch.when {
                let flag = self.clause_expression(patch, root, &Env::new(), Env::new())?;
                let (delta, scale, floor, cap) = adjustments(&[patch])?;
                let term = if delta.0.is_none() {
                    Adjustment::Add(delta.to_string())
                } else {
                    match patch.advice {
                        c::Advice::Add { .. } => Adjustment::Add(delta.to_string()),
                        c::Advice::Scale { .. } => Adjustment::Scale(scale.to_string()),
                        c::Advice::AtLeast { .. } => Adjustment::AtLeast(floor.unwrap().to_string()),
                        c::Advice::AtMost { .. } => Adjustment::AtMost(cap.unwrap().to_string()),
                        _ => return Err("调整量未求出".into()),
                    }
                };
                conditional.push((flag.clone(), term));
                let branch = self.region.steps.len();
                self.emit(id, Op::Branch(flag.clone(), String::new(), String::new()));
                Some((branch, flag))
            } else { None };
            let mut path = self.path.clone();
            path.push(json!({"patch":patch.id}));
            self.emit_at(json!([key(&patch.id), "$adjust", path]).to_string(), |site| Op::Charge(site.clone()));
            if let Some(flag) = &any { self.emit(id, Op::Const(flag.clone(), json!(true))); }
            if let Some((branch, flag)) = guard {
                let join = self.region.steps.len();
                self.emit(id, Op::Mark);
                self.region.steps[branch].op = Op::Branch(flag, self.label(branch + 1), self.label(join));
            }
        }
        let adjust = |builder: &mut Self| {
            let dst = builder.temp(kind.clone());
            builder.emit(id, Op::Adjust {
                dst: dst.clone(), src: src.clone(),
                delta: delta.to_string(), scale: scale.to_string(),
                floor: floor.map(|n| n.to_string()), cap: cap.map(|n| n.to_string()),
                conditional,
            });
            Ok(dst)
        };
        match any {
            Some(flag) => self.choose(id, flag, kind.clone(), adjust, |_| Ok(src.clone())),
            None => adjust(self),
        }
    }
}
pub(crate) fn adjustments(patches: &[&c::Patch]) -> Check<(Coefficient, Coefficient, Option<Coefficient>, Option<Coefficient>)> {
    use c::Advice::*;
    let mut delta = Exact::integer(0);
    let mut scale = Exact::integer(1);
    let (mut floor, mut cap) = (None::<Exact>, None::<Exact>);
    let mut finite = true;
    for patch in patches {
        let (Add { n } | Scale { n } | AtLeast { n } | AtMost { n }) = &patch.advice else { return Err("调整组混入顺序层".into()); };
        let kind = number(&patch.api.result).ok_or("调整目标不是数值")?;
        let amount = if let Some(raw) = n.as_number() {
            let exact: Exact = raw.to_string().parse().map_err(|_| "调整量不是十进制数")?;
            match kind {
                Number::F32 | Number::F64 if exact.float_bits(kind == Number::F32).is_none() => None,
                Number::Integer { .. } if !kind.fits(n) => return Err("调整量不是目标类型的整数".into()),
                Number::Fix if exact.nearest_fixed().is_none() => return Err("定点调整量越界".into()),
                _ => Some(exact),
            }
        } else if matches!(kind, Number::F32 | Number::F64) {
            let bits = kind.from_literal(n).and_then(|raw| raw.as_u64()).ok_or("浮点调整量位型无效")?;
            Exact::float(bits, kind == Number::F32)
        } else { return Err("调整量不是数值".into()); };
        let Some(amount) = amount else { finite = false; continue; };
        match patch.advice {
            Add { .. } => delta = delta.add(&amount), Scale { .. } => scale = scale.mul(&amount),
            AtLeast { .. } => floor = Some(floor.map_or_else(|| amount.clone(), |old| old.max(amount.clone()))),
            AtMost { .. } => cap = Some(cap.map_or_else(|| amount.clone(), |old| old.min(amount.clone()))),
            _ => unreachable!(),
        }
    }
    Ok((Coefficient(finite.then_some(delta)), Coefficient(Some(scale)), floor.map(|x| Coefficient(Some(x))), cap.map(|x| Coefficient(Some(x)))))
}
fn child_key<'a>(edges: &'a [c::Edge]) -> impl Fn(usize) -> Result<&'a str, &'static str> {
    move |i| edges.get(i).map(|edge| edge.child.as_str()).ok_or("子节点缺失")
}

impl Builder<'_> {
    fn expr<'n>(&mut self, nodes: &'n [c::Node], mut id: &'n str, env: &Env) -> Check<String> {
        let mut owned_env: Option<Env> = None;
        loop {
            let current_env = owned_env.as_ref().unwrap_or(env);
            let patches = self
                .linked
                .patches
                .iter()
                .filter(|patch| key(&patch.target.decl) == self.source && patch.target.key == id
                    && !matches!(patch.advice, c::Advice::ExtraCase { .. }))
                .collect::<Vec<_>>();
            let n = node(nodes, id)?;
            let op = &n.op;
            if !patches.is_empty() && matches!(op, c::Op::Bind { .. } | c::Op::Alias { .. })
                && faux::lineage::temporary_projection(n, |id| node(nodes, id).ok()).is_none() {
                let (slot, alias) = match op {
                    c::Op::Bind { slot } => (slot, false),
                    c::Op::Alias { slot } => (slot, true),
                    _ => unreachable!(),
                };
                let kind = if alias { port(slot)? } else { Ty::Inout(layout(&slot.ty)?) };
                let place = self.temp(kind.clone());
                let value = self.woven(nodes, id, current_env, &patches, None, Some(&place))?;
                if self.returned() { return Ok(value); }
                let scope = owned_env.get_or_insert_with(|| env.clone());
                scope.insert(slot.key.clone(), (place, kind));
                id = &n.edges[1].child;
                continue;
            }
            if patches.is_empty()
                && !n.edges.iter().any(|e| matches!(e.r#use, c::Use::Consume | c::Use::Probe))
            {
                match op {
                    c::Op::Bind { slot } | c::Op::Alias { slot } => {
                        let first = n.edges.first().map(|e| e.child.as_str()).ok_or("子节点缺失")?;
                        let second = n.edges.get(1).map(|e| e.child.as_str()).ok_or("子节点缺失")?;
                        let init = self.expr(nodes, first, current_env)?;
                        let init_kind = self.slot(&init)?;
                        let (place, kind) = if matches!(
                            init_kind,
                            Ty::EntityCursor(_)
                                | Ty::QueryCursor(..)
                                | Ty::InputCursor(_)
                                | Ty::FrozenCursor(_)
                                | Ty::ArrayCursor(..)
                        ) {
                            (init, init_kind)
                        } else if matches!(op, c::Op::Bind { .. }) {
                            let kind = Ty::Inout(layout(&slot.ty)?);
                            let dst = self.temp(kind.clone());
                            self.emit(id, Op::Local(dst.clone(), init));
                            (dst, kind)
                        } else {
                            let kind = self.slot(&init)?;
                            (init, kind)
                        };
                        let scope = owned_env.get_or_insert_with(|| env.clone());
                        scope.insert(slot.key.clone(), (place, kind));
                        id = second;
                        continue;
                    }
                    c::Op::Block | c::Op::Mark { .. } => {
                        let mut last = None;
                        for e in &n.edges {
                            last = Some(self.expr(nodes, &e.child, current_env)?);
                            if self.returned() {
                                return Ok(last.unwrap());
                            }
                        }
                        return if matches!(&n.ty, c::Ty::Prim { name } if name == "unit") {
                            self.unit(id)
                        } else {
                            last.ok_or("值块缺结果".into())
                        };
                    }
                    _ => {}
                }
            }
            return if matches!(op, c::Op::Apply { .. } | c::Op::CallFn | c::Op::Start { .. } | c::Op::Schedule { .. })
                || patches.is_empty()
            {
                self.base(nodes, id, current_env)
            } else {
                self.woven(nodes, id, current_env, &patches, None, None)
            };
        }
    }
    fn woven(
        &mut self,
        nodes: &[c::Node],
        id: &str,
        env: &Env,
        patches: &[&c::Patch],
        call: Option<&CallWindow>,
        binding: Option<&str>,
    ) -> Check<String> {
        let Some(index) = patches.iter().position(|patch| !patch.advice.is_adjustment()) else {
            let value =
                if let Some(CallWindow { target: CallTarget::Closure { value, place, cases }, args, .. }) = call {
                    self.invoke_closure(node(nodes, id)?, value, place, cases, args)?
                } else if let Some(CallWindow { target: CallTarget::Queued { called, delay }, args, .. }) = call {
                    self.emit(id, match delay {
                        Some(frames) => Op::Schedule(called.clone(), args.clone(), frames.clone()),
                        None => Op::Start(called.clone(), args.clone()),
                    });
                    self.unit(id)?
                } else if let Some(CallWindow { target: CallTarget::Direct(plan), args: window, .. }) = call {
                    let result = add_layout(&node(nodes, id)?.ty, &mut self.pool.layouts)?;
                    let dst = self.temp(Ty::Value(result));
                    let (target, actuals) = self.linked.call_target(plan)?;
                    if target.body.is_none()
                        && !self.linked.patches.iter().any(|patch| {
                            patch.target.decl == target.id && patch.target.key == "$entry"
                        })
                    {
                        let args: Vec<String> = target
                            .api
                            .params
                            .iter()
                            .map(|slot| window[&slot.key].clone())
                            .collect();
                        if let Some(intrinsic) = runtime_builtin(target, self.linked, &self.pool.layouts) {
                            self.emit(id, Op::Builtin(dst.clone(), intrinsic, args, true));
                        } else if !self.emit_collection_intrinsic(id, target, &dst, &args, true)? {
                            self.emit(
                                id,
                                Op::ExternCall(dst.clone(), key(&target.id), args, true),
                            );
                        }
                    } else {
                        self.emit(
                            id,
                            Op::Call(
                                dst.clone(),
                                region_key(&target.id, &actuals),
                                window.clone(),
                            ),
                        );
                    }
                    dst
                } else if id == "$entry" {
                    // 子句的入口只包住它的体。下游仍在原子句的词法环境中执行。
                    let parent = self.linked.patches.iter().find(|p| key(&p.id) == self.source)
                        .ok_or("子句入口无所属通知")?;
                    let root = &parent.body.as_ref().ok_or("子句缺通知体")?.root;
                    self.clause_value(parent, nodes, root, env)?
                } else if let Some(place) = binding {
                    let init = node(nodes, id)?;
                    let src = self.expr(nodes, &init.edges[0].child, env)?;
                    if self.returned() { return Ok(src); }
                    self.emit(id, if matches!(init.op, c::Op::Bind { .. }) {
                        Op::Local(place.into(), src)
                    } else {
                        Op::Copy(place.into(), src)
                    });
                    self.unit(id)?
                } else {
                    self.base(nodes, id, env)?
                };
            return if patches.is_empty() || self.returned() {
                Ok(value)
            } else {
                self.adjusted(id, value, patches)
            };
        };
        let patch = patches[index];
        let tail = patches[..index]
            .iter()
            .chain(&patches[index + 1..])
            .copied()
            .collect::<Vec<_>>();
        let mut scope = Env::new();
        if let Some(call) = call && matches!(patch.advice, c::Advice::Around | c::Advice::Replace) {
            for param in &patch.api.params {
                let src = call.args.get(&param.key).ok_or("调用位点缺少形参")?;
                // 调用位点的 own 形参是通知自己的可写槽，可以移交给 next。
                let local = match self.slot(src)? {
                    Ty::Value(ty) if param.mode == c::Mode::Own => {
                        let place = self.temp(Ty::Inout(ty.clone()));
                        self.emit(id, Op::Local(place.clone(), src.clone()));
                        (place, Ty::Inout(ty))
                    }
                    kind => (src.clone(), kind),
                };
                scope.insert(param.key.clone(), local);
            }
        }
        // 顺序通知在本层入口判定。即使通知体在下层之后执行，也要保留本次入口的值。
        let test = patch.when.as_deref().map(|root|
            self.clause_expression(patch, root, env, Env::new())).transpose()?;
        let advice_body = |builder: &mut Self, scope: &Env| -> Check<String> {
            let around = matches!(patch.advice, c::Advice::Around);
            if around {
                builder.downstream.push(NodeAdvice {
                    source: builder.source.clone(),
                    path: builder.path.clone(),
                    nodes: nodes.to_vec(),
                    node: id.into(),
                    scope: env.clone(),
                    layers: tail.iter().map(|layer| layer.id.clone()).collect(),
                    call: call.cloned(),
                    binding: binding.map(str::to_owned),
                });
            }
            let value = builder.node_clause(patch, env, scope.clone());
            if around {
                builder.downstream.pop();
            }
            value
        };
        match patch.advice {
            c::Advice::Around | c::Advice::Replace => {
                if let Some(test) = test {
                    let ty = if id == "$entry" {
                        let parent = self.linked.patches.iter().find(|p| key(&p.id) == self.source)
                            .ok_or("子句入口无所属通知")?;
                        &node(nodes, &parent.body.as_ref().ok_or("子句缺通知体")?.root)?.ty
                    } else if matches!(node(nodes, id)?.op, c::Op::Mark { .. } | c::Op::Bind { .. } | c::Op::Alias { .. }) {
                        &patch.api.result
                    } else { &node(nodes, id)?.ty };
                    let layout = add_layout(ty, &mut self.pool.layouts)?;
                    self.choose(id, test, Ty::Value(layout), |builder| advice_body(builder, &scope),
                        |builder| builder.woven(nodes, id, env, &tail, call, binding))
                } else { advice_body(self, &scope) }
            }
            c::Advice::Before => {
                let value = if let Some(test) = test {
                    self.choose(id, test, Ty::Value("unit".into()), |builder| advice_body(builder, &scope),
                        |builder| builder.unit(id))?
                } else { advice_body(self, &scope)? };
                if self.returned() {
                    return Ok(value);
                }
                self.woven(nodes, id, env, &tail, call, binding)
            }
            c::Advice::Map | c::Advice::After => {
                let downstream = self.woven(nodes, id, env, &tail, call, binding)?;
                if self.returned() {
                    return Ok(downstream);
                }
                let Ty::Value(layout) = self.slot(&downstream)? else {
                    return Err("通知结果不是值槽".into());
                };
                let kind = Ty::ReadOnly(layout.clone());
                let position = self.temp(kind.clone());
                self.emit(id, Op::ReadOnlyLocal(position.clone(), downstream.clone()));
                scope.insert("$result".into(), (position, kind));
                let apply = |builder: &mut Self| {
                    let value = advice_body(builder, &scope)?;
                    Ok(if patch.advice == c::Advice::Map { value } else { downstream.clone() })
                };
                if let Some(test) = test {
                    self.choose(id, test, Ty::Value(layout), apply, |_| Ok(downstream.clone()))
                } else { apply(self) }
            }
            _ => Err("未支持节点通知种类".into()),
        }
    }
    // 新增分支与普通节点子句具有相同的词法作用域和独立的返回出口。
    fn node_clause(&mut self, patch: &c::Patch, host: &Env, scope: Env) -> Check<String> {
        let root = &patch.body.as_ref().ok_or("节点子句没有体")?.root;
        self.clause_expression(patch, root, host, scope)
    }
    fn clause_expression(&mut self, patch: &c::Patch, root: &str, host: &Env, mut scope: Env) -> Check<String> {
        let mut body = patch.body.clone().ok_or("节点子句没有体")?;
        instantiate_nodes(self.linked, &mut body.nodes, self.types)?;
        for (name, value) in host {
            scope.insert(format!("host.{name}"), value.clone());
        }
        let layer = self.linked.patches.iter().filter(|item| item.target == patch.target)
            .position(|item| item.id == patch.id).ok_or("节点子句不在有效链中")?;
        let condition = patch.when.as_deref() == Some(root);
        let owner = if condition { self.linked.guard_owner(patch) } else { &patch.id };
        let original = std::mem::replace(&mut self.source, key(owner));
        self.path.push(json!({"patch":patch.id,"layer":layer}));
        let produced = if condition {
            self.expr(&body.nodes, root, &scope)
        } else {
            self.clause_entry(patch, &body, &scope, true)
        };
        self.path.pop();
        self.source = original;
        produced
    }
    fn clause_entry(&mut self, patch: &c::Patch, body: &c::Body, env: &Env, local: bool) -> Check<String> {
        let layers = self.linked.patches.iter()
            .filter(|p| p.target.decl == patch.id && p.target.key == "$entry").collect::<Vec<_>>();
        if !layers.is_empty() {
            self.woven(&body.nodes, "$entry", env, &layers, None, None)
        } else if local {
            self.clause_value(patch, &body.nodes, &body.root, env)
        } else {
            self.expr(&body.nodes, &body.root, env)
        }
    }
    fn clause_value(&mut self, patch: &c::Patch, nodes: &[c::Node], root: &str, env: &Env) -> Check<String> {
        if matches!(patch.advice, c::Advice::Before | c::Advice::After) && nodes.iter().any(|node| node.op == c::Op::Ret) {
            return Err("前后通知不能 return".into());
        }
        self.local_value(&patch.id, &patch.target.key, nodes, root, env)
    }
    // 子句和变体回退都在宿主区域展开。return 只交回这段计算的结果。
    fn local_value(&mut self, owner: &c::Id, id: &str, nodes: &[c::Node], root: &str, env: &Env) -> Check<String> {
        if !nodes.iter().any(|node| node.op == c::Op::Ret) { return self.expr(nodes, root, env); }
        let ty = add_layout(&node(nodes, root)?.ty, &mut self.pool.layouts)?;
        let result = self.temp(Ty::Value(ty));
        self.node_exits.push(NodeExit {
            owner: key(owner), result, cleanups: self.cleanups.len(), jumps: vec![],
        });
        let produced = self.expr(nodes, root, env);
        let exit = self.node_exits.pop().unwrap();
        let produced = produced?;
        let mut jumps = exit.jumps;
        if !self.returned() {
            self.emit(id, Op::Copy(exit.result.clone(), produced));
            jumps.push(self.region.steps.len());
            self.emit(id, Op::Jump(String::new()));
        }
        if !jumps.is_empty() {
            let join = self.region.steps.len();
            self.emit(id, Op::Mark);
            for jump in jumps {
                self.region.steps[jump].op = Op::Jump(self.label(join));
            }
        }
        Ok(exit.result)
    }
    // 每个递归调用保留当前操作需要的临时值，避免为普通表达式逐层分配
    // 迭代、参数窗口和模式匹配的全部临时空间。
    fn base(&mut self, nodes: &[c::Node], id: &str, env: &Env) -> Check<String> {
        use c::Op as C;
        let n = node(nodes, id)?;
        let kids = &n.edges;
        if matches!(n.op, C::MakeFnInstance { .. }) { return self.make_closure(nodes, n, env); }
        if n.op == C::CallFn { return self.call_closure(nodes, n, env); }
        if kids.iter().any(|e| {
            matches!(e.r#use, c::Use::Consume) && !matches!(n.op, C::Next { .. } | C::Arguments { .. } | C::Load)
                || matches!(e.r#use, c::Use::Probe) && !matches!(n.op, C::Load)
        }) {
            return Err("未支持消耗或探测边".into());
        }
        match &n.op {
            C::ConstParam { .. } | C::Lit { .. } | C::Block | C::Mark { .. } | C::Loop
            | C::Brk { .. } | C::Cont { .. } | C::Yield | C::Snapshot | C::WithScope { .. }
            | C::DeferScope { .. } => self.control_node(nodes, n, env),
            C::Resource { .. } | C::Spawn | C::Destroy | C::Install { .. } | C::Remove { .. }
            | C::Component { .. } | C::Query { .. } | C::OpenCursor { .. } | C::AdvanceRow { .. }
            | C::Advance => self.entity_or_cursor(nodes, n, env),
            C::Field { .. } | C::Index | C::Inside | C::Load | C::Store | C::Insert | C::InsertKey
            | C::Lift | C::Local { .. } | C::LocalPos { .. } | C::Bind { .. } | C::Alias { .. }
            | C::Constant { .. } | C::EntryId { .. } | C::EntryName | C::RegistryGet { .. }
                => self.storage_node(nodes, n, env),
            C::Arguments { .. } => self.argument_node(nodes, n, env),
            C::Apply { .. } | C::Start { .. } | C::Schedule { .. }
            | C::Emit | C::Events { .. } | C::Next { .. } => self.call_node(nodes, n, env),
            C::Binary { .. } | C::Convert | C::Branch => self.operation_node(nodes, n, env),
            _ => self.result_node(nodes, n, env),
        }
    }
    fn make_closure(&mut self, nodes: &[c::Node], n: &c::Node, env: &Env) -> Check<String> {
        use c::Op as C;
        let id = n.key.as_str();
        let kids = &n.edges;
        let C::MakeFnInstance { target, types } = &n.op else { unreachable!() };
        let (layout, cases) = self.closure_cases(&n.ty)?;
        let instance = region_key(target, types);
        let case = cases.get(&instance).ok_or("函数值目标签名不符")?;
        let api = closure_api(self.linked, &self.linked.decls[&key(target)], types)?;
        let captures = &api.captures;
        if captures.len() != kids.len() { return Err("捕获槽数量不符".into()); }
        let mut fields = Names::new();
        for (slot, edge) in captures.iter().zip(kids) {
            fields.insert(slot.key.clone(), self.expr(nodes, &edge.child, env)?);
        }
        let payload = match &self.pool.layouts[case] {
            Layout::Array(inner) => inner,
            _ => case,
        };
        let record = self.temp(Ty::Value(payload.clone()));
        self.emit(id, Op::PackRecord(record.clone(), fields));
        let record = if matches!(&self.pool.layouts[case], Layout::Array(_)) {
            let empty = self.literal(id, case, json!([]))?;
            let place = self.temp(Ty::Inout(case.clone()));
            self.emit(id, Op::Local(place.clone(), empty));
            let zero = self.literal(id, "i32", json!(0))?;
            self.emit(id, Op::Insert(place.clone(), zero, record));
            let value = self.temp(Ty::Value(case.clone()));
            self.emit(id, Op::Read(value.clone(), place));
            value
        } else { record };
        let dst = self.temp(Ty::Value(layout));
        self.emit(id, Op::PackSum(dst.clone(), instance, record));
        Ok(dst)
    }
    fn control_node(&mut self, nodes: &[c::Node], n: &c::Node, env: &Env) -> Check<String> {
        use c::Op as C;
        let id = n.key.as_str();
        let kids = &n.edges;
        let get = child_key(kids);
        match &n.op {
            C::ConstParam { name } => return Err(format!("常量形参 `{name}` 尚未实例化")),
            C::Lit { v } => {
                if v.is_null() && layout(&n.ty).as_deref() == Ok("unit") {
                    self.unit(id)
                } else {
                    let ty = self.numeric_layout(&n.ty)?;
                    let value = if let Some(number) = number(&n.ty) {
                        number.from_literal(v).ok_or("数值字面量超出布局")?
                    } else {
                        v.clone()
                    };
                    self.literal(id, &ty, value)
                }
            }
            C::Block | C::Mark { .. } => {
                let mut last = None;
                for e in kids {
                    last = Some(self.expr(nodes, &e.child, env)?);
                    if self.returned() {
                        return Ok(last.unwrap());
                    }
                }
                if matches!(n.op, C::Mark { .. }) || matches!(&n.ty, c::Ty::Prim { name } if name == "unit") {
                    self.unit(id)
                } else {
                    last.ok_or("值块缺结果".into())
                }
            }
            C::Loop => {
                let entry = self.region.steps.len();
                self.path.push(json!({"loop":"header"}));
                self.emit(id, Op::Mark);
                self.path.pop();
                self.loops.push(LoopExit {
                    entry,
                    header: self.label(entry),
                    breaks: vec![],
                    cleanup_depth: self.cleanups.len(),
                });
                let value = self.expr(nodes, get(0)?, env)?;
                let LoopExit { header, breaks, .. } = self.loops.pop().unwrap();
                if !self.returned() {
                    self.emit(id, Op::Back(header));
                }
                if breaks.is_empty() {
                    return Ok(value);
                }
                let end = self.region.steps.len();
                let value = self.unit(id)?;
                let label = self.label(end);
                for exit in breaks {
                    self.region.steps[exit].op = Op::Jump(label.clone());
                }
                Ok(value)
            }
            C::Brk { depth } | C::Cont { depth } => {
                let index = self
                    .loops
                    .len()
                    .checked_sub(1 + *depth as usize)
                    .ok_or("循环出口越界")?;
                let value = self.unit(id)?;
                let depth = self.loops[index].cleanup_depth;
                if matches!(n.op, C::Brk { .. }) {
                    self.run_cleanups(depth, c::Exit::Broken, id)?;
                    let exit = self.region.steps.len();
                    self.loops[index].breaks.push(exit);
                    self.emit(id, Op::Jump(String::new()));
                } else {
                    self.run_cleanups(depth, c::Exit::Continued, id)?;
                    self.emit(id, Op::Back(self.loops[index].header.clone()));
                }
                Ok(value)
            }
            C::Yield => {
                self.emit(id, Op::Yield);
                self.unit(id)
            }
            C::Snapshot => {
                let dst = self.temp(Ty::Value(layout(&n.ty)?));
                self.emit(id, Op::Snapshot(dst.clone()));
                Ok(dst)
            }
            C::WithScope { on_exit } | C::DeferScope { on_exit } => {
                let cleanup = node(nodes, get(1)?)?;
                if matches!(cleanup.op, C::Block) && cleanup.edges.is_empty() {
                    return self.expr(nodes, get(0)?, env);
                }
                let depth = self.cleanups.len();
                self.cleanups.push(Cleanup {
                    source: self.source.clone(),
                    path: self.path.clone(),
                    nodes: nodes.to_vec(),
                    root: cleanup.key.clone(),
                    env: env.clone(),
                    exits: on_exit.clone(),
                });
                let value = self.expr(nodes, get(0)?, env)?;
                if !self.returned() {
                    self.run_cleanups(depth, c::Exit::Normal, id)?;
                }
                self.cleanups.pop();
                Ok(value)
            }
            _ => unreachable!(),
        }
    }
    fn entity_or_cursor(&mut self, nodes: &[c::Node], n: &c::Node, env: &Env) -> Check<String> {
        use c::Op as C;
        let id = n.key.as_str();
        let kids = &n.edges;
        let ty = layout(&n.ty);
        let get = child_key(kids);
        match &n.op {
            C::Resource { id: res, .. } => {
                let dst = self.temp(Ty::Inout(ty?));
                self.emit(id, Op::Resource(dst.clone(), key(res)));
                Ok(dst)
            }
            C::Spawn => {
                ensure_prim_layout("entity", &mut self.pool.layouts);
                let dst = self.temp(Ty::Value("entity".into()));
                self.emit(id, Op::Spawn(dst.clone()));
                Ok(dst)
            }
            C::Destroy | C::Install { .. } | C::Remove { .. } => {
                let entity = self.expr(nodes, get(0)?, env)?;
                let op = match &n.op {
                    C::Install { id: component } => {
                        Op::Attach(entity, key(component), self.expr(nodes, get(1)?, env)?)
                    }
                    C::Remove { id: component } => Op::DetachEntity(entity, key(component)),
                    _ => Op::Destroy(entity),
                };
                self.emit(id, op);
                self.unit(id)
            }
            C::Component { id: component } => {
                let entity = self.expr(nodes, get(0)?, env)?;
                let writable = n.access == c::Access::Write;
                let dst = self.temp(if writable {
                    Ty::Inout(ty?)
                } else {
                    Ty::ReadOnly(ty?)
                });
                self.emit(
                    id,
                    Op::EntityComponent(dst.clone(), entity, key(component), writable),
                );
                Ok(dst)
            }
            C::Query { required } => {
                ensure_prim_layout("entity", &mut self.pool.layouts);
                let keys = required.iter().map(key).collect::<Vec<_>>();
                let dst = self.temp(Ty::EntityCursor(keys.clone()));
                self.emit(id, Op::OpenEntities(dst.clone(), keys));
                Ok(dst)
            }
            C::OpenCursor {
                source: c::CursorSource::Rows { terms, pairs },
            } => {
                ensure_prim_layout("entity", &mut self.pool.layouts);
                let terms = terms
                    .iter()
                    .map(|(component, access)| {
                        (
                            key(component),
                            match access {
                                c::QueryTerm::Read => QueryAccess::Read,
                                c::QueryTerm::Write => QueryAccess::Write,
                                c::QueryTerm::Optional => QueryAccess::Optional,
                                c::QueryTerm::Without => QueryAccess::Without,
                            },
                        )
                    })
                    .collect::<Vec<_>>();
                for (component, access) in &terms {
                    if *access == QueryAccess::Optional {
                        self.pool.layouts.insert(
                            format!("optional<{component}>"),
                            Layout::Sum(Names::from([
                                ("some".into(), component.clone()),
                                ("none".into(), "unit".into()),
                            ])),
                        );
                    }
                }
                let dst = self.temp(Ty::QueryCursor(terms.clone(), *pairs));
                self.emit(id, Op::OpenQuery(dst.clone(), terms, *pairs));
                Ok(dst)
            }
            C::OpenCursor {
                source: c::CursorSource::Inputs { id: input },
            } => {
                let ty = key(input);
                let dst = self.temp(Ty::InputCursor(ty.clone()));
                self.emit(id, Op::OpenInputs(dst.clone(), ty));
                Ok(dst)
            }
            C::OpenCursor {
                source: c::CursorSource::Registry { id: registry },
            } => {
                let decl = &self.linked.decls[&key(registry)];
                let row = registry_row_type(registry, &decl.api.result);
                let layout = add_layout(&row, &mut self.pool.layouts)?;
                let rows = self.tables[&key(registry)]
                    .iter()
                    .map(|(name, value)| {
                        let value =
                            transform(self.linked, self.tables, &decl.api.result, value, None)?;
                        Ok(json!({"0":name,"1":value}))
                    })
                    .collect::<Check<_>>()?;
                let dst = self.temp(Ty::FrozenCursor(layout.clone()));
                self.emit(id, Op::OpenFrozen(dst.clone(), layout, rows));
                Ok(dst)
            }
            C::OpenCursor {
                source: c::CursorSource::Sequence,
            } => {
                let id = &cursor_site(nodes, id);
                let mut base = self.expr(nodes, get(0)?, env)?;
                let (ty, writable) = match self.slot(&base)? {
                    Ty::Inout(ty) => (ty, true),
                    Ty::ReadOnly(ty) => (ty, false),
                    // 刚算出来的数组还没有位置，给它一个只读的。
                    Ty::Value(ty) => {
                        let place = self.temp(Ty::ReadOnly(ty.clone()));
                        self.emit(id, Op::ReadOnlyLocal(place.clone(), base));
                        base = place;
                        (ty, false)
                    }
                    _ => return Err("序列游标需要位置".into()),
                };
                let element = match &self.pool.layouts[&ty] {
                    Layout::Array(element) | Layout::FixedArray(element, _) => element.clone(),
                    Layout::Map(key, _) => {
                        // 打开时把键列出来，逐个走这份名单。
                        let element = key.clone();
                        let list = format!("array<{element}>");
                        self.pool.layouts.insert(list.clone(), Layout::Array(element.clone()));
                        let keys = self.temp(Ty::Value(list.clone()));
                        self.emit(id, Op::Builtin(keys.clone(), Builtin::MapKeys, vec![base.clone()], false));
                        let place = self.temp(Ty::ReadOnly(list));
                        self.emit(id, Op::ReadOnlyLocal(place.clone(), keys));
                        let dst = self.temp(Ty::ArrayCursor(element, false));
                        self.emit(id, Op::OpenArray(dst.clone(), place, false));
                        self.tables_open.insert(dst.clone(), base);
                        return Ok(dst);
                    }
                    _ => return Err("未支持非数组序列游标".into()),
                };
                let dst = self.temp(Ty::ArrayCursor(element, writable));
                self.emit(id, Op::OpenArray(dst.clone(), base, writable));
                Ok(dst)
            }
            C::AdvanceRow { pattern, slots } => {
                let cursor = self.expr(nodes, get(0)?, env)?;
                if let Ty::ArrayCursor(element, writable) = self.slot(&cursor)? {
                    let id = &cursor_site(nodes, id);
                    let dst = self.temp(if writable {
                        Ty::Inout(element)
                    } else {
                        Ty::ReadOnly(element)
                    });
                    let table = self.tables_open.get(&cursor).cloned();
                    if let Some(table) = &table {
                        // 表的位置每次取行都要还在，走完的那一次也不例外。
                        let live = self.temp(Ty::Value("i32".into()));
                        self.emit(id, Op::Builtin(live, Builtin::MapLength, vec![table.clone()], false));
                    }
                    let advance = self.region.steps.len();
                    self.emit(
                        id,
                        Op::AdvanceArray(cursor.clone(), dst.clone(), String::new()),
                    );
                    let mut scope = env.clone();
                    let mut misses = vec![];
                    match table {
                        Some(table) => self.bind_table_row(id, pattern, &table, &dst, slots, &mut scope, &mut misses)?,
                        None => self.bind_row_place(id, pattern, &dst, slots, &mut scope, &mut misses)?,
                    }
                    let result = self.expr(nodes, get(1)?, &scope)?;
                    let skip = self.region.steps.len();
                    let falls = !self.returned();
                    if falls {
                        self.emit(id, Op::Jump(String::new()));
                    }
                    let end = self.region.steps.len();
                    self.expr(nodes, get(2)?, env)?;
                    self.region.steps[advance].op = Op::AdvanceArray(cursor, dst, self.label(end));
                    if falls || !misses.is_empty() {
                        let join = self.region.steps.len();
                        self.pattern_target(id, &mut misses);
                        if falls {
                            self.region.steps[skip].op = Op::Jump(self.label(join));
                        }
                    }
                    return Ok(result);
                }
                if let Ty::FrozenCursor(layout) = self.slot(&cursor)? {
                    let row = self
                        .linked
                        .decls
                        .values()
                        .filter(|decl| decl.kind == c::Kind::Registry)
                        .map(|decl| registry_row_type(&decl.id, &decl.api.result))
                        .find(|ty| crate::lower::layout(ty).as_ref() == Ok(&layout))
                        .ok_or("冻结游标缺注册表行布局")?;
                    let mut scope = env.clone();
                    let dst =
                        (!matches!(pattern, c::Pattern::Any)).then(|| self.temp(Ty::Value(layout)));
                    let advance = self.region.steps.len();
                    self.emit(
                        id,
                        Op::AdvanceFrozen(cursor.clone(), dst.clone(), String::new()),
                    );
                    if let Some(value) = &dst {
                        self.bind_tuple(id, pattern, &row, value.clone(), &mut scope)?;
                    }
                    let result = self.expr(nodes, get(1)?, &scope)?;
                    let skip = self.region.steps.len();
                    let falls = !self.returned();
                    if falls {
                        self.emit(id, Op::Jump(String::new()));
                    }
                    let end = self.region.steps.len();
                    self.expr(nodes, get(2)?, env)?;
                    self.region.steps[advance].op = Op::AdvanceFrozen(cursor, dst, self.label(end));
                    if falls {
                        let join = self.region.steps.len();
                        self.emit(id, Op::Mark);
                        self.region.steps[skip].op = Op::Jump(self.label(join));
                    }
                    return Ok(result);
                }
                if let Ty::InputCursor(ty) = self.slot(&cursor)? {
                    let mut scope = env.clone();
                    let dst = (!matches!(pattern, c::Pattern::Any)).then(|| self.temp(Ty::Value(ty.clone())));
                    let advance = self.region.steps.len();
                    self.emit(
                        id,
                        Op::AdvanceInput(cursor.clone(), dst.clone(), String::new()),
                    );
                    let mut misses = vec![];
                    if let Some(value) = &dst {
                        let place = self.temp(Ty::ReadOnly(ty));
                        self.emit(id, Op::ReadOnlyLocal(place.clone(), value.clone()));
                        self.bind_row_place(id, pattern, &place, slots, &mut scope, &mut misses)?;
                    }
                    let result = self.expr(nodes, get(1)?, &scope)?;
                    let skip = self.region.steps.len();
                    let falls = !self.returned();
                    if falls {
                        self.emit(id, Op::Jump(String::new()));
                    }
                    let end = self.region.steps.len();
                    self.expr(nodes, get(2)?, env)?;
                    self.region.steps[advance].op = Op::AdvanceInput(cursor, dst, self.label(end));
                    if falls || !misses.is_empty() {
                        let join = self.region.steps.len();
                        self.pattern_target(id, &mut misses);
                        if falls {
                            self.region.steps[skip].op = Op::Jump(self.label(join));
                        }
                    }
                    return Ok(result);
                }
                let Ty::QueryCursor(terms, pairs) = self.slot(&cursor)? else {
                    return Err("未支持这种取行操作".into());
                };
                let mut row_types = vec![Ty::Value("entity".into())];
                row_types.extend(terms.iter().filter_map(|(component, access)| {
                    Some(match access {
                        QueryAccess::Read => Ty::ReadOnly(component.clone()),
                        QueryAccess::Write => Ty::Inout(component.clone()),
                        QueryAccess::Optional => Ty::Value(format!("optional<{component}>")),
                        QueryAccess::Without => return None,
                    })
                }));
                let width = row_types.len();
                if pairs { row_types.extend(row_types.clone()); }
                let mut scope = env.clone();
                let destinations = row_types.iter().map(|ty| {
                    (!matches!(pattern, c::Pattern::Any)).then(|| self.temp(ty.clone()))
                }).collect::<Vec<_>>();
                let advance = self.region.steps.len();
                self.emit(
                    id,
                    Op::AdvanceQuery(cursor.clone(), destinations.clone(), String::new()),
                );
                let mut misses = vec![];
                if !matches!(pattern, c::Pattern::Any) {
                    let leaves = destinations.iter().map(|slot| slot.clone().unwrap()).collect::<Vec<_>>();
                    if pairs {
                        match pattern {
                            c::Pattern::Tuple { items } if items.len() == 2 => {
                                for (item, row) in items.iter().zip(leaves.chunks_exact(width)) {
                                    self.bind_query_row(id, item, row, slots, &mut scope, &mut misses)?;
                                }
                            }
                            c::Pattern::Bind { slot } => {
                                let shape = slots.iter().find(|shape| shape.key == *slot).ok_or("配对模式缺槽声明")?;
                                let items = tuple_items(&shape.ty).filter(|items| items.len() == 2).ok_or("配对整行需要二元组")?;
                                let fields = items.into_iter().zip(leaves.chunks_exact(width)).enumerate()
                                    .map(|(index, (ty, row))| Ok((index.to_string(), self.pack_query_row(id, ty, row)?)))
                                    .collect::<Check<_>>()?;
                                let layout = add_layout(&shape.ty, &mut self.pool.layouts)?;
                                let value = self.temp(Ty::Value(layout));
                                self.emit(id, Op::PackRecord(value.clone(), fields));
                                self.bind_tuple(id, pattern, &shape.ty, value, &mut scope)?;
                            }
                            _ => return Err("配对模式需要二元组".into()),
                        }
                    } else {
                        self.bind_query_row(id, pattern, &leaves, slots, &mut scope, &mut misses)?;
                    }
                }
                let result = self.expr(nodes, get(1)?, &scope)?;
                let skip = self.region.steps.len();
                let falls = !self.returned();
                if falls {
                    self.emit(id, Op::Jump(String::new()));
                }
                let end = self.region.steps.len();
                self.expr(nodes, get(2)?, env)?;
                self.region.steps[advance].op =
                    Op::AdvanceQuery(cursor, destinations, self.label(end));
                if falls || !misses.is_empty() {
                    let join = self.region.steps.len();
                    self.pattern_target(id, &mut misses);
                    if falls { self.region.steps[skip].op = Op::Jump(self.label(join)); }
                }
                Ok(result)
            }
            C::Advance => {
                let cursor = self.expr(nodes, get(0)?, env)?;
                let ty = ty?;
                self.pool.layouts.insert(
                    ty.clone(),
                    Layout::Sum(Names::from([
                        ("some".into(), "entity".into()),
                        ("none".into(), "unit".into()),
                    ])),
                );
                let dst = self.temp(Ty::Value(ty));
                self.emit(id, Op::AdvanceEntity(dst.clone(), cursor));
                Ok(dst)
            }
            _ => unreachable!(),
        }
    }
    fn storage_node(&mut self, nodes: &[c::Node], n: &c::Node, env: &Env) -> Check<String> {
        use c::Op as C;
        let id = n.key.as_str();
        let kids = &n.edges;
        let ty = layout(&n.ty);
        let get = child_key(kids);
        let local = |name: &str| {
            env.get(name)
                .cloned()
                .ok_or_else(|| format!("槽不存在：{name}"))
        };
        match &n.op {
            C::Field { .. } | C::Index | C::Inside => {
                let parent = self.expr(nodes, get(0)?, env)?;
                if matches!(&n.op, C::Field { name } if name == "value")
                    && matches!(
                        number(&node(nodes, get(0)?)?.ty),
                        Some(Number::Integer {
                            overflow: Overflow::Wrap | Overflow::Saturate,
                            ..
                        })
                    )
                {
                    let ty = add_layout(&n.ty, &mut self.pool.layouts)?;
                    let dst = self.temp(Ty::ReadOnly(ty));
                    self.emit(id, Op::IntegerRepr(dst.clone(), parent));
                    return Ok(dst);
                }
                let parent_ty = self.slot(&parent)?;
                let dst = self.temp(if matches!(parent_ty, Ty::ReadOnly(_)) {
                    Ty::ReadOnly(ty?)
                } else {
                    Ty::Inout(ty?)
                });
                let op = if let C::Field { name } = &n.op {
                    Op::Field(dst.clone(), parent, name.clone())
                } else if matches!(n.op, C::Inside) {
                    Op::Case(dst.clone(), parent, "some".into())
                } else {
                    let index = self.expr(nodes, get(1)?, env)?;
                    if map_parts(&node(nodes, get(0)?)?.ty).is_some() {
                        Op::Key(dst.clone(), parent, index)
                    } else {
                        Op::Index(dst.clone(), parent, index)
                    }
                };
                self.emit(id, op);
                Ok(dst)
            }
            C::Load => {
                if kids[0].r#use == c::Use::Consume {
                    let source = node(nodes, get(0)?)?;
                    if !matches!(source.op, C::LocalPos { .. }) { return Err("只能移交整个自有槽".into()); }
                    let place = self.expr(nodes, get(0)?, env)?;
                    let dst = self.temp(Ty::Value(layout(&source.ty)?));
                    self.emit(id, Op::TakeLocal(dst.clone(), place));
                    return Ok(dst);
                }
                if matches!(kids[0].r#use, c::Use::Probe) {
                    let projected = node(nodes, get(0)?)?;
                    if let C::Component { id: component } = &projected.op {
                        let entity = self.expr(
                            nodes,
                            &projected.edges.first().ok_or("组件缺实体")?.child,
                            env,
                        )?;
                        let ty = add_layout(&n.ty, &mut self.pool.layouts)?;
                        let dst = self.temp(Ty::Value(ty));
                        self.emit(id, Op::ProbeComponent(dst.clone(), entity, key(component)));
                        return Ok(dst);
                    }
                    if !matches!(projected.op, C::Index) {
                        return self.probe_value(nodes, projected, n, env);
                    }
                    let base = self.expr(nodes, &projected.edges[0].child, env)?;
                    let index = self.expr(nodes, &projected.edges[1].child, env)?;
                    let ty = ty?;
                    self.pool.layouts.insert(
                        ty.clone(),
                        Layout::Sum(Names::from([
                            ("some".into(), layout(&projected.ty)?),
                            ("none".into(), "unit".into()),
                        ])),
                    );
                    let dst = self.temp(Ty::Value(ty));
                    self.require_base(&projected.key, &base, false)?;
                    self.emit(id, Op::ProbeIndex(dst.clone(), base, index));
                    return Ok(dst);
                }
                let pos = self.expr(nodes, get(0)?, env)?;
                let dst = self.temp(Ty::Value(ty?));
                self.emit(id, Op::Read(dst.clone(), pos));
                Ok(dst)
            }
            C::Store => {
                let pos = self.expr(nodes, get(0)?, env)?;
                let value = self.expr(nodes, get(1)?, env)?;
                let site = match &node(nodes, get(0)?)?.op {
                    C::LocalPos { slot } => target_site(slot, id),
                    _ => id.to_owned(),
                };
                self.emit(&site, Op::Write(pos, value));
                self.unit(id)
            }
            C::Insert => {
                let place = self.expr(nodes, get(0)?, env)?;
                let index = self.expr(nodes, get(1)?, env)?;
                let value = self.expr(nodes, get(2)?, env)?;
                self.emit(id, Op::Put(place, index, value));
                self.unit(id)
            }
            C::InsertKey => {
                let table_node = node(nodes, get(0)?)?;
                let (_, _, item) = map_parts(&table_node.ty).ok_or("插入键需要映射")?;
                let item = add_layout(item, &mut self.pool.layouts)?;
                let table = self.expr(nodes, &table_node.key, env)?;
                let index = self.expr(nodes, get(1)?, env)?;
                let value = self.expr(nodes, get(2)?, env)?;
                let optional = format!("optional<{item}>");
                self.pool.layouts.entry(optional.clone()).or_insert_with(|| {
                    Layout::Sum(Names::from([("some".into(), item), ("none".into(), "unit".into())]))
                });
                let probe = format!("{id}$insertKey");
                let found = self.temp(Ty::Value(optional));
                self.require_base(id, &table, false)?;
                self.emit(&probe, Op::ProbeIndex(found.clone(), table.clone(), index.clone()));
                let present = self.temp(Ty::Value("bool".into()));
                self.emit(&probe, Op::IsCase(present.clone(), found, "some".into()));
                self.choose(&probe, present, Ty::Value("bool".into()),
                    |builder| builder.literal(&probe, "bool", json!(false)),
                    |builder| {
                        builder.emit(id, Op::Put(table, index, value));
                        builder.literal(&probe, "bool", json!(true))
                    })
            }
            C::Lift => {
                let ty = add_layout(&n.ty, &mut self.pool.layouts)?;
                let child = node(nodes, get(0)?)?;
                let value = self.expr(nodes, &child.key, env)?;
                let result = self.temp(Ty::Value(ty));
                self.emit(id, Op::PackSum(result.clone(), "some".into(), value));
                Ok(result)
            }
            C::Local { slot } | C::LocalPos { slot } => {
                let (src, kind) = local(slot)?;
                if matches!(n.op, C::LocalPos { .. }) {
                    if let Ty::Value(layout) = kind {
                        // 只在显式借用时为不可变值建立只读位置，普通转发仍直接使用值槽。
                        if n.access != c::Access::Read {
                            return Err(format!("{} / {id}：值槽 {slot} 没有可写地址", self.source));
                        }
                        let place = self.temp(Ty::ReadOnly(layout));
                        self.emit(id, Op::ReadOnlyLocal(place.clone(), src));
                        return Ok(place);
                    }
                    Ok(src)
                } else if matches!(kind, Ty::Inout(_) | Ty::ReadOnly(_)) {
                    let dst = self.temp(Ty::Value(ty?));
                    self.emit(&target_site(slot, id), Op::Read(dst.clone(), src));
                    Ok(dst)
                } else {
                    Ok(src)
                }
            }
            C::Bind { slot } | C::Alias { slot } => {
                let mut scope = env.clone();
                let init = self.expr(nodes, get(0)?, env)?;
                let init_kind = self.slot(&init)?;
                let (place, kind) = if matches!(
                    init_kind,
                    Ty::EntityCursor(_)
                        | Ty::QueryCursor(..)
                        | Ty::InputCursor(_)
                        | Ty::FrozenCursor(_)
                        | Ty::ArrayCursor(..)
                ) {
                    (init, init_kind)
                } else if matches!(n.op, C::Bind { .. }) {
                    let kind = Ty::Inout(layout(&slot.ty)?);
                    let dst = self.temp(kind.clone());
                    self.emit(id, Op::Local(dst.clone(), init));
                    (dst, kind)
                } else {
                    let kind = self.slot(&init)?;
                    (init, kind)
                };
                scope.insert(slot.key.clone(), (place, kind));
                self.expr(nodes, get(1)?, &scope)
            }
            C::Constant { id: constant } => {
                let initial = self
                    .linked
                    .decls
                    .get(&key(constant))
                    .and_then(|d| d.initial.as_ref())
                    .ok_or("常量缺初值")?
                    .value
                    .clone();
                let ty = add_layout(&n.ty, &mut self.pool.layouts)?;
                let value = transform(self.linked, self.tables, &n.ty, &initial, None)?;
                self.literal(id, &ty, value)
            }
            C::EntryId {
                registry,
                key: entry,
            } => {
                let ty = add_layout(&n.ty, &mut self.pool.layouts)?;
                if self
                    .tables
                    .get(&key(registry))
                    .and_then(|rows| rows.get(entry))
                    .is_none()
                {
                    return Err(format!("冻结注册表没有该项：{entry}"));
                }
                self.literal(id, &ty, json!(entry))
            }
            C::EntryName => {
                let value = self.expr(nodes, get(0)?, env)?;
                let dst = self.temp(Ty::Value("text".into()));
                self.emit(
                    id,
                    Op::Builtin(dst.clone(), Builtin::EntryName, vec![value], false),
                );
                Ok(dst)
            }
            C::RegistryGet { id: registry } => {
                let rows = self.tables.get(&key(registry)).ok_or("冻结注册表不存在")?;
                let result = add_layout(&n.ty, &mut self.pool.layouts)?;
                if let c::Op::Lit {
                    v: Value::String(entry),
                } = &node(nodes, get(0)?)?.op
                {
                    let value = rows.get(entry).ok_or("冻结注册表没有该项")?;
                    let value = transform(self.linked, self.tables, &n.ty, value, None)?;
                    self.literal(id, &result, value)
                } else {
                    let key = self.expr(nodes, get(0)?, env)?;
                    let values = rows
                        .iter()
                        .map(|(name, value)| {
                            Ok((
                                name.clone(),
                                transform(self.linked, self.tables, &n.ty, value, None)?,
                            ))
                        })
                        .collect::<Check<_>>()?;
                    let dst = self.temp(Ty::Value(result));
                    self.emit(id, Op::RegistryLookup(dst.clone(), key, values));
                    Ok(dst)
                }
            }
            _ => unreachable!(),
        }
    }
    fn operation_node(&mut self, nodes: &[c::Node], n: &c::Node, env: &Env) -> Check<String> {
        use c::Op as C;
        let id = n.key.as_str();
        let get = child_key(&n.edges);
        match &n.op {
            C::Branch => {
                let test = self.expr(nodes, get(0)?, env)?;
                let yes = get(1)?;
                let no = get(2)?;
                self.choose(
                    id,
                    test,
                    Ty::Value(layout(&n.ty)?),
                    |b| b.expr(nodes, yes, env),
                    |b| b.expr(nodes, no, env),
                )
            }
            C::Binary { name } => {
                let left = self.expr(nodes, get(0)?, env)?;
                if self.returned() {
                    return Ok(left);
                }
                let right = self.expr(nodes, get(1)?, env)?;
                if self.returned() {
                    return Ok(right);
                }
                let result_type = layout(&n.ty)?;
                let dst = self.temp(Ty::Value(result_type.clone()));
                if number(&node(nodes, get(0)?)?.ty).is_some() {
                    let op = match name.as_str() {
                        "add" => NumericOp::Add,
                        "sub" => NumericOp::Sub,
                        "mul" => NumericOp::Mul,
                        "div" => NumericOp::Div,
                        "rem" => NumericOp::Rem,
                        "shl" => NumericOp::Shl,
                        "shr" => NumericOp::Shr,
                        "eq" => NumericOp::Eq,
                        "ne" => NumericOp::Ne,
                        "lt" => NumericOp::Lt,
                        "le" => NumericOp::Le,
                        "gt" => NumericOp::Gt,
                        "ge" => NumericOp::Ge,
                        _ => return Err(format!("未支持数值运算：{name}")),
                    };
                    self.emit(id, Op::Numeric(dst.clone(), op, left, right));
                    return Ok(dst);
                }
                self.emit(
                    id,
                    match name.as_str() {
                        "add" if result_type == "i64" => Op::Add64(dst.clone(), left, right),
                        "add" if result_type == "text" => {
                            Op::Builtin(dst.clone(), Builtin::TextConcat, vec![left, right], false)
                        }
                        "add" => Op::Add(dst.clone(), left, right),
                        "lt" => Op::Less(dst.clone(), left, right),
                        "gt" => Op::Less(dst.clone(), right, left),
                        "eq" | "ne" => Op::Equal(dst.clone(), left, right, name == "ne"),
                        "sub" | "mul" | "div" | "rem" if result_type == "i32" => Op::Arithmetic32(
                            dst.clone(),
                            match name.as_str() {
                                "sub" => IntArithmetic::Sub,
                                "mul" => IntArithmetic::Mul,
                                "div" => IntArithmetic::Div,
                                _ => IntArithmetic::Rem,
                            },
                            left,
                            right,
                        ),
                        _ => return Err(format!("未支持二元操作：{name}")),
                    },
                );
                Ok(dst)
            }
            C::Convert => {
                let src = self.expr(nodes, get(0)?, env)?;
                let ty = self.numeric_layout(&n.ty)?;
                let dst = self.temp(Ty::Value(ty));
                self.emit(id, Op::Convert(dst.clone(), src));
                Ok(dst)
            }
            _ => unreachable!(),
        }
    }
    fn argument_node(&mut self, nodes: &[c::Node], n: &c::Node, env: &Env) -> Check<String> {
        use c::Op as C;
        let id = n.key.as_str();
        match &n.op {
            C::Arguments { plan } => {
                let (target, actuals) = self.linked.call_target(plan)?;
                let types = substitution(self.linked, target, &actuals)?;
                let mut values = vec![];
                for edge in &n.edges {
                    let value = self.expr(nodes, &edge.child, env)?;
                    if edge.r#use == c::Use::Consume {
                        let source = node(nodes, &edge.child)?;
                        // 刚算出来的值没有别的持有者，直接交出去。
                        if matches!(self.slot(&value)?, Ty::Value(_)) && !matches!(source.op, C::LocalPos { .. }) {
                            values.push(value);
                            continue;
                        }
                        if !matches!(source.op, C::LocalPos { .. }) {
                            return Err("消耗不是整个局部槽".into());
                        }
                        let dst = self.temp(Ty::Value(layout(&source.ty)?));
                        self.emit(&edge.child, Op::TakeLocal(dst.clone(), value));
                        values.push(dst);
                    } else {
                        values.push(value);
                    }
                }
                let mut window = Names::new();
                let mut bound = Env::new();
                for slot in &target.api.params {
                    let mut slot = slot.clone();
                    instantiate(&mut slot.ty, &types);
                    self.linked.project(&mut slot.ty)?;
                    add_layout(&slot.ty, &mut self.pool.layouts)?;
                    let origin = &plan
                        .slots
                        .iter()
                        .find(|(k, _)| k == &slot.key)
                        .ok_or("实参计划缺槽")?
                        .1;
                    let value = match origin {
                        c::Origin::Arg { index } => values
                            .get(*index as usize + usize::from(plan.receiver))
                            .ok_or("实参越界")?
                            .clone(),
                        c::Origin::Receiver => values.first().ok_or("缺接收者")?.clone(),
                        c::Origin::DefaultValue => {
                            let root = slot.default_root.as_ref().ok_or("缺默认值树根")?;
                            let source = std::mem::replace(&mut self.source, key(&target.id));
                            let path = std::mem::take(&mut self.path);
                            self.path.push(json!({"defaultCopy":[source,id,path]}));
                            if !actuals.is_empty() { self.path.push(json!({"types":actuals})); }
                            let mut defaults = target.default_nodes.clone();
                            instantiate_nodes(self.linked, &mut defaults, &types)?;
                            let value = self.expr(&defaults, root, &bound)?;
                            self.path = path;
                            self.source = source;
                            value
                        }
                    };
                    let kind = port(&slot)?;
                    let value = if let Ty::ReadOnly(ty) = &kind {
                        match self.slot(&value)? {
                            Ty::Value(from) if from == *ty => {
                                let dst = self.temp(kind.clone());
                                self.emit(id, Op::ReadOnlyLocal(dst.clone(), value));
                                dst
                            }
                            Ty::Inout(from) if from == *ty => {
                                let dst = self.temp(kind.clone());
                                self.emit(id, Op::BorrowRead(dst.clone(), value));
                                dst
                            }
                            _ => value,
                        }
                    } else {
                        value
                    };
                    bound.insert(slot.key.clone(), (value.clone(), kind));
                    window.insert(slot.key.clone(), value);
                }
                let index = self.windows.len();
                self.windows.push(window);
                Ok(format!("$args:{index}"))
            }
            _ => unreachable!(),
        }
    }
    fn call_node(&mut self, nodes: &[c::Node], n: &c::Node, env: &Env) -> Check<String> {
        use c::Op as C;
        let id = n.key.as_str();
        let kids = &n.edges;
        let ty = layout(&n.ty);
        let get = child_key(kids);
        match &n.op {
            C::Apply { plan } | C::Start { plan } | C::Schedule { plan } => {
                // Schedule 按 [延迟，实参包] 编码。表层先写动作，须先求其实参再求延迟。
                let scheduled = matches!(n.op, C::Schedule { .. });
                let pack = self.expr(nodes, get(usize::from(scheduled))?, env)?;
                let delay = if scheduled {
                    Some(self.expr(nodes, get(0)?, env)?)
                } else {
                    None
                };
                let index = pack.strip_prefix("$args:").and_then(|key| key.parse::<usize>().ok()).ok_or("施用缺少实参包")?;
                let window = self.windows[index].clone();
                let (target, actuals) = self.linked.call_target(plan)?;
                let called = region_key(&target.id, &actuals);
                let layered =
                    self.linked.patches.iter().any(|patch| {
                        patch.target.decl == target.id && patch.target.key == "$entry"
                    });
                if target.body.is_some() || layered {
                    self.instances
                        .insert(called.clone(), (target.id.clone(), actuals));
                }
                let operation = if matches!(n.op, C::Start { .. } | C::Schedule { .. }) {
                    CallTarget::Queued { called, delay }
                } else {
                    CallTarget::Direct(plan.clone())
                };
                self.call_layers(nodes, id, env, operation, window, &target.api.params)
            }
            C::Emit => {
                let event = node(nodes, get(0)?)?;
                let value = self.expr(nodes, &event.key, env)?;
                self.emit(id, Op::Emit(layout(&event.ty)?, value));
                self.unit(id)
            }
            C::Events { event_type } => {
                let ty = ty?;
                self.pool
                    .layouts
                    .insert(ty.clone(), Layout::Array(key(event_type)));
                let dst = self.temp(Ty::Value(ty));
                self.emit(id, Op::Events(dst.clone(), key(event_type)));
                Ok(dst)
            }
            C::Next { replace } => {
                if replace.len() != kids.len() {
                    return Err("下层参数数量不符".into());
                }
                let mut window = Names::new();
                for (k, e) in replace.iter().zip(kids) {
                    let value = self.expr(nodes, &e.child, env)?;
                    let kind = self
                        .region
                        .header
                        .signature
                        .params
                        .iter()
                        .find(|(name, _)| name == k)
                        .map(|(_, ty)| ty);
                    let value = if e.r#use == c::Use::Consume
                        || matches!(kind, Some(Ty::Value(ty)) if self.pool.layouts[ty] == Layout::SaveTicket)
                            && matches!(self.slot(&value)?, Ty::Inout(_))
                    {
                        let source = node(nodes, &e.child)?;
                        if !matches!(source.op, C::LocalPos { .. }) {
                            return Err("消耗不是整个局部槽".into());
                        }
                        let dst = self.temp(Ty::Value(layout(&source.ty)?));
                        self.emit(&e.child, Op::TakeLocal(dst.clone(), value));
                        dst
                    } else {
                        value
                    };
                    window.insert(k.clone(), value);
                }
                if let Some(mut downstream) = self.downstream.pop() {
                    if !window.is_empty() {
                        let args = &mut downstream.call.as_mut().ok_or("节点下层没有参数窗口")?.args;
                        for (key, value) in window {
                            *args.get_mut(&key).ok_or("下层没有替换参数")? = value;
                        }
                    }
                    let exclusive = downstream.call.as_ref().map(CallWindow::exclusive);
                    self.emit(id, match exclusive {
                        Some(slots) if slots.len() > 1 => Op::GuardInout(slots, true),
                        _ => Op::ChargeNext,
                    });
                    std::mem::swap(&mut self.source, &mut downstream.source);
                    std::mem::swap(&mut self.path, &mut downstream.path);
                    let layers = downstream
                        .layers
                        .iter()
                        .map(|id| {
                            self.linked
                                .patches
                                .iter()
                                .find(|patch| &patch.id == id)
                                .unwrap()
                        })
                        .collect::<Vec<_>>();
                    let result = self.woven(
                        &downstream.nodes,
                        &downstream.node,
                        &downstream.scope,
                        &layers,
                        downstream.call.as_ref(),
                        downstream.binding.as_deref(),
                    );
                    std::mem::swap(&mut self.source, &mut downstream.source);
                    std::mem::swap(&mut self.path, &mut downstream.path);
                    self.downstream.push(downstream);
                    return result;
                }
                let dst = self.temp(Ty::Value(ty?));
                self.emit(id, Op::Next(dst.clone(), window));
                Ok(dst)
            }
            _ => unreachable!(),
        }
    }
    fn result_node(&mut self, nodes: &[c::Node], n: &c::Node, env: &Env) -> Check<String> {
        use c::Op as C;
        let id = n.key.as_str();
        let kids = &n.edges;
        let ty = layout(&n.ty);
        let get = child_key(kids);
        match &n.op {
            C::Construct { form, .. } if form == "none" => {
                self.literal(id, &ty?, json!({"none":{}}))
            }
            C::Ret => {
                let value = if kids.is_empty() {
                    self.unit(id)?
                } else {
                    self.expr(nodes, get(0)?, env)?
                };
                // next 正在展开的宿主可以提前返回。它只使用自身词法所属的出口。
                if let Some(index) = self.node_exits.iter().rposition(|exit| exit.owner == self.source) {
                    let exit = &self.node_exits[index];
                    let (result, depth) = (exit.result.clone(), exit.cleanups);
                    self.run_cleanups(depth, c::Exit::Returned, id)?;
                    self.emit(id, Op::Copy(result.clone(), value));
                    let jump = self.region.steps.len();
                    self.emit(id, Op::Jump(String::new()));
                    self.node_exits[index].jumps.push(jump);
                    return Ok(result);
                }
                self.run_cleanups(0, c::Exit::Returned, id)?;
                let value = self.finish_return(value)?;
                self.emit(id, Op::Return(value.clone()));
                Ok(value)
            }
            C::Conditions { checks } => {
                if kids.len() != checks.len() + 2 || checks.is_empty() {
                    return Err("条件链缺分支".into());
                }
                let mut bound = env.clone();
                let mut branches = vec![];
                let mut probes = vec![];
                for (index, check) in checks.iter().enumerate() {
                    let child = get(index)?;
                    let (test, binding) = match check {
                        c::Condition::Test => (self.expr(nodes, child, &bound)?, None),
                        c::Condition::Present { pattern } => {
                            let ty = &node(nodes, child)?.ty;
                            let arg = match ty {
                                c::Ty::App { head, arg } if matches!(&**head, c::Ty::Prim { name } if name == "optional") => arg,
                                // 不是可选值时直接拿模式去对，对不上就走另一支。
                                _ => {
                                    let value = self.expr(nodes, child, &bound)?;
                                    self.match_pattern(id, pattern, ty, &value, &mut bound, &mut branches)?;
                                    continue;
                                }
                            };
                            let optional = add_layout(ty, &mut self.pool.layouts)?;
                            let payload = layout(arg)?;
                            let value = self.expr(nodes, child, &bound)?;
                            let none = self.literal(id, &optional, json!({"none":{}}))?;
                            let test = self.temp(Ty::Value("bool".into()));
                            self.emit(id, Op::Equal(test.clone(), value.clone(), none, true));
                            (test, Some((pattern, &**arg, optional, payload, value)))
                        }
                        c::Condition::Probe { slot } => {
                            let kind = port(slot)?;
                            let dst = self.probe_place(nodes, child, id, &bound, kind.clone(), &mut probes)?;
                            bound.insert(slot.key.clone(), (dst, kind));
                            continue;
                        }
                    };
                    let branch = self.region.steps.len();
                    self.emit(id, Op::Branch(test.clone(), String::new(), String::new()));
                    branches.push((branch, test));
                    self.emit(id, Op::Mark);
                    if let Some((pattern, arg, optional, payload, value)) = binding {
                        let base = self.temp(Ty::ReadOnly(optional));
                        let position = self.temp(Ty::ReadOnly(payload.clone()));
                        let value_slot = self.temp(Ty::Value(payload));
                        self.emit(id, Op::ReadOnlyLocal(base.clone(), value));
                        self.emit(id, Op::Case(position.clone(), base, "some".into()));
                        self.emit(id, Op::Read(value_slot.clone(), position));
                        if irrefutable(pattern) {
                            self.bind_tuple(id, pattern, arg, value_slot, &mut bound)?;
                        } else {
                            self.match_pattern(id, pattern, arg, &value_slot, &mut bound, &mut branches)?;
                        }
                    }
                }
                let dst = self.temp(Ty::Value(ty?));
                let yes = self.expr(nodes, get(checks.len())?, &bound)?;
                let jump = if self.returned() {
                    None
                } else {
                    self.emit(id, Op::Copy(dst.clone(), yes));
                    let jump = self.region.steps.len();
                    self.emit(id, Op::Jump(String::new()));
                    Some(jump)
                };
                let failure = self.region.steps.len();
                self.emit(id, Op::Mark);
                let no = self.expr(nodes, get(checks.len() + 1)?, env)?;
                if !self.returned() {
                    self.emit(id, Op::Copy(dst.clone(), no));
                }
                if let Some(jump) = jump {
                    let join = self.region.steps.len();
                    self.emit(id, Op::Mark);
                    self.region.steps[jump].op = Op::Jump(self.label(join));
                }
                for (branch, test) in branches {
                    self.region.steps[branch].op =
                        Op::Branch(test, self.label(branch + 1), self.label(failure));
                }
                self.patch_probe_misses(probes, failure);
                Ok(dst)
            }
            C::Construct { form, names } if form == "variant" && names.len() == 1 => {
                let ty = ty?;
                let tags = &self.linked.decls.get(&ty).ok_or("缺变体类型")?.members;
                let tag = tags
                    .iter()
                    .position(|member| member.name == names[0])
                    .ok_or("变体标签不存在")?;
                if matches!(self.pool.layouts[&ty], Layout::Record(_)) {
                    if !kids.is_empty() {
                        return Err("无负载变体有实参".into());
                    }
                    return self.literal(id, &ty, json!({"$tag":tag}));
                }
                let member_ty = &tags[tag].ty;
                let payload = if kids.len() == 1 {
                    self.expr(nodes, get(0)?, env)?
                } else if let Some(items) = tuple_items(member_ty) {
                    if items.len() != kids.len() {
                        return Err("变体负载宽度不符".into());
                    }
                    self.pack_tuple(nodes, id, member_ty, kids, env)?
                } else if kids.is_empty() && layout(member_ty)? == "unit" {
                    self.unit(id)?
                } else {
                    return Err("变体负载宽度不符".into());
                };
                let dst = self.temp(Ty::Value(ty));
                self.emit(id, Op::PackSum(dst.clone(), names[0].clone(), payload));
                Ok(dst)
            }
            C::Construct { form, .. } if form == "tuple" => {
                self.pack_tuple(nodes, id, &n.ty, kids, env)
            }
            C::MatchOn { patterns } => self.match_on(nodes, n, patterns, env),
            C::Construct { form, names } if form == "record" => {
                let ty = ty?;
                let decl = self.linked.decls.get(&ty).ok_or("未知记录类型")?;
                if names.len() != kids.len() {
                    return Err("字段数量不符".into());
                }
                let mut fields = Names::new();
                for (name, edge) in names.iter().zip(kids) {
                    let value = self.expr(nodes, &edge.child, env)?;
                    fields.insert(name.clone(), value);
                }
                for member in &decl.members {
                    if fields.contains_key(&member.name) {
                        continue;
                    }
                    let initial = &member.initial.as_ref().ok_or("构造字段缺默认值")?.value;
                    let data = transform(self.linked, self.tables, &member.ty, initial, None)?;
                    fields.insert(
                        member.name.clone(),
                        self.literal(id, &layout(&member.ty)?, data)?,
                    );
                }
                let result = self.temp(Ty::Value(ty));
                self.emit(id, Op::PackRecord(result.clone(), fields));
                Ok(result)
            }
            C::Construct { form, .. } if form == "array" => {
                let ty = ty?;
                let c::Ty::App { arg, .. } = &n.ty else {
                    return Err("数组布局不符".into());
                };
                if fixed_array(&n.ty).is_some() {
                    // 定长数组没有插入：先放一份空白的，再逐个写。
                    add_layout(&n.ty, &mut self.pool.layouts)?;
                    let init = self.literal(id, &ty, blank(&self.pool.layouts, &ty)?)?;
                    let place = self.temp(Ty::Inout(ty.clone()));
                    self.emit(id, Op::Local(place.clone(), init));
                    let Layout::FixedArray(element, _) = self.pool.layouts[&ty].clone() else { unreachable!() };
                    for (i, e) in kids.iter().enumerate() {
                        let value = self.expr(nodes, &e.child, env)?;
                        let index = self.literal(id, "i32", json!(i))?;
                        let slot = self.temp(Ty::Inout(element.clone()));
                        self.emit(id, Op::Index(slot.clone(), place.clone(), index));
                        self.emit(id, Op::Write(slot, value));
                    }
                    let dst = self.temp(Ty::Value(ty));
                    self.emit(id, Op::Read(dst.clone(), place));
                    return Ok(dst);
                }
                self.pool
                    .layouts
                    .insert(ty.clone(), Layout::Array(layout(arg)?));
                let init = self.literal(id, &ty, json!([]))?;
                let place = self.temp(Ty::Inout(ty.clone()));
                self.emit(id, Op::Local(place.clone(), init));
                for (i, e) in kids.iter().enumerate() {
                    let v = self.expr(nodes, &e.child, env)?;
                    let index = self.literal(id, "i32", json!(i))?;
                    self.emit(id, Op::Insert(place.clone(), index, v));
                }
                let dst = self.temp(Ty::Value(ty));
                self.emit(id, Op::Read(dst.clone(), place));
                Ok(dst)
            }
            C::Construct { form, .. } if matches!(form.as_str(), "map" | "orderedmap" | "set") => {
                let ty = add_layout(&n.ty, &mut self.pool.layouts)?;
                if !kids.is_empty() {
                    return Err("未支持有实参的表构造".into());
                }
                self.literal(id, &ty, json!({}))
            }
            _ => Err(format!("未支持游戏节点：{:?}", n.op)),
        }
    }
    fn pack_tuple(
        &mut self,
        nodes: &[c::Node],
        id: &str,
        ty: &c::Ty,
        kids: &[c::Edge],
        env: &Env,
    ) -> Check<String> {
        let ty = add_layout(ty, &mut self.pool.layouts)?;
        let fields = kids
            .iter()
            .enumerate()
            .map(|(index, edge)| Ok((index.to_string(), self.expr(nodes, &edge.child, env)?)))
            .collect::<Check<_>>()?;
        let dst = self.temp(Ty::Value(ty));
        self.emit(id, Op::PackRecord(dst.clone(), fields));
        Ok(dst)
    }
    fn match_on(
        &mut self,
        nodes: &[c::Node],
        selection: &c::Node,
        patterns: &[c::Pattern],
        env: &Env,
    ) -> Check<String> {
        let anchor = &selection.key;
        let scrutinee = &selection.edges.first().ok_or("匹配缺值")?.child;
        let input = node(nodes, scrutinee)?;
        let value = self.expr(nodes, scrutinee, env)?;
        let patches = self
            .linked
            .patches
            .iter()
            .filter(|patch| key(&patch.target.decl) == self.source && patch.target.key == *anchor
                && matches!(patch.advice, c::Advice::ExtraCase { .. }))
            .collect::<Vec<_>>();
        let added = patches.iter().filter_map(|patch| match &patch.advice {
            c::Advice::ExtraCase { pattern } => Some(pattern),
            _ => None,
        });
        let refutable_payload = patterns.iter().chain(added).any(|pattern| {
            matches!(pattern, c::Pattern::Tag { payload, .. } if !payload.iter().all(irrefutable))
        });
        let ordered_total = patches.is_empty() && patterns.last().is_some_and(irrefutable);
        if let c::Ty::Named { id } = &input.ty
            && matches!(self.pool.layouts.get(&key(id)), Some(Layout::Sum(_)))
            && (refutable_payload || patches.iter().any(|p| p.when.is_some())
                || self.linked.decls[&key(id)].members.iter().any(|member| member.fallback_tree.is_some()))
        {
            return self.match_ordered(nodes, selection, patterns, &patches, &input.ty, value, env);
        }
        if let c::Ty::Named { id } = &input.ty
            && matches!(self.pool.layouts.get(&key(id)), Some(Layout::Sum(_)))
            && !(refutable_payload && ordered_total)
        {
            return self.match_sum(nodes, selection, patterns, &patches, id, value, env);
        }
        if patches.is_empty()
            && let [pattern @ c::Pattern::Tuple { .. }] = patterns
            && irrefutable(pattern)
        {
            let mut bound = env.clone();
            self.bind_tuple(anchor, pattern, &input.ty, value, &mut bound)?;
            return self.expr(nodes, &selection.edges[1].child, &bound);
        }
        if ordered_total
            && (tuple_items(&input.ty).is_some()
                || refutable_payload
                || number(&input.ty).is_some()
                || matches!(
                    &input.ty,
                    c::Ty::Prim { name } if matches!(name.as_str(), "text" | "bool")
                )
                || matches!(
                    &input.ty,
                    c::Ty::App { head, .. } if matches!(&**head, c::Ty::Prim { name } if name == "optional")
                ))
        {
            let result_layout = add_layout(&selection.ty, &mut self.pool.layouts)?;
            let result = self.temp(Ty::Value(result_layout));
            let mut exits = vec![];
            let mut misses: Vec<(usize, String)> = vec![];
            for (index, pattern) in patterns.iter().enumerate() {
                let start = self.region.steps.len();
                self.emit(anchor, Op::Mark);
                let next = self.label(start);
                for (branch, test) in misses.drain(..) {
                    let yes = self.label(branch + 1);
                    self.region.steps[branch].op = Op::Branch(test, yes, next.clone());
                }
                let mut bound = env.clone();
                self.match_pattern(anchor, pattern, &input.ty, &value, &mut bound, &mut misses)?;
                let edge = selection.edges.get(index + 1).ok_or("分支缺表达式")?;
                let output = self.expr(nodes, &edge.child, &bound)?;
                if !self.returned() {
                    self.emit(anchor, Op::Copy(result.clone(), output));
                    exits.push(self.region.steps.len());
                    self.emit(anchor, Op::Jump(String::new()));
                }
            }
            if !exits.is_empty() {
                let join = self.region.steps.len();
                self.emit(anchor, Op::Mark);
                for exit in exits {
                    self.region.steps[exit].op = Op::Jump(self.label(join));
                }
            }
            return Ok(result);
        }
        if matches!(&input.ty, c::Ty::App { head, .. } if matches!(&**head, c::Ty::Prim { name } if name == "optional"))
            && matches!(
                patterns,
                [c::Pattern::Literal { value: Value::Null }, c::Pattern::Any]
            )
            && patches.is_empty()
        {
            let optional = layout(&input.ty)?;
            let none = self.literal(anchor, &optional, json!({"none":{}}))?;
            let test = self.temp(Ty::Value("bool".into()));
            self.emit(anchor, Op::Equal(test.clone(), value, none, false));
            return self.choose(
                anchor,
                test,
                Ty::Value(layout(&selection.ty)?),
                |builder| builder.expr(nodes, &selection.edges[1].child, env),
                |builder| builder.expr(nodes, &selection.edges[2].child, env),
            );
        }
        let (tag, variants) = match &input.ty {
            c::Ty::Prim { name } if name == "bool" => {
                (None, vec![(json!(false), None), (json!(true), None)])
            }
            c::Ty::Named { id } => {
                let decl = self.linked.decls.get(&key(id)).ok_or("匹配类型不存在")?;
                if decl.kind != c::Kind::Variant
                    || decl
                        .members
                        .iter()
                        .any(|member| !matches!(&member.ty,c::Ty::Prim{name} if name=="unit"))
                {
                    return Err("未支持复合模式".into());
                }
                let local = self.temp(Ty::Inout(key(id)));
                self.emit(anchor, Op::Local(local.clone(), value.clone()));
                let field = self.temp(Ty::Inout("i32".into()));
                self.emit(anchor, Op::Field(field.clone(), local, "$tag".into()));
                let tag = self.temp(Ty::Value("i32".into()));
                self.emit(anchor, Op::Read(tag.clone(), field));
                (
                    Some(tag),
                    decl.members
                        .iter()
                        .map(|member| {
                            (
                                json!(member.name),
                                member.fallback.as_ref().map(|key| json!(key)),
                            )
                        })
                        .collect(),
                )
            }
            _ => return Err("未支持匹配值的布局".into()),
        };
        fn accepts(pattern: &c::Pattern, value: &Value) -> Check<bool> {
            match pattern {
                c::Pattern::Any | c::Pattern::Bind { .. } => Ok(true),
                c::Pattern::Literal { value: literal } => Ok(literal == value),
                c::Pattern::Tag { name, payload } if payload.is_empty() => {
                    Ok(value.as_str() == Some(name))
                }
                _ => Err("未支持复合模式".into()),
            }
        }
        let mut arms = vec![];
        for (variant, _) in &variants {
            let mut probe = variant.clone();
            let mut visited = std::collections::BTreeSet::new();
            let arm = 'resolve: loop {
                if !visited.insert(probe.to_string()) {
                    return Err("变体回退有环".into());
                }
                for (index, pattern) in patterns.iter().enumerate() {
                    if accepts(pattern, &probe)? {
                        break 'resolve index;
                    }
                }
                for (index, patch) in patches.iter().enumerate() {
                    if let c::Advice::ExtraCase { pattern } = &patch.advice
                        && accepts(pattern, &probe)?
                    {
                        break 'resolve patterns.len() + index;
                    }
                }
                probe = variants
                    .iter()
                    .find(|(candidate, _)| candidate == &probe)
                    .and_then(|(_, fallback)| fallback.clone())
                    .ok_or("匹配未覆盖且没有回退")?;
            };
            arms.push(arm);
        }
        if arms.is_empty() {
            return Err("空匹配".into());
        }
        let mut jumps = vec![];
        for (index, arm) in arms.iter().enumerate() {
            let last = index + 1 == arms.len();
            let test = if last {
                None
            } else if let Some(tag) = &tag {
                let limit = self.literal(anchor, "i32", json!(index + 1))?;
                let flag = self.temp(Ty::Value("bool".into()));
                self.emit(anchor, Op::Less(flag.clone(), tag.clone(), limit));
                Some(flag)
            } else {
                Some(value.clone())
            };
            let index = self.region.steps.len();
            self.emit(
                anchor,
                if let Some(flag) = test {
                    Op::Branch(flag, String::new(), String::new())
                } else {
                    Op::Jump(String::new())
                },
            );
            jumps.push((index, *arm));
        }
        let mut labels = Names::new();
        let mut exits = vec![];
        let dst = self.temp(Ty::Value(layout(&selection.ty)?));
        for arm in arms
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>()
        {
            let start = self.region.steps.len();
            let result = if arm < patterns.len() {
                let mut bound = env.clone();
                if let c::Pattern::Bind { slot } = &patterns[arm] {
                    bound.insert(slot.clone(), (value.clone(), self.slot(&value)?));
                }
                let edge = selection.edges.get(arm + 1).ok_or("分支缺表达式")?;
                self.expr(nodes, &edge.child, &bound)?
            } else {
                let patch = patches[arm - patterns.len()];
                let mut bound = Env::new();
                if let c::Advice::ExtraCase { pattern: c::Pattern::Bind { slot } } = &patch.advice {
                    bound.insert(slot.clone(), (value.clone(), self.slot(&value)?));
                }
                self.node_clause(patch, env, bound)?
            };
            if self.region.steps.len() == start || !self.returned() {
                self.emit(anchor, Op::Copy(dst.clone(), result));
                exits.push(self.region.steps.len());
                self.emit(anchor, Op::Jump(String::new()));
            }
            labels.insert(arm.to_string(), self.region.steps[start].site.to_string());
        }
        if !exits.is_empty() {
            self.emit(anchor, Op::Copy(dst.clone(), dst.clone()));
            let join = self.region.steps.last().unwrap().site.to_string();
            for exit in exits {
                self.region.steps[exit].op = Op::Jump(join.clone())
            }
        }
        for (index, arm) in jumps {
            let target = labels[&arm.to_string()].clone();
            self.region.steps[index].op = match &self.region.steps[index].op {
                Op::Branch(flag, ..) => {
                    let next = self.region.steps[index + 1].site.to_string();
                    if tag.is_some() {
                        Op::Branch(flag.clone(), target, next)
                    } else {
                        Op::Branch(flag.clone(), next, target)
                    }
                }
                _ => Op::Jump(target),
            }
        }
        Ok(dst)
    }
    fn match_ordered(
        &mut self,
        nodes: &[c::Node],
        selection: &c::Node,
        patterns: &[c::Pattern],
        patches: &[&c::Patch],
        input: &c::Ty,
        value: String,
        env: &Env,
    ) -> Check<String> {
        let anchor = &selection.key;
        let variant = layout(input)?;
        let result_ty = add_layout(&selection.ty, &mut self.pool.layouts)?;
        let result = self.temp(Ty::Value(result_ty));
        let subject = self.temp(Ty::Value(variant.clone()));
        self.emit(anchor, Op::Copy(subject.clone(), value));
        let retry = self.region.steps.len();
        let mut misses = vec![];
        let mut exits = vec![];
        let mut exhausted = true;
        for index in 0..patterns.len() + patches.len() {
            self.pattern_target(anchor, &mut misses);
            let output = if let Some(pattern) = patterns.get(index) {
                let mut scope = env.clone();
                self.match_pattern(anchor, pattern, input, &subject, &mut scope, &mut misses)?;
                self.expr(nodes, &selection.edges[index + 1].child, &scope)?
            } else {
                let patch = patches[index - patterns.len()];
                let c::Advice::ExtraCase { pattern } = &patch.advice else { unreachable!() };
                let mut scope = Env::new();
                self.match_pattern(anchor, pattern, input, &subject, &mut scope, &mut misses)?;
                if let Some(root) = &patch.when {
                    let test = self.clause_expression(patch, root, env, Env::new())?;
                    misses.push((self.region.steps.len(), test.clone()));
                    self.emit(anchor, Op::Branch(test, String::new(), String::new()));
                }
                self.node_clause(patch, env, scope)?
            };
            if !self.returned() {
                self.emit(anchor, Op::Copy(result.clone(), output));
                exits.push(self.region.steps.len());
                self.emit(anchor, Op::Jump(String::new()));
            }
            if misses.is_empty() {
                exhausted = false;
                break;
            }
        }
        let mut members = self.linked.decls[&variant].members.clone();
        for member in members.iter_mut().filter(|_| exhausted) {
            let replacement = member.fallback_tree.as_mut();
            if replacement.is_none() && member.fallback.is_none() {
                continue;
            }
            self.fallbacks.insert((self.source.clone(), anchor.clone(), variant.clone(), member.name.clone()));
            self.pattern_target(anchor, &mut misses);
            let test = self.temp(Ty::Value("bool".into()));
            self.emit(anchor, Op::IsCase(test.clone(), subject.clone(), member.name.clone()));
            misses.push((self.region.steps.len(), test.clone()));
            self.emit(anchor, Op::Branch(test, String::new(), String::new()));
            let next = if let Some(tree) = replacement {
                let mut scope = Env::new();
                if tree.payload.iter().any(Option::is_some) {
                    let payload = self.sum_payload(anchor, &variant, &member.name, &member.ty, subject.clone())?;
                    let items = tree.payload.iter().map(|slot| match slot {
                        Some(slot) => c::Pattern::Bind { slot: slot.key.clone() },
                        None => c::Pattern::Any,
                    }).collect::<Vec<_>>();
                    let pattern = if items.len() == 1 { items[0].clone() } else { c::Pattern::Tuple { items } };
                    self.bind_tuple(anchor, &pattern, &member.ty, payload, &mut scope)?;
                }
                let original = std::mem::replace(&mut self.source, key(&tree.decl));
                instantiate_nodes(self.linked, &mut tree.body.nodes, &Names::new())?;
                let next = self.local_value(&tree.decl, &tree.body.root, &tree.body.nodes, &tree.body.root, &scope)?;
                self.source = original;
                next
            } else {
                let tag = member.fallback.as_ref().unwrap();
                let target = self.linked.decls[&variant].members.iter().find(|target| target.name == *tag).ok_or("回退目标不存在")?;
                let data = if layout(&target.ty)? == "unit" {
                    self.unit(anchor)?
                } else {
                    self.sum_payload(anchor, &variant, &member.name, &member.ty, subject.clone())?
                };
                let next = self.temp(Ty::Value(variant.clone()));
                self.emit(anchor, Op::PackSum(next.clone(), tag.clone(), data));
                next
            };
            self.emit(anchor, Op::Copy(subject.clone(), next));
            self.emit(anchor, Op::Back(self.label(retry)));
        }
        if exhausted {
            self.pattern_target(anchor, &mut misses);
            self.emit(anchor, Op::Todo);
        }
        if !exits.is_empty() {
            let join = self.region.steps.len();
            self.emit(anchor, Op::Mark);
            for exit in exits {
                self.region.steps[exit].op = Op::Jump(self.label(join));
            }
        }
        Ok(result)
    }
    fn pattern_target(&mut self, anchor: &str, misses: &mut Vec<(usize, String)>) {
        let start = self.region.steps.len();
        self.emit(anchor, Op::Mark);
        let next = self.label(start);
        for (branch, test) in misses.drain(..) {
            self.region.steps[branch].op = Op::Branch(test, self.label(branch + 1), next.clone());
        }
    }
    fn match_sum(
        &mut self,
        nodes: &[c::Node],
        selection: &c::Node,
        patterns: &[c::Pattern],
        patches: &[&c::Patch],
        variant: &c::Id,
        value: String,
        env: &Env,
    ) -> Check<String> {
        use c::{Advice, Pattern};
        let pattern_at = |index: usize| {
            patterns.get(index).unwrap_or_else(|| {
                let Advice::ExtraCase { pattern } = &patches[index - patterns.len()].advice else {
                    unreachable!()
                };
                pattern
            })
        };
        let anchor = &selection.key;
        let variant_ty = key(variant);
        let decl = &self.linked.decls[&variant_ty];
        let count = patterns.len() + patches.len();
        let mut branches = vec![];
        let subject = self.temp(Ty::Value(variant_ty.clone()));
        let result_layout = add_layout(&selection.ty, &mut self.pool.layouts)?;
        let result = self.temp(Ty::Value(result_layout));
        for (index, source) in decl.members.iter().enumerate() {
            let mut tag = source;
            let mut visited = std::collections::BTreeSet::new();
            let arm = 'find: loop {
                if !visited.insert(&tag.name) {
                    return Err("变体回退有环".into());
                }
                for arm in 0..count {
                    match pattern_at(arm) {
                        Pattern::Any | Pattern::Bind { .. } => break 'find arm,
                        Pattern::Tag { name, payload } if name == &tag.name => {
                            if !payload.iter().all(irrefutable) {
                                return Err("未支持可失败的变体负载模式".into());
                            }
                            break 'find arm;
                        }
                        _ => {}
                    }
                }
                let fallback = tag.fallback.as_ref().ok_or("匹配未覆盖且没有回退")?;
                tag = decl
                    .members
                    .iter()
                    .find(|member| &member.name == fallback)
                    .ok_or("回退变体不存在")?;
            };
            let test = if index + 1 == decl.members.len() {
                None
            } else {
                let flag = self.temp(Ty::Value("bool".into()));
                self.emit(
                    anchor,
                    Op::IsCase(flag.clone(), value.clone(), source.name.clone()),
                );
                let branch = self.region.steps.len();
                self.emit(
                    anchor,
                    Op::Branch(flag.clone(), String::new(), String::new()),
                );
                Some((branch, flag))
            };
            if source.name == tag.name {
                self.emit(anchor, Op::Copy(subject.clone(), value.clone()));
            } else {
                self.fallbacks.insert((self.source.clone(), anchor.clone(), variant_ty.clone(), source.name.clone()));
                let payload = if layout(&tag.ty)? == "unit" {
                    self.unit(anchor)?
                } else if source.ty == tag.ty {
                    self.sum_payload(anchor, &variant_ty, &source.name, &source.ty, value.clone())?
                } else {
                    return Err("旧标签回退缺少负载表达式".into());
                };
                self.emit(
                    anchor,
                    Op::PackSum(subject.clone(), tag.name.clone(), payload),
                );
            }
            let jump = self.region.steps.len();
            self.emit(anchor, Op::Jump(String::new()));
            if let Some((branch, flag)) = test {
                self.emit(anchor, Op::Mark);
                self.region.steps[branch].op =
                    Op::Branch(flag, self.label(branch + 1), self.label(jump + 1));
            }
            branches.push((jump, arm));
        }
        let mut exits = vec![];
        for arm in branches
            .iter()
            .map(|(_, arm)| *arm)
            .collect::<std::collections::BTreeSet<_>>()
        {
            let start = self.region.steps.len();
            self.emit(anchor, Op::Mark);
            for (jump, _) in branches.iter().filter(|(_, target)| *target == arm) {
                self.region.steps[*jump].op = Op::Jump(self.label(start));
            }
            let mut bound = if arm < patterns.len() { env.clone() } else { Env::new() };
            match pattern_at(arm) {
                Pattern::Bind { slot } => self.bind_tuple(
                    anchor,
                    &Pattern::Bind { slot: slot.clone() },
                    &c::Ty::Named {
                        id: variant.clone(),
                    },
                    subject.clone(),
                    &mut bound,
                )?,
                Pattern::Tag { name, payload } if !payload.is_empty() => {
                    let ty = &decl
                        .members
                        .iter()
                        .find(|member| &member.name == name)
                        .ok_or("匹配变体不存在")?
                        .ty;
                    let data = self.sum_payload(anchor, &variant_ty, name, ty, subject.clone())?;
                    let pattern = if let [pattern] = payload.as_slice() {
                        pattern.clone()
                    } else if tuple_items(ty).is_some() {
                        Pattern::Tuple {
                            items: payload.clone(),
                        }
                    } else {
                        return Err("变体负载模式宽度不符".into());
                    };
                    self.bind_tuple(anchor, &pattern, ty, data, &mut bound)?;
                }
                _ => {}
            }
            let output = if arm < patterns.len() {
                self.expr(
                    nodes,
                    &selection.edges.get(arm + 1).ok_or("分支缺表达式")?.child,
                    &bound,
                )?
            } else {
                let patch = patches[arm - patterns.len()];
                self.node_clause(patch, env, bound)?
            };
            if !self.returned() {
                self.emit(anchor, Op::Copy(result.clone(), output));
                exits.push(self.region.steps.len());
                self.emit(anchor, Op::Jump(String::new()));
            }
        }
        if !exits.is_empty() {
            let join = self.region.steps.len();
            self.emit(anchor, Op::Mark);
            for exit in exits {
                self.region.steps[exit].op = Op::Jump(self.label(join));
            }
        }
        Ok(result)
    }
    fn match_pattern(
        &mut self,
        anchor: &str,
        pattern: &c::Pattern,
        ty: &c::Ty,
        value: &str,
        env: &mut Env,
        misses: &mut Vec<(usize, String)>,
    ) -> Check<()> {
        let layout = add_layout(ty, &mut self.pool.layouts)?;
        match pattern {
            c::Pattern::Any => {}
            c::Pattern::Bind { .. } => self.bind_tuple(anchor, pattern, ty, value.into(), env)?,
            c::Pattern::Literal { value: expected } => {
                let test = self.temp(Ty::Value("bool".into()));
                if expected.is_null() && matches!(&self.pool.layouts[&layout], Layout::Sum(tags) if tags.contains_key("none")) {
                    self.emit(anchor, Op::IsCase(test.clone(), value.into(), "none".into()));
                } else if let Some(number) = number(ty) {
                    let data = number.from_literal(expected).ok_or("模式字面量超出布局")?;
                    let expected = self.literal(anchor, &layout, data)?;
                    self.emit(anchor, Op::Numeric(test.clone(), NumericOp::Eq, value.into(), expected));
                } else {
                    let expected = self.literal(anchor, &layout, expected.clone())?;
                    self.emit(anchor, Op::Equal(test.clone(), value.into(), expected, false));
                }
                misses.push((self.region.steps.len(), test.clone()));
                self.emit(anchor, Op::Branch(test, String::new(), String::new()));
            }
            c::Pattern::Tuple { items } => {
                let fields = tuple_items(ty).filter(|fields| fields.len() == items.len())
                    .ok_or("元组模式宽度不符")?;
                let base = self.temp(Ty::ReadOnly(layout));
                self.emit(anchor, Op::ReadOnlyLocal(base.clone(), value.into()));
                for (index, (pattern, field_type)) in items.iter().zip(fields).enumerate() {
                    if matches!(pattern, c::Pattern::Any) { continue; }
                    let field_layout = add_layout(field_type, &mut self.pool.layouts)?;
                    let place = self.temp(Ty::ReadOnly(field_layout.clone()));
                    let data = self.temp(Ty::Value(field_layout));
                    self.emit(anchor, Op::Field(place.clone(), base.clone(), index.to_string()));
                    self.emit(anchor, Op::Read(data.clone(), place));
                    self.match_pattern(anchor, pattern, field_type, &data, env, misses)?;
                }
            }
            c::Pattern::Tag { name, payload } => {
                let c::Ty::Named { id } = ty else {
                    return Err("变体模式要求枚举值".into());
                };
                let member = self.linked.decls.get(&key(id))
                    .and_then(|declaration| declaration.members.iter().find(|member| &member.name == name))
                    .ok_or("模式的变体不存在")?;
                let test = self.temp(Ty::Value("bool".into()));
                self.emit(anchor, Op::IsCase(test.clone(), value.into(), name.clone()));
                misses.push((self.region.steps.len(), test.clone()));
                self.emit(anchor, Op::Branch(test, String::new(), String::new()));
                if !payload.is_empty() {
                    let data = self.sum_payload(anchor, &layout, name, &member.ty, value.into())?;
                    let pattern = match payload.as_slice() {
                        [pattern] => pattern.clone(),
                        items => c::Pattern::Tuple { items: items.to_vec() },
                    };
                    self.match_pattern(anchor, &pattern, &member.ty, &data, env, misses)?;
                }
            }
        }
        Ok(())
    }
    fn sum_payload(
        &mut self,
        anchor: &str,
        variant: &str,
        tag: &str,
        payload: &c::Ty,
        value: String,
    ) -> Check<String> {
        let payload = layout(payload)?;
        let base = self.temp(Ty::ReadOnly(variant.into()));
        let position = self.temp(Ty::ReadOnly(payload.clone()));
        let dst = self.temp(Ty::Value(payload));
        self.emit(anchor, Op::ReadOnlyLocal(base.clone(), value));
        self.emit(anchor, Op::Case(position.clone(), base, tag.into()));
        self.emit(anchor, Op::Read(dst.clone(), position));
        Ok(dst)
    }
    fn bind_tuple(
        &mut self,
        anchor: &str,
        pattern: &c::Pattern,
        ty: &c::Ty,
        value: String,
        env: &mut Env,
    ) -> Check<()> {
        match pattern {
            c::Pattern::Any => Ok(()),
            c::Pattern::Bind { slot } => {
                let ty = layout(ty)?;
                let place = self.temp(Ty::ReadOnly(ty.clone()));
                self.emit(anchor, Op::ReadOnlyLocal(place.clone(), value));
                env.insert(slot.clone(), (place, Ty::ReadOnly(ty)));
                Ok(())
            }
            c::Pattern::Tuple { items } => {
                let fields = tuple_items(ty)
                    .filter(|fields| fields.len() == items.len())
                    .ok_or("元组模式宽度不符")?;
                let base = self.temp(Ty::ReadOnly(layout(ty)?));
                self.emit(anchor, Op::ReadOnlyLocal(base.clone(), value));
                for (index, (pattern, ty)) in items.iter().zip(fields).enumerate() {
                    if matches!(pattern, c::Pattern::Any) {
                        continue;
                    }
                    let field = self.temp(Ty::ReadOnly(layout(ty)?));
                    self.emit(
                        anchor,
                        Op::Field(field.clone(), base.clone(), index.to_string()),
                    );
                    let data = self.temp(Ty::Value(layout(ty)?));
                    self.emit(anchor, Op::Read(data.clone(), field));
                    self.bind_tuple(anchor, pattern, ty, data, env)?;
                }
                Ok(())
            }
            _ => Err("未支持可失败的元组模式".into()),
        }
    }
    fn pack_query_row(&mut self, anchor: &str, ty: &c::Ty, leaves: &[String]) -> Check<String> {
        if !tuple_items(ty).is_some_and(|items| items.len() == leaves.len()) {
            return Err("查询整行槽的元组宽度不符".into());
        }
        let layout = add_layout(ty, &mut self.pool.layouts)?;
        let value = self.temp(Ty::Value(layout));
        let fields = leaves.iter().enumerate().map(|(index, leaf)| {
            let data = match self.slot(leaf)? {
                Ty::ReadOnly(ty) | Ty::Inout(ty) => {
                    let dst = self.temp(Ty::Value(ty));
                    self.emit(anchor, Op::Read(dst.clone(), leaf.clone()));
                    dst
                }
                _ => leaf.clone(),
            };
            Ok((index.to_string(), data))
        }).collect::<Check<_>>()?;
        self.emit(anchor, Op::PackRecord(value.clone(), fields));
        Ok(value)
    }
    fn bind_query_row(&mut self, anchor: &str, pattern: &c::Pattern, leaves: &[String], slots: &[c::Slot], env: &mut Env, misses: &mut Vec<(usize, String)>) -> Check<()> {
        match pattern {
            c::Pattern::Any => Ok(()),
            c::Pattern::Bind { slot } => {
                let shape = slots.iter().find(|shape| shape.key == *slot).ok_or("查询模式缺槽声明")?;
                let value = self.pack_query_row(anchor, &shape.ty, leaves)?;
                self.bind_tuple(anchor, pattern, &shape.ty, value, env)
            }
            c::Pattern::Tuple { items } if items.len() == leaves.len() => {
                for (item, leaf) in items.iter().zip(leaves) {
                    if matches!(item, c::Pattern::Any) { continue; }
                    let place = if let Ty::Value(ty) = self.slot(leaf)? {
                        let place = self.temp(Ty::ReadOnly(ty));
                        self.emit(anchor, Op::ReadOnlyLocal(place.clone(), leaf.clone()));
                        place
                    } else { leaf.clone() };
                    self.bind_row_place(anchor, item, &place, slots, env, misses)?;
                }
                Ok(())
            }
            _ => Err("查询行模式需要对应宽度的元组".into()),
        }
    }
    /// 表的一行：键在名单里的位置，和表里对应的值的位置。集合只有键。
    #[allow(clippy::too_many_arguments)]
    fn bind_table_row(
        &mut self,
        anchor: &str,
        pattern: &c::Pattern,
        table: &str,
        key: &str,
        slots: &[c::Slot],
        env: &mut Env,
        misses: &mut Vec<(usize, String)>,
    ) -> Check<()> {
        let (layout, writable) = self.row_place_type(table)?;
        let Layout::Map(key_layout, item) = self.pool.layouts[&layout].clone() else { unreachable!() };
        if layout.starts_with("set<") { return self.bind_row_place(anchor, pattern, key, slots, env, misses); }
        let unused = match pattern {
            c::Pattern::Any => return Ok(()),
            c::Pattern::Tuple { items } => matches!(items.as_slice(), [_, c::Pattern::Any]),
            _ => false,
        };
        let value = if unused { key.to_owned() } else {
            let index = self.temp(Ty::Value(key_layout));
            self.emit(anchor, Op::Read(index.clone(), key.into()));
            let value = self.temp(if writable { Ty::Inout(item) } else { Ty::ReadOnly(item) });
            self.emit(anchor, Op::KeyPlace(value.clone(), table.into(), index));
            value
        };
        self.bind_query_row(anchor, pattern, &[key.to_owned(), value], slots, env, misses)
    }
    fn bind_row_place(
        &mut self,
        anchor: &str,
        pattern: &c::Pattern,
        position: &str,
        slots: &[c::Slot],
        env: &mut Env,
        misses: &mut Vec<(usize, String)>,
    ) -> Check<()> {
        match pattern {
            c::Pattern::Any => Ok(()),
            c::Pattern::Bind { slot } => {
                let shape = slots
                    .iter()
                    .find(|item| item.key == *slot)
                    .ok_or("数组模式缺槽声明")?;
                let kind = port(shape)?;
                let source = self.slot(position)?;
                let dst = if source == kind {
                    position.to_owned()
                } else {
                    let dst = self.temp(kind.clone());
                    let op = match (&source, &kind) {
                        (Ty::Inout(from), Ty::ReadOnly(to)) if from == to => {
                            Op::BorrowRead(dst.clone(), position.into())
                        }
                        (Ty::Inout(from) | Ty::ReadOnly(from), Ty::Value(to)) if from == to => {
                            Op::Read(dst.clone(), position.into())
                        }
                        _ => return Err("数组绑定权限不符".into()),
                    };
                    self.emit(anchor, op);
                    dst
                };
                env.insert(slot.clone(), (dst, kind));
                Ok(())
            }
            c::Pattern::Tuple { items } => {
                let (ty, writable) = match self.slot(position)? {
                    Ty::Inout(ty) => (ty, true),
                    Ty::ReadOnly(ty) => (ty, false),
                    _ => return Err("数组模式需要位置".into()),
                };
                let Layout::Record(fields) = &self.pool.layouts[&ty] else {
                    return Err("数组模式需要元组布局".into());
                };
                if items.len() != fields.len() {
                    return Err("数组元组模式宽度不符".into());
                }
                let fields = fields.clone();
                for (index, item) in items.iter().enumerate() {
                    if matches!(item, c::Pattern::Any) {
                        continue;
                    }
                    let field = index.to_string();
                    let ty = fields.get(&field).ok_or("数组模式缺元组子项")?.clone();
                    let dst = self.temp(if writable {
                        Ty::Inout(ty)
                    } else {
                        Ty::ReadOnly(ty)
                    });
                    self.emit(anchor, Op::Field(dst.clone(), position.into(), field));
                    self.bind_row_place(anchor, item, &dst, slots, env, misses)?;
                }
                Ok(())
            }
            c::Pattern::Literal { value } => {
                let (layout, _) = self.row_place_type(position)?;
                let data = self.temp(Ty::Value(layout.clone()));
                self.emit(anchor, Op::Read(data.clone(), position.into()));
                let expected = if let Some(number) = Number::of(&self.pool.layouts[&layout]) {
                    number.from_literal(value).ok_or("行模式字面量超出布局")?
                } else {
                    value.clone()
                };
                let test = self.temp(Ty::Value("bool".into()));
                if expected.is_null() && matches!(&self.pool.layouts[&layout], Layout::Sum(tags) if tags.contains_key("none")) {
                    self.emit(anchor, Op::IsCase(test.clone(), data, "none".into()));
                } else {
                    let expected = self.literal(anchor, &layout, expected)?;
                    self.emit(anchor, Op::Equal(test.clone(), data, expected, false));
                }
                misses.push((self.region.steps.len(), test.clone()));
                self.emit(anchor, Op::Branch(test, String::new(), String::new()));
                Ok(())
            }
            c::Pattern::Tag { name, payload } => {
                let (layout, writable) = self.row_place_type(position)?;
                let data = self.temp(Ty::Value(layout.clone()));
                let test = self.temp(Ty::Value("bool".into()));
                self.emit(anchor, Op::Read(data.clone(), position.into()));
                if let Layout::Sum(tags) = &self.pool.layouts[&layout] {
                    let ty = tags.get(name).ok_or("行模式的变体不存在")?.clone();
                    self.emit(anchor, Op::IsCase(test.clone(), data, name.clone()));
                    misses.push((self.region.steps.len(), test.clone()));
                    self.emit(anchor, Op::Branch(test, String::new(), String::new()));
                    if !payload.is_empty() {
                        let child = self.temp(if writable { Ty::Inout(ty) } else { Ty::ReadOnly(ty) });
                        self.emit(anchor, Op::Case(child.clone(), position.into(), name.clone()));
                        let pattern = if let [item] = payload.as_slice() { item.clone() } else { c::Pattern::Tuple { items: payload.clone() } };
                        self.bind_row_place(anchor, &pattern, &child, slots, env, misses)?;
                    }
                } else {
                    let tag = self.linked.decls.get(&layout).filter(|decl| decl.kind == c::Kind::Variant)
                        .and_then(|decl| decl.members.iter().position(|member| &member.name == name))
                        .ok_or("行模式的变体不存在")?;
                    let expected = self.literal(anchor, &layout, json!({"$tag":tag}))?;
                    self.emit(anchor, Op::Equal(test.clone(), data, expected, false));
                    misses.push((self.region.steps.len(), test.clone()));
                    self.emit(anchor, Op::Branch(test, String::new(), String::new()));
                }
                Ok(())
            }
        }
    }
    fn row_place_type(&self, position: &str) -> Check<(String, bool)> {
        match self.slot(position)? {
            Ty::Inout(ty) => Ok((ty, true)),
            Ty::ReadOnly(ty) => Ok((ty, false)),
            _ => Err("行模式需要位置".into()),
        }
    }
    fn slot(&self, id: &str) -> Check<Ty> {
        self.region
            .header
            .slots
            .get(id)
            .or_else(|| {
                self.region
                    .header
                    .signature
                    .params
                    .iter()
                    .find(|(k, _)| k == id)
                    .map(|(_, t)| t)
            })
            .cloned()
            .ok_or("未知执行槽".into())
    }
}
pub(crate) fn validate_tree(nodes: &[c::Node]) -> Check<()> {
    let mut done = std::collections::BTreeSet::new();
    fn visit<'a>(
        id: &'a str,
        nodes: &'a [c::Node],
        active: &mut std::collections::BTreeSet<&'a str>,
        done: &mut std::collections::BTreeSet<&'a str>,
    ) -> Check<()> {
        if done.contains(id) {
            return Ok(());
        }
        if !active.insert(id) {
            return Err("节点树有环".into());
        }
        for edge in &node(nodes, id)?.edges {
            visit(&edge.child, nodes, active, done)?;
        }
        done.insert(id);
        active.remove(id);
        Ok(())
    }
    for n in nodes {
        visit(&n.key, nodes, &mut Default::default(), &mut done)?
    }
    Ok(())
}
pub fn lower(
    linked: &Linked,
    tables: &Tables,
    mut pool: Config,
    fallback_uses: &mut Names<BTreeSet<FallbackUse>>,
) -> Check<Program> {
    let mut regions = Names::new();
    let idle = Region {
        header: Header {
            signature: Signature {
                params: vec![],
                result: "i32".into(),
            },
            slots: Names::from([("zero".into(), Ty::Value("i32".into()))]),
            owner: None,
            lower: None,
        },
        steps: [Op::Int("zero".into(), 0), Op::Return("zero".into())]
            .into_iter()
            .enumerate()
            .map(|(i, op)| Step {
                site: Site {
                    node: "$idle".into(),
                    ordinal: i as u32,
                },
                failure: op.can_fail(),
                op,
            })
            .collect(),
    };
    regions.insert("$idle".into(), idle);
    for d in linked.decls.values() {
        validate_tree(&d.default_nodes)?;
        if let Some(body) = &d.body {
            validate_tree(&body.nodes)?
        }
    }
    for p in &linked.patches {
        if let Some(b) = &p.body {
            validate_tree(&b.nodes)?
        }
    }
    let methods: BTreeSet<_> = linked.rules.iter().flat_map(|rule| rule.1.methods.values().map(key)).collect();
    let mut instances = linked
        .decls
        .values()
        .filter(|decl| {
            decl.generics.is_empty()
                && decl.body.is_some() && !methods.contains(&key(&decl.id))
                && matches!(
                    decl.kind,
                    c::Kind::System | c::Kind::Function | c::Kind::Task | c::Kind::Action
                )
        })
        .map(|decl| (key(&decl.id), (decl.id.clone(), vec![])))
        .collect::<Names<_>>();
    instances.extend(linked.closures.clone());
    while let Some((id, (decl, actuals))) = instances.pop_first() {
        if regions.contains_key(&id) {
            continue;
        }
        let d = &linked.decls[&key(&decl)];
        let types = substitution(linked, d, &actuals)?;
        let mut body = d.body.clone();
        if let Some(body) = &mut body {
            instantiate_nodes(linked, &mut body.nodes, &types)?;
        }
        let layers: Vec<_> = linked
            .patches
            .iter()
            .filter(|p| p.target.decl == d.id && p.target.key == "$entry" && !p.advice.is_adjustment())
            .collect();
        let adjustments = linked
            .patches
            .iter()
            .filter(|p| p.target.decl == d.id && p.target.key == "$entry" && p.advice.is_adjustment())
            .collect::<Vec<_>>();
        let mut api = d.api.clone();
        instantiate(&mut api.result, &types);
        linked.project(&mut api.result)?;
        let signature = Signature {
            params: api
                .params
                .iter_mut()
                .chain(api.captures.iter_mut())
                .map(|slot| {
                    instantiate(&mut slot.ty, &types);
                    linked.project(&mut slot.ty)?;
                    add_layout(&slot.ty, &mut pool.layouts)?;
                    Ok((slot.key.clone(), port(slot)?))
                })
                .collect::<Check<_>>()?,
            result: add_layout(&api.result, &mut pool.layouts)?,
        };
        let region_id = |index| {
            if index == 0 {
                id.clone()
            } else {
                format!("{id}#layer{index}")
            }
        };
        for index in (0..=layers.len()).rev() {
            let patch = layers.get(index).copied();
            let source = patch.map(|p| key(&p.id)).unwrap_or_else(|| key(&decl));
            let region = Region {
                header: Header {
                    signature: signature.clone(),
                    slots: Names::new(),
                    lower: patch.map(|_| region_id(index + 1)),
                    owner: patch
                        .map(|p| p.id.pkg.clone())
                        .or_else(|| linked.mods.contains(&d.id.pkg).then(|| d.id.pkg.clone())),
                },
                steps: vec![],
            };
            let mut path = vec![];
            if !actuals.is_empty() {
                path.push(json!({"types":actuals}));
            }
            if let Some(patch) = patch {
                path.push(json!({"patch":patch.id,"layer":index}));
            }
            let mut builder = Builder {
                loops: vec![],
                cleanups: vec![],
                return_adjustments: if patch.is_none() {
                    adjustments.clone()
                } else {
                    vec![]
                },
                linked,
                tables,
                pool: &mut pool,
                tables_open: Names::new(),
                region,
                source,
                ord: Names::new(),
                path,
                instances: &mut instances,
                types: &types,
                downstream: vec![],
                windows: vec![],
                fallbacks: fallback_uses.entry(key(&decl)).or_default(),
                node_exits: vec![],
            };
            let mut env = Env::new();
            for (k, ty) in &signature.params {
                let value = if let Ty::Value(t) = ty {
                    let place = builder.temp(Ty::Inout(t.clone()));
                    builder.emit("$entry", Op::Local(place.clone(), k.clone()));
                    (place, Ty::Inout(t.clone()))
                } else {
                    (k.clone(), ty.clone())
                };
                env.insert(k.clone(), value.clone());
                env.insert(format!("host.{k}"), value);
            }
            let value = if let Some(p) = patch {
                let mut b = p.body.clone().ok_or("未支持精确整数调整层")?;
                instantiate_nodes(linked, &mut b.nodes, &types)?;
                let test = p.when.as_ref().map(|root| {
                    let original = std::mem::replace(&mut builder.source, key(linked.guard_owner(p)));
                    let produced = builder.expr(&b.nodes, root, &env);
                    builder.source = original;
                    produced
                }).transpose()?;
                let enter = |builder: &mut Builder<'_>| {
                    let dst = builder.temp(Ty::Value(signature.result.clone()));
                    builder.emit("$entry", Op::Next(dst.clone(), Names::new()));
                    Ok(dst)
                };
                let run = |builder: &mut Builder<'_>| match p.advice {
                    c::Advice::Around | c::Advice::Replace => builder.clause_entry(p, &b, &env, false),
                    c::Advice::Before => {
                        builder.clause_entry(p, &b, &env, false)?;
                        enter(builder)
                    }
                    c::Advice::Map | c::Advice::After => {
                        let dst = enter(builder)?;
                        let kind = Ty::ReadOnly(signature.result.clone());
                        let position = builder.temp(kind.clone());
                        builder.emit("$entry", Op::ReadOnlyLocal(position.clone(), dst.clone()));
                        env.insert("$result".into(), (position, kind));
                        let out = builder.clause_entry(p, &b, &env, false)?;
                        Ok(if p.advice == c::Advice::Map { out } else { dst })
                    }
                    _ => Err("未支持边界通知".into()),
                };
                if let Some(test) = test {
                    builder.choose("$entry", test, Ty::Value(signature.result.clone()), run, enter)?
                } else {
                    let mut run = run;
                    run(&mut builder)?
                }
            } else if let Some(body) = &body {
                builder.expr(&body.nodes, &body.root, &env)?
            } else {
                let args: Vec<String> = signature
                    .params
                    .iter()
                    .map(|(param, _)| param.clone())
                    .collect();
                let dst = builder.temp(Ty::Value(signature.result.clone()));
                if let Some(intrinsic) = runtime_builtin(d, builder.linked, &builder.pool.layouts) {
                    builder.emit("$entry", Op::Builtin(dst.clone(), intrinsic, args, false));
                } else if !builder.emit_collection_intrinsic("$entry", d, &dst, &args, false)? {
                    builder.emit(
                        "$entry",
                        Op::ExternCall(dst.clone(), key(&d.id), args, false),
                    );
                }
                dst
            };
            if !builder.returned() {
                let value = builder.finish_return(value)?;
                builder.emit("$entry", Op::Return(value));
            }
            remove_unreachable(&mut builder.region.steps);
            regions.insert(region_id(index), builder.region);
        }
    }
    let mut program = Program {
        config: pool,
        regions,
    };
    program.check()?;
    program.config.session = crate::resume::digest(
        &serde_json::to_vec(&(
            crate::resume::LOWERING_VERSION,
            &linked.mods,
            &linked.order,
            program.to_string(),
            tables,
        ))
        .unwrap(),
    );
    Ok(program)
}
