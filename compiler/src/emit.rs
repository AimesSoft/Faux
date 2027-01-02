use crate::ast::{self, DeclKind, Expr, ExprKind, StmtKind};
use crate::check::{self, Checked};
use crate::core::*;
use crate::lexer::Pos;
use crate::resolve::{LocalId, Program, Resolution, SymId, Target};
use crate::types::{Signatures, Ty as Type};
use serde_json::{Value, json};
use std::{collections::{BTreeMap, HashMap, HashSet}, path::Path};

fn prim(name: &str) -> Ty {
    Ty::Prim { name: name.into() }
}
fn app(head: Ty, arg: Ty) -> Ty {
    Ty::App {
        head: Box::new(head),
        arg: Box::new(arg),
    }
}
fn unit() -> Ty {
    prim("unit")
}
fn interface(result: Ty) -> Interface {
    Interface {
        params: vec![],
        captures: vec![],
        result,
    }
}
fn mode(mode: ast::Mode) -> Mode {
    match mode {
        ast::Mode::Value => Mode::Val,
        ast::Mode::Ref => Mode::Ref,
        ast::Mode::Inout => Mode::Inout,
        ast::Mode::Own => Mode::Own,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum CallEncoding { SingleCallback, PriorQueue, Current }

struct Context<'a> {
    instance_check: bool,
    calls: CallEncoding,
    whole_calls: HashSet<(usize, ast::NodeId)>,
    value_sites: HashSet<(usize, ast::NodeId)>,
    // 字面量也有可选择的子节点。存在节点级子句时保留求值树，不能先折叠成一个值。
    node_targets: HashSet<SymId>,
    keys: std::cell::RefCell<HashMap<(usize, ast::NodeId, bool), (String, Option<Id>)>>,
    names: std::cell::RefCell<HashMap<LocalId, String>>,
    derived: std::cell::RefCell<Vec<Decl>>,
    program: &'a Program,
    res: &'a Resolution,
    sigs: &'a Signatures,
    checked: &'a Checked,
}

impl Context<'_> {
    fn variant_member(&self, file: usize, sym: SymId, source: &ast::Variant, item: &crate::types::Variant, owner: Id) -> Result<Member, String> {
        let ty = match item.payload.as_slice() {
            [] => unit(),
            [one] => self.ty(one),
            many => self.ty(&Type::Tuple(many.to_vec())),
        };
        let mut member = Member { name: item.name.clone(), was: None, ty, initial: None, fallback: None, fallback_tree: None, api: None };
        if let Some(expression) = &source.fallback {
            let mut tree = self.tree(file, Ty::Named { id: self.id(sym) });
            let payload = source.payload.iter().zip(&item.payload).map(|((binder, _), ty)| {
                binder.as_ref().map(|binder| {
                    tree.locals.insert(self.res.binders[&(file, binder.id)], binder.name.clone());
                    Slot { key: binder.name.clone(), ty: self.ty(ty), mode: Mode::Val, default_root: None }
                })
            }).collect();
            let root = tree.expr(expression, false)?;
            self.names.borrow_mut().extend(tree.locals);
            let node = &tree.nodes[root];
            if let Op::Construct { form, names } = &node.op && form == "variant" && node.edges.is_empty() {
                member.fallback = Some(names[0].clone());
            }
            member.fallback_tree = Some(VariantFallback { decl: owner, payload,
                body: Body { root: node.key.clone(), nodes: tree.nodes },
            });
        }
        Ok(member)
    }

    fn initializers<'a>(&self, file: usize, expressions: impl Iterator<Item = &'a Expr>) -> Result<Option<Body>, String> {
        let mut tree = self.tree(file, unit());
        let mut root = None;
        for expression in expressions {
            let index = tree.expr(expression, false)?;
            root.get_or_insert_with(|| tree.nodes[index].key.clone());
        }
        Ok(root.map(|root| Body { root, nodes: tree.nodes }))
    }

    // 仅向可编辑发布物提供已折叠字面量的词法节点，使用和选中该初值时相同的键。
    // 已生成求值常量的字段沿用常量自己的图，不能重复登记。
    fn folded_fields(&self, bindings: &mut ReleaseBindings, file: usize, owner: &Id,
                     fields: &[ast::Field], members: &[Member]) -> Result<(), String> {
        for (field, member) in fields.iter().zip(members) {
            if let Some(expr) = &field.default
                && member.initial.as_ref().is_some_and(|i| i.from.is_none())
                && let Some(body) = self.initializers(file, std::iter::once(expr))?
            {
                let id = Id::named(owner.pkg.clone(), format!("{}.{}", owner.name, field.name));
                bindings.folded_initializers.insert(id, body);
            }
        }
        Ok(())
    }

    /// 初值写成字面量时直接给出；否则给出求它的节点树，由装载器在合并补丁之后算。
    fn initial(&self, file: usize, value: &Expr) -> Result<(Option<Initial>, Option<Body>), String> {
        match self.literal(file, value) {
            Ok(value) => Ok((Some(Initial::known(value)), None)),
            Err(_) => Ok((None, self.initializers(file, std::iter::once(value))?)),
        }
    }

    /// 字段默认值。写成表达式的，连同它的求值一起放进 `owner` 名下的一个常量。
    fn default(&self, file: usize, value: &Expr, ty: &Ty, owner: Id) -> Result<Initial, String> {
        if let ExprKind::Name(name) = &value.kind && name == &owner.name
            && let Some(Target::Sym(id)) = self.res.refs.get(&(file, value.id))
            && self.id(*id) == owner {
            return Ok(Initial { value: Value::Null, from: Some(owner) });
        }
        let (initial, body) = self.initial(file, value)?;
        if let Some(initial) = initial { return Ok(initial); }
        let mut decl = instance_root("", String::new(), body.unwrap());
        (decl.id, decl.kind, decl.api) = (owner.clone(), Kind::Constant, interface(ty.clone()));
        self.derived.borrow_mut().push(decl);
        Ok(Initial { value: Value::Null, from: Some(owner) })
    }

    fn tree(&self, file: usize, result: Ty) -> Tree<'_> {
        Tree {
            clause: None,
            ctx: self,
            file,
            pkg: self.program.files[file].1.module.join("."),
            nodes: vec![],
            offset: 0,
            locals: HashMap::new(),
            result,
            params: vec![],
            hosts: HashMap::new(),
        }
    }
    fn id(&self, sym: SymId) -> Id {
        let symbol = &self.res.symbols[sym.0];
        Id::named(symbol.module.clone(), symbol.name.clone())
    }

    fn ty(&self, ty: &Type) -> Ty {
        core_type(self.res, ty)
    }
}

pub(crate) fn core_type(res: &Resolution, ty: &Type) -> Ty {
        let id = |sym: SymId| { let sym = &res.symbols[sym.0]; Id::named(sym.module.clone(), sym.name.clone()) };
        let unary = |name, inner| app(prim(name), core_type(res, inner));
        match ty {
            Type::Record(sym) | Type::Enum(sym) => Ty::Named { id: id(*sym) },
            Type::Id(sym) => app(prim("Id"), Ty::Named { id: id(*sym) }),
            Type::Array(inner) => unary("array", inner),
            Type::Optional(inner) => unary("optional", inner),
            Type::Set(inner) => unary("set", inner),
            Type::Range(inner) => unary("range", inner),
            Type::Wrap(inner) => unary("Wrap", inner),
            Type::Sat(inner) => unary("Sat", inner),
            Type::FixedArray(inner, size) => app(unary("fixedArray", inner), core_type(res, size)),
            Type::Length(size) => Ty::array_length(*size),
            Type::NumericConst(ty, v) => Ty::Const { ty: Box::new(core_type(res, ty)), v: v.clone() },
            Type::Tuple(items) => items.iter().fold(prim("tuple"), |head, item| app(head, core_type(res, item))),
            Type::Map(key, val) | Type::OrderedMap(key, val) => app(
                unary(if matches!(ty, Type::Map(..)) { "map" } else { "orderedMap" }, key),
                core_type(res, val),
            ),
            Type::Param(name) => Ty::Var { name: name.clone() },
            Type::Associated(owner, iface, name) => Ty::Assoc {
                of: Box::new(core_type(res, owner)), iface: id(*iface), name: name.clone(),
            },
            Type::Function { params, result, sim, escaping } => Ty::Fn(FunctionType {
                params: params.iter().map(|(passing, ty)| FunctionParam { ty: core_type(res, ty), mode: mode(*passing) }).collect(),
                result: Box::new(core_type(res, result)),
                effects: Effects { read: *sim, write: *sim, suspend: false, external: None },
                escaping: *escaping,
            }),
            Type::Unit => unit(),
            Type::Never => prim("never"),
            Type::Var(_) | Type::Error => unreachable!("检查后的类型未定"),
            _ => prim(&ty.to_string().to_ascii_lowercase()),
        }
}

pub(crate) fn signature_api(res: &Resolution, signature: &crate::types::Signature) -> Interface {
    let mut api = interface(core_type(res, &signature.result));
    api.params = signature.params.iter().map(|param| Slot {
        key: param.name.clone(), ty: core_type(res, &param.ty), mode: mode(param.mode), default_root: None,
    }).collect();
    api
}

pub(crate) fn core_implementation(res: &Resolution, implementation: &crate::types::Implementation) -> Implementation {
    let id = |sym: SymId| { let symbol = &res.symbols[sym.0]; Id::named(symbol.module.clone(), symbol.name.clone()) };
    Implementation {
        iface: id(implementation.iface), for_type: core_type(res, &implementation.for_type),
        assoc: implementation.assoc.iter().map(|(name, ty)| (name.clone(), core_type(res, ty))).collect(),
        methods: implementation.methods.iter().map(|(name, sym)| (name.clone(), id(*sym))).collect(),
    }
}

pub(crate) fn core_generics(res: &Resolution, names: &[String], constants: &HashMap<String, Type>, bounds: &[(String, SymId)]) -> Vec<Generic> {
    names.iter().map(|name| match constants.get(name) {
        Some(ty) => Generic::Declared { name: name.clone(), kind: GenericKind::Const { ty: core_type(res, ty) } },
        None => {
            let bounds: Vec<_> = bounds.iter().filter(|(param, _)| param == name).map(|(_, iface)| {
                let symbol = &res.symbols[iface.0];
                Id::named(symbol.module.clone(), symbol.name.clone())
            }).collect();
            if bounds.is_empty() { Generic::Plain(name.clone()) }
            else { Generic::Declared { name: name.clone(), kind: GenericKind::Type { bounds } } }
        }
    }).collect()
}

pub(crate) fn core_rule(res: &Resolution, implementation: &crate::types::Implementation) -> crate::instances::Rule {
    (core_generics(res, &implementation.generics, &implementation.const_generics, &implementation.bounds), core_implementation(res, implementation))
}

impl Context<'_> {
    fn literal(&self, file: usize, expr: &Expr) -> Result<Value, String> {
        use crate::code::Value as Literal;
        match self.checked.literals.get(&(file, expr.id)) {
            Some(Literal::Int(value)) => return Ok(json!(value)),
            Some(Literal::Float(value)) => {
                return serde_json::Number::from_f64(value.0)
                    .map(Value::Number)
                    .ok_or("非有限浮点数没有 JSON 表示".into());
            }
            Some(Literal::Fix(raw)) => return Ok(crate::number::fixed_json(*raw)),
            _ => {}
        }
        if let Some(Target::Variant(_, tag)) = self.res.refs.get(&(file, expr.id)) && !matches!(expr.kind, ExprKind::Call { .. }) {
            return Ok(json!({"tag": tag, "args": []}));
        }
        if let Some(Target::Entry(_, key)) = self.res.refs.get(&(file, expr.id)) {
            return Ok(json!(key));
        }
        if let ExprKind::Call { callee, args, .. } = &expr.kind
            && let Some(Target::Variant(_, tag)) = self.res.refs.get(&(file, callee.id)).or_else(|| self.res.refs.get(&(file, expr.id)))
        {
            let args = args.iter().map(|arg| self.literal(file, &arg.value)).collect::<Result<Vec<_>, _>>()?;
            return Ok(json!({"tag": tag, "args": args}));
        }
        match &expr.kind {
            ExprKind::Bool(value) => Ok(json!(value)),
            ExprKind::Str(value) => Ok(json!(value)),
            ExprKind::None => Ok(Value::Null),
            ExprKind::Record { fields, .. } => {
                let Type::Record(id) = self.checked.types[&(file, expr.id)] else { unreachable!() };
                let mut values = serde_json::Map::new();
                for signature in &self.sigs.fields[&id] {
                    if let Some((_, item)) = fields.iter().find(|(name, _)| name == &signature.name) {
                        values.insert(signature.name.clone(), self.literal(file, item)?);
                    } else if !signature.has_default {
                        return Err(format!("常量缺少字段 `{}`", signature.name));
                    } else {
                        // 有默认值的字段由装载器在合并扩展后补齐。
                    }
                }
                Ok(Value::Object(values))
            }
            ExprKind::Array(items) | ExprKind::Tuple(items) =>
                items.iter().map(|item| self.literal(file, item)).collect::<Result<Vec<_>, _>>().map(Value::Array),
            ExprKind::Call { callee, args, .. } if args.is_empty() &&
                matches!(&callee.kind, ExprKind::Name(name) if matches!(name.as_str(), "Map" | "OrderedMap" | "Set")) => Ok(json!([])),
            _ => Err("初值不是已检查的字面量；格式 1 没有初值表达式根".into()),
        }
    }

    fn zero(&self, ty: &Type) -> Result<Value, String> {
        Ok(match ty {
            Type::Int { .. } | Type::F32 | Type::F64 | Type::Fix | Type::Wrap(_) | Type::Sat(_) | Type::Entity | Type::Id(_) => json!(0),
            Type::Bool => json!(false),
            Type::Text => json!(""),
            Type::Optional(_) | Type::Unit => Value::Null,
            Type::Array(_) | Type::Map(..) | Type::OrderedMap(..) | Type::Set(_) => json!([]),
            Type::FixedArray(inner, n) => {
                let Type::Length(n) = &**n else { return Err("初值的数组长度尚未实例化".into()); };
                Value::Array(vec![self.zero(inner)?; *n as usize])
            }
            Type::Tuple(items) => Value::Array(items.iter().map(|ty| self.zero(ty)).collect::<Result<_, _>>()?),
            Type::Record(sym) => {
                let mut fields = serde_json::Map::new();
                for field in self.sigs.fields[sym].iter().filter(|field| field.added_by.is_none()) {
                    fields.insert(field.name.clone(), self.zero(&field.ty)?);
                }
                Value::Object(fields)
            }
            Type::Enum(sym) => {
                let first = &self.sigs.variants[sym][0];
                json!({"tag":first.name,"args":first.payload.iter().map(|ty| self.zero(ty)).collect::<Result<Vec<_>,_>>()?})
            }
            _ => return Err(format!("没有 `{ty}` 的初值")),
        })
    }

    fn predecessors(&self, sym: SymId) -> Vec<Id> {
        let mut result = vec![];
        for (&owner, orders) in &self.res.orders {
            for &(after, other) in orders {
                let (from, to) = if after { (other, owner) } else { (owner, other) };
                if to == sym { result.push(self.id(from)); }
            }
        }
        result.sort();
        result
    }

    fn declaration(&self, file: usize, index: usize) -> Result<Decl, String> {
        let source = &self.program.files[file].1.decls[index];
        let sym = self.res.decl_syms[&(file, index)];
        let id = self.id(sym);
        let effect = self.checked.effects.get(&sym).copied().unwrap_or_default();
        let mut decl = Decl {
            extern_record: None,
            standard_effects: crate::standard::effects(&id.pkg, &id.name, source),
            private: source.private,
            was: source.was.clone(),
            default_nodes: vec![],
            id: id.clone(),
            api: interface(unit()),
            kind: Kind::Stage,
            generics: vec![],
            members: vec![],
            assoc: None,
            implementation: None,
            initial: None,
            body: None,
            effects: Effects {
                read: effect.reads_world,
                write: effect.writes_world,
                suspend: effect.suspends,
                external: (source.external || effect.external).then_some(effect.external),
            },
            stage: self.res.phases.get(&sym).map(|sym| self.id(*sym)),
            after: self.predecessors(sym),
            transient: false, nosuspend: false,
        };
        match &source.kind {
            DeclKind::Phase { .. } | DeclKind::Stage { .. } => {}
            DeclKind::Interface { assoc, .. } => {
                decl.kind = Kind::Interface;
                decl.assoc = Some(assoc.clone());
                decl.members = self.sigs.interfaces[&sym].iter().map(|(name, signature)| {
                    let api = signature_api(self.res, signature);
                    Member { name: name.clone(), was: None, ty: unit(), initial: None, fallback: None, fallback_tree: None, api: Some(api) }
                }).collect();
            }
            DeclKind::Impl { .. } => {
                decl.kind = Kind::Impl;
                let implementation = &self.sigs.implementations[&sym];
                decl.generics = core_generics(self.res, &implementation.generics, &implementation.const_generics, &implementation.bounds);
                decl.implementation = Some(core_implementation(self.res, implementation));
            }
            DeclKind::Record { flavor, fields, .. } => {
                decl.extern_record = fields.is_empty().then_some(source.external);
                decl.kind = match flavor {
                    ast::Record::Component => Kind::Component,
                    ast::Record::Unique => Kind::UniqueRecord,
                    _ => Kind::Record,
                };
                decl.api.result = Ty::Named { id };
                if self.instance_check {
                    // 实例检查也要看值的嵌套字段，例如含临时快照的任务实参。
                    decl.body = self.initializers(file, fields.iter().filter_map(|field| field.default.as_ref()))?;
                }
                for (field, signature) in fields.iter().zip(&self.sigs.fields[&sym]) {
                    let ty = self.ty(&signature.ty);
                    let owner = || Id::named(decl.id.pkg.clone(), format!("$default.{}.{}", decl.id.name, field.name));
                    let initial = field.default.as_ref().filter(|_| !self.instance_check)
                        .map(|expr| self.default(file, expr, &ty, owner())).transpose()?;
                    decl.members.push(Member {
                        name: field.name.clone(),
                        was: field.was.clone(),
                        ty,
                        initial,
                        fallback: None,
                        fallback_tree: None,
                        api: None,
                    });
                }
            }
            DeclKind::Enum { variants, .. } => {
                decl.kind = Kind::Variant;
                decl.api.result = Ty::Named { id };
                for (source, variant) in variants.iter().zip(&self.sigs.variants[&sym]) {
                    let kind = &self.program.files[file].1.decls[index].kind;
                    let owner = Id::named(decl.id.pkg.clone(), crate::resolve::fallback_name(kind, index, &variant.name));
                    decl.members.push(self.variant_member(file, sym, source, variant, owner)?);
                }
            }
            DeclKind::Registry { .. } => {
                decl.kind = Kind::Registry;
                decl.api.result = self.ty(&self.sigs.registries[&sym]);
            }
            DeclKind::State { transient, value, param, .. } => {
                decl.transient = *transient;
                if let Some((name, _)) = param {
                    let bounds = self.res.bounds.get(&(file, source.pos)).cloned().unwrap_or_default();
                    decl.generics = core_generics(self.res, std::slice::from_ref(name), &HashMap::new(), &bounds);
                }
                let ty = &self.sigs.states[&sym];
                decl.kind = Kind::Resource;
                decl.api.result = self.ty(ty);
                if self.instance_check || self.node_targets.contains(&sym) {
                    decl.body = self.initializers(file, value.iter())?;
                } else if let Some(value) = value {
                    (decl.initial, decl.body) = self.initial(file, value)?;
                } else {
                    let mut initial = self.zero(ty)?;
                    if let Type::Record(record) = ty {
                        for field in &self.sigs.fields[record] {
                            if field.has_default { initial.as_object_mut().unwrap().remove(&field.name); }
                        }
                    }
                    decl.initial = Some(Initial::known(initial));
                }
            }
            DeclKind::Const { value, .. } => {
                decl.kind = Kind::Constant;
                decl.api.result = self.ty(&self.sigs.consts[&sym]);
                if self.instance_check || self.node_targets.contains(&sym) {
                    decl.body = self.initializers(file, std::iter::once(value))?;
                } else {
                    (decl.initial, decl.body) = self.initial(file, value)?;
                }
            }
            DeclKind::Generate { body, .. } => {
                decl.kind = Kind::Generator;
                let mut tree = self.tree(file, unit());
                let root = tree.source_block(body, &unit())?;
                decl.body = Some(Body {
                    root: tree.nodes[root].key.clone(),
                    nodes: tree.nodes,
                });
            }
            DeclKind::Routine(routine) => {
                decl.kind = match routine.flavor {
                    ast::RoutineKind::Fn => Kind::Function,
                    ast::RoutineKind::Task => Kind::Task,
                    ast::RoutineKind::Action => Kind::Action,
                    ast::RoutineKind::System => Kind::System,
                };
                let signature = &self.sigs.routines[&sym];
                decl.generics = core_generics(self.res, &signature.generics, &signature.const_generics, &signature.bounds);
                decl.api.result = self.ty(&signature.result);
                decl.nosuspend = routine.claims.iter().any(|claim| matches!(claim, ast::Claim::NoSuspend));
                let mut tree = Tree {
                    clause: None,
                    ctx: self,
                    file,
                    pkg: decl.id.pkg.clone(),
                    nodes: vec![],
                    offset: 0,
                    locals: HashMap::new(),
                    result: decl.api.result.clone(),
                    params: vec![],
                    hosts: HashMap::new(),
                };
                for (param, slot) in routine.params.iter().zip(&signature.params) {
                    let default_root = param
                        .default
                        .as_ref()
                        .map(|expr| tree.expr(expr, false).map(|child| tree.lift(child, &self.ty(&slot.ty), expr.pos)))
                        .transpose()?
                        .map(|index| tree.nodes[index].key.clone());
                    tree.locals.insert(self.res.binders[&(file, param.binder.id)], slot.name.clone());
                    decl.api.params.push(Slot {
                        key: slot.name.clone(),
                        ty: self.ty(&slot.ty),
                        mode: mode(slot.mode),
                        default_root,
                    });
                }
                decl.default_nodes = std::mem::take(&mut tree.nodes);
                tree.offset = decl.default_nodes.len();
                if let Some(body) = &routine.body {
                    let root = tree.source_block(body, &decl.api.result)?;
                    decl.body = Some(Body {
                        root: tree.nodes[root].key.clone(),
                        nodes: tree.nodes,
                    });
                }
                self.names.borrow_mut().extend(tree.locals);
            }
            _ => return Err("这一类声明尚未实现核心形发射".into()),
        }
        Ok(decl)
    }
}

struct Tree<'a> {
    clause: Option<Id>,
    ctx: &'a Context<'a>,
    file: usize,
    pkg: String,
    nodes: Vec<Node>,
    offset: usize,
    locals: HashMap<LocalId, String>,
    result: Ty,
    params: Vec<Slot>,
    hosts: HashMap<String, String>,
}
impl Tree<'_> {
    fn register(&mut self, define: &ast::Define) -> Result<usize, String> {
        let (base, key) = match &define.target.kind {
            ExprKind::Field { base, name } => (base, name),
            ExprKind::Index { base, index } => {
                let ExprKind::Str(key) = &index.kind else {
                    return Err("格式 1 的登记键不能是动态表达式".into());
                };
                (base, key)
            }
            _ => unreachable!(),
        };
        let Target::Sym(sym) = self.ctx.res.refs[&(self.file, base.id)] else {
            unreachable!()
        };
        let value = self.expr(&define.value, false)?;
        Ok(self.val(
            Op::Register {
                registry: self.ctx.id(sym),
                key: key.clone(),
            },
            unit(),
            define.target.pos,
            &[value],
        ))
    }
    fn register_value(&mut self, define: &ast::Define) -> Result<usize, String> {
        let (base, key) = match &define.target.kind {
            ExprKind::Index { base, index } => (base, self.expr(index, false)?),
            ExprKind::Field { base, name } => (base, self.val(Op::Lit { v: json!(name) }, prim("text"), define.target.pos, &[])),
            _ => unreachable!(),
        };
        let Target::Sym(sym) = self.ctx.res.refs[&(self.file, base.id)] else { unreachable!() };
        let value = self.expr(&define.value, false)?;
        Ok(self.val(Op::RegisterValue { registry: self.ctx.id(sym) }, self.ctx.ty(&Type::Id(sym)), define.target.pos, &[key, value]))
    }
    fn slot(&self, name: &str, ty: Ty, mode: Mode) -> Slot {
        Slot {
            key: format!("{name}${}", self.nodes.len()),
            ty,
            mode,
            default_root: None,
        }
    }
    fn local(&mut self, slot: &Slot, pos: Pos, place: bool) -> usize {
        if place {
            self.node(
                Op::LocalPos { slot: slot.key.clone() },
                slot.ty.clone(),
                if slot.mode == Mode::Inout { Access::Write } else { Access::Read },
                pos,
                &[],
            )
        } else {
            self.val(Op::Local { slot: slot.key.clone() }, slot.ty.clone(), pos, &[])
        }
    }
    fn scope(&mut self, slot: Slot, init: usize, body: usize, pos: Pos, alias: bool) -> usize {
        self.val(
            if alias { Op::Alias { slot } } else { Op::Bind { slot } },
            self.nodes[body].ty.clone(),
            pos,
            &[init, body],
        )
    }
    fn variable(&mut self, pattern: &ast::Pattern) -> Result<Option<Slot>, String> {
        match pattern {
            ast::Pattern::Wildcard => Ok(None),
            ast::Pattern::Bind(binder) => {
                let local = self.ctx.res.binders[&(self.file, binder.id)];
                let key = format!("{}@{}", binder.name, binder.id.0);
                self.locals.insert(local, key.clone());
                let (ty, access) = &self.ctx.checked.locals[&local];
                Ok(Some(Slot {
                    key,
                    ty: self.ctx.ty(ty),
                    mode: if *access == check::Access::Write { Mode::Inout } else { Mode::Val },
                    default_root: None,
                }))
            }
            _ => Err("遍历项的解构尚未发射".into()),
        }
    }
    fn optional_branch(&mut self, subject: usize, empty: usize, present: usize, ty: Ty, pos: Pos) -> usize {
        let miss = self.val(Op::Miss, ty.clone(), pos, &[]);
        self.val(
            Op::MatchOn {
                patterns: vec![Pattern::Literal { value: Value::Null }, Pattern::Any],
            },
            ty,
            pos,
            &[subject, empty, present, miss],
        )
    }
    fn inside(&mut self, slot: &Slot, ty: Ty, pos: Pos) -> usize {
        let root = self.local(slot, pos, true);
        let index = self.node(Op::Inside, ty.clone(), self.nodes[root].access.clone(), pos, &[root]);
        self.val(Op::Load, ty, pos, &[index])
    }
    fn increment(&mut self, slot: &Slot, pos: Pos) -> usize {
        let dest = self.local(slot, pos, true);
        let left = self.local(slot, pos, false);
        let one = self.val(Op::Lit { v: json!(1) }, slot.ty.clone(), pos, &[]);
        let sum = self.val(Op::Binary { name: "add".into() }, slot.ty.clone(), pos, &[left, one]);
        self.val(Op::Store, unit(), pos, &[dest, sum])
    }
    fn row_slots(&self, pattern: &ast::Pattern, slots: &mut Vec<Slot>) {
        match pattern {
            ast::Pattern::Bind(binder) => {
                let local = self.ctx.res.binders[&(self.file, binder.id)];
                let (ty, access) = &self.ctx.checked.locals[&local];
                slots.push(Slot { key: self.locals[&local].clone(), ty: self.ctx.ty(ty),
                    mode: match access { check::Access::Write => Mode::Inout, check::Access::Read => Mode::Ref, _ => Mode::Val }, default_root: None });
            }
            ast::Pattern::Tuple(items) => { for item in items { self.row_slots(item, slots); } }
            ast::Pattern::Variant { args, .. } => { for item in args { self.row_slots(item, slots); } }
            _ => {}
        }
    }

    fn scan(&mut self, source: CursorSource, operands: &[usize], pat: &ast::Pattern, body: &ast::Block, pos: Pos) -> Result<usize, String> {
        let open = self.val(Op::OpenCursor { source }, prim("cursor"), pos, operands);
        let cursor = self.slot("cursor", prim("cursor"), Mode::Val);
        let read = self.local(&cursor, pos, false);
        let pattern = self.pattern(pat)?;
        let mut slots = vec![];
        self.row_slots(pat, &mut slots);
        let row = self.source_block(body, &unit())?;
        let end = self.val(Op::Brk { depth: 0 }, unit(), pos, &[]);
        let advance = self.val(Op::AdvanceRow { pattern, slots }, unit(), pos, &[read, row, end]);
        let looping = self.val(Op::Loop, unit(), pos, &[advance]);
        Ok(self.scope(cursor, open, looping, pos, false))
    }

    fn iteration(&mut self, pat: &ast::Pattern, iter: &Expr, body: &ast::Block, pos: Pos) -> Result<usize, String> {
        if let ExprKind::Binary {
            op: ast::BinOp::Range,
            left,
            right,
        } = &iter.kind
        {
            let start = self.expr(left, false)?;
            let end = self.expr(right, false)?;
            let cursor = self.slot("index", self.nodes[start].ty.clone(), Mode::Inout);
            let stop = self.slot("end", cursor.ty.clone(), Mode::Val);
            let current = self.local(&cursor, pos, false);
            let bound = self.local(&stop, pos, false);
            let test = self.val(Op::Binary { name: "lt".into() }, prim("bool"), pos, &[current, bound]);
            let variable = self.variable(pat)?;
            let value = variable.as_ref().map(|_| self.local(&cursor, pos, false));
            let inc = self.increment(&cursor, pos);
            let run = self.source_block(body, &unit())?;
            let run = self.val(Op::Block, unit(), pos, &[inc, run]);
            let run = if let Some((slot, value)) = variable.zip(value) {
                self.scope(slot, value, run, pos, false)
            } else {
                run
            };
            let stop_loop = self.val(Op::Brk { depth: 0 }, unit(), pos, &[]);
            let branch = self.val(Op::Branch, unit(), pos, &[test, run, stop_loop]);
            let looping = self.val(Op::Loop, unit(), pos, &[branch]);
            let tail = self.scope(stop, end, looping, pos, false);
            return Ok(self.scope(cursor, start, tail, pos, false));
        }
        let ExprKind::Call { callee, .. } = &iter.kind else {
            if let Some(Target::Sym(id)) = self.ctx.res.refs.get(&(self.file, iter.id)) && self.ctx.sigs.registries.contains_key(id) {
                return self.scan(CursorSource::Registry { id: self.ctx.id(*id) }, &[], pat, body, pos);
            }
            let sequence = self.expr(iter, true)?;
            return self.scan(CursorSource::Sequence, &[sequence], pat, body, pos);
        };
        // 其余的调用得到一个数组，照样逐项走。
        let Some(name) = self.ctx.res.intrinsic_name(self.file, callee) else {
            let sequence = self.expr(iter, true)?;
            return self.scan(CursorSource::Sequence, &[sequence], pat, body, pos);
        };
        let args = crate::framework::arguments(iter);
        if name == "pairs" || (crate::framework::query(name).is_some() && (!matches!(pat, ast::Pattern::Tuple(items) if items.iter().all(|item| matches!(item, ast::Pattern::Bind(_) | ast::Pattern::Wildcard))) || args.iter().any(|arg| matches!(arg.value.kind, ExprKind::Try(_) | ExprKind::Unary { op: ast::UnOp::Not, .. })))) {
            let args = if name == "pairs" { crate::framework::arguments(&args[0].value) } else { args };
            let terms = args.iter().map(|arg| {
                let (expr, term) = match &arg.value.kind {
                    ExprKind::Unary { op: ast::UnOp::Place, operand } => (&**operand, QueryTerm::Write),
                    ExprKind::Unary { op: ast::UnOp::Not, operand } => (&**operand, QueryTerm::Without),
                    ExprKind::Try(inner) => (&**inner, QueryTerm::Optional),
                    _ => (&arg.value, QueryTerm::Read),
                };
                let Target::Sym(id) = self.ctx.res.refs[&(self.file, expr.id)] else { unreachable!() };
                (self.ctx.id(id), term)
            }).collect();
            return self.scan(CursorSource::Rows { terms, pairs: name == "pairs" }, &[], pat, body, pos);
        }
        if crate::framework::query(name).is_some() {
            let ast::Pattern::Tuple(items) = pat else {
                return Err("查询行需要元组".into());
            };
            let mut components = vec![];
            for arg in args {
                let expr = match &arg.value.kind {
                    ExprKind::Unary {
                        op: ast::UnOp::Place,
                        operand,
                    } => operand,
                    _ => &arg.value,
                };
                let Some(Target::Sym(id)) = self.ctx.res.refs.get(&(self.file, expr.id)) else {
                    return Err("格式 1 的查询只描述必需组件".into());
                };
                components.push(self.ctx.id(*id));
            }
            let open = self.val(
                Op::Query {
                    required: components.clone(),
                },
                prim("cursor"),
                iter.pos,
                &[],
            );
            let cursor = self.slot("cursor", prim("cursor"), Mode::Val);
            let current = self.local(&cursor, pos, false);
            let optional = app(prim("optional"), prim("entity"));
            let advance = self.val(Op::Advance, optional.clone(), pos, &[current]);
            let row = self.slot("row", optional, Mode::Val);
            let mut slots = vec![];
            for (index, item) in items.iter().enumerate() {
                if let Some(mut slot) = self.variable(item)? {
                    let entity = self.inside(&row, prim("entity"), pos);
                    let value = if index == 0 {
                        entity
                    } else {
                        if slot.mode != Mode::Inout {
                            slot.mode = Mode::Ref
                        }
                        self.node(
                            Op::Component {
                                id: components[index - 1].clone(),
                            },
                            slot.ty.clone(),
                            Access::Write,
                            pos,
                            &[entity],
                        )
                    };
                    slots.push((slot, value, index != 0));
                }
            }
            let mut run = self.source_block(body, &unit())?;
            for (slot, value, alias) in slots.into_iter().rev() {
                run = self.scope(slot, value, run, pos, alias);
            }
            let done = self.val(Op::Brk { depth: 0 }, unit(), pos, &[]);
            let subject = self.local(&row, pos, false);
            let branch = self.optional_branch(subject, done, run, unit(), pos);
            let row = self.scope(row, advance, branch, pos, false);
            let looping = self.val(Op::Loop, unit(), pos, &[row]);
            return Ok(self.scope(cursor, open, looping, pos, false));
        }
        if name == "inputs" {
            let Target::Sym(id) = self.ctx.res.refs[&(self.file, args[0].value.id)] else { unreachable!() };
            return self.scan(CursorSource::Inputs { id: self.ctx.id(id) }, &[], pat, body, pos);
        }
        if name == "events" {
            let Target::Sym(event) = self.ctx.res.refs[&(self.file, args[0].value.id)] else {
                unreachable!()
            };
            let element = Ty::Named { id: self.ctx.id(event) };
            let array = app(prim("array"), element.clone());
            let events = self.val(
                Op::Events {
                    event_type: self.ctx.id(event),
                },
                array.clone(),
                iter.pos,
                &[],
            );
            let table = self.slot("events", array, Mode::Val);
            let zero = self.val(Op::Lit { v: json!(0) }, prim("i32"), pos, &[]);
            let cursor = self.slot("index", prim("i32"), Mode::Inout);
            let base = self.local(&table, pos, true);
            let index = self.local(&cursor, pos, false);
            let item = self.node(Op::Index, element.clone(), Access::Read, pos, &[base, index]);
            let ty = app(prim("optional"), element.clone());
            let probe = self.val(Op::Load, ty.clone(), pos, &[item]);
            self.nodes[probe].edges[0].r#use = Use::Probe;
            let row = self.slot("row", ty, Mode::Val);
            let var = self.variable(pat)?;
            let inc = self.increment(&cursor, pos);
            let run = self.source_block(body, &unit())?;
            let run = if let Some(slot) = var {
                let value = self.inside(&row, element, pos);
                self.scope(slot, value, run, pos, false)
            } else {
                run
            };
            let run = self.val(Op::Block, unit(), pos, &[inc, run]);
            let subject = self.local(&row, pos, false);
            let done = self.val(Op::Brk { depth: 0 }, unit(), pos, &[]);
            let branch = self.optional_branch(subject, done, run, unit(), pos);
            let body = self.scope(row, probe, branch, pos, false);
            let looping = self.val(Op::Loop, unit(), pos, &[body]);
            let loop_scope = self.scope(cursor, zero, looping, pos, false);
            return Ok(self.scope(table, events, loop_scope, pos, false));
        }
        Err(format!("遍历 `{name}` 尚未发射"))
    }
    fn pattern(&mut self, pattern: &ast::Pattern) -> Result<Pattern, String> {
        Ok(match pattern {
            ast::Pattern::Wildcard => Pattern::Any,
            ast::Pattern::Literal(expr) => Pattern::Literal {
                value: self.ctx.literal(self.file, expr)?,
            },
            ast::Pattern::Bind(binder) => {
                let slot = format!("{}@{}", binder.name, binder.id.0);
                self.locals.insert(self.ctx.res.binders[&(self.file, binder.id)], slot.clone());
                Pattern::Bind { slot }
            }
            ast::Pattern::Tuple(items) => Pattern::Tuple {
                items: items.iter().map(|item| self.pattern(item)).collect::<Result<_, _>>()?,
            },
            ast::Pattern::Variant { id, args, .. } => {
                let Target::Variant(_, name) = &self.ctx.res.refs[&(self.file, *id)] else {
                    unreachable!()
                };
                Pattern::Tag {
                    name: name.clone(),
                    payload: args.iter().map(|item| self.pattern(item)).collect::<Result<_, _>>()?,
                }
            }
        })
    }
    fn checks(&mut self, conds: &[ast::Cond]) -> Result<(Vec<Condition>, Vec<usize>), String> {
        let mut checks = vec![];
        let mut kids = vec![];
        for cond in conds {
            let (check, child) = match cond {
                ast::Cond::Test(expr) => (Condition::Test, self.expr(expr, false)?),
                ast::Cond::Let { pattern, value } => {
                    let child = self.expr(value, false)?;
                    (Condition::Present { pattern: self.pattern(pattern)? }, child)
                }
                ast::Cond::Alias { binder, place } => {
                    let inner = match &place.kind { ExprKind::Try(inner) => &**inner, _ => place };
                    let child = self.expr(inner, true)?;
                    let local = self.ctx.res.binders[&(self.file, binder.id)];
                    let slot = Slot { key: format!("{}@{}", binder.name, binder.id.0), ty: self.nodes[child].ty.clone(),
                        mode: if self.nodes[child].access == Access::Write { Mode::Inout } else { Mode::Ref }, default_root: None };
                    self.locals.insert(local, slot.key.clone());
                    (Condition::Probe { slot }, child)
                }
            };
            checks.push(check);
            kids.push(child);
        }
        Ok((checks, kids))
    }
    fn node(&mut self, op: Op, ty: Ty, access: Access, pos: Pos, children: &[usize]) -> usize {
        let index = self.nodes.len();
        let edges = children
            .iter()
            .map(|&child| Edge {
                child: self.nodes[child].key.clone(),
                r#use: if self.nodes[child].access == Access::Value {
                    Use::Read
                } else {
                    Use::Forward
                },
            })
            .collect();
        let tick = match op {
            Op::Apply { .. } | Op::CallFn => Some(Tick::Call),
            Op::Next { .. } => Some(Tick::Next),
            Op::Loop => Some(Tick::Back),
            Op::Spawn => Some(Tick::Spawn),
            Op::Start { .. } => Some(Tick::Start),
            _ => None,
        };
        self.nodes.push(Node {
            named: false,
            key: (self.offset + index + 1).to_string(),
            op,
            ty,
            access,
            edges,
            site: Source {
                pkg: self.pkg.clone(),
                file: self.ctx.program.files[self.file].0.clone(),
                line: pos.line.into(),
                column: pos.col.into(),
            },
            tick,
        });
        index
    }
    fn val(&mut self, op: Op, ty: Ty, pos: Pos, children: &[usize]) -> usize {
        self.node(op, ty, Access::Value, pos, children)
    }
    /// 从刚算出来的值里取一部分：先给整个值一个只活在这里的名字，再从那里读。
    fn part_of(&mut self, base: usize, owner: crate::ast::NodeId, op: Op, ty: Ty, pos: Pos, rest: &[usize]) -> usize {
        let slot = Slot { key: format!("record${}", owner.0), ty: self.nodes[base].ty.clone(), mode: Mode::Val, default_root: None };
        let root = self.node(Op::LocalPos { slot: slot.key.clone() }, slot.ty.clone(), Access::Read, pos, &[]);
        let kids: Vec<_> = [root].into_iter().chain(rest.iter().copied()).collect();
        let part = self.node(op, ty.clone(), Access::Read, pos, &kids);
        let value = self.val(Op::Load, ty.clone(), pos, &[part]);
        self.val(Op::Bind { slot }, ty, pos, &[base, value])
    }
    fn empty(&mut self, pos: Pos) -> usize {
        self.val(Op::Block, unit(), pos, &[])
    }
    /// 表达式是表时的键类型。
    fn key_type(&self, base: &Expr) -> Option<Ty> {
        match self.ctx.checked.types.get(&(self.file, base.id)) {
            Some(Type::Map(key, _) | Type::OrderedMap(key, _)) => Some(self.ctx.ty(key)),
            _ => None,
        }
    }
    fn lift(&mut self, index: usize, want: &Ty, pos: Pos) -> usize {
        if *want == app(prim("optional"), self.nodes[index].ty.clone()) {
            self.val(Op::Lift, want.clone(), pos, &[index])
        } else {
            index
        }
    }

    // 递归下降只携带子节点和索引。连续运算时不为每一层保留构造
    // 调用计划、闭包和记录所需的临时值，也不改变结合次序或子句锚点。
    fn expr(&mut self, expr: &Expr, place: bool) -> Result<usize, String> {
        use ExprKind::*;
        let pos = expr.pos;
        let index = match &expr.kind {
            Int(_) | Decimal(_) | Bool(_) | Str(_) => self.literal_expr(expr)?,
            Binary { op, left, right } => {
                let left = self.expr(left, false)?;
                let right = self.expr(right, false)?;
                self.binary(expr, *op, left, right)
            }
            Unary { op: ast::UnOp::Place, operand } => return self.expr(operand, true),
            Unary { op: ast::UnOp::Move, operand } if place => return self.expr(operand, true),
            Block(body) => {
                let ty = self.ctx.ty(&self.ctx.checked.types[&(self.file, expr.id)]);
                return self.source_block(body, &ty);
            }
            Array(_) | Tuple(_) | Record { .. } | Update { .. } => self.aggregate_expr(expr)?,
            Call { .. } => self.call_expr(expr)?,
            Lambda { .. } | Define(_) => self.definition_expr(expr)?,
            If { .. } | Match { .. } => self.selection_expr(expr)?,
            // 最小负整数的绝对值不一定能表示，类型检查后直接发射有符号字面量。
            Unary { .. } if self.ctx.checked.literals.contains_key(&(self.file, expr.id)) =>
                self.literal_expr(expr)?,
            Unary { .. } | Force(_) | Try(_) | Labeled { .. } => self.unary_expr(expr, place)?,
            _ => self.value_node(expr, place)?,
        };
        // 读取临时记录的字段会生成内部 Bind。为选中的值保留单独的整式，
        // 不把补丁误作选中了引入局部变量的语句。
        let index = if matches!(&self.nodes[index].op, Op::Bind { .. }) && self.ctx.value_sites.contains(&(self.file, expr.id)) {
            self.val(Op::Block, self.nodes[index].ty.clone(), pos, &[index])
        } else if !place && self.nodes[index].access != Access::Value {
            self.nodes[index].key = format!("e{}", expr.id.0);
            let load = self.val(Op::Load, self.nodes[index].ty.clone(), pos, &[index]);
            self.nodes[load].key = format!("e{}$read", expr.id.0);
            load
        } else {
            index
        };
        if !matches!(expr.kind, Labeled { .. }) && self.nodes[index].key.bytes().all(|byte| byte.is_ascii_digit()) {
            self.nodes[index].key = format!("e{}", expr.id.0);
        }
        for whole in [false, true] {
            self.ctx.keys
                .borrow_mut()
                .insert((self.file, expr.id, whole), (self.nodes[index].key.clone(), self.clause.clone()));
        }
        // 裸调用在结构化编辑中也可按 eN$expr 选择。未被选择时保留原图编号。
        if self.ctx.whole_calls.contains(&(self.file, expr.id)) && self.has_call_stage(index) {
            return Ok(self.call_expression(index, expr, pos));
        }
        Ok(index)
    }

    fn has_call_stage(&self, index: usize) -> bool {
        matches!(self.nodes[index].op, Op::Apply { .. }) ||
            self.ctx.calls != CallEncoding::SingleCallback && self.nodes[index].op == Op::CallFn
    }

    /// 排队是求好实参后的操作。标记和整式通知可以在其外面再包一层，
    /// 所以只能把实际的施用改成排队，不能改写外层块。
    fn enqueue(&mut self, call: &Expr, delay: Option<usize>) -> Result<usize, String> {
        let outer = self.expr(call, false)?;
        let index = match &self.nodes[outer].op {
            Op::Apply { .. } => outer,
            Op::Block => {
                let [edge] = self.nodes[outer].edges.as_slice() else { return Err("排队表达式缺少唯一调用".into()) };
                self.nodes[..outer].iter().rposition(|n| n.key == edge.child).ok_or("排队调用缺失")?
            }
            _ => return Err("排队需要任务或动作调用".into()),
        };
        let Op::Apply { plan } = self.nodes[index].op.clone() else { return Err("排队需要任务或动作调用".into()) };
        if let Some(delay) = delay {
            let delay = self.nodes[delay].key.clone();
            let node = &mut self.nodes[index];
            node.op = Op::Schedule { plan };
            node.tick = None;
            node.edges.insert(0, Edge { child: delay, r#use: Use::Read });
        } else {
            self.nodes[index].op = Op::Start { plan };
            self.nodes[index].tick = Some(Tick::Start);
        }
        Ok(outer)
    }

    fn call_expression(&mut self, child: usize, expr: &Expr, pos: Pos) -> usize {
        let outer = self.val(Op::Block, self.nodes[child].ty.clone(), pos, &[child]);
        self.nodes[outer].key = format!("{}$expr", self.nodes[child].key);
        self.nodes[outer].named = self.nodes[child].named;
        self.ctx.keys.borrow_mut().insert((self.file, expr.id, true), (self.nodes[outer].key.clone(), self.clause.clone()));
        outer
    }

    fn expr_access(&self, expr: &Expr) -> Access {
        match self.ctx.checked.access.get(&(self.file, expr.id)) {
            Some(check::Access::Read) => Access::Read,
            Some(check::Access::Write) => Access::Write,
            _ => Access::Value,
        }
    }

    fn literal_expr(&mut self, expr: &Expr) -> Result<usize, String> {
        let value = self.ctx.literal(self.file, expr)?;
        let ty = self.ctx.ty(&self.ctx.checked.types[&(self.file, expr.id)]);
        Ok(self.val(Op::Lit { v: value }, ty, expr.pos, &[]))
    }

    fn binary(&mut self, expr: &Expr, op: ast::BinOp, left: usize, right: usize) -> usize {
        let pos = expr.pos;
        let ty = self.ctx.ty(&self.ctx.checked.types[&(self.file, expr.id)]);
        match op {
            ast::BinOp::Or | ast::BinOp::And => {
                let or = matches!(op, ast::BinOp::Or);
                let literal = self.val(Op::Lit { v: json!(or) }, ty.clone(), pos, &[]);
                self.val(
                    Op::Branch,
                    ty,
                    pos,
                    if or { [left, literal, right] } else { [left, right, literal] }.as_slice(),
                )
            }
            ast::BinOp::Else => {
                let slot = self.slot("optional", self.nodes[left].ty.clone(), Mode::Val);
                let present = self.inside(&slot, ty.clone(), pos);
                let subject = self.local(&slot, pos, false);
                let branch = self.optional_branch(subject, right, present, ty, pos);
                self.scope(slot, left, branch, pos, false)
            }
            _ => self.val(
                Op::Binary {
                    name: format!("{op:?}").to_lowercase(),
                },
                ty,
                pos,
                &[left, right],
            ),
        }
    }

    fn unsupported_expr(pos: Pos) -> String {
        format!("{}:{} 的表达式尚未实现核心形发射", pos.line, pos.col)
    }

    fn value_node(&mut self, expr: &Expr, place: bool) -> Result<usize, String> {
        use ExprKind::*;
        let ctx = self.ctx;
        let key = (self.file, expr.id);
        let pos = expr.pos;
        let ty = ctx.checked.types.get(&key).map(|ty| ctx.ty(ty));
        let access = self.expr_access(expr);
        let target = ctx.res.refs.get(&key);
        let index = match &expr.kind {
            Name(_) | Field { .. } if matches!(&ty, Some(Ty::Fn(_)))
                && matches!(target, Some(Target::Sym(id) | Target::Method(id)) if ctx.res.symbols[id.0].kind == crate::resolve::SymKind::Routine) => {
                let Some(Target::Sym(id) | Target::Method(id)) = target else { unreachable!() };
                self.val(Op::MakeFn { target: ctx.id(*id) }, ty.unwrap(), pos, &[])
            }
            // 源码运行器的 todo 只可故障退出。实例检查需要保留这条
            // 不再返回的路径，但不会把它作为可发布的匹配失败发射。
            Name(name) if ctx.instance_check && name == "todo" && target == Some(&Target::Intrinsic) =>
                self.val(Op::Miss, ty.unwrap(), pos, &[]),
            Name(name) if target == Some(&Target::ConstGeneric) => self.val(
                Op::ConstParam { name: name.clone() }, ty.unwrap(), pos, &[],
            ),
            None => self.val(
                Op::Construct {
                    form: "none".into(),
                    names: vec![],
                },
                ty.unwrap(),
                pos,
                &[],
            ),
            Name(_) | Field { .. } if matches!(target, Some(Target::Sym(_))) && ty.is_some() => {
                let Some(Target::Sym(sym)) = target else { unreachable!() };
                if ctx.sigs.consts.contains_key(sym) {
                    self.val(Op::Constant { id: ctx.id(*sym) }, ty.unwrap(), pos, &[])
                } else {
                    let argument = ctx.checked.state_args.get(&(self.file, expr.id)).map(|ty| ctx.ty(ty));
                    self.node(Op::Resource { id: ctx.id(*sym), argument }, ty.unwrap(), access, pos, &[])
                }
            }
            Name(_) | Field { .. } if matches!(target, Some(Target::Variant(..))) => {
                let Some(Target::Variant(_, tag)) = target else { unreachable!() };
                self.val(
                    Op::Construct {
                        form: "variant".into(),
                        names: vec![tag.clone()],
                    },
                    ty.unwrap(),
                    pos,
                    &[],
                )
            }
            Field { .. } if matches!(target, Some(Target::Entry(..))) => {
                let Some(Target::Entry(registry, key)) = target else { unreachable!() };
                self.val(Op::EntryId { registry: ctx.id(*registry), key: key.clone() }, ty.unwrap(), pos, &[])
            }
            Field { base, name } if name == "name" && matches!(ctx.checked.types.get(&(self.file, base.id)), Some(Type::Id(_))) => {
                let id = self.expr(base, false)?;
                self.val(Op::EntryName, prim("text"), pos, &[id])
            }
            Field { .. } if matches!(target, Some(Target::Host(_))) => {
                let Some(Target::Host(name)) = target else { unreachable!() };
                let slot = format!("host.{}", self.hosts[name]);
                if place {
                    self.node(Op::LocalPos { slot }, ty.unwrap(), access, pos, &[])
                } else {
                    self.val(Op::Local { slot }, ty.unwrap(), pos, &[])
                }
            }
            Name(_) if matches!(target, Some(Target::Local(_))) => {
                let Some(Target::Local(local)) = target else { unreachable!() };
                let slot = self.locals[local].clone();
                if place {
                    self.node(Op::LocalPos { slot }, ty.unwrap(), access, pos, &[])
                } else {
                    self.val(Op::Local { slot }, ty.unwrap(), pos, &[])
                }
            }
            Field { base, name } => {
                let base = self.expr(base, true)?;
                if self.nodes[base].access == Access::Value {
                    self.part_of(base, expr.id, Op::Field { name: name.clone() }, ty.unwrap(), pos, &[])
                } else {
                    self.node(Op::Field { name: name.clone() }, ty.unwrap(), access, pos, &[base])
                }
            }
            Index { base, index } => {
                let (base, index) = ctx.checked.index(self.file, base, index);
                if let Some(Target::Sym(registry)) = ctx.res.refs.get(&(self.file, base.id))
                    && ctx.sigs.registries.contains_key(registry)
                {
                    let key = if let Some(Target::Entry(_, name)) = ctx.res.refs.get(&(self.file, index.id)) {
                        self.val(Op::Lit { v: json!(name) }, prim("text"), index.pos, &[])
                    } else {
                        self.expr(index, false)?
                    };
                    self.val(Op::RegistryGet { id: ctx.id(*registry) }, ty.unwrap(), pos, &[key])
                } else if let Some((key, component)) = ctx.checked.column(self.file, expr) {
                    let entity = self.expr(key, false)?;
                    self.node(Op::Component { id: ctx.id(component) }, ty.unwrap(), access, pos, &[entity])
                } else {
                    let key = self.key_type(base);
                    let base = self.expr(base, true)?;
                    let at = index.pos;
                    let mut index = self.expr(index, false)?;
                    if let Some(key) = key { index = self.lift(index, &key, at); }
                    if self.nodes[base].access == Access::Value {
                        self.part_of(base, expr.id, Op::Index, ty.unwrap(), pos, &[index])
                    } else {
                        self.node(Op::Index, ty.unwrap(), access, pos, &[base, index])
                    }
                }
            }
            _ => return Err(Self::unsupported_expr(pos)),
        };
        Ok(index)
    }

    fn aggregate_expr(&mut self, expr: &Expr) -> Result<usize, String> {
        use ExprKind::*;
        let ctx = self.ctx;
        let key = (self.file, expr.id);
        let pos = expr.pos;
        let ty = ctx.checked.types.get(&key).map(|ty| ctx.ty(ty));
        let index = match &expr.kind {
            Array(items) | Tuple(items) => {
                let form = if matches!(expr.kind, Array(_)) { "array" } else { "tuple" };
                let mut kids = vec![];
                for (index, item) in items.iter().enumerate() {
                    let value = self.expr(item, false)?;
                    let element = match &ctx.checked.types[&key] {
                        Type::Tuple(types) => &types[index],
                        Type::Array(element) | Type::FixedArray(element, _) => element,
                        _ => unreachable!(),
                    };
                    kids.push(self.lift(value, &ctx.ty(element), item.pos));
                }
                self.val(
                    Op::Construct {
                        form: form.into(),
                        names: vec![],
                    },
                    ty.unwrap(),
                    pos,
                    &kids,
                )
            }
            Record { fields, .. } => {
                let Type::Record(id) = ctx.checked.types[&key] else { unreachable!() };
                let mut kids = vec![];
                for (name, expr) in fields {
                    let child = self.expr(expr, false)?;
                    let field = ctx.sigs.fields[&id].iter().find(|field| &field.name == name).unwrap();
                    kids.push(self.lift(child, &ctx.ty(&field.ty), expr.pos));
                }
                self.val(
                    Op::Construct {
                        form: "record".into(),
                        names: fields.iter().map(|(name, _)| name.clone()).collect(),
                    },
                    ty.unwrap(),
                    pos,
                    &kids,
                )
            }
            Update { base, fields } => {
                let init = self.expr(base, false)?;
                if fields.is_empty() {
                    init
                } else {
                    let Type::Record(id) = ctx.checked.types[&key] else { unreachable!() };
                    let ty = ty.unwrap();
                    let slot = self.slot("update", ty.clone(), Mode::Inout);
                    let mut kids = vec![];
                    for (name, expr) in fields {
                        let val = self.expr(expr, false)?;
                        let field = ctx.sigs.fields[&id].iter().find(|field| &field.name == name).unwrap();
                        let field_ty = ctx.ty(&field.ty);
                        let val = self.lift(val, &field_ty, expr.pos);
                        let root = self.local(&slot, expr.pos, true);
                        let target = self.node(Op::Field { name: name.clone() }, field_ty, Access::Write, expr.pos, &[root]);
                        kids.push(self.val(Op::Store, unit(), expr.pos, &[target, val]));
                    }
                    kids.push(self.local(&slot, pos, false));
                    let block = self.val(Op::Block, ty, pos, &kids);
                    self.scope(slot, init, block, pos, false)
                }
            }
            _ => return Err(Self::unsupported_expr(pos)),
        };
        Ok(index)
    }

    fn unary_expr(&mut self, expr: &Expr, place: bool) -> Result<usize, String> {
        use ExprKind::*;
        let ctx = self.ctx;
        let key = (self.file, expr.id);
        let pos = expr.pos;
        let ty = ctx.checked.types.get(&key).map(|ty| ctx.ty(ty));
        let access = self.expr_access(expr);
        let index = match &expr.kind {
            Labeled { label, inner } => {
                let child = self.expr(inner, place)?;
                self.nodes[child].key = label.clone();
                self.nodes[child].named = true;
                ctx.keys.borrow_mut().insert((self.file, inner.id, false), (label.clone(), self.clause.clone()));
                if self.has_call_stage(child) {
                    self.call_expression(child, inner, pos)
                } else {
                    ctx.keys.borrow_mut().insert((self.file, inner.id, true), (label.clone(), self.clause.clone()));
                    child
                }
            }
            Unary { op: ast::UnOp::Move, operand } => {
                let source = self.expr(operand, true)?;
                let load = self.val(Op::Load, ty.unwrap(), pos, &[source]);
                self.nodes[load].edges[0].r#use = Use::Consume;
                load
            }
            Unary {
                op: ast::UnOp::Neg,
                operand,
            } => {
                let ty = ty.unwrap();
                let zero = self.val(Op::Lit { v: json!(0) }, ty.clone(), pos, &[]);
                let value = self.expr(operand, false)?;
                self.val(Op::Binary { name: "sub".into() }, ty, pos, &[zero, value])
            }
            Unary { op: ast::UnOp::Not, operand } => {
                let test = self.expr(operand, false)?;
                let yes = self.val(Op::Lit { v: json!(false) }, prim("bool"), pos, &[]);
                let no = self.val(Op::Lit { v: json!(true) }, prim("bool"), pos, &[]);
                self.val(Op::Branch, prim("bool"), pos, &[test, yes, no])
            }
            Force(inner) => {
                let src = self.expr(inner, true)?;
                self.node(Op::Inside, ty.unwrap(), access, pos, &[src])
            }
            Try(inner) if matches!(ctx.res.refs.get(&(self.file, inner.id)), Some(Target::MissingEntry(_))) =>
                self.val(Op::Construct { form: "none".into(), names: vec![] }, ty.unwrap(), pos, &[]),
            Try(inner) if matches!(ctx.res.refs.get(&(self.file, inner.id)), Some(Target::Entry(..))) => {
                let entry = self.expr(inner, false)?;
                self.val(Op::Lift, ty.unwrap(), pos, &[entry])
            }
            Try(inner) if ctx.checked.propagations.contains_key(&key) => {
                // 用普通匹配和词法 return 表达。错误臂绑定原始和类型值，避免重建负载和丢失新增变体。
                let source = self.expr(inner, false)?;
                let ty = ty.unwrap();
                let success = self.slot("ok", ty.clone(), Mode::Val);
                let failure = self.slot("failure", self.nodes[source].ty.clone(), Mode::Val);
                let plain = self.local(&success, pos, false);
                let error = self.local(&failure, pos, false);
                let returned = self.val(Op::Ret, failure.ty, pos, &[error]);
                let missed = self.val(Op::Miss, ty.clone(), pos, &[]);
                let patterns = vec![
                    Pattern::Tag { name: "Ok".into(), payload: vec![Pattern::Bind { slot: success.key }] },
                    Pattern::Bind { slot: failure.key },
                ];
                self.val(Op::MatchOn { patterns }, ty, pos, &[source, plain, returned, missed])
            }
            Try(inner) => {
                let src = self.expr(inner, true)?;
                let load = self.val(Op::Load, ty.unwrap(), pos, &[src]);
                self.nodes[load].edges[0].r#use = Use::Probe;
                load
            }
            _ => return Err(Self::unsupported_expr(pos)),
        };
        Ok(index)
    }

    fn definition_expr(&mut self, expr: &Expr) -> Result<usize, String> {
        use ExprKind::*;
        let ctx = self.ctx;
        let key = (self.file, expr.id);
        let pos = expr.pos;
        let ty = ctx.checked.types.get(&key).map(|ty| ctx.ty(ty));
        let index = match &expr.kind {
            Define(define) => self.register_value(define)?,
            Lambda { params, body, .. } => {
                let target = ctx.res.lambda_ids[&key].clone();
                let Type::Function { params: signature, result, sim, .. } = &ctx.checked.types[&key] else { unreachable!() };
                let result = ctx.ty(result);
                let mut derived = ctx.tree(self.file, result.clone());
                let mut api = interface(result.clone());
                let mut kids = vec![];
                for (index, local) in ctx.res.lambda_captures[&key].iter().enumerate() {
                    let capture_ty = ctx.ty(&ctx.checked.locals[local].0);
                    let capture = format!("capture{index}");
                    kids.push(self.val(Op::Local { slot: self.locals[local].clone() }, capture_ty.clone(), pos, &[]));
                    derived.locals.insert(*local, capture.clone());
                    api.captures.push(Slot { key: capture, ty: capture_ty, mode: Mode::Val, default_root: Option::None });
                }
                for (param, (passing, param_ty)) in params.iter().zip(signature) {
                    let name = if api.captures.iter().any(|slot| slot.key == param.binder.name) {
                        format!("{}@{}", param.binder.name, param.binder.id.0)
                    } else {
                        param.binder.name.clone()
                    };
                    derived.locals.insert(ctx.res.binders[&(self.file, param.binder.id)], name.clone());
                    api.params.push(Slot { key: name, ty: ctx.ty(param_ty), mode: mode(*passing), default_root: Option::None });
                }
                let root = derived.source_block(body, &result)?;
                ctx.names.borrow_mut().extend(derived.locals);
                let generics = ctx.sigs.routines.get(&ctx.res.lambda_owners[&key]).map_or_else(Vec::new, |owner| {
                    core_generics(ctx.res, &owner.generics, &owner.const_generics, &owner.bounds)
                });
                let declaration = Decl {
                    extern_record: Option::None,
                    standard_effects: Option::None,
                    id: target.clone(), kind: Kind::Function, api, was: Option::None, private: false,
                    body: Some(Body { root: derived.nodes[root].key.clone(), nodes: derived.nodes }),
                    effects: Effects { read: *sim, write: *sim, suspend: false, external: Some(*sim) },
                    transient: false, nosuspend: true, default_nodes: vec![], generics, assoc: Option::None, implementation: Option::None,
                    members: vec![], initial: Option::None, stage: Option::None, after: vec![],
                };
                let mut declarations = ctx.derived.borrow_mut();
                if !declarations.iter().any(|decl| decl.id == target) { declarations.push(declaration); }
                self.val(Op::MakeFn { target }, ty.unwrap(), pos, &kids)
            }
            _ => return Err(Self::unsupported_expr(pos)),
        };
        Ok(index)
    }

    fn call_expr(&mut self, expr: &Expr) -> Result<usize, String> {
        use ExprKind::*;
        let ctx = self.ctx;
        let key = (self.file, expr.id);
        let pos = expr.pos;
        let ty = ctx.checked.types.get(&key).map(|ty| ctx.ty(ty));
        let index = match &expr.kind {
            Call { callee, args, .. } if matches!(ctx.checked.types.get(&(self.file, callee.id)), Some(Type::Function { .. })) => {
                let Type::Function { params, .. } = &ctx.checked.types[&(self.file, callee.id)] else { unreachable!() };
                let mut kids = vec![self.expr(callee, false)?];
                for (arg, (passing, param)) in args.iter().zip(params) {
                    let value = self.expr(&arg.value, matches!(passing, ast::Mode::Ref | ast::Mode::Inout))?;
                    kids.push(self.lift(value, &ctx.ty(param), arg.value.pos));
                }
                self.val(Op::CallFn, ty.unwrap(), pos, &kids)
            }
            Call { callee, args, .. } if matches!(&callee.kind, Field { base, name } if name == "insert"
                && matches!(ctx.checked.types.get(&(self.file, base.id)), Some(Type::Map(..) | Type::OrderedMap(..)))) => {
                let Field { base, .. } = &callee.kind else { unreachable!() };
                let (Type::Map(key, item) | Type::OrderedMap(key, item)) = &ctx.checked.types[&(self.file, base.id)] else { unreachable!() };
                let table = self.expr(base, true)?;
                let key_value = self.expr(&args[0].value, false)?;
                let key_value = self.lift(key_value, &ctx.ty(key), args[0].value.pos);
                let item_value = self.expr(&args[1].value, false)?;
                let item_value = self.lift(item_value, &ctx.ty(item), args[1].value.pos);
                self.val(Op::InsertKey, prim("bool"), pos, &[table, key_value, item_value])
            }
            Call { callee, .. } if matches!(&callee.kind, Field { name, .. } if name == "clone") && !ctx.checked.calls.contains_key(&key) => {
                let Field { base, .. } = &callee.kind else { unreachable!() };
                let value = self.expr(base, false)?;
                self.val(Op::Block, ty.unwrap(), pos, &[value])
            }
            Call { callee, args, .. } if matches!(ctx.res.refs.get(&(self.file, callee.id)), Some(Target::Variant(..))) => {
                let Target::Variant(owner, name) = &ctx.res.refs[&(self.file, callee.id)] else { unreachable!() };
                let payload = &ctx.sigs.variants[owner].iter().find(|variant| &variant.name == name).unwrap().payload;
                let mut kids = vec![];
                for (arg, target) in args.iter().zip(payload) {
                    let child = self.expr(&arg.value, false)?;
                    kids.push(self.lift(child, &ctx.ty(target), arg.value.pos));
                }
                self.val(Op::Construct { form: "variant".into(), names: vec![name.clone()] }, ty.unwrap(), pos, &kids)
            }
            Call { callee, args, .. } if ctx.res.refs.get(&(self.file, callee.id)) == Some(&Target::Next) => {
                let params = ctx.checked.next_slots[&key].iter().map(|&index| self.params[index].clone()).collect::<Vec<_>>();
                let mut children = vec![];
                for (arg, slot) in args.iter().zip(&params) {
                    let child = self.expr(&arg.value, slot.mode != Mode::Val)?;
                    children.push(self.lift(child, &slot.ty, pos))
                }
                let next = self.val(
                    Op::Next {
                        replace: params.iter().map(|slot| slot.key.clone()).collect(),
                    },
                    ty.unwrap(),
                    pos,
                    &children,
                );
                for (edge, slot) in self.nodes[next].edges.iter_mut().zip(&params) {
                    if slot.mode == Mode::Own { edge.r#use = Use::Consume; }
                }
                next
            }
            Call { callee, args, .. } if let Some(name) = ctx.res.intrinsic_name(self.file, callee) => {
                match (name.as_str(), args.as_slice()) {
                    ("Map" | "OrderedMap" | "Set" | "Array", []) => self.val(Op::Construct { form: name.to_ascii_lowercase(), names: vec![] }, ty.unwrap(), pos, &[]),
                    ("snapshot", []) => self.val(Op::Snapshot, ty.unwrap(), pos, &[]),
                    ("emit", [arg]) => {
                        let event = self.expr(&arg.value, false)?;
                        self.val(Op::Emit, unit(), pos, &[event])
                    }
                    ("spawn", args) => {
                        let mut slots = vec![];
                        for arg in args {
                            let item = self.expr(&arg.value, false)?;
                            let slot = self.slot("component", self.nodes[item].ty.clone(), Mode::Val);
                            slots.push((slot, item));
                        }
                        let entity = self.val(Op::Spawn, prim("entity"), pos, &[]);
                        if slots.is_empty() {
                            entity
                        } else {
                            let slot = self.slot("new", prim("entity"), Mode::Val);
                            let mut kids = vec![];
                            for (component, _) in &slots {
                                let Ty::Named { id } = &component.ty else { unreachable!() };
                                let target = self.local(&slot, pos, false);
                                let value = self.local(component, pos, false);
                                kids.push(self.val(Op::Install { id: id.clone() }, unit(), pos, &[target, value]));
                            }
                            kids.push(self.local(&slot, pos, false));
                            let result = self.val(Op::Block, prim("entity"), pos, &kids);
                            let mut result = self.scope(slot, entity, result, pos, false);
                            for (slot, item) in slots.into_iter().rev() {
                                result = self.scope(slot, item, result, pos, false)
                            }
                            result
                        }
                    }
                    ("destroy", [arg]) => {
                        let entity = self.expr(&arg.value, false)?;
                        self.val(Op::Destroy, unit(), pos, &[entity])
                    }
                    ("schedule", [action, frames]) => {
                        let delay = self.expr(&frames.value, false)?;
                        let queued = self.enqueue(&action.value, Some(delay))?;
                        // 外层 schedule 是内建求值表达式。它自己的标签不能改写动作调用的键。
                        if ctx.calls == CallEncoding::Current && (matches!(action.value.kind, Labeled { .. })
                            || ctx.checked.bindings.iter().any(|binding| binding.node == Some(expr.id)
                                && ctx.res.symbols[binding.target.0].file == self.file)) {
                            self.val(Op::Block, unit(), pos, &[queued])
                        } else { queued }
                    }
                    (_, [arg]) if crate::resolve::INTRINSIC_TYPES.contains(&name.as_str()) => {
                        let child = self.expr(&arg.value, false)?;
                        self.val(Op::Convert, ty.unwrap(), pos, &[child])
                    }
                    _ => return Err(format!("内建 `{name}` 尚未发射")),
                }
            }
            Call { callee, args, .. } if ctx.checked.calls.contains_key(&key) => {
                let checked = &ctx.checked.calls[&key];
                let mut kids = vec![];
                let mut uses = vec![];
                let receiver = checked.slots.iter().any(|slot| slot.from == check::Source::Receiver);
                let mut arg = |expr: &Expr, from| -> Result<(), String> {
                    let slot = checked.slots.iter().find(|slot| slot.from == from).unwrap();
                    let child = self.expr(expr, slot.mode != ast::Mode::Value)?;
                    kids.push(self.lift(child, &ctx.ty(&slot.ty), expr.pos));
                    uses.push(mode(slot.mode));
                    Ok(())
                };
                if receiver {
                    let Field { base, .. } = &callee.kind else { unreachable!() };
                    arg(base, check::Source::Receiver)?;
                }
                for (index, value) in args.iter().enumerate() {
                    arg(&value.value, check::Source::Arg(index))?;
                }
                let slots = checked.names
                    .iter()
                    .zip(&checked.slots)
                    .map(|(param, slot)| {
                        (
                            param.clone(),
                            match slot.from {
                                check::Source::Arg(index) => Origin::Arg { index: index as u64 },
                                check::Source::Receiver => Origin::Receiver,
                                check::Source::Default => Origin::DefaultValue,
                            },
                        )
                    })
                    .collect();
                let plan = Plan {
                    target: match &checked.method {
                        Some((iface, name, self_type)) => PlanTarget::Method { method: MethodTarget {
                            iface: ctx.id(*iface), name: name.clone(), self_type: ctx.ty(self_type),
                        } },
                        Option::None => PlanTarget::Decl(ctx.id(checked.target)),
                    },
                    types: checked.types.iter().map(|ty| ctx.ty(ty)).collect(),
                    receiver,
                    slots,
                };
                let pack = Ty::Args { slots: checked.names.iter().zip(&checked.slots).map(|(param, slot)| ArgSlot {
                    key: param.clone(), ty: ctx.ty(&slot.ty), mode: mode(slot.mode),
                }).collect() };
                let arguments = self.val(Op::Arguments { plan: plan.clone() }, pack, pos, &kids);
                for (edge, mode) in self.nodes[arguments].edges.iter_mut().zip(uses) {
                    if mode == Mode::Own {
                        edge.r#use = Use::Consume;
                    }
                }
                let result = if checked.queued && ctx.calls == CallEncoding::Current { unit() } else { ty.unwrap() };
                self.val(Op::Apply { plan }, result, pos, &[arguments])
            }
            Call { callee, .. } if let Field { base, name } = &callee.kind
                && ctx.checked.types.get(&(self.file, base.id)) == Some(&Type::Entity)
                && matches!(name.as_str(), "add" | "remove" | "has") => {
                let args = crate::framework::arguments(expr);
                let entity = self.expr(base, false)?;
                let arg = &args[0].value;
                if name == "add" {
                    let value = self.expr(arg, false)?;
                    let Ty::Named { id } = self.nodes[value].ty.clone() else {
                        unreachable!()
                    };
                    self.val(Op::Install { id }, unit(), pos, &[entity, value])
                } else {
                    let Target::Sym(id) = ctx.res.refs[&(self.file, arg.id)] else {
                        unreachable!()
                    };
                    let id = ctx.id(id);
                    if name == "has" {
                        // 只探测位置，不复制整个组件。实体或安装已失效都走失败臂。
                        let slot = self.slot("probe", Ty::Named { id: id.clone() }, Mode::Ref);
                        let place = self.node(Op::Component { id }, slot.ty.clone(), Access::Read, pos, &[entity]);
                        let yes = self.val(Op::Lit { v: json!(true) }, prim("bool"), pos, &[]);
                        let no = self.val(Op::Lit { v: json!(false) }, prim("bool"), pos, &[]);
                        let checks = vec![Condition::Probe { slot }];
                        self.val(Op::Conditions { checks }, prim("bool"), pos, &[place, yes, no])
                    } else {
                        self.val(Op::Remove { id }, unit(), pos, &[entity])
                    }
                }
            }
            _ => return Err(Self::unsupported_expr(pos)),
        };
        Ok(index)
    }

    fn selection_expr(&mut self, expr: &Expr) -> Result<usize, String> {
        use ExprKind::*;
        let ctx = self.ctx;
        let key = (self.file, expr.id);
        let pos = expr.pos;
        let ty = ctx.checked.types.get(&key).map(|ty| ctx.ty(ty));
        let index = match &expr.kind {
            Match { scrutinee, arms } => {
                let ty = ty.unwrap();
                let mut kids = vec![self.expr(scrutinee, false)?];
                let mut patterns = vec![];
                for arm in arms {
                    patterns.push(self.pattern(&arm.pattern)?);
                    let value = self.expr(&arm.body, false)?;
                    kids.push(self.lift(value, &ty, arm.body.pos));
                }
                kids.push(self.val(Op::Miss, ty.clone(), pos, &[]));
                self.val(Op::MatchOn { patterns }, ty, pos, &kids)
            }
            If { conds, then, otherwise } if matches!(conds.as_slice(), [ast::Cond::Test(_)]) => {
                let [ast::Cond::Test(test)] = conds.as_slice() else {
                    unreachable!()
                };
                let ty = ty.unwrap();
                let test = self.expr(test, false)?;
                if ty != unit() && let Some(other) = otherwise && then.stmts.last().is_some_and(|stmt| {
                    matches!(stmt.kind, StmtKind::Break | StmtKind::Continue | StmtKind::Return(_))
                }) {
                    let exit = self.source_block(then, &unit())?;
                    let pass = self.empty(pos);
                    let guard = self.val(Op::Branch, unit(), pos, &[test, exit, pass]);
                    let value = self.expr(other, false)?;
                    let value = self.lift(value, &ty, other.pos);
                    self.val(Op::Block, ty, pos, &[guard, value])
                } else {
                let yes = self.source_block(then, &ty)?;
                let no = if let Some(other) = otherwise {
                    let value = self.expr(other, false)?;
                    self.lift(value, &ty, other.pos)
                } else {
                    self.empty(pos)
                };
                self.val(Op::Branch, ty, pos, &[test, yes, no])
                }
            }
            If { conds, then, otherwise } if matches!(conds.as_slice(), [ast::Cond::Let { pattern: ast::Pattern::Bind(_) | ast::Pattern::Wildcard, .. }]) => {
                let [ast::Cond::Let { pattern, value }] = conds.as_slice() else {
                    unreachable!()
                };
                let ty = ty.unwrap();
                let init = self.expr(value, false)?;
                let subject = self.slot("optional", self.nodes[init].ty.clone(), Mode::Val);
                let Ty::App { head, arg } = &subject.ty else {
                    return Err("条件模式尚未发射".into());
                };
                if **head != prim("optional") {
                    return Err("条件模式不是可选值".into());
                }
                let slot = self.variable(pattern)?;
                let yes = self.source_block(then, &ty)?;
                let yes = if let Some(slot) = slot {
                    let value = self.inside(&subject, *arg.clone(), pos);
                    self.scope(slot, value, yes, pos, false)
                } else {
                    yes
                };
                let no = if let Some(other) = otherwise {
                    let value = self.expr(other, false)?;
                    self.lift(value, &ty, other.pos)
                } else {
                    self.empty(pos)
                };
                let read = self.local(&subject, pos, false);
                let branch = self.optional_branch(read, no, yes, ty, pos);
                self.scope(subject, init, branch, pos, false)
            }
            If { conds, then, otherwise } => {
                let ty = ty.unwrap();
                let (checks, mut children) = self.checks(conds)?;
                children.push(self.source_block(then, &ty)?);
                children.push(if let Some(expr) = otherwise {
                    let value = self.expr(expr, false)?;
                    self.lift(value, &ty, expr.pos)
                } else { self.empty(pos) });
                self.val(Op::Conditions { checks }, ty, pos, &children)
            }
            _ => return Err(Self::unsupported_expr(pos)),
        };
        Ok(index)
    }

    fn source_block(&mut self, block: &ast::Block, result: &Ty) -> Result<usize, String> {
        let root = self.block(&block.stmts, block.pos, result)?;
        let key = format!("b{}", block.id.0);
        self.nodes[root].key = key.clone();
        self.ctx.keys.borrow_mut().insert((self.file, block.id, true), (key, self.clause.clone()));
        Ok(root)
    }

    fn binding_init(&mut self, value: &ast::Expr, alias: bool) -> Result<usize, String> {
        let child = self.expr(value, alias)?;
        if !self.has_call_stage(child) {
            return Ok(child);
        }
        Ok(self.call_expression(child, value, value.pos))
    }

    fn binding_anchor(&mut self, binding: usize, stmt: &ast::Stmt) -> usize {
        let anchor = stmt.label.clone().unwrap_or_else(|| format!("s{}$stmt", stmt.id.0));
        self.nodes[binding].key = anchor.clone();
        self.nodes[binding].named = stmt.label.is_some();
        self.ctx.keys.borrow_mut().insert((self.file, stmt.id, true), (anchor, self.clause.clone()));
        binding
    }

    fn block(&mut self, stmts: &[ast::Stmt], pos: Pos, result: &Ty) -> Result<usize, String> {
        let mut children = vec![];
        for (offset, stmt) in stmts.iter().enumerate() {
            let pos = stmt.pos;
            let index = match &stmt.kind {
                StmtKind::Expr(Expr {
                    kind: ExprKind::Define(define),
                    ..
                }) => if matches!(&define.target.kind, ExprKind::Index { index, .. } if !matches!(index.kind, ExprKind::Str(_))) {
                    self.register_value(define)?
                } else { self.register(define)? },
                StmtKind::Expr(expr) => self.expr(expr, false)?,
                StmtKind::Assign { place, op: None, value } => {
                    if let Some((key, component)) = self.ctx.checked.column(self.file, place) {
                        let id = self.ctx.id(component);
                        let ty = Ty::Named { id: id.clone() };
                        let entity = self.expr(key, false)?;
                        let src = self.expr(value, false)?;
                        let target = self.slot("entity", prim("entity"), Mode::Val);
                        let item = self.slot("item", ty.clone(), Mode::Val);
                        let read = self.local(&target, pos, false);
                        let cell = self.node(Op::Component { id: id.clone() }, ty.clone(), Access::Read, pos, &[read]);
                        let probe = self.val(Op::Load, app(prim("optional"), ty.clone()), pos, &[cell]);
                        self.nodes[probe].edges[0].r#use = Use::Probe;
                        let dest = self.local(&target, pos, false);
                        let write = self.node(Op::Component { id: id.clone() }, ty, Access::Write, pos, &[dest]);
                        let payload = self.local(&item, pos, false);
                        let store = self.val(Op::Store, unit(), pos, &[write, payload]);
                        let dest = self.local(&target, pos, false);
                        let payload = self.local(&item, pos, false);
                        let install = self.val(Op::Install { id }, unit(), pos, &[dest, payload]);
                        let branch = self.optional_branch(probe, install, store, unit(), pos);
                        let body = self.scope(item, src, branch, pos, false);
                        self.scope(target, entity, body, pos, false)
                    } else if let ExprKind::Index { base, index } = &place.kind
                        && let (base, index) = self.ctx.checked.index(self.file, base, index)
                        && matches!(
                            self.ctx.checked.types.get(&(self.file, base.id)),
                            Some(Type::Map(..) | Type::OrderedMap(..))
                        )
                    {
                        let (key_ty, item_ty) = (self.key_type(base), self.ctx.ty(&self.ctx.checked.types[&(self.file, place.id)]));
                        let table = self.expr(base, true)?;
                        let key = self.expr(index, false)?;
                        let key = self.lift(key, &key_ty.unwrap(), index.pos);
                        let src = self.expr(value, false)?;
                        let src = self.lift(src, &item_ty, value.pos);
                        self.val(Op::Insert, unit(), pos, &[table, key, src])
                    } else {
                        let dst = self.expr(place, true)?;
                        let src = self.expr(value, false)?;
                        let src = self.lift(src, &self.nodes[dst].ty.clone(), pos);
                        self.val(Op::Store, unit(), pos, &[dst, src])
                    }
                }
                StmtKind::Assign {
                    place,
                    op: Some(op),
                    value,
                } => {
                    let dst = self.expr(place, true)?;
                    let ty = self.nodes[dst].ty.clone();
                    let slot = Slot {
                        key: format!("dst${}", stmt.id.0),
                        ty: ty.clone(),
                        mode: Mode::Inout,
                        default_root: None,
                    };
                    let write = self.node(Op::LocalPos { slot: slot.key.clone() }, ty.clone(), Access::Write, pos, &[]);
                    let read = self.val(Op::Local { slot: slot.key.clone() }, ty.clone(), pos, &[]);
                    let right = self.expr(value, false)?;
                    let calc = self.val(
                        Op::Binary {
                            name: format!("{op:?}").to_ascii_lowercase(),
                        },
                        ty,
                        pos,
                        &[read, right],
                    );
                    self.nodes[calc].key = format!("s{}", stmt.id.0);
                    let store = self.val(Op::Store, unit(), pos, &[write, calc]);
                    self.val(Op::Alias { slot }, unit(), pos, &[dst, store])
                }
                StmtKind::Let {
                    pattern: ast::Pattern::Bind(binder),
                    value: Some(value),
                    ..
                }
                | StmtKind::Alias { binder, place: value } => {
                    let alias = matches!(stmt.kind, StmtKind::Alias { .. });
                    let child = self.binding_init(value, alias)?;
                    let local = self.ctx.res.binders[&(self.file, binder.id)];
                    let key = format!("{}@{}", binder.name, stmt.id.0);
                    self.locals.insert(local, key.clone());
                    let writable = if let StmtKind::Let { mutable, .. } = &stmt.kind {
                        *mutable
                    } else {
                        self.nodes[child].access == Access::Write
                    };
                    let ty = self.ctx.ty(&self.ctx.checked.locals[&local].0);
                    let child = self.lift(child, &ty, pos);
                    let slot = Slot {
                        key,
                        ty,
                        default_root: None,
                        mode: if writable {
                            Mode::Inout
                        } else if alias {
                            Mode::Ref
                        } else {
                            Mode::Val
                        },
                    };
                    let tail = self.block(&stmts[offset + 1..], pos, result)?;
                    let op = if alias { Op::Alias { slot } } else { Op::Bind { slot } };
                    let binding = self.val(op, result.clone(), pos, &[child, tail]);
                    children.push(self.binding_anchor(binding, stmt));
                    break;
                }
                StmtKind::Return(value) => {
                    let child = if let Some(value) = value {
                        self.expr(value, false)?
                    } else {
                        self.empty(pos)
                    };
                    let result = self.result.clone();
                    let child = self.lift(child, &result, pos);
                    self.val(Op::Ret, result, pos, &[child])
                }
                StmtKind::Let { pattern: pattern @ (ast::Pattern::Tuple(_) | ast::Pattern::Wildcard), value: Some(value), mutable: false, .. } => {
                    let init = self.binding_init(value, false)?;
                    let slot = self.slot("binding", self.nodes[init].ty.clone(), Mode::Val);
                    let pattern = self.pattern(pattern)?;
                    let tail = self.block(&stmts[offset + 1..], pos, result)?;
                    let tail = if matches!(pattern, Pattern::Any) {
                        tail
                    } else {
                        let read = self.local(&slot, pos, false);
                        let miss = self.val(Op::Miss, result.clone(), pos, &[]);
                        self.val(Op::MatchOn { patterns: vec![pattern] }, result.clone(), pos, &[read, tail, miss])
                    };
                    let binding = self.scope(slot, init, tail, pos, false);
                    children.push(self.binding_anchor(binding, stmt));
                    break;
                }
                StmtKind::Yield { .. } => self.val(Op::Yield, unit(), pos, &[]),
                StmtKind::Start(expr) => self.enqueue(expr, None)?,
                StmtKind::Break | StmtKind::Continue => self.val(
                    if matches!(stmt.kind, StmtKind::Break) {
                        Op::Brk { depth: 0 }
                    } else {
                        Op::Cont { depth: 0 }
                    },
                    unit(),
                    pos,
                    &[],
                ),
                StmtKind::Loop(body) => {
                    let body = self.source_block(body, &unit())?;
                    self.val(Op::Loop, unit(), pos, &[body])
                }
                StmtKind::While { conds, body } if matches!(conds.as_slice(), [ast::Cond::Test(_)]) => {
                    let [ast::Cond::Test(test)] = conds.as_slice() else {
                        unreachable!()
                    };
                    let test = self.expr(test, false)?;
                    let body = self.source_block(body, &unit())?;
                    let done = self.val(Op::Brk { depth: 0 }, unit(), pos, &[]);
                    let branch = self.val(Op::Branch, unit(), pos, &[test, body, done]);
                    self.val(Op::Loop, unit(), pos, &[branch])
                }
                StmtKind::While { conds, body } => {
                    let (checks, mut kids) = self.checks(conds)?;
                    kids.push(self.source_block(body, &unit())?);
                    kids.push(self.val(Op::Brk { depth: 0 }, unit(), pos, &[]));
                    let cond = self.val(Op::Conditions { checks }, unit(), pos, &kids);
                    self.val(Op::Loop, unit(), pos, &[cond])
                }
                StmtKind::For { pattern, iter, body } => {
                    let start = self.nodes.len();
                    let result = self.iteration(pattern, iter, body, pos)?;
                    let index = start + self.nodes[start..].iter().rposition(|node| node.op == Op::Loop).unwrap();
                    let key = format!("s{}", stmt.id.0);
                    let old = std::mem::replace(&mut self.nodes[index].key, key.clone());
                    for node in &mut self.nodes[index + 1..] {
                        for edge in &mut node.edges { if edge.child == old { edge.child.clone_from(&key); } }
                    }
                    result
                }
                StmtKind::Guard { conds, otherwise } if matches!(conds.as_slice(), [ast::Cond::Test(_)]) => {
                    let [ast::Cond::Test(test)] = conds.as_slice() else {
                        unreachable!()
                    };
                    let test = self.expr(test, false)?;
                    let yes = self.empty(pos);
                    let no = self.source_block(otherwise, &unit())?;
                    self.val(Op::Branch, unit(), pos, &[test, yes, no])
                }
                StmtKind::Guard { conds, otherwise } if matches!(conds.as_slice(), [ast::Cond::Let { pattern: ast::Pattern::Bind(_), .. }]) => {
                    let [ast::Cond::Let { pattern, value }] = conds.as_slice() else {
                        unreachable!()
                    };
                    let init = self.expr(value, false)?;
                    let subject = self.slot("guard", self.nodes[init].ty.clone(), Mode::Val);
                    let slot = self.variable(pattern)?.unwrap();
                    let yes = self.block(&stmts[offset + 1..], pos, result)?;
                    let value = self.inside(&subject, slot.ty.clone(), pos);
                    let yes = self.scope(slot, value, yes, pos, false);
                    let no = self.source_block(otherwise, result)?;
                    let read = self.local(&subject, pos, false);
                    let branch = self.optional_branch(read, no, yes, result.clone(), pos);
                    children.push(self.scope(subject, init, branch, pos, false));
                    break;
                }
                StmtKind::Guard { conds, otherwise } => {
                    let (checks, mut branches) = self.checks(conds)?;
                    branches.push(self.block(&stmts[offset + 1..], pos, result)?);
                    branches.push(self.source_block(otherwise, result)?);
                    children.push(self.val(Op::Conditions { checks }, result.clone(), pos, &branches));
                    break;
                }
                StmtKind::With { binder, source, body } => {
                    let init = self.expr(source, false)?;
                    let local = self.ctx.res.binders[&(self.file, binder.id)];
                    let slot = self.slot("own", self.nodes[init].ty.clone(), Mode::Own);
                    self.locals.insert(local, slot.key.clone());
                    let body = self.source_block(body, &unit())?;
                    let cleanup = self.empty(pos);
                    let scope = self.val(Op::WithScope { on_exit: vec![Exit::Normal, Exit::Returned, Exit::Broken, Exit::Continued] }, unit(), pos, &[body, cleanup]);
                    self.scope(slot, init, scope, pos, false)
                }
                StmtKind::Defer(body) => {
                    let flag = self.slot("defer", prim("bool"), Mode::Inout);
                    let initial = self.val(Op::Lit { v: json!(false) }, prim("bool"), pos, &[]);
                    let dest = self.local(&flag, pos, true);
                    let enabled = self.val(Op::Lit { v: json!(true) }, prim("bool"), pos, &[]);
                    let store = self.val(Op::Store, unit(), pos, &[dest, enabled]);
                    let key = stmt.label.clone().unwrap_or_else(|| format!("s{}$stmt", stmt.id.0));
                    let register = self.val(Op::Mark { label: key.clone() }, unit(), pos, &[store]);
                    self.nodes[register].key = key.clone();
                    self.nodes[register].named = stmt.label.is_some();
                    self.ctx.keys.borrow_mut().insert((self.file, stmt.id, true), (key, self.clause.clone()));
                    let tail = self.block(&stmts[offset + 1..], pos, result)?;
                    let tail = self.val(Op::Block, result.clone(), pos, &[register, tail]);
                    let cleanup = self.source_block(body, &unit())?;
                    let test = self.local(&flag, pos, false);
                    let skip = self.empty(pos);
                    let cleanup = self.val(Op::Branch, unit(), pos, &[test, cleanup, skip]);
                    let scope = self.val(Op::DeferScope { on_exit: vec![Exit::Normal, Exit::Returned, Exit::Broken, Exit::Continued] }, result.clone(), pos, &[tail, cleanup]);
                    children.push(self.scope(flag, initial, scope, pos, false));
                    break;
                }
                _ => return Err(format!("{}:{} 的语句尚未实现核心形发射", pos.line, pos.col)),
            };
            if matches!(stmt.kind, StmtKind::Assign { op: None, .. } | StmtKind::Loop(_) | StmtKind::While { .. }) {
                self.nodes[index].key = format!("s{}", stmt.id.0);
            }
            let anchor = stmt.label.clone().or_else(|| {
                (!matches!(stmt.kind, StmtKind::Expr(_) | StmtKind::Let { .. } | StmtKind::Alias { .. } | StmtKind::Defer(_)))
                    .then(|| format!("s{}$stmt", stmt.id.0))
            });
            children.push(if let Some(anchor) = anchor {
                let mark = self.val(Op::Mark { label: anchor.clone() }, self.nodes[index].ty.clone(), pos, &[index]);
                self.nodes[mark].key = anchor.clone();
                self.nodes[mark].named = stmt.label.is_some();
                self.ctx.keys.borrow_mut().insert((self.file, stmt.id, true), (anchor, self.clause.clone()));
                mark
            } else {
                index
            });
        }
        if result == &unit() && children.last().is_some_and(|&idx| self.nodes[idx].ty != unit()) {
            children.push(self.empty(pos));
        }
        if let Some(last) = children.last_mut() {
            *last = self.lift(*last, result, pos);
        }
        Ok(self.val(Op::Block, result.clone(), pos, &children))
    }
}

fn restricted_imports(artifact: &Artifact) -> BTreeMap<Id, bool> {
    fn visit(nodes: &[Node], roots: impl IntoIterator<Item = String>, mut visit_call: impl FnMut(&Id)) {
        let index = nodes.iter().map(|node| (node.key.as_str(), node)).collect::<HashMap<_, _>>();
        let mut pending = roots.into_iter().map(|root| index[root.as_str()]).collect::<Vec<_>>();
        let mut seen = std::collections::HashSet::new();
        while let Some(node) = pending.pop() {
            if !seen.insert(&node.key) { continue; }
            if let Op::Apply { plan: Plan { target: PlanTarget::Decl(id), .. } } = &node.op { visit_call(id); }
            pending.extend(node.edges.iter().map(|edge| index[edge.child.as_str()]));
        }
    }
    fn cleanups(body: &Body) -> impl Iterator<Item = String> + '_ {
        body.nodes.iter().filter(|node| matches!(node.op, Op::DeferScope { .. }))
            .map(|node| node.edges[1].child.clone())
    }
    let mut pending = vec![];
    let declarations = artifact.decls.iter().map(|decl| (&decl.id, decl)).collect::<BTreeMap<_, _>>();
    for decl in &artifact.decls {
        if let Some(body) = &decl.body {
            let pure = matches!(decl.kind, Kind::Generator | Kind::Constant | Kind::Entry)
                || (decl.id.derivation().is_some() && !decl.effects.read && !decl.effects.write);
            let sync = pure || decl.nosuspend || (decl.kind == Kind::System && artifact.domain == Domain::View);
            visit(&body.nodes, cleanups(body).chain(sync.then(|| body.root.clone())), |id| pending.push((id.clone(), pure)));
        }
    }
    for body in artifact.patches.iter().filter_map(|patch| patch.body.as_ref()) {
        visit(&body.nodes, cleanups(body), |id| pending.push((id.clone(), false)));
    }
    for tree in artifact.decls.iter().flat_map(|decl| &decl.members)
        .chain(artifact.extensions.iter().flat_map(|extension| &extension.members))
        .filter_map(|member| member.fallback_tree.as_ref()) {
        visit(&tree.body.nodes, [tree.body.root.clone()], |id| pending.push((id.clone(), true)));
    }
    let mut targets = BTreeMap::new();
    while let Some((id, pure)) = pending.pop() {
        if targets.get(&id).is_some_and(|prior| *prior || !pure) { continue; }
        targets.insert(id.clone(), pure);
        if let Some(decl) = declarations.get(&id) && let Some(body) = &decl.body {
            visit(&body.nodes, [body.root.clone()], |id| pending.push((id.clone(), pure)));
        }
    }
    targets
}

fn imports(artifact: &Artifact, shapes: &HashMap<(String, String), &Decl>) -> Result<(Vec<Import>, usize), String> {
    fn copied_types(ty: &Ty, refs: &mut Vec<(Id, Option<Usage>, Vec<String>)>) {
        match ty {
            Ty::Named { id } => refs.push((id.clone(), Some(Usage::Copy), vec![])),
            Ty::App { head, arg } => {
                copied_types(head, refs);
                copied_types(arg, refs);
            }
            _ => (),
        }
    }
    fn types(ty: &Ty, refs: &mut Vec<(Id, Option<Usage>, Vec<String>)>) {
        match ty {
            Ty::Named { id } => refs.push((id.clone(), None, vec![])),
            Ty::Args { slots } => slots.iter().for_each(|slot| types(&slot.ty, refs)),
            Ty::Fn(function) => {
                function.params.iter().for_each(|param| types(&param.ty, refs));
                types(&function.result, refs);
            }
            Ty::Assoc { of, iface, .. } => {
                types(of, refs);
                refs.push((iface.clone(), None, vec![]));
            }
            Ty::Const { ty, .. } => types(ty, refs),
            Ty::App { head, arg } => {
                types(head, refs);
                types(arg, refs)
            }
            _ => {}
        }
    }
    let mut refs = vec![];
    // 类型实参决定泛型状态根的身份，即使状态的值类型并不含该实参。
    // 单列这些引用，保持原来引入表的次序和前缀，以便重开格式 1。
    let mut state_types = vec![];
    let mut function_values = BTreeMap::<Id, Effects>::new();
    for decl in &artifact.decls {
        for id in decl.after.iter().chain(&decl.stage) {
            refs.push((id.clone(), None, vec![]));
        }
        types(&decl.api.result, &mut refs);
        for generic in &decl.generics {
            if let Generic::Declared { kind: GenericKind::Type { bounds }, .. } = generic {
                refs.extend(bounds.iter().map(|iface| (iface.clone(), None, vec![])));
            }
        }
        if let Some(implementation) = &decl.implementation {
            refs.push((implementation.iface.clone(), None, vec![]));
            types(&implementation.for_type, &mut refs);
            for ty in implementation.assoc.values() { types(ty, &mut refs); }
        }
        for slot in &decl.api.params {
            types(&slot.ty, &mut refs)
        }
        for member in &decl.members {
            if let Some(api) = &member.api {
                types(&api.result, &mut refs);
                for slot in &api.params { types(&slot.ty, &mut refs); }
            } else {
                types(&member.ty, &mut refs);
            }
        }
    }
    for extension in &artifact.extensions {
        refs.push((extension.target.clone(), None, vec![]));
        for member in &extension.members {
            types(&member.ty, &mut refs);
        }
    }
    let fallbacks = artifact.decls.iter().flat_map(|decl| &decl.members)
        .chain(artifact.extensions.iter().flat_map(|extension| &extension.members))
        .filter_map(|member| member.fallback_tree.as_ref());
    for fallback in fallbacks.clone() {
        for slot in fallback.payload.iter().flatten() { types(&slot.ty, &mut refs); }
    }
    for nodes in artifact
        .decls
        .iter()
        .filter_map(|decl| decl.body.as_ref())
        .chain(artifact.patches.iter().filter_map(|patch| patch.body.as_ref()))
        .chain(fallbacks.map(|tree| &tree.body))
        .map(|body| &body.nodes)
        .chain(artifact.decls.iter().map(|decl| &decl.default_nodes))
    {
        for node in nodes {
            types(&node.ty, &mut refs);
            match &node.op {
                Op::Binary { name } if matches!(name.as_str(), "eq" | "ne") => {
                    fn compared(ty: &Ty, refs: &mut Vec<(Id, Option<Usage>, Vec<String>)>) {
                        match ty {
                            Ty::Named { id } => refs.push((id.clone(), Some(Usage::Compare), vec![])),
                            Ty::App { head, arg } => { compared(head, refs); compared(arg, refs); }
                            _ => (),
                        }
                    }
                    let subject = nodes.iter().find(|child| child.key == node.edges[0].child).unwrap();
                    compared(&subject.ty, &mut refs);
                }
                Op::Load if node.edges[0].r#use != Use::Consume => copied_types(&node.ty, &mut refs),
                Op::Local { .. } => copied_types(&node.ty, &mut refs),
                Op::MatchOn { patterns } => {
                    if let Some(Ty::Named { id }) = node.edges.first().and_then(|edge| nodes.iter().find(|child| child.key == edge.child)).map(|child| &child.ty)
                        && shapes.get(&(id.pkg.clone(), id.key_name())).is_some_and(|decl| decl.kind == Kind::Variant) {
                        let names = patterns.iter().filter_map(|pattern| match pattern {
                            Pattern::Tag { name, .. } => Some(name.clone()), _ => None,
                        }).collect();
                        refs.push((id.clone(), Some(Usage::Cases), names));
                        if patterns.iter().any(|pattern| matches!(pattern, Pattern::Any | Pattern::Bind { .. })) {
                            refs.push((id.clone(), Some(Usage::Wildcard), vec![]));
                        }
                    }
                }
                Op::MakeFn { target } => {
                    let Ty::Fn(signature) = &node.ty else { unreachable!() };
                    let allowed = function_values.entry(target.clone()).or_insert_with(|| signature.effects.clone());
                    if !signature.permits_external() { allowed.external = Some(false); }
                    allowed.read &= signature.effects.read;
                    allowed.write &= signature.effects.write;
                    allowed.suspend &= signature.effects.suspend;
                    refs.push((target.clone(), Some(Usage::Call), vec![]));
                }
                Op::Arguments { plan } => {
                    for ty in &plan.types {
                        types(ty, &mut refs)
                    }
                    match &plan.target {
                        PlanTarget::Decl(id) => refs.push((id.clone(), Some(Usage::Call), vec![])),
                        PlanTarget::Method { method } => {
                            refs.push((method.iface.clone(), None, vec![]));
                            types(&method.self_type, &mut refs);
                        }
                    }
                }
                Op::Construct { form, names } if form == "record" || form == "variant" => {
                    if let Ty::Named { id } = &node.ty {
                        refs.push((id.clone(), Some(Usage::Construct), names.clone()))
                    }
                }
                Op::Field { name } => {
                    let base = nodes.iter().find(|child| child.key == node.edges[0].child).unwrap();
                    if let Ty::Named { id } = &base.ty {
                        refs.push((id.clone(), Some(Usage::Fields), vec![name.clone()]));
                    }
                }
                Op::Resource { id, argument } => {
                    refs.push((id.clone(), None, vec![]));
                    if let Some(ty) = argument { types(ty, &mut state_types); }
                }
                Op::Component { id }
                | Op::Install { id }
                | Op::Remove { id }
                | Op::Constant { id }
                | Op::RegistryGet { id }
                | Op::Events { event_type: id }
                | Op::Register { registry: id, .. } => refs.push((id.clone(), None, vec![])),
                Op::Query { required } => refs.extend(required.iter().map(|id| (id.clone(), None, vec![]))),
                Op::OpenCursor { source: CursorSource::Registry { id } | CursorSource::Inputs { id } }
                | Op::EntryId { registry: id, .. } | Op::RegisterValue { registry: id } => refs.push((id.clone(), None, vec![])),
                Op::OpenCursor { source: CursorSource::Rows { terms, .. } } => refs.extend(terms.iter().map(|(id, _)| (id.clone(), None, vec![]))),
                Op::AdvanceRow { slots, .. } => { for slot in slots { types(&slot.ty, &mut refs); } }
                _ => {}
            }
        }
    }
    let restrictions = restricted_imports(artifact);
    let mut imports: Vec<Import> = vec![];
    let original = refs.len();
    let mut added = 0;
    for (at, (id, usage, names)) in refs.into_iter().chain(state_types).enumerate() {
        if id.pkg == artifact.pkg {
            continue;
        }
        let decl = shapes
            .get(&(id.pkg.clone(), id.key_name()))
            .ok_or_else(|| format!("找不到引入：{}.{}", id.pkg, id.name))?;
        let index = if let Some(index) = imports.iter().position(|import| import.target == id) {
            index
        } else {
            if at >= original { added += 1; }
            let restriction = restrictions.get(&id);
            let world = restriction != Some(&true);
            imports.push(Import {
                target: id,
                kind: decl.kind.clone(),
                anchor: None,
                api: interface(decl.api.result.clone()),
                members: vec![],
                uses: vec![],
                domain: artifact.domain.clone(),
                allowed: Effects {
                    read: world && matches!(artifact.domain, Domain::View | Domain::Sim),
                    write: world && artifact.domain == Domain::Sim,
                    suspend: restriction.is_none(),
                    external: (!world).then_some(false),
                },
            });
            imports.len() - 1
        };
        let import = &mut imports[index];
        if let Some(allowed) = function_values.get(&import.target) {
            import.allowed.read &= allowed.read;
            import.allowed.write &= allowed.write;
            import.allowed.suspend &= allowed.suspend;
            if allowed.external == Some(false) { import.allowed.external = Some(false); }
        }
        if let Some(usage) = usage {
            if usage == Usage::Call {
                import.api.params = decl.api.params.clone();
            }
            if !import.uses.contains(&usage) {
                import.uses.push(usage);
            }
        }
        for name in names {
            if let Some(member) = decl.members.iter().find(|member| member.name == name)
                && !import.members.contains(member)
            {
                import.members.push(member.clone());
            }
        }
    }
    Ok((imports, added))
}

pub fn write(sources: &[crate::SourceFile], dir: &Path) -> Result<(), String> {
    write_version(sources, dir, "1")
}

pub fn write_version(sources: &[crate::SourceFile], dir: &Path, base: &str) -> Result<(), String> {
    write_version_with_prior(sources, dir, base, None)
}

pub fn write_version_with_prior(sources: &[crate::SourceFile], dir: &Path, base: &str, prior: Option<&Path>) -> Result<(), String> {
    let mut artifacts = crate::emit_artifacts(sources).map_err(|messages| messages.join("\n"))?;
    let mods = sources
        .iter()
        .enumerate()
        .filter_map(|(index, source)| source.is_mod.then_some(index))
        .collect::<Vec<_>>();
    let mut revisions = std::collections::BTreeMap::new();
    if let Some(prior) = prior {
        let mut found = false;
        let mut keys = std::collections::BTreeMap::new();
        for (index, artifact) in artifacts.iter_mut().enumerate() {
            if mods.contains(&index) { continue; }
            let path = prior.join(format!("{}.json", artifact.pkg));
            // 旧版没有的模块从这一版开始记账。
            let previous = match std::fs::read_to_string(&path) {
                Ok(text) => Some(serde_json::from_str(&text).map_err(|error| format!("制品或身份账格式错误：{error}"))?),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(format!("无法读取 {}：{error}", path.display())),
            };
            found |= previous.is_some();
            let (history, mapping) = crate::lineage::publish_with_keys(artifact, base.into(), previous, vec![])?;
            revisions.insert(artifact.pkg.clone(), history);
            keys.extend(mapping);
        }
        if !found { return Err(format!("{} 里没有旧本体的制品", prior.display())); }
        for artifact in &mut artifacts {
            let map_defaults = |owner: &Id, api: &mut Interface| {
                for root in api.params.iter_mut().filter_map(|slot| slot.default_root.as_mut()) {
                    if let Some(mapped) = keys.get(&Anchor { decl: owner.clone(), key: root.clone() }) {
                        root.clone_from(&mapped.key);
                    }
                }
            };
            for patch in &mut artifact.patches {
                if patch.target.decl.pkg != artifact.pkg {
                    map_defaults(&patch.target.decl, &mut patch.api);
                    if let Some(target) = keys.get(&patch.target) { patch.target = target.clone(); }
                }
            }
            for import in &mut artifact.imports {
                if import.target.pkg != artifact.pkg { map_defaults(&import.target, &mut import.api); }
                if let Some(anchor) = &mut import.anchor
                    && let Some(target) = keys.get(&Anchor { decl: import.target.clone(), key: anchor.clone() }) {
                    import.target = target.decl.clone();
                    anchor.clone_from(&target.key);
                }
            }
        }
    }
    std::fs::create_dir_all(dir).map_err(|err| format!("不能创建制品目录：{err}"))?;
    for mut artifact in artifacts {
        artifact.base = base.into();
        let text = if let Some(history) = revisions.remove(&artifact.pkg) {
            serde_json::to_string(&crate::lineage::Publication { artifact: artifact.clone(), revisions: history })
                .map_err(|error| format!("制品编码失败：{error}"))?
        } else { encode(&artifact)? };
        if decode(&text)? != artifact {
            return Err(format!("{} 的制品往返不一致", artifact.pkg));
        }
        let path = dir.join(format!("{}.json", artifact.pkg));
        std::fs::write(&path, text).map_err(|err| format!("不能写入 {}：{err}", path.display()))?;
    }
    Ok(())
}

/// 活跃制品省去恒假的子句。编辑发布物还需要其绑定及构成条件的引用，
/// 以便再次开启时核对目标。enabled 为 None 表示执行时才决定。
#[derive(Clone, Debug, serde::Serialize)]
pub struct PatchCondition {
    pub target: Anchor,
    pub enabled: Option<bool>,
    pub references: Vec<Id>,
    /// 条件中有源码对应的语义位置。匿名函数体另有自己的声明。
    pub sites: std::collections::BTreeSet<String>,
}

pub type PatchConditions = BTreeMap<Id, PatchCondition>;

/// 顶层登记的值可能在独立的无参函数里计算。登记目标节点属于展开前的
/// 源文件，保留它才能在同文件含多个声明形式、同名注册表时找回具体的值。
#[derive(Clone, Debug)]
pub struct Registration {
    pub target: ast::NodeId,
    pub value: Id,
}

/// 声明形式的可选编号可能在展开时被省略。保留原参数和解析出的表，
/// 供发布物从声明或登记值反查该依赖。发布物重开时按语法重新生成。
#[derive(Debug)]
pub struct FormCheck {
    pub argument: ast::NodeId,
    pub reference: String,
    pub pos: Pos,
    pub clause: String,
    pub field: String,
    pub registry: Id,
    pub entry: String,
    pub present: bool,
}

/// 声明形式和引入它的 use 在展开后都不再是普通声明，发布时保留它们
/// 实际绑定的定义。字段名和关键字仍取自原语法。
#[derive(Debug, PartialEq)]
pub struct FormDefinition {
    pub registry: Id,
    pub record: Id,
    pub field_registries: BTreeMap<String, Id>,
    /// 即使尚无应用，声明形式也已绑定这些扩展字段的贡献模块。
    pub field_providers: BTreeMap<String, String>,
}

#[derive(Default)]
pub struct FormBindings {
    pub declarations: BTreeMap<Id, FormDefinition>,
    pub applications: Vec<FormRegistration>,
}

#[derive(Debug)]
pub struct FormRegistration {
    pub pos: Pos,
    pub file: usize,
    pub target: ast::NodeId,
    pub form: Id,
    pub name: String,
    pub callback: bool,
    pub registry: Id,
    pub checks: Vec<FormCheck>,
    /// 记录构造节点，各原实参在展开后写入的字段和列表下标。省去的
    /// 可选编号没有运行位置，后续列表下标也随本版实际命中情况变化。
    pub record: ast::NodeId,
    pub arguments: BTreeMap<ast::NodeId, (String, Option<usize>)>,
}

#[derive(Default)]
pub struct ReleaseBindings {
    /// 行列、编号选择器及登记求值函数内部的实际绑定，供原文重排与重新展开时核对。
    pub position_sites: BTreeMap<Id, (usize, ast::NodeId)>,
    /// 只因泛型状态实参而新增引入的模块下标及其旧表长度。由类型图重新计算。
    pub state_type_imports: Vec<(usize, usize)>,
    /// 常量、状态及字段默认值折叠前的类型图。执行和归档仍只需要字面量。
    pub folded_initializers: BTreeMap<Id, Body>,
    /// 使用方模块 → 扩展成员 → 声明该成员的模块。与拥有类型的模块分开。
    pub extension_uses: BTreeMap<String, BTreeMap<Id, String>>,
    /// `x.f(…)` 中的 `x.f` → 按 x 的类型选中的方法、接口方法或函数字段。
    /// 名称解析给不出这些绑定。后两种写作 `接口.#interface.方法` 和 `类型.#member.字段`。
    /// 声明名允许 `模块::Score.value` 同时指接口方法和导入类型上的方法，不能省去标记。
    pub member_calls: BTreeMap<(usize, ast::NodeId), Id>,
    /// 模块 → 每个空位之前已发射的声明数，按空位先后排列。
    pub removed: BTreeMap<String, Vec<usize>>,
    pub conditions: PatchConditions,
    /// 省去恒假子句或折叠条件的模块另存完整的类型图，供重绑、查询和再次编辑。
    pub unpruned: BTreeMap<String, Artifact>,
    pub registrations: BTreeMap<Id, Registration>,
    pub forms: FormBindings,
}

/// 只在核对格式 1 的旧发布物时重建它的单一函数值调用位点。禁止用此图执行。
#[doc(hidden)]
pub fn previous_call_graph(files: Vec<(String, ast::File)>) -> Result<Vec<Artifact>, Vec<String>> {
    prior_graph(files, CallEncoding::SingleCallback)
}

/// 较早的格式 1 还把任务或动作的返回类型记在排队节点上，仅用于重开时比较。
#[doc(hidden)]
pub fn previous_queue_graph(files: Vec<(String, ast::File)>) -> Result<Vec<Artifact>, Vec<String>> {
    prior_graph(files, CallEncoding::PriorQueue)
}

fn prior_graph(files: Vec<(String, ast::File)>, calls: CallEncoding) -> Result<Vec<Artifact>, Vec<String>> {
    let (program, res, sigs, checked) = crate::check_syntax(files)?;
    let mut bindings = ReleaseBindings::default();
    emit_graph(&program, &res, &sigs, &checked, false, Some(&mut bindings), calls).map_err(|why| vec![why])
}

pub(crate) fn artifacts(program: &Program, res: &Resolution, sigs: &Signatures, checked: &Checked,
                        instance_check: bool, bindings: Option<&mut ReleaseBindings>) -> Result<Vec<Artifact>, String> {
    emit_graph(program, res, sigs, checked, instance_check, bindings, CallEncoding::Current)
}

fn emit_graph(program: &Program, res: &Resolution, sigs: &Signatures, checked: &Checked,
          instance_check: bool, mut bindings: Option<&mut ReleaseBindings>, calls: CallEncoding) -> Result<Vec<Artifact>, String> {
    let legacy_calls = calls == CallEncoding::SingleCallback;
    let mut whole_calls = HashSet::new();
    for binding in &checked.bindings {
        let Some(node) = binding.node else { continue };
        let host = res.symbols[binding.target.0].file;
        let patch = &res.symbols[binding.patch.0];
        let DeclKind::Patch(patch) = &program.files[patch.file].1.decls[patch.decl].kind else { continue };
        if legacy_calls {
            // 旧写法不可能在间接调用位点绑定实参，不能借此接受缺参数的伪造图。
            if binding.call && !checked.calls.contains_key(&(host, node)) && !binding.params.is_empty()
                && patch.advice.iter().any(|a| matches!(a, ast::Advice::Around { .. } | ast::Advice::Replace { .. })) {
                return Err("旧函数值调用位点不能绑定实参".into());
            }
        } else if matches!(patch.site, ast::Site::Node { whole: true, .. })
            || binding.whole && res.condition_sites.get(&(host, node)) == Some(&node) {
            whole_calls.insert((host, node));
        }
    }
    let ctx = Context {
        instance_check,
        calls,
        whole_calls,
        value_sites: checked.bindings.iter().filter_map(|b| Some((res.symbols[b.target.0].file, b.node?))).collect(),
        node_targets: checked.bindings.iter().filter(|b| b.node.is_some()).map(|b| b.target).collect(),
        program,
        res,
        sigs,
        checked,
        keys: Default::default(),
        names: Default::default(),
        derived: Default::default(),
    };
    if let Some(bindings) = &mut bindings {
        let mut record = |pkg: String, mut member: Id, name: &str, provider: &str| {
            if pkg != provider {
                member.name.push('.');
                member.name.push_str(name);
                bindings.extension_uses.entry(pkg).or_default().insert(member, provider.to_owned());
            }
        };
        for (form, definition) in &bindings.forms.declarations {
            for (field, provider) in &definition.field_providers {
                record(form.pkg.clone(), definition.record.clone(), field, provider);
            }
        }
        let mut field = |file: usize, owner, name: &str| {
            if let Some(provider) = sigs.fields[&owner].iter().find(|f| f.name == name).and_then(|f| f.added_by.as_ref()) {
                record(program.files[file].1.module.join("."), ctx.id(owner), name, provider);
            }
        };
        for (file, owner, name) in &checked.extension_fields {
            field(*file, *owner, name);
        }
        for (&call, target) in &checked.member_calls {
            use crate::check::MemberCall;
            let member = |owner: SymId, name: &str, marker: &str| {
                let mut id = ctx.id(owner);
                id.name = format!("{}.{marker}{name}", id.name);
                id
            };
            let target = match target {
                MemberCall::Method(method) => ctx.id(*method),
                MemberCall::Interface(iface, name) => member(*iface, name, "#interface."),
                MemberCall::Field(owner, name) => member(*owner, name, "#member."),
            };
            bindings.member_calls.insert(call, target);
        }
        // 关联位置在类型检查时定下，展开到使用方之前绑定在实现所在模块。
        for (id, implementation) in &sigs.implementations {
            if let Some(store) = &implementation.store {
                for pair in store.steps.windows(2) {
                    if let Type::Record(owner) = pair[0].1 {
                        field(res.symbols[id.0].file, owner, &pair[1].0);
                    }
                }
            }
        }
        // 嵌套模式、附加分支和已折叠的变体构造都沿用名称解析的绑定。
        for (&(file, _), target) in &res.refs {
            if let Target::Variant(owner, name) = target
                && let Some(provider) = sigs.variants[owner].iter().find(|v| v.name == *name).and_then(|v| v.added_by.as_ref())
            {
                record(program.files[file].1.module.join("."), ctx.id(*owner), name, provider);
            }
        }
    }
    let mut artifacts = vec![];
    let mut indices = HashMap::new();
    for (file, (path, module)) in program.files.iter().enumerate() {
        if !instance_check && module.implicit { continue; }
        let pkg = module.module.join(".");
        let domain = match module.domain.as_str() {
            "sim" => Domain::Sim,
            "view" => Domain::View,
            "gpu" => Domain::Gpu,
            "any" => Domain::Any,
            _ => return Err(format!("未知域：{}", module.domain)),
        };
        let mut artifact = Artifact {
            format: 1,
            base: "1".into(),
            pkg,
            domain,
            imports: vec![],
            decls: vec![],
            extensions: vec![],
            patches: vec![],
            patch_groups: vec![],
        };
        for (index, source) in module.decls.iter().enumerate() {
            if !instance_check && let DeclKind::Impl { .. } = &source.kind {
                let iface = sigs.implementations[&res.decl_syms[&(file, index)]].iface;
                if program.files[res.symbols[iface.0].file].1.implicit { continue; }
            }
            if let DeclKind::Define(define) = &source.kind {
                let stage = Id::named(artifact.pkg.clone(), "$entries".into());
                let mut decl = Decl {
                    extern_record: None,
                    standard_effects: None,
                    private: false,
                    was: None,
                    default_nodes: vec![],
                    id: stage.clone(),
                    kind: Kind::Stage,
                    generics: vec![],
                    assoc: None,
                    implementation: None,
                    api: interface(unit()),
                    members: vec![],
                    initial: None,
                    body: None,
                    effects: Effects {
                        read: false,
                        write: false,
                        suspend: false,
                        external: None,
                    },
                    stage: None,
                    after: vec![],
                    transient: false, nosuspend: false,
                };
                if !artifact.decls.iter().any(|decl| decl.id == stage) {
                    artifact.decls.push(decl.clone());
                }
                let mut tree = ctx.tree(file, unit());
                let root = tree.register(define)?;
                decl.kind = Kind::Entry;
                decl.id.name = format!("$entry{index}");
                if let Some(bindings) = bindings.as_deref_mut() {
                    let value = checked.calls.get(&(file, define.value.id)).filter(|call| {
                        let target = &res.symbols[call.target.0];
                        matches!(define.target.kind, ExprKind::Field { .. }) && target.file == file &&
                            matches!(&module.decls[target.decl].kind, DeclKind::Routine(r)
                                if matches!(r.result, Some(ast::Type::EntryOf { .. })))
                    }).map_or_else(|| decl.id.clone(), |call| ctx.id(call.target));
                    bindings.registrations.insert(decl.id.clone(), Registration { target: define.target.id, value });
                }
                decl.stage = Some(stage);
                decl.body = Some(Body {
                    root: tree.nodes[root].key.clone(),
                    nodes: tree.nodes,
                });
                artifact.decls.push(decl);
                continue;
            }
            if let DeclKind::Extend { fields, variants, .. } = &source.kind {
                let sym = res.extends[&(file, index)];
                let mut members = vec![];
                for field in fields {
                    if field.was.is_some() { return Err("扩展字段不能声明本体旧身份".into()); }
                    let ty = ctx.ty(&sigs.fields[&sym].iter().find(|member| member.name == field.name).unwrap().ty);
                    let owner = || Id::named(artifact.pkg.clone(), format!("$default.{index}.{}", field.name));
                    let initial = (!instance_check).then_some(field)
                        .and_then(|field| field.default.as_ref())
                        .map(|expr| ctx.default(file, expr, &ty, owner()))
                        .transpose()?;
                    members.push(Member {
                        name: field.name.clone(),
                        was: None,
                        ty,
                        initial,
                        fallback: None,
                        fallback_tree: None,
                        api: None,
                    });
                }
                if instance_check && let Some(body) = ctx.initializers(file, fields.iter().filter_map(|field| field.default.as_ref()))? {
                    artifact.decls.push(instance_root(&artifact.pkg, format!("$extend-init.{index}"), body));
                }
                for variant in variants {
                    let item = sigs.variants[&sym].iter().find(|member| member.name == variant.name).unwrap();
                    let owner = Id::named(artifact.pkg.clone(), crate::resolve::fallback_name(&source.kind, index, &item.name));
                    members.push(ctx.variant_member(file, sym, variant, item, owner)?);
                }
                let target = ctx.id(sym);
                if let Some(bindings) = bindings.as_deref_mut() {
                    ctx.folded_fields(bindings, file, &target, fields, &members)?;
                }
                artifact.extensions.push(Extension {
                    target,
                    members,
                });
                continue;
            }
            if matches!(source.kind, DeclKind::Removed) {
                if let Some(bindings) = bindings.as_deref_mut() {
                    bindings.removed.entry(artifact.pkg.clone()).or_default().push(artifact.decls.len());
                }
                continue;
            }
            if matches!(source.kind, DeclKind::Patch(_)) { continue; }
            let decl = ctx
                .declaration(file, index)
                .map_err(|err| format!("{path}:{}:{}: {err}", source.pos.line, source.pos.col))?;
            if let Some(bindings) = bindings.as_deref_mut() {
                match &source.kind {
                    DeclKind::Const { value, .. } | DeclKind::State { value: Some(value), .. }
                        if decl.initial.is_some() && decl.body.is_none() => {
                            if let Some(body) = ctx.initializers(file, std::iter::once(value))? {
                                bindings.folded_initializers.insert(decl.id.clone(), body);
                            }
                        }
                    DeclKind::Record { fields, .. } => {
                        ctx.folded_fields(bindings, file, &decl.id, fields, &decl.members)?;
                    }
                    _ => {}
                }
            }
            artifact.decls.push(decl);
        }
        indices.insert(file, artifacts.len());
        artifacts.push(artifact);
    }
    // 先发射声明，再按词法依赖发射各子句。包内的最终顺序取原声明序。
    let signatures = artifacts.iter().flat_map(|a| &a.decls).map(|d| (d.id.clone(), (d.kind.clone(), d.api.clone())))
        .collect::<BTreeMap<_, _>>();
    let mut order = BTreeMap::new();
    let mut disabled = HashSet::new();
    let mut dormant = std::collections::BTreeSet::new();
    let mut folded = BTreeMap::new();
    let mut folded_closures = std::collections::BTreeSet::new();
    let mut condition_owners = HashMap::new();
    let mut binding_layers = std::collections::BTreeSet::new();
    for binding in &checked.bindings {
        let sym = binding.patch;
        let (file, index) = (res.symbols[sym.0].file, res.symbols[sym.0].decl);
        let Some(&at) = indices.get(&file) else { continue };
        let artifact = &mut artifacts[at];
        let (path, module) = &program.files[file];
        let source = &module.decls[index];
        let DeclKind::Patch(patch) = &source.kind else { unreachable!() };
        let enabled = patch.when.as_ref().and_then(|when| crate::effects::known(program, res, checked, file, when));
        // 短路折叠可能仅保留通知体。条件里的匿名函数和织入其中的
        // 子句都随条件离开执行图，即使本条通知本身仍然启用。
        if let Some(when) = &patch.when && enabled.is_some() {
            crate::walk::expr(when, &mut |_| {}, &mut |expr| {
                if let Some(id) = res.lambda_ids.get(&(file, expr.id)) {
                    folded_closures.insert(id.clone());
                }
            });
        }
        let host = &res.symbols[binding.target.0];
        if let Some(bindings) = &mut bindings
            && let Some(node) = binding.node
            && (matches!(patch.site, ast::Site::Position(_) | ast::Site::Node { .. })
                || matches!(&program.files[host.file].1.decls[host.decl].kind, DeclKind::Routine(r)
                    if matches!(r.result, Some(ast::Type::EntryOf { .. }))))
        {
            bindings.position_sites.insert(ctx.id(sym), (host.file, node));
        }
        let lambda = binding.node.and_then(|node| res.lambda_sites.get(&(host.file, node)));
        // 先按词法依赖检查关闭的父子句及其内部子句。只在产生执行图
        // 时省略它们，后续编辑仍能选取其节点及局部绑定。
        let inactive = enabled == Some(false) || disabled.contains(&binding.target)
            || lambda.is_some_and(|id| folded_closures.contains(&res.lambda_ids[&(host.file, *id)]));
        if inactive {
            disabled.insert(sym);
            if bindings.is_none() { continue; }
        }
        let when = patch.when.as_ref().filter(|_| enabled.is_none() || bindings.is_some());
        if let Some(when) = when && instance_check {
            let body = ctx.initializers(file, std::iter::once(when))?.unwrap();
            artifact.decls.push(instance_root(&artifact.pkg, format!("$patch-condition.{index}"), body));
        }
        let declaration = signatures.get(&ctx.id(binding.target));
        let (key, clause) = match binding.node {
            Some(node) => ctx
                .keys
                .borrow()
                .get(&(host.file, node, binding.whole))
                .cloned()
                .ok_or("选中的节点没有发射身份")?,
            None => ("$entry".into(), None),
        };
        let target = if binding.node.is_some_and(|node| res.condition_sites.contains_key(&(host.file, node))) {
            // 条件随每条通知执行，但子句只绑定到声明中第一次出现的那份。
            ctx.id(binding.target)
        } else {
            lambda.map_or_else(|| clause.unwrap_or_else(|| ctx.id(binding.target)), |lambda| res.lambda_ids[&(host.file, *lambda)].clone())
        };
        let key = if host.kind == crate::resolve::SymKind::Patch
            && matches!(patch.site, ast::Site::Boundary | ast::Site::Clause(_)) {
            "$entry".to_owned()
        } else { key };
        let anchor = Anchor { decl: target.clone(), key };
        if let (Some(bindings), Some(expression)) = (bindings.as_deref_mut(), patch.when.as_ref()) {
            let mut references = std::collections::BTreeSet::new();
            crate::walk::expr(expression, &mut |_| {}, &mut |expr| {
                if let Some(Target::Sym(id) | Target::Method(id) | Target::Entry(id, _)
                    | Target::MissingEntry(id) | Target::Variant(id, _)) = res.refs.get(&(file, expr.id))
                {
                    references.insert(ctx.id(*id));
                }
            });
            let record = PatchCondition {
                target: anchor.clone(), enabled, references: references.into_iter().collect(), sites: Default::default(),
            };
            let owners = condition_owners.entry((file, expression.id)).or_insert_with(Vec::new);
            for number in 0..patch.advice.len() {
                let mut id = ctx.id(sym);
                if number != 0 { id.name = format!("{}@{}", id.name, number + 1); }
                owners.push(id.clone());
                bindings.conditions.insert(id, record.clone());
            }
        }
        let mut api = if binding.node.is_none() {
            declaration.ok_or("缺少目标声明的边界签名")?.1.clone()
        } else {
            interface(ctx.ty(&binding.result))
        };
        if let Some(node) = binding.node && binding.call && (!legacy_calls || checked.calls.contains_key(&(host.file, node))) {
            let names = checked.calls.get(&(host.file, node)).map(|plan| &plan.names);
            for (index, (ty, passing)) in binding.params.iter().enumerate() {
                api.params.push(Slot {
                    key: names.map_or_else(|| FunctionType::argument(index), |names| names[index].clone()),
                    ty: ctx.ty(ty),
                    mode: mode(*passing),
                    default_root: None,
                });
            }
        }
        let mut uses = vec![];
        let mut captures = Vec::<Slot>::new();
        for (number, advice) in patch.advice.iter().enumerate() {
            let mut api = api.clone();
            let mut id = ctx.id(sym);
            if number > 0 {
                id.name = format!("{}@{}", id.name, number + 1)
            }
            let mut condition = None;
            let linear = matches!(advice, ast::Advice::Around { linear: Some(_), .. });
            if !inactive && binding.binds && matches!(advice, ast::Advice::Around { .. }) {
                binding_layers.insert(id.clone());
            }
            let (advice, body) = if let ast::Advice::Adjust { op, amount } = advice {
                let op = match op {
                    ast::Adjust::Add => Adjustment::Add,
                    ast::Adjust::Scale => Adjustment::Scale,
                    ast::Adjust::AtLeast => Adjustment::AtLeast,
                    ast::Adjust::AtMost => Adjustment::AtMost,
                };
                let mut tree = ctx.tree(file, api.result.clone());
                tree.clause = Some(id.clone());
                let (advice, root) = match checked.literals.get(&(file, amount.id)) {
                    Some(crate::code::Value::Int(value)) => (op.literal(json!(value)), None),
                    Some(crate::code::Value::Float(_) | crate::code::Value::Fix(_)) => {
                        let n = crate::number::literal_text(amount).ok_or("调整量不是字面值")?.parse().map_err(|_| "调整量不是十进制数")?;
                        (op.literal(n), None)
                    }
                    _ => (Advice::Computed { op }, Some(tree.expr(amount, false)?)),
                };
                if enabled.is_some() && when.is_some() { folded.insert(id.clone(), tree.nodes.len()); }
                let guard = when.map(|test| tree.expr(test, false)).transpose()?;
                condition = guard.map(|index| tree.nodes[index].key.clone());
                let body = root.or(guard).map(|index| Body {
                    root: tree.nodes[index].key.clone(), nodes: tree.nodes,
                });
                (advice, body)
            } else {
                let mut tree = Tree {
                    clause: Some(id.clone()),
                    ctx: &ctx,
                    file,
                    pkg: id.pkg.clone(),
                    nodes: vec![],
                    offset: 0,
                    locals: HashMap::new(),
                    result: api.result.clone(),
                    params: api.params.clone(),
                    hosts: HashMap::new(),
                };
                let (advice, block) = match advice {
                    ast::Advice::Around { params, body, .. } | ast::Advice::Replace { params, body } => {
                        for (binder, slot) in params.iter().zip(&api.params) {
                            tree.locals.insert(res.binders[&(file, binder.id)], slot.key.clone());
                        }
                        (
                            if matches!(advice, ast::Advice::Around { .. }) {
                                Advice::Around
                            } else {
                                Advice::Replace
                            },
                            body,
                        )
                    }
                    ast::Advice::Map { result, body } => {
                        tree.locals.insert(res.binders[&(file, result.id)], "$result".into());
                        (Advice::Map, body)
                    }
                    ast::Advice::Case { pattern, body } => {
                        (Advice::ExtraCase { pattern: tree.pattern(pattern)? }, body)
                    }
                    ast::Advice::Before(body) => {
                        tree.result = unit();
                        (Advice::Before, body)
                    }
                    ast::Advice::After { result, body } => {
                        if let Some(binder) = result {
                            tree.locals.insert(res.binders[&(file, binder.id)], "$result".into());
                        }
                        tree.result = unit();
                        (Advice::After, body)
                    }
                    _ => return Err(format!("{path}:{}: 通知种类尚未发射", source.pos.line)),
                };
                let mut host = |expr: &Expr| {
                    if let Some(Target::Host(name)) = res.refs.get(&(file, expr.id))
                        && !tree.hosts.contains_key(name)
                    {
                        let (_, local) = binding.captures.iter().rev().find(|(key, _)| key == name).unwrap();
                        let capture = lambda.and_then(|lambda| res.lambda_captures[&(host.file, *lambda)].iter().position(|capture| capture == local));
                        let key = capture.map_or_else(|| ctx.names.borrow()[local].clone(), |index| format!("capture{index}"));
                        let (ty, _) = &checked.locals[local];
                        tree.hosts.insert(name.clone(), key.clone());
                        let slot = Slot {
                            key,
                            ty: ctx.ty(ty),
                            mode: if checked.host_writes[&(file, block.id)].contains(name) { Mode::Inout } else { Mode::Ref },
                            default_root: None,
                        };
                        if let Some(existing) = captures.iter_mut().find(|existing| existing.key == slot.key) {
                            if slot.mode == Mode::Inout { existing.mode = Mode::Inout; }
                        } else {
                            captures.push(slot.clone());
                        }
                        api.captures.push(slot);
                    }
                };
                crate::walk::block(block, &mut |_| {}, &mut host);
                if let Some(when) = when { crate::walk::expr(when, &mut |_| {}, &mut host); }
                let root = tree.source_block(block, &tree.result.clone())?;
                if let Some(when) = when {
                    if enabled.is_some() { folded.insert(id.clone(), tree.nodes.len()); }
                    let test = tree.expr(when, false)?;
                    condition = Some(tree.nodes[test].key.clone());
                }
                ctx.names.borrow_mut().extend(tree.locals);
                (
                    advice,
                    Some(Body {
                        root: tree.nodes[root].key.clone(),
                        nodes: tree.nodes,
                    }),
                )
            };
            let mut downstream_counts = match advice {
                Advice::Around => crate::downstream::counts(body.as_ref().unwrap()),
                Advice::Replace => DownstreamCounts::exact(0),
                _ => DownstreamCounts::exact(1),
            };
            if condition.is_some() && enabled.is_none() {
                downstream_counts.min = downstream_counts.min.min(1);
                downstream_counts.max = downstream_counts.max.map(|n| n.max(1));
            }
            uses.push(Usage::Wrap {
                downstream_counts,
            });
            if inactive { dormant.insert(id.clone()); }
            order.insert(id.clone(), (index, number));
            artifact.patches.push(Patch {
                id,
                target: anchor.clone(),
                api: api.clone(),
                advice,
                linear,
                when: condition,
                body,
                after: ctx.predecessors(sym),
            });
        }
        if !inactive && target.pkg != artifact.pkg {
            api.captures = captures;
            artifact.imports.push(Import {
                target,
                kind: if lambda.is_some() { Kind::Function } else { declaration.map_or(Kind::Function, |(kind, _)| kind.clone()) },
                anchor: Some(anchor.key),
                api,
                members: vec![],
                uses,
                domain: artifact.domain.clone(),
                allowed: Effects {
                    read: artifact.domain == Domain::Sim || artifact.domain == Domain::View,
                    write: artifact.domain == Domain::Sim,
                    suspend: true,
                    external: None,
                },
            })
        }
    }
    if let Some(bindings) = bindings.as_deref_mut() {
        // 取和结构化变更同一张映射表。短路分支、参数包等辅助节点
        // 也有图内身份，但没有独立的源码位置。
        let keys = ctx.keys.borrow();
        for (&(file, node), &root) in &res.condition_sites {
            let Some(owners) = condition_owners.get(&(file, root)) else { continue; };
            for whole in [false, true] {
                let Some((key, _)) = keys.get(&(file, node, whole)) else { continue; };
                for owner in owners {
                    bindings.conditions.get_mut(owner).unwrap().sites.insert(key.clone());
                }
            }
        }
    }
    // 保留格式 1 的平铺前驱用于旧读者。装载时按声明分组排序，所有通知
    // 一起展开。没有约束且每个声明只有一条通知的包不需要额外信息。
    for binding in crate::lower::patch_declarations(res, checked) {
        let sym = binding.patch;
        let owner = &res.symbols[sym.0];
        let Some(&at) = indices.get(&owner.file) else { continue };
        let source = &program.files[owner.file].1.decls[owner.decl];
        let DeclKind::Patch(patch) = &source.kind else { unreachable!() };
        let id = ctx.id(sym);
        artifacts[at].patch_groups.push(PatchGroup {
            count: if disabled.contains(&sym) { 0 } else { patch.advice.len() },
            id,
            order: res.patch_orders.get(&sym).cloned().unwrap_or_default(),
        });
    }
    for artifact in &mut artifacts {
        artifact.patches.sort_by_key(|patch| order[&patch.id]);
        if artifact.patch_groups.iter().all(|group| group.count == 1 && group.order.is_empty())
            && artifact.patches.iter().all(|patch| patch.after.is_empty()) {
            artifact.patch_groups.clear();
        }
    }
    for decl in ctx.derived.into_inner() {
        artifacts.iter_mut().find(|artifact| artifact.pkg == decl.id.pkg).unwrap().decls.push(decl);
    }
    let entries = artifacts
        .iter()
        .flat_map(|artifact| &artifact.decls)
        .filter(|decl| decl.kind == Kind::Stage && decl.id.name == "$entries")
        .map(|decl| decl.id.clone())
        .collect::<Vec<_>>();
    for artifact in &mut artifacts {
        for decl in &mut artifact.decls {
            if decl.kind == Kind::Stage && decl.id.name != "$entries" {
                decl.after.extend_from_slice(&entries);
            }
        }
    }
    if !checked.bindings.is_empty() {
        // 在发射制品和直接执行源码时使用同一个组合次序。关闭的前驱也参与排序。
        let symbols = crate::lower::patch_declarations(res, checked).iter().map(|b| b.patch).collect::<Vec<_>>();
        let positions = crate::lower::ordered(symbols.len(), &res.order_edges(&symbols))
            .map_err(|_| "补丁先后约束成环")?;
        let ranks = positions.iter().enumerate().map(|(i, &index)| {
            let owner = &res.symbols[symbols[index].0];
            ((owner.module.as_str(), owner.decl), i)
        }).collect::<BTreeMap<_, _>>();
        let mut active = artifacts.iter().flat_map(|a| &a.patches)
            .filter(|p| !dormant.contains(&p.id)).collect::<Vec<_>>();
        active.sort_by_key(|patch| {
            let (decl, ordinal) = order[&patch.id];
            (ranks[&(patch.id.pkg.as_str(), decl)], ordinal)
        });
        crate::check_ownership(artifacts.iter().flat_map(|a| &a.decls), active)?;
    }
    crate::check_linear(artifacts.iter().flat_map(|a| &a.patches)
        .filter(|p| !dormant.contains(&p.id)), &binding_layers)?;
    if checked.bindings.iter().any(|b| matches!(res.symbols[b.target.0].kind, crate::resolve::SymKind::Fallback(_))) {
        crate::check_fallback_exits(&artifacts,
            artifacts.iter().flat_map(|a| &a.patches).filter(|p| !dormant.contains(&p.id)))?;
    }
    if instance_check { return Ok(artifacts); }
    if (!dormant.is_empty() || !folded.is_empty()) && let Some(bindings) = bindings.as_deref_mut() {
        // 拆分前只取依赖。关闭子句引入的外部调用、匿名函数均不加入
        // 当前图的执行入口或引入契约。语法图是重开时的唯一来源。
        let shapes = artifacts.iter().flat_map(|a| &a.decls)
            .map(|d| ((d.id.pkg.clone(), d.id.key_name()), d)).collect();
        for artifact in &artifacts {
            if !artifact.patches.iter().any(|patch| dormant.contains(&patch.id) || folded.contains_key(&patch.id)) { continue; }
            let mut complete = artifact.clone();
            complete.imports.extend(imports(artifact, &shapes)?.0);
            bindings.unpruned.insert(artifact.pkg.clone(), complete);
        }
        for artifact in &mut artifacts {
            artifact.patches.retain(|patch| !dormant.contains(&patch.id));
            // 条件节点总是追加在通知体之后，不影响原来节点的编号。
            for patch in &mut artifact.patches {
                if let Some(&length) = folded.get(&patch.id) {
                    patch.when = None;
                    if length == 0 { patch.body = None; }
                    else if let Some(body) = &mut patch.body { body.nodes.truncate(length); }
                }
            }
            artifact.decls.retain(|decl| {
                let mut owner = &decl.id;
                while let Some(parent) = owner.derivation() { owner = &parent.owner; }
                !dormant.contains(owner) && !folded_closures.contains(&decl.id)
            });
        }
    }
    let shapes = artifacts
        .iter()
        .flat_map(|artifact| artifact.decls.iter())
        .map(|decl| ((decl.id.pkg.clone(), decl.id.key_name()), decl))
        .collect();
    let imported = artifacts
        .iter()
        .map(|artifact| imports(artifact, &shapes))
        .collect::<Result<Vec<_>, _>>()?;
    for (index, (artifact, (imports, added))) in artifacts.iter_mut().zip(imported).enumerate() {
        artifact.imports.extend(imports);
        if added != 0 {
            let previous = artifact.imports.len() - added;
            if calls != CallEncoding::Current {
                artifact.imports.truncate(previous);
            } else if let Some(bindings) = bindings.as_deref_mut() {
                bindings.state_type_imports.push((index, previous));
            }
        }
    }
    Ok(artifacts)
}

fn instance_root(pkg: &str, name: String, body: Body) -> Decl {
    Decl {
        extern_record: None,
        standard_effects: None,
        id: Id::named(pkg.into(), name), kind: Kind::Entry, api: interface(unit()), was: None, private: false,
        default_nodes: vec![], generics: vec![], members: vec![], assoc: None, implementation: None,
        initial: None, body: Some(body), effects: Effects { read: false, write: false, suspend: false, external: None },
        stage: None, after: vec![], transient: false, nosuspend: false,
    }
}
