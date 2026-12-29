use crate::{link::*, lower::StageInstance};
use faux::core::*;
use faux_exec::abi::{Change, Fact, Names};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub type Tables = Names<Rows>;

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct Rows(Vec<(String, Value)>);
impl Rows {
    pub fn iter(&self) -> impl Iterator<Item = (&String, &Value)> {
        self.0.iter().map(|(name, value)| (name, value))
    }
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value)
    }
    fn insert(&mut self, name: String, value: Value) -> Option<Value> {
        if let Some((_, previous)) = self.0.iter_mut().find(|(key, _)| *key == name) {
            return Some(std::mem::replace(previous, value));
        }
        self.0.push((name, value));
        None
    }
}
pub fn graph(linked: &Linked, kind: Kind) -> Vec<(String, Vec<String>)> {
    linked
        .order
        .iter()
        .filter(|id| linked.decls[*id].kind == kind)
        .map(|id| (id.clone(), linked.decls[id].after.iter().map(key).collect()))
        .collect()
}
fn ancestors(graph: &[(String, Vec<String>)], id: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut todo = vec![id.to_owned()];
    while let Some(id) = todo.pop() {
        if let Some((_, after)) = graph.iter().find(|(k, _)| k == &id) {
            for dep in after {
                if found.insert(dep.clone()) {
                    todo.push(dep.clone())
                }
            }
        }
    }
    found
}
pub fn node<'a>(nodes: &'a [Node], id: &str) -> Check<&'a Node> {
    nodes
        .iter()
        .find(|n| n.key == id)
        .ok_or_else(|| format!("节点不存在：{id}"))
}
/// 数据阶段的求值器。登记发生在装载时，这时程序还没有编译，也没有世界可以读写，
/// 所以直接在源节点上算：值用初值的写法表示，局部量放在一个只增不减的数组里。
#[derive(Clone)]
enum Slot {
    /// 哪个值，以及从它往里走的路径。
    Data(usize, Vec<String>),
    Cursor(Vec<(String, Value)>),
}
/// 离开当前节点的方式。普通的值不走这里。
enum Stop {
    Error(String),
    Break(u64),
    Continue(u64),
    /// 由哪一次调用返回，返回什么。
    Return(usize, Value),
}
impl From<String> for Stop {
    fn from(error: String) -> Self { Stop::Error(error) }
}
impl From<&str> for Stop {
    fn from(error: &str) -> Self { Stop::Error(error.into()) }
}
type Flow<T> = Result<T, Stop>;

/// 装载时执行的步数和嵌套深度都有上限，坏模组只能让自己装不上。
const STEPS: usize = 20_000_000;
const DEPTH: usize = 96;

#[derive(Default)]
struct Locals {
    slots: Names<Slot>,
    // None 只表示已移交，合法的 unit / 空可选值仍是 Some(Null)。
    values: Vec<Option<Value>>,
    rows: Tables,
    registrations: Vec<(String, String, String)>,
    /// 已按实参写出的泛型函数。
    generic: Names<std::rc::Rc<StageInstance>>,
    steps: usize,
    depth: usize,
    /// 当前这次调用的编号，和已经用掉的编号数。
    call: usize,
    calls: usize,
}
fn part<'a>(value: &'a Value, step: &str) -> Option<&'a Value> {
    match value {
        Value::Array(items) => items.get(step.parse::<usize>().ok()?),
        value => value.get(step),
    }
}
fn part_mut<'a>(value: &'a mut Value, step: &str) -> Option<&'a mut Value> {
    match value {
        Value::Array(items) => items.get_mut(step.parse::<usize>().ok()?),
        value => value.get_mut(step),
    }
}
impl Locals {
    fn data(&mut self, value: Value) -> Slot {
        let index = self.values.len();
        self.values.push(Some(value));
        Slot::Data(index, vec![])
    }
    fn read(&self, slot: &Slot) -> Check<Value> {
        let Slot::Data(index, path) = slot else { return Err("阶段游标不是值".into()) };
        let mut value = self.values[*index].as_ref().ok_or("阶段值已移交")?;
        for step in path { value = part(value, step).ok_or_else(|| format!("数据阶段里 `{step}` 不存在"))?; }
        Ok(value.clone())
    }
    fn place(&mut self, slot: &Slot) -> Check<&mut Value> {
        let Slot::Data(index, path) = slot else { return Err("阶段游标不是值".into()) };
        let mut value = self.values[*index].as_mut().ok_or("阶段值已移交")?;
        for step in path { value = part_mut(value, step).ok_or_else(|| format!("数据阶段里 `{step}` 不存在"))?; }
        Ok(value)
    }
    fn specialized(&mut self, linked: &Linked, target: &Decl, types: &[Ty]) -> Check<std::rc::Rc<StageInstance>> {
        let name = crate::lower::region_key(&target.id, types);
        if !self.generic.contains_key(&name) {
            self.generic.insert(name.clone(), crate::lower::specialized(linked, target, types)?.into());
        }
        Ok(self.generic[&name].clone())
    }
    /// 换一批局部名字执行一段代码，结束后换回来。
    fn within<T>(&mut self, slots: Names<Slot>, run: impl FnOnce(&mut Self) -> Flow<T>) -> Flow<T> {
        let prior = std::mem::replace(&mut self.slots, slots);
        let result = run(self);
        self.slots = prior;
        result
    }
    /// 一次调用：里面的 `return` 只到这里。
    fn activation(&mut self, slots: Names<Slot>, run: impl FnOnce(&mut Self) -> Flow<Value>) -> Flow<Value> {
        if self.depth == DEPTH { return Err("数据阶段里的调用嵌套太深".into()); }
        self.calls += 1;
        let call = self.calls;
        let prior = std::mem::replace(&mut self.call, call);
        self.depth += 1;
        let result = self.within(slots, run);
        self.depth -= 1;
        self.call = prior;
        match result {
            Err(Stop::Return(from, value)) if from == call => Ok(value),
            result => result,
        }
    }
}
/// 第二个参数是 `next(…)` 换掉的实参。
type StageAction<'a> = dyn Fn(&mut Locals, Names<Slot>) -> Flow<Value> + 'a;

/// 正在求值的是哪个声明的哪棵节点树，`next` 往下走到哪里。
#[derive(Clone, Copy)]
struct Scope<'a> {
    linked: &'a Linked,
    tables: &'a Tables,
    owner: &'a Id,
    instance: Option<&'a StageInstance>,
    body: &'a Body,
    next: Option<&'a StageAction<'a>>,
}

fn clause_body<'a>(scope: Scope<'a>, patch: &'a Patch) -> Check<&'a Body> {
    match scope.instance {
        Some(instance) => instance.clauses.get(&patch.id),
        None => patch.body.as_ref(),
    }.ok_or_else(|| format!("数据阶段缺少子句体：{}", key(&patch.id)))
}

fn clause_entry(scope: Scope<'_>, locals: &mut Locals) -> Flow<Value> {
    let layers: Vec<_> = scope.linked.patches.iter().filter(|p|
        &p.target.decl == scope.owner && p.target.key == "$entry").collect();
    layered(scope, &layers, locals, None, &|locals, _| {
        match evaluate(scope, &scope.body.root, locals) {
            Err(Stop::Return(from, value)) if from == locals.call => Ok(value),
            result => result,
        }
    })
}

/// 调用位点的实参已经求值。它们和宿主的同名槽分开，每次 next 以原窗口为起点。
fn layered(scope: Scope<'_>, layers: &[&Patch], locals: &mut Locals, arguments: Option<&Names<Slot>>, original: &StageAction<'_>) -> Flow<Value> {
    let base = |locals: &mut Locals| original(locals, arguments.cloned().unwrap_or_default());
    if layers.is_empty() { return base(locals); }
    let Some(index) = layers.iter().position(|patch| !patch.advice.is_adjustment()) else {
        let original = base(locals)?;
        let mut active = Vec::new();
        for patch in layers {
            if let Some(root) = &patch.when {
                let body = clause_body(scope, patch)?;
                let condition = Scope { owner: scope.linked.guard_owner(patch), body, next: None, ..scope };
                if evaluate(condition, root, locals)? != Value::Bool(true) { continue; }
            }
            if matches!(patch.advice, Advice::Computed { .. }) {
                return Err(format!("{} 的调整量依赖尚未求出的常量", key(&patch.id)).into());
            }
            active.push(*patch);
        }
        if active.is_empty() { return Ok(original); }
        let (delta, scale, floor, cap) = crate::lower::adjustments(&active)?;
        let number = crate::lower::number(&layers[0].api.result).ok_or("阶段调整需要数值")?;
        return adjust_literal(number, &original, &delta, &scale, floor, cap)
            .map_err(|fault| format!("阶段调整失败：{fault:?}").into());
    };
    let patch = layers[index];
    let tail = layers[..index].iter().chain(&layers[index+1..]).copied().collect::<Vec<_>>();
    let body = clause_body(scope, patch)?;
    let (host, call) = (locals.slots.clone(), locals.call);
    if let Some(root) = &patch.when {
        let guard = Scope { owner: scope.linked.guard_owner(patch), body, next: None, ..scope };
        if evaluate(guard, root, locals)? != Value::Bool(true) {
            return layered(scope, &tail, locals, arguments, original);
        }
    }
    let downstream = |locals: &mut Locals, replace: Names<Slot>| {
        // 下游属于被补丁的那次调用，里面的 `return` 要回到它那里。
        let mut window = arguments.unwrap_or(&host).clone();
        window.extend(replace);
        check_inout(&patch.api, &window)?;
        let own = std::mem::replace(&mut locals.call, call);
        let result = match arguments {
            Some(_) => locals.within(host.clone(), |locals| layered(scope, &tail, locals, Some(&window), original)),
            None => locals.within(window, |locals| layered(scope, &tail, locals, None, original)),
        };
        locals.call = own;
        result
    };
    let advice = |locals: &mut Locals, result: Option<&Value>| {
        let mut slots: Names<Slot> = host.iter().map(|(name, slot)| (format!("host.{name}"), slot.clone())).collect();
        // 整个函数的参数在入口环境中；调用位点的参数来自此次求出的实参包。
        for param in &patch.api.params {
            if let Some(slot) = arguments.unwrap_or(&host).get(&param.key) { slots.insert(param.key.clone(), slot.clone()); }
        }
        if let Some(value) = result {
            let slot = locals.data(value.clone());
            slots.insert("$result".into(), slot);
        }
        locals.activation(slots, |locals|
            clause_entry(Scope { owner: &patch.id, body, next: Some(&downstream), ..scope }, locals))
    };
    match patch.advice {
        Advice::Around | Advice::Replace => advice(locals, None),
        Advice::Before => { advice(locals, None)?; downstream(locals, Names::new()) }
        Advice::After | Advice::Map => {
            let value = downstream(locals, Names::new())?;
            let mapped = advice(locals, Some(&value))?;
            Ok(if patch.advice == Advice::Map { mapped } else { value })
        }
        _ => Err("阶段节点通知种类不符".into()),
    }
}
fn check_inout(api: &Interface, window: &Names<Slot>) -> Check<()> {
    let mut positions: Vec<(&usize, &[String])> = vec![];
    for param in api.params.iter().filter(|p| p.mode == Mode::Inout) {
        let Some(Slot::Data(index, path)) = window.get(&param.key) else { return Err("阶段调用缺少可写实参".into()) };
        for (other, steps) in &positions {
            if index == *other && (path.starts_with(*steps) || steps.starts_with(path)) {
                return Err("数据阶段的可写实参位置重叠".into());
            }
        }
        positions.push((index, path.as_slice()));
    }
    Ok(())
}
fn evaluate(scope: Scope<'_>, id: &str, locals: &mut Locals) -> Flow<Value> {
    locals.steps += 1;
    if locals.steps > STEPS { return Err("数据阶段执行的步数太多".into()); }
    let layers: Vec<_> = scope.linked.patches.iter().filter(|patch| patch.target.key == id
        && &patch.target.decl == scope.owner && !matches!(patch.advice, Advice::ExtraCase { .. })).collect();
    let n = node(&scope.body.nodes, id)?;
    if let Op::Apply { plan } = &n.op {
        apply(scope, n, plan, &layers, locals)
    } else if n.op == Op::CallFn {
        apply_fn(scope, n, &layers, locals)
    } else if let Op::Bind { slot } | Op::Alias { slot } = &n.op {
        if !layers.is_empty()
            && faux::lineage::temporary_projection(n, |id| node(&scope.body.nodes, id).ok()).is_some() {
            return layered(scope, &layers, locals, None, &|locals, _| binding(scope, n, &slot.key, &[], locals));
        }
        binding(scope, n, &slot.key, &layers, locals)
    } else if layers.is_empty() {
        evaluate_node(scope, n, locals)
    } else {
        layered(scope, &layers, locals, None, &|locals, _| evaluate_node(scope, n, locals))
    }
}
/// 节点表示的位置。不是位置的节点先算出值，再给这个值一个临时位置。
fn position(scope: Scope<'_>, id: &str, locals: &mut Locals) -> Flow<Slot> {
    let n = node(&scope.body.nodes, id)?;
    let kid = |index: usize| n.edges.get(index).map(|edge| edge.child.as_str()).ok_or("阶段位置缺子项");
    let step = match &n.op {
        Op::LocalPos { slot } => return match locals.slots.get(slot) {
            Some(slot @ Slot::Data(..)) => Ok(slot.clone()),
            _ => Err(format!("阶段局部位置不存在：{slot}").into()),
        },
        Op::Field { name } => name.clone(),
        Op::Inside => "some".into(),
        Op::Index => {
            let base = position(scope, kid(0)?, locals)?;
            let index = evaluate(scope, kid(1)?, locals)?;
            let Slot::Data(value, mut path) = base else { return Err("阶段游标不是位置".into()) };
            path.push(index.as_u64().ok_or("数据阶段里的下标越界")?.to_string());
            return Ok(Slot::Data(value, path));
        }
        _ => {
            let value = evaluate(scope, id, locals)?;
            return Ok(locals.data(value));
        }
    };
    let Slot::Data(value, mut path) = position(scope, kid(0)?, locals)? else { return Err("阶段游标不是位置".into()) };
    path.push(step);
    Ok(Slot::Data(value, path))
}
/// 用模式对一个值。对上时把名字放进当前局部量。
fn bind(pattern: &Pattern, value: Value, locals: &mut Locals) -> Flow<bool> {
    match pattern {
        Pattern::Any => (),
        Pattern::Bind { slot } => {
            let value = locals.data(value);
            locals.slots.insert(slot.clone(), value);
        }
        Pattern::Tuple { items } => {
            let values = value.as_array().filter(|values| values.len() == items.len()).ok_or("阶段行模式宽度不符")?;
            for (pattern, value) in items.iter().zip(values) {
                if !bind(pattern, value.clone(), locals)? { return Ok(false); }
            }
        }
        Pattern::Literal { value: expected } => return Ok(expected == &value),
        Pattern::Tag { name, payload } => {
            if value.get("tag").and_then(Value::as_str) != Some(name) { return Ok(false); }
            let args = value.get("args").and_then(Value::as_array).filter(|args| args.len() == payload.len()).ok_or("阶段变体负载宽度不符")?;
            for (pattern, item) in payload.iter().zip(args) {
                if !bind(pattern, item.clone(), locals)? { return Ok(false); }
            }
        }
    }
    Ok(true)
}
/// 调用一个函数，连同打在它上面的补丁。参数已经放好位置。
fn call(scope: Scope<'_>, target: &Decl, slots: Names<Slot>, result: &Ty, locals: &mut Locals) -> Flow<Value> {
    let layers: Vec<_> = scope.linked.patches.iter()
        .filter(|patch| patch.target.key == "$entry" && patch.target.decl == target.id).collect();
    if !target.generics.is_empty() { return Err(format!("阶段调用缺少类型实参：{}", key(&target.id)).into()); }
    if !matches!(target.kind, Kind::Function) { return Err(format!("数据阶段里只能调用函数：{}", key(&target.id)).into()); }
    let inner = Scope { owner: &target.id, next: None, ..scope };
    locals.activation(slots, |locals| layered(inner, &layers, locals, None, &|locals, _| {
        let Some(body) = &target.body else {
            let args = target.api.params.iter().map(|p| locals.slots.get(&p.key).cloned().ok_or("内建调用缺实参"))
                .collect::<Result<Vec<_>, _>>()?;
            let values = args.iter().map(|slot| locals.read(slot)).collect::<Check<Vec<_>>>()?;
            // 协议按原声明核对，实际运算使用已具体化的类型。
            return Ok(builtin(scope.linked, target, &args, &values, result, locals)?);
        };
        // 本体里提前的 `return` 只离开本体，外面的补丁还要接着走。
        match evaluate(Scope { body, ..inner }, &body.root, locals) {
            Err(Stop::Return(from, value)) if from == locals.call => Ok(value),
            result => result,
        }
    }))
}
fn builtin(linked: &Linked, target: &Decl, places: &[Slot], values: &[Value], result: &Ty, locals: &mut Locals) -> Check<Value> {
    use faux_exec::ir::Builtin as B;
    let unknown = || format!("装载期还不能调用 {}", key(&target.id));
    let original = linked.decls.get(&key(&target.id)).ok_or_else(unknown)?;
    let kind = crate::lower::builtin(linked, original).ok_or_else(unknown)?;
    let number = crate::lower::number(result);
    let raw = |index: usize| values.get(index).and_then(|value| number?.from_literal(value)).ok_or_else(unknown);
    let done = |value: Value| Ok(literal(number.unwrap(), value));
    let smaller = |left: Value, right: Value| if number.unwrap().order(&right, &left).is_lt() { right } else { left };
    let larger = |left: Value, right: Value| if number.unwrap().order(&right, &left).is_gt() { right } else { left };
    match kind {
        B::Min => done(smaller(raw(0)?, raw(1)?)),
        B::Max => done(larger(raw(0)?, raw(1)?)),
        B::Clamp => done(smaller(larger(raw(0)?, raw(1)?), raw(2)?)),
        B::Abs => done(number.ok_or_else(unknown)?.abs(&raw(0)?).map_err(|fault| format!("数据阶段的计算出错：{fault:?}"))?),
        B::Floor if number == Some(Number::Fix) => done(json!(raw(0)?.as_i64().unwrap() & !0xffff_ffff)),
        B::SinTurns if number == Some(Number::Fix) => done(json!(Number::sin_turns(raw(0)?.as_i64().unwrap()))),
        B::CosTurns if number == Some(Number::Fix) => done(json!(Number::sin_turns(raw(0)?.as_i64().unwrap().wrapping_add(1 << 30)))),
        B::Format => {
            Ok(match (&values[0], crate::lower::number(&target.api.params[0].ty)) {
                (text @ Value::String(_), _) => text.clone(),
                (Value::Bool(value), _) => json!(value.to_string()),
                (value, Some(number)) => {
                    let digits = values.get(1).and_then(Value::as_u64).filter(|digits| *digits < 1000).ok_or_else(unknown)?;
                    json!(number.format(&number.from_literal(value).ok_or_else(unknown)?, digits as usize))
                }
                _ => return Err(unknown()),
            })
        }
        B::BitAnd | B::BitOr | B::BitXor => done(faux_exec::builtin::bitwise(kind, &raw(0)?, &raw(1)?)),
        B::FixBits => Ok(Number::Fix.from_literal(&values[0]).ok_or_else(unknown)?),
        B::FixFromBits => Ok(literal(Number::Fix, values[0].clone())),
        B::TextLength => Ok(json!(values[0].as_str().ok_or_else(unknown)?.chars().count() as i32)),
        B::TextTake | B::TextDrop => {
            let chars = values[0].as_str().ok_or_else(unknown)?.chars();
            let count = values[1].as_i64().ok_or_else(unknown)?.max(0) as usize;
            Ok(Value::String(if kind == B::TextTake { chars.take(count).collect() } else { chars.skip(count).collect() }))
        }
        B::TextContains => Ok(json!(values[0].as_str().ok_or_else(unknown)?.contains(values[1].as_str().ok_or_else(unknown)?))),
        B::TextCodes => Ok(faux_exec::builtin::codes(&values[0])),
        B::TextFromCodes => Ok(faux_exec::builtin::from_codes(&values[0])),
        B::ArrayFirst => Ok(values[0].as_array().ok_or_else(unknown)?.first().map_or(Value::Null, |item| json!({"some":item}))),
        B::ArrayContains => Ok(json!(values[0].as_array().ok_or_else(unknown)?.contains(&values[1]))),
        B::ArrayPop => Ok(locals.place(&places[0])?.as_array_mut().ok_or_else(unknown)?.pop().map_or(Value::Null, |item| json!({"some":item}))),
        B::ArrayClear => { locals.place(&places[0])?.as_array_mut().ok_or_else(unknown)?.clear(); Ok(Value::Null) }
        B::ArrayLength => Ok(json!(values[0].as_array().ok_or_else(unknown)?.len())),
        B::ArrayPush => {
            let value = values.get(1).cloned().ok_or_else(unknown)?;
            locals.place(&places[0])?.as_array_mut().ok_or_else(unknown)?.push(value);
            Ok(Value::Null)
        }
        _ => Err(unknown()),
    }
}
/// 两个值的二元运算。数值按各自类型的规则算，与运行时同一份实现。
fn binary(name: &str, ty: &Ty, result: &Ty, left: &Value, right: &Value) -> Check<Value> {
    use faux_exec::number::NumericOp::*;
    let equal = matches!(name, "eq" | "ne");
    let Some(number) = crate::lower::number(ty) else {
        return match (name, left, right) {
            ("add", Value::String(left), Value::String(right)) => Ok(json!(format!("{left}{right}"))),
            _ if equal => Ok(json!((left == right) == (name == "eq"))),
            _ => Err(format!("数据阶段里还不能做 `{name}` 运算")),
        };
    };
    let op = match name {
        "add" => Add, "sub" => Sub, "mul" => Mul, "div" => Div, "rem" => Rem, "shl" => Shl, "shr" => Shr,
        "eq" => Eq, "ne" => Ne, "lt" => Lt, "le" => Le, "gt" => Gt, "ge" => Ge,
        _ => return Err(format!("数据阶段里还不能做 `{name}` 运算")),
    };
    let raw = |value| number.from_literal(value).ok_or("数据阶段里的数值不合法");
    // 移位的右侧总是整数，和左侧的类型无关。
    let right = if op.shift() { right.clone() } else { raw(right)? };
    let value = number.binary(op, &raw(left)?, &right).map_err(|fault| format!("数据阶段的计算出错：{fault:?}"))?;
    Ok(if op.comparison() { value } else { literal(crate::lower::number(result).unwrap_or(number), value) })
}
// 消耗整槽与交出临时值分开处理。局部位置本身不是可求值的表达式，
// 这里取走其内容。织入后的所有权检查已排除用别名再次取用。
fn argument_value(scope: Scope<'_>, edge: &Edge, locals: &mut Locals) -> Flow<Value> {
    if edge.r#use == Use::Consume {
        let source = node(&scope.body.nodes, &edge.child)?;
        if matches!(source.op, Op::LocalPos { .. }) {
            if let Slot::Data(index, path) = position(scope, &edge.child, locals)? && path.is_empty() {
                return locals.values[index].take().ok_or_else(|| "阶段值已移交".into());
            }
            return Err("阶段移交要求整个自有槽".into());
        }
        if source.access != Access::Value || matches!(source.op, Op::Local { .. }) {
            return Err("只能移交整个自有槽或新求出的值".into());
        }
    }
    evaluate(scope, &edge.child, locals)
}
/// 先求完显式实参和默认值，再进入调用位点的子句。包住表达式的子句在外层节点上。
fn apply(scope: Scope<'_>, n: &Node, plan: &Plan, layers: &[&Patch], locals: &mut Locals) -> Flow<Value> {
    let Scope { linked, body, .. } = scope;
    let (target, types) = linked.call_target(plan)?;
    let written = if types.is_empty() { None } else { Some(locals.specialized(linked, target, &types)?) };
    let target = written.as_ref().map_or(target, |instance| &instance.decl);
    let actuals = node(&body.nodes, &n.edges.first().ok_or("调用缺实参包")?.child)?;
    let kids = &actuals.edges;
    let callee = Scope { instance: written.as_deref(), ..scope };
    let mut window = Names::new();
    // 先按书写顺序求出给了的实参，再补默认值。
    let mut given = vec![];
    for (index, edge) in kids.iter().enumerate() {
        let mode = plan.slots.iter().position(|(_, origin)| match origin {
            Origin::Receiver => index == 0,
            Origin::Arg { index: at } => *at as usize + usize::from(plan.receiver) == index,
            Origin::DefaultValue => false,
        }).and_then(|at| target.api.params.get(at)).map(|param| &param.mode);
        given.push(if matches!(mode, Some(Mode::Ref | Mode::Inout)) {
            position(scope, &edge.child, locals)?
        } else {
            let value = argument_value(scope, edge, locals)?;
            locals.data(value)
        });
    }
    for ((_, origin), param) in plan.slots.iter().zip(&target.api.params) {
        let arg = match origin {
            Origin::Receiver => given.first().cloned().ok_or("调用缺接收者")?,
            Origin::Arg { index } => given.get(*index as usize + usize::from(plan.receiver)).cloned().ok_or("调用缺实参")?,
            Origin::DefaultValue => {
                let root = param.default_root.as_ref().ok_or("形参没有默认值")?;
                let tree = Body { nodes: target.default_nodes.clone(), root: root.clone() };
                let value = locals.activation(window.clone(), |locals|
                    evaluate(Scope { owner: &target.id, body: &tree, next: None, ..callee }, root, locals))?;
                locals.data(value)
            }
        };
        window.insert(param.key.clone(), arg);
    }
    check_inout(&target.api, &window)?;
    if layers.is_empty() { return call(callee, target, window, &n.ty, locals); }
    layered(scope, layers, locals, Some(&window), &|locals, window| call(callee, target, window, &n.ty, locals))
}
// 目标和实参只求一次。子句只看到按位置命名的参数，进入实际目标时才绑定其形参和捕获。
fn apply_fn(scope: Scope<'_>, n: &Node, layers: &[&Patch], locals: &mut Locals) -> Flow<Value> {
    let Scope { linked, body, .. } = scope;
    let (callee, args) = n.edges.split_first().ok_or("函数值调用缺目标")?;
    let Ty::Fn(signature) = &node(&body.nodes, &callee.child)?.ty else { return Err("调用目标不是函数值".into()) };
    let function = evaluate(scope, &callee.child, locals)?;
    let illegal = |_| "数据阶段里的函数值不合法".to_owned();
    let mut id = function["target"].clone();
    let types = id.as_object_mut().and_then(|id| id.remove("path"));
    let types: Vec<Ty> = types.map_or(Ok(vec![]), |path| serde_json::from_value(path[0]["types"].clone())).map_err(illegal)?;
    let id: Id = serde_json::from_value(id).map_err(illegal)?;
    let target = linked.decls.get(&key(&id)).ok_or("函数值的目标不存在")?;
    let written = if types.is_empty() { None } else { Some(locals.specialized(linked, target, &types)?) };
    let target = written.as_ref().map_or(target, |instance| &instance.decl);
    let mut captures = Names::new();
    for (name, value) in function["captures"].as_object().into_iter().flatten() {
        captures.insert(name.clone(), locals.data(value.clone()));
    }
    let api = Interface { params: signature.call_slots(), result: n.ty.clone(), captures: vec![] };
    let mut window = Names::new();
    for (param, edge) in api.params.iter().zip(args) {
        let slot = if matches!(param.mode, Mode::Ref | Mode::Inout) {
            position(scope, &edge.child, locals)?
        } else {
            let value = evaluate(scope, &edge.child, locals)?;
            locals.data(value)
        };
        window.insert(param.key.clone(), slot);
    }
    check_inout(&api, &window)?;
    layered(scope, layers, locals, Some(&window), &|locals, args| {
        let mut slots = captures.clone();
        for (actual, param) in target.api.params.iter().zip(&api.params) {
            slots.insert(actual.key.clone(), args[&param.key].clone());
        }
        call(Scope { instance: written.as_deref(), ..scope }, target, slots, &n.ty, locals)
    })
}
/// 绑定节点的第二个子项是余下语句。绑定上的通知在初值算出后即结束。
fn binding(scope: Scope<'_>, n: &Node, name: &str, layers: &[&Patch], locals: &mut Locals) -> Flow<Value> {
    let [first, rest] = n.edges.as_slice() else { return Err("阶段绑定缺初值或作用域".into()) };
    let tables = scope.tables;
    let init = node(&scope.body.nodes, &first.child)?;
    let initialize = |locals: &mut Locals| -> Flow<Slot> {
        let val = if let Op::OpenCursor { source: CursorSource::Registry { id } } = &init.op {
            Slot::Cursor(
                tables
                    .get(&key(id))
                    .into_iter()
                    .flat_map(|rows| rows.iter().map(|(id, value)| (id.clone(), value.clone())))
                    .collect(),
            )
        } else if let Op::OpenCursor { source: CursorSource::Sequence } = &init.op {
            let source = init.edges.first().ok_or("阶段遍历缺来源")?;
            let place = position(scope, &source.child, locals)?;
            let items = locals.read(&place)?;
            Slot::Cursor(items.as_array().ok_or("数据阶段里只能遍历数组和注册表")?.iter().map(|item| (String::new(), item.clone())).collect())
        } else if matches!(n.op, Op::Alias { .. }) {
            position(scope, &init.key, locals)?
        } else {
            let value = evaluate(scope, &init.key, locals)?;
            locals.data(value)
        };
        Ok(val)
    };
    let value = if layers.is_empty() {
        initialize(locals)?
    } else {
        let slot = std::cell::Cell::new(None);
        layered(scope, layers, locals, None, &|locals, _| {
            if slot.replace(Some(initialize(locals)?)).is_some() { return Err("阶段绑定重复执行".into()); }
            Ok(Value::Null)
        })?;
        slot.into_inner().ok_or("阶段绑定未执行")?
    };
    let prior = locals.slots.insert(name.into(), value);
    let result = evaluate(scope, &rest.child, locals);
    match prior {
        Some(prior) => locals.slots.insert(name.into(), prior),
        None => locals.slots.remove(name),
    };
    result
}

/// 原有分支优先，其次是此处新增的 case。都未匹配才由所选变体构造回退值。
fn selection(scope: Scope<'_>, n: &Node, patterns: &[Pattern], locals: &mut Locals) -> Flow<Value> {
    let subject = &n.edges.first().ok_or("阶段匹配缺值")?.child;
    let mut value = evaluate(scope, subject, locals)?;
    let mut visited = BTreeSet::new();
    loop {
        for (index, pattern) in patterns.iter().enumerate() {
            let result = locals.within(locals.slots.clone(), |locals| {
                if !bind(pattern, value.clone(), locals)? { return Ok(None); }
                let item = n.edges.get(index+1).ok_or("阶段匹配缺分支体")?;
                evaluate(scope, &item.child, locals).map(Some)
            })?;
            if let Some(result) = result { return Ok(result); }
        }
        for patch in scope.linked.patches.iter().filter(|p| p.target.key == n.key && &p.target.decl == scope.owner) {
            let Advice::ExtraCase { pattern } = &patch.advice else { continue };
            let body = clause_body(scope, patch)?;
            let host = locals.slots.iter().map(|(name, slot)| (format!("host.{name}"), slot.clone())).collect();
            let result = locals.within(host, |locals| {
                if !bind(pattern, value.clone(), locals)? { return Ok(None); }
                let arm = Scope { owner: &patch.id, body, next: None, ..scope };
                let guard = Scope { owner: scope.linked.guard_owner(patch), ..arm };
                if let Some(test) = &patch.when && evaluate(guard, test, locals)? != Value::Bool(true) {
                    return Ok(None);
                }
                let slots = std::mem::take(&mut locals.slots);
                locals.activation(slots, |locals| clause_entry(arm, locals)).map(Some)
            })?;
            if let Some(result) = result { return Ok(result); }
        }
        let Ty::Named { id } = &node(&scope.body.nodes, subject)?.ty else { break };
        let Some(tag) = value.get("tag").and_then(Value::as_str) else { break };
        if !visited.insert(tag.to_owned()) { return Err("变体回退有环".into()); }
        let decl = scope.linked.decls.get(&key(id)).ok_or("匹配类型不存在")?;
        let member = decl.members.iter().find(|m| m.name == tag).ok_or("匹配变体不存在")?;
        let args = value.get("args").and_then(Value::as_array).ok_or("阶段变体负载不符")?;
        value = if let Some(tree) = &member.fallback_tree {
            if tree.payload.len() != args.len() { return Err("回退负载数量不符".into()); }
            let slots = tree.payload.iter().zip(args).filter_map(|(slot, value)|
                Some((slot.as_ref()?.key.clone(), locals.data(value.clone())))).collect();
            let fallback = Scope { owner: &tree.decl, body: &tree.body, instance: None, next: None, ..scope };
            locals.activation(slots, |locals| evaluate(fallback, &tree.body.root, locals))?
        } else if let Some(tag) = &member.fallback {
            let target = decl.members.iter().find(|m| m.name == *tag).ok_or("回退目标不存在")?;
            let args = if matches!(&target.ty, Ty::Prim { name } if name == "unit") { &[][..] } else { args.as_slice() };
            json!({"tag":tag,"args":args})
        } else { break };
    }
    Err("数据阶段里的 `match` 没有对上任何分支".into())
}

fn evaluate_node(scope: Scope<'_>, n: &Node, locals: &mut Locals) -> Flow<Value> {
    let Scope { linked, tables, body, next, .. } = scope;
    let child = |index: usize| {
        n.edges
            .get(index)
            .map(|edge| edge.child.as_str())
            .ok_or("阶段节点缺子项")
    };
    match &n.op {
        Op::Next { replace } => {
            let run = next.ok_or("阶段下层入口不存在")?;
            let mut window = Names::new();
            for (name, edge) in replace.iter().zip(&n.edges) {
                let place = matches!(node(&body.nodes, &edge.child)?.access, Access::Read | Access::Write);
                let slot = if place && !matches!(edge.r#use, Use::Consume) {
                    position(scope, &edge.child, locals)?
                } else {
                    let value = argument_value(scope, edge, locals)?;
                    locals.data(value)
                };
                window.insert(name.clone(), slot);
            }
            return run(locals, window);
        }
        Op::Loop => {
            let inner = child(0)?;
            loop {
                match evaluate(scope, inner, locals) {
                    Ok(_) | Err(Stop::Continue(0)) => (),
                    Err(Stop::Break(0)) => return Ok(Value::Null),
                    Err(Stop::Break(depth)) => return Err(Stop::Break(depth - 1)),
                    Err(Stop::Continue(depth)) => return Err(Stop::Continue(depth - 1)),
                    Err(stop) => return Err(stop),
                }
            }
        }
        Op::AdvanceRow { pattern, .. } => {
            let [source, each, end] = n.edges.as_slice() else { return Err("阶段取行子项不符".into()) };
            let Op::Local { slot } = &node(&body.nodes, &source.child)?.op else { return Err("阶段游标不是局部槽".into()) };
            let Some(Slot::Cursor(entries)) = locals.slots.get_mut(slot) else { return Err("阶段游标不存在".into()) };
            if entries.is_empty() { return evaluate(scope, &end.child, locals); }
            let (entry, value) = entries.remove(0);
            let row = if entry.is_empty() { value } else { json!([entry, value]) };
            // 每一行的名字只在这一行里有效，游标本身要留下来。
            let names: Vec<String> = locals.slots.keys().cloned().collect();
            let result = match bind(pattern, row, locals) {
                Ok(true) => evaluate(scope, &each.child, locals),
                Ok(false) => Ok(Value::Null),
                Err(stop) => Err(stop),
            };
            locals.slots.retain(|name, _| names.contains(name));
            return result;
        }
        Op::Branch => {
            let test = evaluate(scope, child(0)?, locals)?
                .as_bool()
                .ok_or("阶段条件不是布尔值")?;
            return evaluate(scope, child(if test { 1 } else { 2 })?, locals);
        }
        Op::MatchOn { patterns } => return selection(scope, n, patterns, locals),
        Op::Conditions { checks } => {
            let slots = locals.slots.clone();
            let taken = locals.within(slots, |locals| {
                for (index, check) in checks.iter().enumerate() {
                    match check {
                        Condition::Test => {
                            if evaluate(scope, child(index)?, locals)? != json!(true) { return Ok(None); }
                        }
                        Condition::Present { pattern } => {
                            let source = child(index)?;
                            let optional = matches!(&node(&body.nodes, source)?.ty, Ty::App { head, .. }
                                if matches!(&**head, Ty::Prim { name } if name == "optional"));
                            let mut value = evaluate(scope, source, locals)?;
                            if optional {
                                let Some(inner) = value.get_mut("some") else { return Ok(None) };
                                value = inner.take();
                            }
                            if !bind(pattern, value, locals)? { return Ok(None); }
                        }
                        Condition::Probe { slot } => {
                            let place = position(scope, child(index)?, locals)?;
                            if locals.read(&place).is_err() { return Ok(None); }
                            locals.slots.insert(slot.key.clone(), place);
                        }
                    }
                }
                evaluate(scope, child(checks.len())?, locals).map(Some)
            })?;
            return match taken {
                Some(value) => Ok(value),
                None => evaluate(scope, child(checks.len() + 1)?, locals),
            };
        }
        Op::Brk { depth } => return Err(Stop::Break(*depth)),
        Op::Cont { depth } => return Err(Stop::Continue(*depth)),
        Op::Ret => {
            let value = match n.edges.first() { Some(edge) => evaluate(scope, &edge.child, locals)?, None => Value::Null };
            return Err(Stop::Return(locals.call, value));
        }
        Op::Store => {
            let place = position(scope, child(0)?, locals)?;
            let value = evaluate(scope, child(1)?, locals)?;
            *locals.place(&place)? = value;
            return Ok(Value::Null);
        }
        Op::Load => {
            if let Some(edge) = n.edges.first() && edge.r#use == Use::Consume {
                return argument_value(scope, edge, locals);
            }
            let place = position(scope, child(0)?, locals)?;
            return Ok(locals.read(&place)?);
        }
        Op::Local { slot } => {
            let slot = locals.slots.get(slot).ok_or_else(|| format!("阶段值槽不存在：{slot}"))?;
            return Ok(locals.read(slot)?);
        }
        _ => (),
    }
    let mut values = vec![];
    for edge in &n.edges {
        values.push(evaluate(scope, &edge.child, locals)?);
    }
    match (&n.op, values.as_slice()) {
        (Op::Lit { v }, []) => Ok(v.clone()),
        (Op::EntryId { key, .. }, []) => Ok(json!(key)),
        (Op::MakeFn { .. } | Op::MakeFnInstance { .. }, captured) => {
            let (target, types) = match &n.op {
                Op::MakeFn { target } => (target, &[][..]),
                Op::MakeFnInstance { target, types } => (target, types.as_slice()),
                _ => unreachable!(),
            };
            let names = linked.decls.get(&key(target)).map(|decl| &decl.api.captures).ok_or("函数值的目标不存在")?;
            let captures: serde_json::Map<_, _> = names.iter().map(|slot| slot.key.clone()).zip(captured.iter().cloned()).collect();
            Ok(json!({"target":target.function_target(types),"captures":captures}))
        }
        (Op::EntryName, [Value::String(name)]) => Ok(json!(name)),
        (Op::Binary { name }, [left, right]) => Ok(binary(name, &node(&body.nodes, child(0)?)?.ty, &n.ty, left, right)?),
        (Op::Convert, [value]) => {
            let source = &node(&body.nodes, child(0)?)?.ty;
            let (Some(from), Some(to)) = (crate::lower::number(source), crate::lower::number(&n.ty)) else {
                return if *source == n.ty { Ok(value.clone()) } else { Err("数据阶段里只能在数值之间转换".into()) };
            };
            let value = from.from_literal(value).ok_or("数据阶段里的数值不合法")?;
            Ok(literal(to, from.convert(&value, to).map_err(|fault| format!("数据阶段的计算出错：{fault:?}"))?))
        }
        (Op::Constant { id }, []) => Ok(linked
            .decls
            .get(&key(id))
            .and_then(|d| d.initial.as_ref())
            .ok_or("常量缺初值")?
            .value
            .clone()),
        (Op::Construct { form, names }, args) if form == "record" && names.len() == args.len() => {
            let Ty::Named { id } = &n.ty else {
                return Err("记录构造缺类型".into());
            };
            let mut object = serde_json::Map::new();
            for member in &linked.decls.get(&key(id)).ok_or("记录类型不存在")?.members {
                let value = names
                    .iter()
                    .position(|k| k == &member.name)
                    .map(|i| &args[i])
                    .or_else(|| member.initial.as_ref().filter(|initial| initial.from.is_none()).map(|initial| &initial.value))
                    .ok_or_else(|| format!("字段 `{}` 没有值，或默认值还没算好", member.name))?;
                object.insert(member.name.clone(), value.clone());
            }
            Ok(Value::Object(object))
        }
        (Op::Construct { form, names }, args) if form == "variant" && names.len() == 1 => {
            Ok(json!({"tag": names[0], "args":args}))
        }
        (Op::Construct { form, .. }, args) if matches!(form.as_str(), "tuple" | "array") => {
            Ok(json!(args))
        }
        (Op::Construct { form, .. }, []) if form == "none" => Ok(Value::Null),
        (Op::Lift, [value]) => Ok(json!({"some":value})),
        (Op::RegistryGet { id }, [Value::String(k)]) => tables
            .get(&key(id))
            .and_then(|t| t.get(k))
            .cloned()
            .ok_or_else(|| format!("阶段不可见条目：{k}").into()),
        (Op::Register { registry, .. }, [_])
        | (Op::RegisterValue { registry }, [Value::String(_), _]) => {
            let (entry, value, result) = match (&n.op, values.as_slice()) {
                (Op::Register { key, .. }, [value]) => (key, value, Value::Null),
                (_, [Value::String(entry), value]) => (entry, value, json!(entry)),
                _ => unreachable!(),
            };
            let reg = key(registry);
            if linked
                .decls
                .get(&reg)
                .is_none_or(|d| d.kind != Kind::Registry)
            {
                return Err("登记目标不是注册表".into());
            }
            if tables.get(&reg).is_some_and(|t| t.get(entry).is_some())
                || locals.rows
                    .entry(reg.clone())
                    .or_default()
                    .insert(entry.clone(), value.clone())
                    .is_some()
            {
                return Err(format!("重复登记：{entry}").into());
            }
            locals.registrations.push((reg, entry.clone(), key(scope.owner)));
            Ok(result)
        }
        (Op::Block | Op::Mark { .. }, items) => Ok(items.last().cloned().unwrap_or(Value::Null)),
        _ => Err(format!("未支持阶段操作：{} / {:?}", key(scope.owner), n.op).into()),
    }
}
use faux_exec::number::{Number, Coefficient};
/// 运行时的数写回初值的写法。
fn literal(number: Number, raw: Value) -> Value {
    match number {
        Number::Fix => faux_exec::exact::Exact::fixed_literal(raw.as_i64().unwrap()).parse().unwrap(),
        Number::F32 | Number::F64 => json!({"bits":raw}),
        Number::Integer { .. } => raw,
    }
}
fn adjust_literal(number: Number, original: &Value, delta: &Coefficient, scale: &Coefficient,
    floor: Option<Coefficient>, cap: Option<Coefficient>) -> faux_exec::model::Outcome<Value> {
    let input = number.from_literal(original).ok_or(faux_exec::model::Fault::Overflow)?;
    Ok(literal(number, number.adjust_integer(&input, delta, scale, floor, cap)?))
}
pub(crate) fn compose_constants(linked: &mut Linked) -> Check<()> {
    let ready = linked.decls.iter().filter(|(_, decl)| matches!(decl.kind, Kind::Constant | Kind::Resource)
        && decl.generics.is_empty() && decl.initial.is_some())
        .map(|(id, _)| id.clone()).collect::<Vec<_>>();
    for id in ready {
        let decl = linked.decls.get_mut(&id).unwrap();
        let owner = linked.root_templates.get(&id).map_or(&decl.id, |t| &t.declaration);
        if linked.patches.iter().any(|p| &p.target.decl == owner && p.target.key == "$entry" && p.body.is_some()) {
            // 后置、替换和包围通知可能引入别的常量甚至注册表依赖。
            // 不能让其他初值先读到没有织入的字面量。
            linked.pending_literals.insert(id, decl.initial.take().unwrap().value);
        } else {
            compose_constant(linked, &id)?;
        }
    }
    Ok(())
}
/// 把模组对一个初值的数值调整算进去。
fn compose_constant(linked: &mut Linked, id: &str) -> Check<()> {
    let decl = linked.decls.get_mut(id).unwrap();
    let owner = linked.root_templates.get(id).map_or(&decl.id, |t| &t.declaration);
    let patches = linked.patches.iter().filter(|patch|
        &patch.target.decl == owner && patch.target.key == "$entry").collect::<Vec<_>>();
    if patches.is_empty() { return Ok(()); }
    let number = crate::lower::number(&decl.api.result).ok_or("常量调整需要数值")?;
    let initial = decl.initial.as_mut().ok_or("常量缺初值")?;
    let evaluate = |group: &[&Patch]| {
        let (delta, scale, floor, cap) = crate::lower::adjustments(group)?;
        Ok::<_, String>(adjust_literal(number, &initial.value, &delta, &scale, floor, cap))
    };
    let next = match evaluate(&patches)? {
        Ok(value) => value,
        Err(fault) => {
            let mut cause = patches.len() - 1;
            while cause > 0 && evaluate(&patches[..cause])?.is_err() { cause -= 1; }
            return Err(format!("常量 {} 调整越界，补丁 {}：{fault:?}", key(&decl.id), key(&patches[cause].id)));
        }
    };
    if next != initial.value {
        linked.changes.push(Change {
            key: Fact::Constant(key(&decl.id)),
            before: initial.value.to_string(),
            after: next.to_string(),
            patch: patches.iter().map(|patch| key(&patch.id)).collect::<Vec<_>>().join(","),
        });
        initial.value = next;
    }
    Ok(())
}
// 调整量与初值共用相同的依赖顺序。引用的是合成后的常量，
// 求值完成后复用字面量的精确归并、计费和错误归因。
fn computed_amounts(linked: &mut Linked, tables: &Tables) -> Check<(bool, Option<String>)> {
    let mut progress = false;
    let mut missing = None;
    for index in 0..linked.patches.len() {
        let patch = &linked.patches[index];
        let Advice::Computed { op } = patch.advice else { continue; };
        let body = patch.body.as_ref().ok_or("调整通知缺少常量表达式")?;
        let guard = guard_nodes(patch)?;
        if let Some(dependency) = body.nodes.iter().filter(|node| !guard.contains(node.key.as_str())).find_map(|node| match &node.op {
            Op::Constant { id } if linked.decls[&key(id)].initial.is_none() => Some(id),
            _ => None,
        }) {
            missing.get_or_insert_with(|| format!("{} 的调整量缺少常量 {}", key(&patch.id), key(dependency)));
            continue;
        }
        let scope = Scope { linked, tables, owner: &patch.id, instance: None, body, next: None };
        let amount = evaluate(scope, &body.root, &mut Locals::default()).map_err(|cause| match cause {
            Stop::Error(error) => format!("{} 的调整量算不出来：{error}", key(&patch.id)),
            _ => "调整量不能跳转".to_owned(),
        })?;
        let number = crate::lower::number(&patch.api.result).ok_or("调整量要求数值类型")?;
        let raw = number.from_literal(&amount).ok_or("调整量不是合法的数值")?;
        let remaining = patch.when.as_ref().map(|root| Body {
            root: root.clone(),
            nodes: body.nodes.iter().filter(|node| guard.contains(node.key.as_str())).cloned().collect(),
        });
        let patch = &mut linked.patches[index];
        patch.advice = op.literal(literal(number, raw));
        patch.body = remaining;
        progress = true;
    }
    Ok((progress, missing))
}

/// 算出写成表达式的初值。它们可以用别的常量、函数和注册表：用到的还没算好就先放着，
/// 一轮轮算到没有进展为止。`last` 表示注册表已经冻结，剩下的都是错误。
pub(crate) fn initials(linked: &mut Linked, tables: &Tables, last: bool) -> Check<()> {
    loop {
        let pending = linked.decls.iter().filter(|(id, decl)| matches!(decl.kind, Kind::Constant | Kind::Resource)
            && decl.generics.is_empty() && decl.initial.is_none() && (decl.body.is_some() || linked.pending_literals.contains_key(*id)))
            .map(|(id, _)| id.clone()).collect::<Vec<_>>();
        let (mut progress, missing) = computed_amounts(linked, tables)?;
        let mut failure = None;
        for id in &pending {
            // 具体根有独立的初值，选择器仍指向模板声明，与泛型函数采用相同的类型实参替换。
            let instance = linked.root_templates.get(id).map(|template| {
                let decl = &linked.decls[&key(&template.declaration)];
                crate::lower::specialized(linked, decl, std::slice::from_ref(&template.argument))
            }).transpose()?;
            let decl = instance.as_ref().map_or(&linked.decls[id], |i| &i.decl);
            let layers = linked.patches.iter().filter(|p|
                p.target.decl == decl.id && p.target.key == "$entry").collect::<Vec<_>>();
            let ordered = layers.iter().any(|p| p.body.is_some());
            if !ordered && let Some(value) = linked.pending_literals.remove(id) {
                linked.decls.get_mut(id).unwrap().initial = Some(Initial::known(value));
                compose_constant(linked, id)?;
                progress = true;
                continue;
            }
            let literal = linked.pending_literals.get(id);
            let body = decl.body.as_ref().or_else(|| layers.iter().find_map(|p| p.body.as_ref()))
                .ok_or("初值缺表达式或通知体")?;
            let scope = Scope { linked, tables, owner: &decl.id, body, next: None, instance: instance.as_ref() };
            let mut locals = Locals::default();
            let compute = |locals: &mut Locals, _: Names<Slot>| match literal {
                Some(value) => Ok(value.clone()),
                None => evaluate(scope, &body.root, locals),
            };
            let result = locals.activation(Names::new(), |locals| {
                if ordered { layered(scope, &layers, locals, None, &compute) }
                else { compute(locals, Names::new()) }
            });
            match result {
                Ok(value) => {
                    if let Some(before) = linked.pending_literals.remove(id) && value != before {
                        linked.changes.push(Change {
                            key: Fact::Constant(id.clone()),
                            before: before.to_string(),
                            after: value.to_string(),
                            patch: layers.iter().map(|p| key(&p.id)).collect::<Vec<_>>().join(","),
                        });
                    }
                    linked.decls.get_mut(id).unwrap().initial = Some(Initial::known(value));
                    // 纯数值组在这里一次归并并保留原有的溢出归因。节点上的调整由 evaluate 完成。
                    if !ordered { compose_constant(linked, id)?; }
                    progress = true;
                }
                Err(Stop::Error(error)) => { failure.get_or_insert_with(|| format!("{id} 的初值算不出来：{error}")); }
                Err(_) => { failure.get_or_insert_with(|| format!("{id} 的初值里有跳不出去的跳转")); }
            }
        }
        // 字段默认值取自算好的常量。
        let values = linked.decls.iter().filter_map(|(id, decl)| Some((id.clone(), decl.initial.as_ref()?.value.clone()))).collect::<Names<_>>();
        for member in linked.decls.values_mut().flat_map(|decl| &mut decl.members) {
            if let Some(initial) = &mut member.initial
                && let Some(value) = initial.from.as_ref().and_then(|from| values.get(&key(from))) {
                *initial = Initial::known(value.clone());
                progress = true;
            }
        }
        if !progress {
            if last && let Some(error) = missing.or(failure) { return Err(error); }
            return Ok(());
        }
    }
}
pub fn freeze(linked: &mut Linked) -> Check<(Tables, Vec<String>)> {
    let stages = graph(linked, Kind::Stage);
    let mut frozen = Tables::new();
    let mut sources = EntrySources::new();
    for d in linked.decls.values() {
        if d.kind == Kind::Registry {
            frozen.insert(key(&d.id), Rows::default());
        }
        if matches!(d.kind, Kind::Entry | Kind::Generator)
            && !stages
                .iter()
                .any(|(id, _)| Some(id) == d.stage.as_ref().map(key).as_ref())
        {
            return Err("生成器阶段不存在".into());
        }
    }
    let mut history = vec![];
    let order = topo(&stages, &BTreeSet::new())?;
    for stage in &order {
        let generators: Vec<_> = linked
            .order
            .iter()
            .filter(|id| {
                let d = &linked.decls[*id];
                matches!(d.kind, Kind::Entry | Kind::Generator)
                    && d.stage.as_ref().map(key).as_ref() == Some(stage)
            })
            .map(|id| (id.clone(), linked.decls[id].after.iter().map(key).collect()))
            .collect();
        let prior = ancestors(&stages, stage);
        let mut batch = vec![];
        for id in topo(&generators, &BTreeSet::new())? {
            let pred = ancestors(&generators, &id);
            let mut visible = Tables::new();
            for (source, rows) in history
                .iter()
                .filter(|(s, _)| prior.contains(s))
                .chain(batch.iter().filter(|(g, _)| pred.contains(g)))
            {
                let _: &String = source;
                for (reg, items) in rows as &Tables {
                    let target = visible.entry(reg.clone()).or_default();
                    for (name, value) in items.iter() {
                        target.insert(name.clone(), value.clone());
                    }
                }
            }
            let d = &linked.decls[&id];
            let body = d.body.as_ref().ok_or("生成器没有函数体")?;
            let layers: Vec<_> = linked.patches.iter().filter(|patch|
                patch.target.decl == d.id && patch.target.key == "$entry").collect();
            let scope = Scope { linked, tables: &visible, owner: &d.id, body, next: None, instance: None };
            let mut locals = Locals::default();
            match locals.activation(Names::new(), |locals|
                layered(scope, &layers, locals, None, &|locals, _| evaluate(scope, &body.root, locals)))
            {
                Ok(_) => (),
                Err(Stop::Error(error)) => return Err(error),
                Err(_) => return Err("数据阶段里的跳转没有落点".into()),
            }
            // 动态生成的键、条件分支和通知都以实际执行的登记为准。
            for (reg, entry, owner) in locals.registrations {
                sources.entry(format!("Id<{reg}>")).or_default()
                    .insert(entry, [reg, id.clone(), owner]);
            }
            let rows = locals.rows;
            batch.push((id, rows));
        }
        let mut next = frozen.clone();
        for (_, rows) in &batch {
            for (reg, items) in rows {
                for (k, v) in items.iter() {
                    if next
                        .get_mut(reg)
                        .ok_or("未知注册表")?
                        .insert(k.clone(), v.clone())
                        .is_some()
                    {
                        return Err(format!("阶段冻结重名：{reg}/{k}"));
                    }
                }
            }
        }
        for (reg, items) in &next {
            if items != &frozen[reg] {
                // 归因到本阶段里给这张表写了条目的生成器，而不是阶段本身：模组的生成器
                // 可以挂在本体的阶段里。
                let sources = batch
                    .iter()
                    .filter(|(_, rows)| rows.get(reg).is_some_and(|rows| rows.iter().next().is_some()))
                    .map(|(id, _)| id.clone())
                    .collect::<Vec<_>>();
                linked.changes.push(Change {
                    key: Fact::Registry(reg.clone()),
                    before: json!(frozen[reg]).to_string(),
                    after: json!(items).to_string(),
                    patch: sources.join(","),
                })
            }
        }
        frozen = next;
        history.extend(batch.into_iter().map(|(_, rows)| (stage.clone(), rows)));
    }
    // 链接时尚无完整登记表，部分初值只能延后求出。发布物检查和装载都须完成这一步。
    initials(linked, &frozen, true)?;
    linked.entry_sources = sources;
    Ok((frozen, order))
}
