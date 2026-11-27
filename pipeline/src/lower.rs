use crate::{
    link::*,
    stage::{Tables, node},
};
use faux::core as c;
use faux_exec::{abi::*, ir::*};
use num_bigint::BigInt;
use serde_json::{Value, json};

pub fn layout(ty: &c::Ty) -> Check<String> {
    match ty {
        c::Ty::Prim { name } if matches!(name.as_str(), "i32" | "bool" | "unit") => {
            Ok(name.clone())
        }
        c::Ty::Named { id } => Ok(key(id)),
        c::Ty::App { head, arg } if matches!(&**head,c::Ty::Prim{name} if name=="optional") => {
            Ok(format!("optional<{}>", layout(arg)?))
        }
        c::Ty::App { head, arg } if matches!(&**head,c::Ty::App{head,arg} if matches!(&**head,c::Ty::Prim{name} if name=="map")&&matches!(&**arg,c::Ty::Prim{name} if name=="i32")) => {
            Ok(format!("map<{}>", layout(arg)?))
        }
        c::Ty::App { head, arg } if matches!(&**head,c::Ty::Prim{name} if name=="array") => {
            Ok(format!("array<{}>", layout(arg)?))
        }
        _ => Err(format!("未支持布局：{ty:?}")),
    }
}
fn port(slot: &c::Slot) -> Check<Ty> {
    let ty = layout(&slot.ty)?;
    Ok(match slot.mode {
        c::Mode::Val => Ty::Value(ty),
        c::Mode::Inout => Ty::Inout(ty),
        c::Mode::Ref => Ty::ReadOnly(ty),
        c::Mode::Own => return Err("未支持独占转移槽".into()),
    })
}
pub fn config(linked: &Linked, budget: u64, fuel: u64) -> Check<Config> {
    let mut layouts = Names::from([
        ("i32".into(), Layout::I32),
        ("bool".into(), Layout::Bool),
        ("unit".into(), Layout::Record(Names::new())),
    ]);
    let mut resources = Names::new();
    let mut components = Names::new();
    fn add(ty: &c::Ty, layouts: &mut Names<Layout>) -> Check<String> {
        let id = layout(ty)?;
        if let c::Ty::App { arg, .. } = ty {
            let elem = add(arg, layouts)?;
            let kind = if id.starts_with("map<") {
                Layout::Map(elem)
            } else if id.starts_with("optional<") {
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
    for (id, d) in &linked.decls {
        if d.kind == c::Kind::Variant
            && d.members
                .iter()
                .all(|member| matches!(&member.ty,c::Ty::Prim{name} if name=="unit"))
        {
            layouts.insert(
                id.clone(),
                Layout::Record(Names::from([("$tag".into(), "i32".into())])),
            );
        }
        if matches!(
            d.kind,
            c::Kind::Record | c::Kind::Component | c::Kind::Resource | c::Kind::UniqueRecord
        ) {
            let fields = d
                .members
                .iter()
                .map(|m| Ok((m.name.clone(), add(&m.ty, &mut layouts)?)))
                .collect::<Check<_>>()?;
            layouts.insert(id.clone(), Layout::Record(fields));
        }
        if d.kind == c::Kind::Resource {
            let mut initial = d.initial.as_ref().ok_or("资源缺初值")?.value.clone();
            let object = initial.as_object_mut().ok_or("资源初值不是记录")?;
            for member in &d.members {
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
                    id.clone(),
                    transform(linked, &d.api.result, &initial, false)?,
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
        resources,
        components,
        installed: vec![],
        before_resume: None,
        budget,
        fuel,
    })
}

type Env = Names<(String, Ty)>;
pub fn transform(linked: &Linked, ty: &c::Ty, value: &Value, dump: bool) -> Check<Value> {
    match ty {
        c::Ty::Named { id } => {
            let decl = linked.decls.get(&key(id)).ok_or("类型不存在")?;
            if decl.kind == c::Kind::Variant {
                if dump {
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
                    transform(linked, &member.ty, field, dump)?,
                );
            }
            Ok(Value::Object(object))
        }
        c::Ty::App { head, arg } if matches!(&**head,c::Ty::Prim{name} if name=="optional") => {
            if let Some(inner) = value.get("some") {
                let data = transform(linked, arg, inner, dump)?;
                Ok(if dump { data } else { json!({"some":data}) })
            } else if (!dump && value.is_null()) || (dump && value.get("none").is_some()) {
                Ok(if dump {
                    Value::Null
                } else {
                    json!({"none":{}})
                })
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
                    .map(|item| transform(linked, arg, item, dump))
                    .collect::<Check<_>>()?,
            ))
        }
        c::Ty::App { arg, .. } if layout(ty)?.starts_with("map<") => {
            if dump {
                let mut pairs = vec![];
                for (key, val) in value.as_object().ok_or("表布局错误")? {
                    pairs.push((
                        key.parse::<i32>().map_err(|_| "表键不合法")?,
                        transform(linked, arg, val, true)?,
                    ))
                }
                pairs.sort_by_key(|(key, _)| *key);
                Ok(json!(pairs))
            } else {
                let mut rows = serde_json::Map::new();
                for pair in value.as_array().ok_or("表初值格式错误")? {
                    let [key, val] = pair.as_array().ok_or("表项不是键值对")?.as_slice()
                    else {
                        return Err("表项不是键值对".into());
                    };
                    rows.insert(
                        key.as_i64()
                            .and_then(|key| i32::try_from(key).ok())
                            .ok_or("表键非 i32")?
                            .to_string(),
                        transform(linked, arg, val, false)?,
                    );
                }
                Ok(Value::Object(rows))
            }
        }
        _ => Ok(value.clone()),
    }
}
struct Builder<'a> {
    linked: &'a Linked,
    pool: &'a mut Config,
    tables: &'a Tables,
    region: Region,
    source: String,
    ord: Names<u32>,
    path: Vec<Value>,
}
impl Builder<'_> {
    fn temp(&mut self, ty: Ty) -> String {
        let name = format!("%{}", self.region.header.slots.len());
        self.region.header.slots.insert(name.clone(), ty);
        name
    }
    fn emit(&mut self, anchor: &str, op: Op) {
        let name = json!([self.source, anchor, self.path]).to_string();
        let ordinal = self.ord.entry(name.clone()).or_default();
        self.region.steps.push(Step {
            site: Site {
                node: name,
                ordinal: *ordinal,
            },
            failure: op.can_fail(),
            op: op.clone(),
        });
        *ordinal += op.phases().len() as u32;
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
            let constant = format!("$literal:{}", json!([ty, v]));
            self.pool.resources.insert(constant.clone(), (ty.into(), v));
            let pos = self.temp(Ty::Inout(ty.into()));
            self.emit(id, Op::Resource(pos.clone(), constant));
            self.emit(id, Op::Read(dst.clone(), pos));
        }
        Ok(dst)
    }
    fn unit(&mut self, id: &str) -> Check<String> {
        self.literal(id, "unit", json!({}))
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
        self.emit(id, Op::Copy(dst.clone(), first));
        let jump = self.region.steps.len();
        self.emit(id, Op::Jump(String::new()));
        let start_no = self.region.steps.len();
        let second = no(self)?;
        self.emit(id, Op::Copy(dst.clone(), second));
        let join = self.region.steps.len();
        self.emit(id, Op::Copy(dst.clone(), dst.clone()));
        let label = |index: usize| self.region.steps[index].site.to_string();
        let target = label(join);
        self.region.steps[branch].op = Op::Branch(test, label(start_yes), label(start_no));
        self.region.steps[jump].op = Op::Jump(target);
        Ok(dst)
    }
    fn plus(&mut self, id: &str, left: String, right: String) -> String {
        let dst = self.temp(Ty::Value("i32".into()));
        self.emit(id, Op::Add(dst.clone(), left, right));
        dst
    }
    fn times(&mut self, id: &str, value: String, factor: u32) -> Check<String> {
        let mut bit = value;
        let mut count = factor;
        let mut result = None;
        while count > 0 {
            if count & 1 == 1 {
                result = Some(match result {
                    None => bit.clone(),
                    Some(old) => self.plus(id, old, bit.clone()),
                })
            }
            count >>= 1;
            if count != 0 {
                bit = self.plus(id, bit.clone(), bit)
            }
        }
        match result {
            Some(value) => Ok(value),
            None => self.literal(id, "i32", json!(0)),
        }
    }
    fn adjusted_literal(&mut self, id: &str, raw: i32, patches: &[&c::Patch]) -> Check<String> {
        let mut delta = BigInt::from(0);
        let mut scale = BigInt::from(1);
        let mut floor = None::<i128>;
        let mut cap = None::<i128>;
        for patch in patches {
            match patch.advice {
                c::Advice::Add { n } => delta += n,
                c::Advice::Scale { n } => scale *= n,
                c::Advice::AtLeast { n } => floor = Some(floor.map_or(n, |old| old.max(n))),
                c::Advice::AtMost { n } => cap = Some(cap.map_or(n, |old| old.min(n))),
                _ => return Err("调整组混入顺序层".into()),
            }
        }
        let mut value = (BigInt::from(raw) + delta) * scale;
        if let Some(min) = floor {
            value = value.max(min.into())
        }
        if let Some(max) = cap {
            value = value.min(max.into())
        }
        if let Ok(result) = i32::try_from(value) {
            self.literal(id, "i32", json!(result))
        } else {
            let max = self.literal(id, "i32", json!(i32::MAX))?;
            let one = self.literal(id, "i32", json!(1))?;
            Ok(self.plus(id, max, one))
        }
    }
    fn expr(&mut self, nodes: &[c::Node], id: &str, env: &Env) -> Check<String> {
        let patches = self
            .linked
            .patches
            .iter()
            .filter(|patch| key(&patch.target.decl) == self.source && patch.target.key == id)
            .collect::<Vec<_>>();
        if matches!(
            node(nodes, id)?.op,
            c::Op::Apply { .. } | c::Op::MatchOn { .. }
        ) || patches.is_empty()
        {
            self.base(nodes, id, env)
        } else {
            self.woven(nodes, id, env, &patches, None)
        }
    }
    fn woven(
        &mut self,
        nodes: &[c::Node],
        id: &str,
        env: &Env,
        patches: &[&c::Patch],
        call: Option<(&c::Plan, &Names<String>)>,
    ) -> Check<String> {
        let Some((patch, tail)) = patches.split_first() else {
            if let Some((plan, window)) = call {
                let dst = self.temp(Ty::Value(layout(&node(nodes, id)?.ty)?));
                self.emit(id, Op::Call(dst.clone(), key(&plan.target), window.clone()));
                return Ok(dst);
            }
            return self.base(nodes, id, env);
        };
        let body = patch.body.as_ref().ok_or("未支持节点内整数调整")?;
        if body
            .nodes
            .iter()
            .any(|n| matches!(n.op, c::Op::Next { .. } | c::Op::Ret))
        {
            return Err("未支持节点通知的下层窗口或非局部出口".into());
        }
        let mut scope = Env::new();
        for (name, value) in env {
            scope.insert(format!("host.{name}"), value.clone());
        }
        if let Some((_, window)) = call {
            for (name, src) in window {
                scope.insert(name.clone(), (src.clone(), self.slot(src)?));
            }
        }
        let advice_body = |builder: &mut Self, scope: &Env| -> Check<String> {
            let owner = std::mem::replace(&mut builder.source, key(&patch.id));
            builder
                .path
                .push(json!({"patch":patch.id,"layer":builder.linked.patches.iter().filter(|item|item.target==patch.target).position(|item|item.id==patch.id).unwrap()}));
            let value = builder.expr(&body.nodes, &body.root, scope)?;
            builder.path.pop();
            builder.source = owner;
            Ok(value)
        };
        match patch.advice {
            c::Advice::Replace => advice_body(self, &scope),
            c::Advice::Before => {
                advice_body(self, &scope)?;
                self.woven(nodes, id, env, tail, call)
            }
            c::Advice::Map | c::Advice::After => {
                let downstream = self.woven(nodes, id, env, tail, call)?;
                scope.insert(
                    "$result".into(),
                    (downstream.clone(), self.slot(&downstream)?),
                );
                let value = advice_body(self, &scope)?;
                Ok(if patch.advice == c::Advice::Map {
                    value
                } else {
                    downstream
                })
            }
            _ => Err("未支持节点通知种类".into()),
        }
    }
    fn base(&mut self, nodes: &[c::Node], id: &str, env: &Env) -> Check<String> {
        use c::Op as C;
        let n = node(nodes, id)?;
        let kids = &n.edges;
        let ty = layout(&n.ty);
        let get = |i: usize| kids.get(i).map(|e| e.child.as_str()).ok_or("子节点缺失");
        let local = |name: &str| {
            env.get(name)
                .cloned()
                .ok_or_else(|| format!("槽不存在：{name}"))
        };
        if kids
            .iter()
            .any(|e| matches!(e.r#use, c::Use::Consume | c::Use::Probe))
        {
            return Err("未支持消耗或探测边".into());
        }
        match &n.op {
            C::Lit { v } => {
                if v.is_null() && ty.as_deref() == Ok("unit") {
                    self.unit(id)
                } else {
                    self.literal(id, &ty?, v.clone())
                }
            }
            C::Block | C::Mark { .. } => {
                let mut last = None;
                for e in kids {
                    last = Some(self.expr(nodes, &e.child, env)?);
                }
                if ty? == "unit" {
                    self.unit(id)
                } else {
                    last.ok_or("值块缺结果".into())
                }
            }
            C::Resource { id: res } => {
                let dst = self.temp(Ty::Inout(ty?));
                self.emit(id, Op::Resource(dst.clone(), key(res)));
                Ok(dst)
            }
            C::Field { .. } | C::Index | C::Inside => {
                let parent = self.expr(nodes, get(0)?, env)?;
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
                    if layout(&node(nodes, get(0)?)?.ty)?.starts_with("map<") {
                        Op::Key(dst.clone(), parent, index)
                    } else {
                        Op::Index(dst.clone(), parent, index)
                    }
                };
                self.emit(id, op);
                Ok(dst)
            }
            C::Load => {
                let pos = self.expr(nodes, get(0)?, env)?;
                let dst = self.temp(Ty::Value(ty?));
                self.emit(id, Op::Read(dst.clone(), pos));
                Ok(dst)
            }
            C::Store => {
                let pos = self.expr(nodes, get(0)?, env)?;
                let value = self.expr(nodes, get(1)?, env)?;
                self.emit(id, Op::Write(pos, value));
                self.unit(id)
            }
            C::Insert => {
                let place = self.expr(nodes, get(0)?, env)?;
                let index = self.expr(nodes, get(1)?, env)?;
                let value = self.expr(nodes, get(2)?, env)?;
                self.emit(id, Op::Put(place, index, value));
                self.unit(id)
            }
            C::Construct { form, .. } if form == "none" => {
                self.literal(id, &ty?, json!({"none":{}}))
            }
            C::Lift => {
                let ty = ty?;
                let child = node(nodes, get(0)?)?;
                let inner = layout(&child.ty)?;
                self.pool.layouts.insert(
                    ty.clone(),
                    Layout::Sum(Names::from([
                        ("some".into(), inner.clone()),
                        ("none".into(), "unit".into()),
                    ])),
                );
                let value = self.expr(nodes, &child.key, env)?;
                let zero = match inner.as_str() {
                    "i32" => json!(0),
                    "bool" => json!(false),
                    _ => return Err("未支持复合可选值构造".into()),
                };
                let init = self.literal(id, &ty, json!({"some":zero}))?;
                let place = self.temp(Ty::Inout(ty.clone()));
                self.emit(id, Op::Local(place.clone(), init));
                let target = self.temp(Ty::Inout(inner));
                self.emit(id, Op::Case(target.clone(), place.clone(), "some".into()));
                self.emit(id, Op::Write(target, value));
                let result = self.temp(Ty::Value(ty));
                self.emit(id, Op::Read(result.clone(), place));
                Ok(result)
            }
            C::Local { slot } | C::LocalPos { slot } => {
                let (src, kind) = local(slot)?;
                if matches!(n.op, C::LocalPos { .. }) {
                    if matches!(kind, Ty::Value(_)) {
                        return Err("值槽没有地址".into());
                    }
                    Ok(src)
                } else if matches!(kind, Ty::Inout(_) | Ty::ReadOnly(_)) {
                    let dst = self.temp(Ty::Value(ty?));
                    self.emit(id, Op::Read(dst.clone(), src));
                    Ok(dst)
                } else {
                    Ok(src)
                }
            }
            C::Bind { slot } | C::Alias { slot } => {
                let mut scope = env.clone();
                let init = self.expr(nodes, get(0)?, env)?;
                let (place, kind) = if matches!(n.op, C::Bind { .. }) {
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
                let value = self
                    .linked
                    .decls
                    .get(&key(constant))
                    .and_then(|d| d.initial.as_ref())
                    .ok_or("常量缺初值")?
                    .value
                    .clone();
                self.literal(id, &ty?, value)
            }
            C::RegistryGet { id: registry } => {
                let c::Op::Lit {
                    v: Value::String(entry),
                } = &node(nodes, get(0)?)?.op
                else {
                    return Err("未支持动态注册表索引".into());
                };
                let value = self
                    .tables
                    .get(&key(registry))
                    .and_then(|t| t.get(entry))
                    .ok_or("冻结注册表没有该项")?
                    .clone();
                self.literal(id, &ty?, value)
            }
            C::Binary { name } => {
                let left = self.expr(nodes, get(0)?, env)?;
                let right = self.expr(nodes, get(1)?, env)?;
                if name == "mul" && ty.as_deref() == Ok("i32") {
                    for (index, value) in [(1, &left), (0, &right)] {
                        if let C::Lit { v } = &node(nodes, get(index)?)?.op
                            && let Some(factor) = v.as_u64().and_then(|n| u32::try_from(n).ok())
                        {
                            return self.times(id, value.clone(), factor);
                        }
                    }
                }
                let dst = self.temp(Ty::Value(ty?));
                self.emit(
                    id,
                    match name.as_str() {
                        "add" => Op::Add(dst.clone(), left, right),
                        "lt" => Op::Less(dst.clone(), left, right),
                        "gt" => Op::Less(dst.clone(), right, left),
                        _ => return Err(format!("未支持二元操作：{name}")),
                    },
                );
                Ok(dst)
            }
            C::Apply { plan } => {
                if !plan.types.is_empty() {
                    return Err("未支持泛型实例".into());
                }
                let args = node(nodes, get(0)?)?;
                if !matches!(&args.op,C::Arguments{plan:p} if p==plan) {
                    return Err("调用与实参计划不符".into());
                }
                let target = self
                    .linked
                    .decls
                    .get(&key(&plan.target))
                    .ok_or("被调声明不存在")?;
                let mut values = vec![];
                for edge in &args.edges {
                    values.push(self.expr(nodes, &edge.child, env)?);
                }
                let mut window = Names::new();
                let mut bound = Env::new();
                for slot in &target.api.params {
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
                            self.path
                                .push(json!({"caller":source,"call":id,"default":slot.key}));
                            let value = self.expr(&target.default_nodes, root, &bound)?;
                            self.path.pop();
                            self.source = source;
                            value
                        }
                    };
                    bound.insert(slot.key.clone(), (value.clone(), port(slot)?));
                    window.insert(slot.key.clone(), value);
                }
                let patches = self
                    .linked
                    .patches
                    .iter()
                    .filter(|patch| {
                        key(&patch.target.decl) == self.source && patch.target.key == id
                    })
                    .collect::<Vec<_>>();
                self.woven(nodes, id, env, &patches, Some((plan, &window)))
            }
            C::Next { replace } => {
                if replace.len() != kids.len() {
                    return Err("下层参数数量不符".into());
                }
                let mut window = Names::new();
                for (k, e) in replace.iter().zip(kids) {
                    window.insert(k.clone(), self.expr(nodes, &e.child, env)?);
                }
                let dst = self.temp(Ty::Value(ty?));
                self.emit(id, Op::Next(dst.clone(), window));
                Ok(dst)
            }
            C::Ret => {
                let value = if kids.is_empty() {
                    self.unit(id)?
                } else {
                    self.expr(nodes, get(0)?, env)?
                };
                self.emit(id, Op::Return(value.clone()));
                Ok(value)
            }
            C::Branch => {
                let test = self.expr(nodes, get(0)?, env)?;
                let yes = get(1)?;
                let no = get(2)?;
                self.choose(
                    id,
                    test,
                    Ty::Value(ty?),
                    |b| b.expr(nodes, yes, env),
                    |b| b.expr(nodes, no, env),
                )
            }
            C::Construct { form, names }
                if form == "variant" && names.len() == 1 && kids.is_empty() =>
            {
                let ty = ty?;
                let tags = &self.linked.decls.get(&ty).ok_or("缺变体类型")?.members;
                if !tags
                    .iter()
                    .all(|member| matches!(&member.ty,c::Ty::Prim{name} if name=="unit"))
                {
                    return Err("未支持带负载的变体".into());
                }
                let tag = tags
                    .iter()
                    .position(|member| member.name == names[0])
                    .ok_or("变体标签不存在")?;
                self.literal(id, &ty, json!({"$tag":tag}))
            }
            C::MatchOn { patterns } => self.match_on(nodes, n, patterns, env),
            C::Construct { form, names } if form == "record" => {
                let ty = ty?;
                let decl = self.linked.decls.get(&ty).ok_or("未知记录类型")?;
                if names.len() != kids.len() {
                    return Err("字段数量不符".into());
                }
                let mut initial = serde_json::Map::new();
                let mut dynamic = vec![];
                for member in &decl.members {
                    let field = &member.name;
                    let value = if let Some(index) = names.iter().position(|n| n == field) {
                        let child = node(nodes, get(index)?)?;
                        if let C::Lit { v } = &child.op {
                            v.clone()
                        } else {
                            dynamic.push((index, member));
                            match layout(&member.ty)?.as_str() {
                                "i32" => json!(0),
                                "bool" => json!(false),
                                name if name.starts_with("optional<") => json!({"none":{}}),
                                _ => return Err("未支持复合字段的动态构造".into()),
                            }
                        }
                    } else {
                        member
                            .initial
                            .as_ref()
                            .ok_or("构造字段缺默认值")?
                            .value
                            .clone()
                    };
                    initial.insert(field.clone(), value);
                }
                let init = self.literal(id, &ty, Value::Object(initial))?;
                if dynamic.is_empty() {
                    return Ok(init);
                }
                let place = self.temp(Ty::Inout(ty.clone()));
                self.emit(id, Op::Local(place.clone(), init));
                dynamic.sort_by_key(|(index, _)| *index);
                for (index, member) in dynamic {
                    let value = self.expr(nodes, get(index)?, env)?;
                    let field = self.temp(Ty::Inout(layout(&member.ty)?));
                    self.emit(
                        id,
                        Op::Field(field.clone(), place.clone(), member.name.clone()),
                    );
                    self.emit(id, Op::Write(field, value));
                }
                let result = self.temp(Ty::Value(ty));
                self.emit(id, Op::Read(result.clone(), place));
                Ok(result)
            }
            C::Construct { form, .. } if form == "array" => {
                let ty = ty?;
                let c::Ty::App { arg, .. } = &n.ty else {
                    return Err("数组布局不符".into());
                };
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
            _ => Err(format!("未支持游戏节点：{:?}", n.op)),
        }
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
            .filter(|patch| key(&patch.target.decl) == self.source && patch.target.key == *anchor)
            .collect::<Vec<_>>();
        if patches
            .iter()
            .any(|patch| !matches!(patch.advice, c::Advice::ExtraCase { .. }))
        {
            return Err("未支持匹配外的顺序层".into());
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
                let body = patch.body.as_ref().ok_or("新增分支没有体")?;
                let owner = std::mem::replace(&mut self.source, key(&patch.id));
                self.path
                    .push(json!({"patch":patch.id,"layer":arm-patterns.len()}));
                let result = self.expr(&body.nodes, &body.root, env)?;
                self.path.pop();
                self.source = owner;
                result
            };
            self.emit(anchor, Op::Copy(dst.clone(), result));
            labels.insert(arm.to_string(), self.region.steps[start].site.to_string());
            exits.push(self.region.steps.len());
            self.emit(anchor, Op::Jump(String::new()));
        }
        self.emit(anchor, Op::Copy(dst.clone(), dst.clone()));
        let join = self.region.steps.last().unwrap().site.to_string();
        for exit in exits {
            self.region.steps[exit].op = Op::Jump(join.clone())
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
fn validate_tree(nodes: &[c::Node]) -> Check<()> {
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
pub fn lower(linked: &Linked, tables: &Tables, mut pool: Config) -> Check<Program> {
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
    for (id, d) in &linked.decls {
        if !matches!(
            d.kind,
            c::Kind::System | c::Kind::Function | c::Kind::Task | c::Kind::Action
        ) {
            continue;
        }
        let Some(body) = &d.body else { continue };
        let layers: Vec<_> = linked
            .patches
            .iter()
            .filter(|p| p.target.decl == d.id && p.target.key == "$entry" && p.body.is_some())
            .collect();
        let adjustments = linked
            .patches
            .iter()
            .filter(|p| p.target.decl == d.id && p.target.key == "$entry" && p.body.is_none())
            .collect::<Vec<_>>();
        let signature = Signature {
            params: d
                .api
                .params
                .iter()
                .map(|s| Ok((s.key.clone(), port(s)?)))
                .collect::<Check<_>>()?,
            result: layout(&d.api.result)?,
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
            let source = patch.map(|p| key(&p.id)).unwrap_or_else(|| id.clone());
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
            let mut builder = Builder {
                linked,
                tables,
                pool: &mut pool,
                region,
                source,
                ord: Names::new(),
                path: patch
                    .map(|patch| vec![json!({"patch":patch.id,"layer":index})])
                    .unwrap_or_default(),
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
                let b = p.body.as_ref().ok_or("未支持精确整数调整层")?;
                match p.advice {
                    c::Advice::Around | c::Advice::Replace => {
                        builder.expr(&b.nodes, &b.root, &env)?
                    }
                    c::Advice::Before => {
                        builder.expr(&b.nodes, &b.root, &env)?;
                        let dst = builder.temp(Ty::Value(signature.result.clone()));
                        builder.emit("$entry", Op::Next(dst.clone(), Names::new()));
                        dst
                    }
                    c::Advice::Map | c::Advice::After => {
                        let dst = builder.temp(Ty::Value(signature.result.clone()));
                        builder.emit("$entry", Op::Next(dst.clone(), Names::new()));
                        env.insert(
                            "$result".into(),
                            (dst.clone(), Ty::Value(signature.result.clone())),
                        );
                        let out = builder.expr(&b.nodes, &b.root, &env)?;
                        if p.advice == c::Advice::Map { out } else { dst }
                    }
                    _ => return Err("未支持边界通知".into()),
                }
            } else if !adjustments.is_empty() {
                if !layers.is_empty() {
                    return Err("未支持动态层结果的整数归并".into());
                }
                let mut leaf = node(&body.nodes, &body.root)?;
                while matches!(leaf.op, c::Op::Block | c::Op::Ret | c::Op::Mark { .. })
                    && leaf.edges.len() == 1
                {
                    leaf = node(&body.nodes, &leaf.edges[0].child)?;
                }
                let c::Op::Lit { v } = &leaf.op else {
                    return Err("未支持非常量结果的整数归并".into());
                };
                builder.path.extend(
                    adjustments
                        .iter()
                        .enumerate()
                        .map(|(layer, patch)| json!({"patch":patch.id,"layer":layer})),
                );
                builder.adjusted_literal(
                    "$entry",
                    v.as_i64()
                        .and_then(|n| n.try_into().ok())
                        .ok_or("调整结果类型不是 i32")?,
                    &adjustments,
                )?
            } else {
                builder.expr(&body.nodes, &body.root, &env)?
            };
            builder.emit("$entry", Op::Return(value));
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
