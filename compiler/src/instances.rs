use crate::core::{FunctionType, Generic, GenericKind, Id, Implementation, Ty};
use std::collections::{BTreeMap, BTreeSet};

pub type Rule = (Vec<Generic>, Implementation);
pub type Bindings = BTreeMap<String, Ty>;
pub type Proof = (Id, Ty);

fn bounds(param: &Generic) -> &[Id] {
    match param {
        Generic::Declared { kind: GenericKind::Type { bounds }, .. } => bounds,
        _ => &[],
    }
}

fn sort(param: &Generic) -> Option<Ty> {
    match param {
        Generic::Declared { kind: GenericKind::Const { ty }, .. } => Some(ty.clone()),
        _ => None,
    }
}

pub(crate) fn match_function(
    pattern: &FunctionType,
    actual: &FunctionType,
    mut matches: impl FnMut(&Ty, &Ty) -> bool,
) -> bool {
    pattern.effects == actual.effects && pattern.escaping == actual.escaping
        && pattern.params.len() == actual.params.len()
        && pattern.params.iter().zip(&actual.params).all(|(p, a)| p.mode == a.mode && matches(&p.ty, &a.ty))
        && matches(&pattern.result, &actual.result)
}

fn bind(pattern: &Ty, actual: &Ty, bindings: &mut Bindings) -> bool {
    match (pattern, actual) {
        (Ty::Var { name }, _) => match bindings.get(name) {
            Some(bound) => bound == actual,
            None => { bindings.insert(name.clone(), actual.clone()); true }
        },
        (Ty::App { head, arg }, Ty::App { head: other_head, arg: other_arg }) => {
            bind(head, other_head, bindings) && bind(arg, other_arg, bindings)
        }
        (Ty::Fn(pattern), Ty::Fn(actual)) => match_function(pattern, actual, |p, a| bind(p, a, bindings)),
        _ => pattern == actual,
    }
}

pub fn instantiate(ty: &Ty, bindings: &Bindings) -> Ty {
    match ty {
        Ty::Var { name } => bindings[name].clone(),
        Ty::Fn(function) => Ty::Fn(function.map_types(|ty| instantiate(ty, bindings))),
        Ty::App { head, arg } => Ty::App { head: Box::new(instantiate(head, bindings)), arg: Box::new(instantiate(arg, bindings)) },
        Ty::Assoc { of, iface, name } => Ty::Assoc { of: Box::new(instantiate(of, bindings)), iface: iface.clone(), name: name.clone() },
        _ => ty.clone(),
    }
}

pub fn matches(rule: &Rule, actual: &Ty, assumptions: &[Proof], rules: &[Rule]) -> Option<Bindings> {
    // 一条具体实现遮蔽同一接口在此接收者上的泛型实现。在未知类型实参
    // 上保留泛型规则，到每次实例化时重新选择。同级多解仍由装载器拒绝。
    if !rule.0.is_empty() && rules.iter().any(|other| {
        other.0.is_empty() && other.1.iface == rule.1.iface && &other.1.for_type == actual
    }) {
        return None;
    }
    match_with(rule, actual, assumptions, rules, &mut vec![])
}

fn match_with(rule: &Rule, actual: &Ty, assumptions: &[Proof], rules: &[Rule], active: &mut Vec<Proof>) -> Option<Bindings> {
    let mut bindings = Bindings::new();
    if !bind(&rule.1.for_type, actual, &mut bindings) { return None; }
    for param in &rule.0 {
        let value = bindings.get(param.name())?;
        if !matches!(value, Ty::Var { .. }) && match (sort(param), value) {
            (Some(expected), Ty::Const { ty, .. }) => expected != **ty,
            (None, Ty::Const { .. }) | (Some(_), _) => true,
            _ => false,
        } { return None; }
        if !bounds(param).iter().all(|iface| prove(iface, value, assumptions, rules, active)) { return None; }
    }
    Some(bindings)
}

pub fn satisfies(iface: &Id, ty: &Ty, assumptions: &[Proof], rules: &[Rule]) -> bool {
    prove(iface, ty, assumptions, rules, &mut vec![])
}

fn prove(iface: &Id, ty: &Ty, assumptions: &[Proof], rules: &[Rule], active: &mut Vec<Proof>) -> bool {
    let goal = (iface.clone(), ty.clone());
    if assumptions.contains(&goal) { return true; }
    if active.contains(&goal) { return false; }
    active.push(goal);
    let result = rules.iter().any(|rule| &rule.1.iface == iface && match_with(rule, ty, assumptions, rules, active).is_some());
    active.pop();
    result
}

pub fn validate(rule: &Rule) -> Result<(), String> {
    fn variables<'a>(ty: &'a Ty, found: &mut Vec<&'a str>) -> bool {
        match ty {
            Ty::Var { name } => found.push(name),
            Ty::App { head, arg } => return variables(head, found) && variables(arg, found),
            Ty::Fn(function) => return function.params.iter().all(|param| variables(&param.ty, found)) && variables(&function.result, found),
            Ty::Assoc { .. } | Ty::Args { .. } => return false,
            _ => (),
        }
        true
    }
    let mut found = vec![];
    if !variables(&rule.1.for_type, &mut found) { return Err("实现者类型不能含关联类型投影或参数槽".into()); }
    let names: BTreeSet<_> = rule.0.iter().map(Generic::name).collect();
    if names.len() != rule.0.len() || found.iter().any(|name| !names.contains(name)) {
        return Err("实现的泛型形参重复或未声明".into());
    }
    if let Some(name) = names.iter().find(|name| !found.contains(name)) {
        return Err(format!("实现的泛型形参 `{name}` 必须出现在实现者类型中"));
    }
    Ok(())
}
