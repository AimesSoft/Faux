//! 类型，以及从声明里读出来的签名：结构有哪些字段，函数接收什么、返回什么。
//!
//! 这一遍只看声明，不看函数体。扩展加的字段和变体在这里并进被扩展的类型。

use crate::ast::{self, DeclKind, Mode, Name};
use crate::lexer::Pos;
use crate::resolve::{Diagnostic, Program, Resolution, SymId, SymKind, Target};
use std::collections::HashMap;
use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub enum Ty {
    Int { bits: u8, signed: bool },
    /// 回绕或饱和的整数。
    Wrap(Box<Ty>),
    Sat(Box<Ty>),
    F32,
    F64,
    Fix,
    Bool,
    Text,
    Unit,
    Entity,
    Record(SymId),
    Enum(SymId),
    /// 注册表里一项内容的编号。
    Id(SymId),
    Array(Box<Ty>),
    FixedArray(Box<Ty>, Box<Ty>),
    Length(u64),
    NumericConst(Box<Ty>, serde_json::Value),
    Tuple(Vec<Ty>),
    Optional(Box<Ty>),
    Map(Box<Ty>, Box<Ty>),
    OrderedMap(Box<Ty>, Box<Ty>),
    Set(Box<Ty>),
    /// 整数区间，`a..b`。
    Range(Box<Ty>),
    /// 函数的类型参数。
    Param(Name),
    Associated(Box<Ty>, SymId, Name),
    Function { params: Vec<(Mode, Ty)>, result: Box<Ty>, sim: bool, escaping: bool },
    /// 检查函数体时尚未确定的类型，如还没定宽度的整数字面量。
    Var(u32),
    /// 不会正常产生值的表达式：`return`、`???`。
    Never,
    /// 已经报过错的地方。它和任何类型都相容，免得一个错误引出一串。
    Error,
}

pub struct Field {
    pub name: Name,
    pub ty: Ty,
    pub has_default: bool,
    /// 加这个字段的模块；本体自己的字段是 `None`。
    pub added_by: Option<String>,
}

pub struct Variant {
    pub has_fallback: bool,
    pub name: Name,
    pub payload: Vec<Ty>,
    pub added_by: Option<String>,
}

pub struct Param {
    pub name: Name,
    pub mode: Mode,
    pub ty: Ty,
    pub has_default: bool,
}

pub struct Signature {
    pub generics: Vec<Name>,
    pub const_generics: HashMap<Name, Ty>,
    pub bounds: Vec<(Name, SymId)>,
    pub params: Vec<Param>,
    pub result: Ty,
}

#[derive(Default)]
pub struct Signatures {
    pub fields: HashMap<SymId, Vec<Field>>,
    pub variants: HashMap<SymId, Vec<Variant>>,
    pub routines: HashMap<SymId, Signature>,
    pub interfaces: HashMap<SymId, Vec<(Name, Signature)>>,
    pub implementations: HashMap<SymId, Implementation>,
    pub instance_rules: Vec<(SymId, crate::instances::Rule)>,
    pub consts: HashMap<SymId, Ty>,
    pub states: HashMap<SymId, Ty>,
    /// 注册表里每一项的类型。
    pub registries: HashMap<SymId, Ty>,
}

pub struct Implementation {
    pub store: Option<StorePath>,
    pub generics: Vec<Name>,
    pub const_generics: HashMap<Name, Ty>,
    pub bounds: Vec<(Name, SymId)>,
    pub iface: SymId,
    pub for_type: Ty,
    pub assoc: Vec<(Name, Ty)>,
    pub methods: Vec<(Name, SymId)>,
}

pub struct StorePath {
    pub root: SymId,
    pub argument: Option<Ty>,
    pub steps: Vec<(Name, Ty)>,
}

pub fn signatures(program: &Program, resolution: &Resolution) -> (Signatures, Vec<Diagnostic>) {
    let mut c = Collector { program, resolution, out: Signatures::default(), diagnostics: vec![] };
    for (index, symbol) in resolution.symbols.iter().enumerate() {
        if matches!(symbol.kind, SymKind::Fallback(_)) { continue; }
        let decl = &program.files[symbol.file].1.decls[symbol.decl];
        c.declare(SymId(index), symbol.file, decl);
    }
    for (file, (_, ast)) in program.files.iter().enumerate() {
        for (index, decl) in ast.decls.iter().enumerate() {
            if let (DeclKind::Extend { fields, variants, .. }, Some(&target)) =
                (&decl.kind, resolution.extends.get(&(file, index)))
            {
                c.extend(file, &ast.module.join("."), target, fields, variants, decl.pos);
            }
        }
    }
    c.check_implementations();
    if c.diagnostics.is_empty() {
        c.out.instance_rules = resolution.symbols.iter().enumerate().filter_map(|(index, _)| {
            let id = SymId(index);
            Some((id, crate::emit::core_rule(resolution, c.out.implementations.get(&id)?)))
        }).collect();
    }
    if c.diagnostics.is_empty() {
        for (index, symbol) in resolution.symbols.iter().enumerate() {
            let decl = &program.files[symbol.file].1.decls[symbol.decl];
            if let DeclKind::Impl { store: Some(expr), .. } = &decl.kind {
                let id = SymId(index);
                match c.store_path(id, symbol.file, expr) {
                    Ok(store) => c.out.implementations.get_mut(&id).unwrap().store = Some(store),
                    Err(msg) => c.error(symbol.file, expr.pos, msg),
                }
            }
        }
    }
    (c.out, c.diagnostics)
}

/// 把函数体里写的一个类型标注变成类型。
pub fn lower(program: &Program, resolution: &Resolution, file: usize, ty: &ast::Type, pos: Pos, diagnostics: &mut Vec<Diagnostic>) -> Ty {
    let mut c = Collector { program, resolution, out: Signatures::default(), diagnostics: vec![] };
    let ty = c.lower(file, ty, pos);
    diagnostics.append(&mut c.diagnostics);
    ty
}

struct Collector<'a> {
    program: &'a Program,
    resolution: &'a Resolution,
    out: Signatures,
    diagnostics: Vec<Diagnostic>,
}

impl Collector<'_> {
    fn store_path(&mut self, id: SymId, file: usize, mut expr: &ast::Expr) -> Result<StorePath, String> {
        let mut fields = vec![];
        let root = loop {
            if let Some(Target::Sym(root)) = self.resolution.refs.get(&(file, expr.id))
                && self.out.states.contains_key(root) { break *root; }
            let ast::ExprKind::Field { base, name } = &expr.kind else { return Err("关联位置必须从状态根出发".into()); };
            fields.push(name.clone());
            expr = base;
        };
        let argument = self.program.files[file].1.state_args.get(&expr.id).map(|ty| self.lower(file, ty, expr.pos));
        let symbol = &self.resolution.symbols[root.0];
        let decl = &self.program.files[symbol.file].1.decls[symbol.decl];
        let DeclKind::State { param, .. } = &decl.kind else { unreachable!() };
        let implementation = &self.out.implementations[&id];
        let mut ty = self.out.states[&root].clone();
        match (param, &argument) {
            (None, None) => (),
            (Some((param, _)), Some(arg)) => {
                let rules = self.out.instance_rules.iter().map(|(_, rule)| rule.clone()).collect::<Vec<_>>();
                let identity = |id: SymId| {
                    let sym = &self.resolution.symbols[id.0];
                    crate::core::Id::named(sym.module.clone(), sym.name.clone())
                };
                let assumptions = implementation.bounds.iter().map(|(name, id)| (identity(*id), crate::core::Ty::Var { name: name.clone() })).collect::<Vec<_>>();
                let actual = crate::emit::core_type(self.resolution, arg);
                for (_, bound) in self.resolution.bounds.get(&(symbol.file, decl.pos)).into_iter().flatten() {
                    if !crate::instances::satisfies(&identity(*bound), &actual, &assumptions, &rules) {
                        return Err("关联位置不满足接口约束".into());
                    }
                }
                ty = crate::check::instantiate(&ty, &[(param.clone(), arg.clone())]);
            }
            _ => return Err("关联位置的状态根类型实参数量不符".into()),
        }
        let mut steps = vec![(symbol.name.clone(), ty.clone())];
        for field in fields.into_iter().rev() {
            let Ty::Record(record) = ty else { return Err("只有记录可投影字段".into()); };
            ty = self.out.fields[&record].iter().find(|f| f.name == field)
                .ok_or_else(|| format!("没有字段 `{field}`"))?.ty.clone();
            steps.push((field, ty.clone()));
        }
        let Ty::Tuple(pair) = &implementation.for_type else { unreachable!() };
        let valid = match &ty {
            Ty::Map(key, _) | Ty::OrderedMap(key, _) => **key == pair[0],
            Ty::Array(_) | Ty::FixedArray(..) => matches!(pair[0], Ty::Int { .. }),
            _ => false,
        };
        if !valid || implementation.assoc[0].1 != ty { return Err("关联位置与 Store 或 Index<Self> 不符".into()); }
        Ok(StorePath { root, argument, steps })
    }

    fn check_implementations(&mut self) {
        for (index, symbol) in self.resolution.symbols.iter().enumerate() {
            let Some(implementation) = self.out.implementations.get(&SymId(index)) else { continue; };
            let pos = self.program.files[symbol.file].1.decls[symbol.decl].pos;
            let iface = &self.resolution.symbols[implementation.iface.0];
            let DeclKind::Interface { assoc, .. } = &self.program.files[iface.file].1.decls[iface.decl].kind else { unreachable!() };
            let methods = &self.out.interfaces[&implementation.iface];
            let mut errors = vec![];
            if !assoc.iter().all(|name| implementation.assoc.iter().any(|(item, _)| item == name)) || assoc.len() != implementation.assoc.len() {
                errors.push(format!("接口 `{}` 的关联类型绑定不符", iface.name));
            }
            if !methods.iter().all(|(name, _)| implementation.methods.iter().any(|(item, _)| item == name)) || methods.len() != implementation.methods.len() {
                errors.push(format!("接口 `{}` 的实现方法表不符", iface.name));
            }
            if self.diagnostics.is_empty() && errors.is_empty() {
                if let Err(error) = crate::instances::validate(&crate::emit::core_rule(self.resolution, implementation)) {
                    errors.push(error);
                }
                let wire = crate::emit::core_implementation(self.resolution, implementation);
                for (name, expected) in methods {
                    let target = implementation.methods.iter().find(|(item, _)| item == name).unwrap().1;
                    let actual = &self.out.routines[&target];
                    if !wire.matches(&crate::emit::signature_api(self.resolution, expected), &crate::emit::signature_api(self.resolution, actual)) {
                        errors.push(format!("实现方法 `{name}` 的签名与接口 `{}` 不符", iface.name));
                    }
                }
            }
            for error in errors { self.error(symbol.file, pos, error); }
        }
    }
    fn error(&mut self, file: usize, pos: Pos, message: impl Into<String>) {
        self.diagnostics.push(Diagnostic { file, pos, message: message.into() });
    }

    fn declare(&mut self, id: SymId, file: usize, decl: &ast::Decl) {
        let pos = decl.pos;
        match &decl.kind {
            DeclKind::Record { fields, .. } => {
                let fields = self.fields(file, fields, None, pos);
                self.out.fields.insert(id, fields);
            }
            DeclKind::Enum { variants, .. } => {
                let variants = self.variants(file, variants, None, pos);
                self.out.variants.insert(id, variants);
            }
            DeclKind::Registry { entry, .. } => {
                let ty = self.lower(file, entry, pos);
                self.out.registries.insert(id, ty);
            }
            DeclKind::State { ty, .. } => {
                let ty = self.lower(file, ty, pos);
                self.out.states.insert(id, ty);
            }
            DeclKind::Const { ty, .. } => {
                let ty = self.lower(file, ty, pos);
                self.out.consts.insert(id, ty);
            }
            DeclKind::Routine(routine) => {
                let const_generics = routine.const_generics.iter().map(|(name, ty)| {
                    let ty = self.lower(file, ty, pos);
                    if !matches!(ty, Ty::Int { .. } | Ty::Fix | Ty::F32 | Ty::F64 | Ty::Error) {
                        self.error(file, pos, "常量形参必须使用普通整数、定点数或浮点数类型");
                    }
                    (name.clone(), ty)
                }).collect();
                let params = routine
                    .params
                    .iter()
                    .map(|p| Param {
                        name: p.binder.name.clone(),
                        mode: p.mode,
                        ty: self.lower(file, &p.ty, pos),
                        has_default: p.default.is_some(),
                    })
                    .collect();
                let result = routine.result.as_ref().map_or(Ty::Unit, |ty| self.lower(file, ty, pos));
                let bounds = self.resolution.bounds.get(&(file, routine.name_pos)).cloned().unwrap_or_default();
                self.out.routines.insert(id, Signature { generics: routine.generics.clone(), const_generics, bounds, params, result });
            }
            DeclKind::Interface { methods, .. } => {
                let methods = methods.iter().map(|method| {
                    let params = method.params.iter().map(|param| Param {
                        name: param.binder.name.clone(), mode: param.mode, ty: self.lower(file, &param.ty, pos), has_default: false,
                    }).collect();
                    let result = method.result.as_ref().map_or(Ty::Unit, |ty| self.lower(file, ty, pos));
                    (method.name[0].clone(), Signature { generics: vec![], const_generics: HashMap::new(), bounds: vec![], params, result })
                }).collect();
                self.out.interfaces.insert(id, methods);
            }
            DeclKind::Impl { generics, for_type, assoc, .. } => {
                let (iface, methods) = self.resolution.impls[&id].clone();
                let for_type = self.lower(file, for_type, pos);
                let assoc = assoc.iter().map(|(name, ty)| (name.clone(), self.lower(file, ty, pos))).collect();
                let const_generics = generics.iter().filter_map(|(name, ty, _)| {
                    let ty = self.lower(file, ty.as_ref()?, pos);
                    if !matches!(ty, Ty::Int { .. } | Ty::Fix | Ty::F32 | Ty::F64 | Ty::Error) {
                        self.error(file, pos, "常量形参必须使用普通整数、定点数或浮点数类型");
                    }
                    Some((name.clone(), ty))
                }).collect();
                let generics = generics.iter().map(|(name, _, _)| name.clone()).collect();
                let bounds = self.resolution.bounds.get(&(file, pos)).cloned().unwrap_or_default();
                self.out.implementations.insert(id, Implementation { store: None, generics, const_generics, bounds, iface, for_type, assoc, methods });
            }
            _ => {}
        }
    }

    fn fields(&mut self, file: usize, fields: &[ast::Field], added_by: Option<&str>, pos: Pos) -> Vec<Field> {
        fields
            .iter()
            .map(|f| Field {
                name: f.name.clone(),
                ty: self.lower(file, &f.ty, pos),
                has_default: f.default.is_some(),
                added_by: added_by.map(Into::into),
            })
            .collect()
    }

    fn variants(&mut self, file: usize, variants: &[ast::Variant], added_by: Option<&str>, pos: Pos) -> Vec<Variant> {
        variants
            .iter()
            .map(|v| Variant {
                has_fallback: v.fallback.is_some(),
                name: v.name.clone(),
                payload: v.payload.iter().map(|(_, ty)| self.lower(file, ty, pos)).collect(),
                added_by: added_by.map(Into::into),
            })
            .collect()
    }

    fn extend(
        &mut self,
        file: usize,
        module: &str,
        id: SymId,
        fields: &[ast::Field],
        variants: &[ast::Variant],
        pos: Pos,
    ) {
        let name = &self.resolution.symbols[id.0].name;
        let is_enum = self.out.variants.contains_key(&id);
        if is_enum && !fields.is_empty() {
            return self.error(file, pos, format!("`{name}` 是枚举，不能加字段"));
        }
        if !is_enum && !variants.is_empty() {
            return self.error(file, pos, format!("`{name}` 是结构，不能加变体"));
        }

        // 一个一个地加：每加一个都和已有的成员比名字，本体的和别的扩展加的一视同仁。
        for field in self.fields(file, fields, Some(module), pos) {
            let existing = self.out.fields.get_mut(&id).unwrap();
            if existing.iter().any(|e| e.name == field.name) {
                self.error(file, pos, format!("字段 `{}` 已经存在", field.name));
            } else {
                existing.push(field);
            }
        }
        for field in fields.iter().filter(|field| field.default.is_none()) {
            self.error(file, pos, format!("扩展加的字段 `{}` 必须有默认值", field.name));
        }

        // 变体重名在名字解析时已经查过。
        let added = self.variants(file, variants, Some(module), pos);
        if let Some(existing) = self.out.variants.get_mut(&id) {
            existing.extend(added);
        }
        for variant in variants.iter().filter(|variant| variant.fallback.is_none()) {
            self.error(file, pos, format!("扩展加的变体 `{}` 必须有回退", variant.name));
        }
    }

    fn lower(&mut self, file: usize, ty: &ast::Type, pos: Pos) -> Ty {
        match ty {
            ast::Type::Array(element) => Ty::Array(Box::new(self.lower(file, element, pos))),
            ast::Type::Optional(inner) => Ty::Optional(Box::new(self.lower(file, inner, pos))),
            ast::Type::Tuple(items) if items.is_empty() => Ty::Unit,
            ast::Type::Tuple(items) => Ty::Tuple(items.iter().map(|item| self.lower(file, item, pos)).collect()),
            ast::Type::Function { params, result, sim, escaping } => Ty::Function {
                params: params.iter().map(|(mode, ty)| (*mode, self.lower(file, ty, pos))).collect(),
                result: Box::new(self.lower(file, result, pos)),
                sim: *sim,
                escaping: *escaping,
            },
            ast::Type::FixedArray(element, length) => {
                let element = Box::new(self.lower(file, element, pos));
                match &length.kind {
                    ast::ExprKind::Int(text) => match text.replace('_', "").parse() {
                        Ok(length) => Ty::FixedArray(element, Box::new(Ty::Length(length))),
                        Err(_) => self.bad(file, pos, "数组长度太大"),
                    },
                    ast::ExprKind::Name(name) if self.resolution.refs.get(&(file, length.id)) == Some(&Target::ConstGeneric) => {
                        Ty::FixedArray(element, Box::new(Ty::Param(name.clone())))
                    }
                    _ => self.bad(file, length.pos, "数组长度必须是整数字面值或常量形参"),
                }
            }
            ast::Type::EntryOf { id, .. } => {
                let Some(Target::Sym(sym)) = self.resolution.refs.get(&(file, *id)) else { return Ty::Error };
                let symbol = &self.resolution.symbols[sym.0];
                let program = self.program;
                match &program.files[symbol.file].1.decls[symbol.decl].kind {
                    DeclKind::Registry { entry, .. } => self.lower(symbol.file, entry, pos),
                    _ => Ty::Error,
                }
            }
            // `Id<R>`：R 是注册表而不是类型。
            ast::Type::Named { path, args, .. } if path.len() == 1 && path[0] == "Id" => match args.as_slice() {
                [ast::Type::Named { id, .. }] => match self.resolution.refs.get(&(file, *id)) {
                    Some(Target::Sym(sym)) if self.resolution.symbols[sym.0].kind == SymKind::Registry => Ty::Id(*sym),
                    _ => self.bad(file, pos, "`Id<…>` 的参数必须是注册表"),
                },
                _ => self.bad(file, pos, "`Id` 需要一个注册表作参数"),
            },
            ast::Type::Named { id, pos, path, args } => {
                let pos = *pos;
                let args: Vec<Ty> = args.iter().map(|arg| self.lower(file, arg, pos)).collect();
                let name = path.last().unwrap().as_str();
                match self.resolution.refs.get(&(file, *id)) {
                    Some(Target::Generic) => Ty::Param(name.into()),
                    Some(Target::Associated(iface, parameter)) => Ty::Associated(Box::new(Ty::Param(parameter.clone())), *iface, name.into()),
                    Some(Target::ImplSelf(implementation) | Target::ImplAssociated(implementation)) => {
                        let symbol = &self.resolution.symbols[implementation.0];
                        let DeclKind::Impl { for_type, assoc, .. } = &self.program.files[symbol.file].1.decls[symbol.decl].kind else { unreachable!() };
                        let ty = if name == "Self" { for_type } else { &assoc.iter().find(|(item, _)| item == name).unwrap().1 };
                        self.lower(file, ty, pos)
                    }
                    Some(Target::Sym(sym)) => self.named(file, pos, name, *sym, &args),
                    Some(Target::Intrinsic) => self.intrinsic(file, pos, name, args),
                    // 名字解析已经报过错。
                    _ => Ty::Error,
                }
            }
        }
    }

    fn bad(&mut self, file: usize, pos: Pos, message: impl Into<String>) -> Ty {
        self.error(file, pos, message);
        Ty::Error
    }

    fn named(&mut self, file: usize, pos: Pos, name: &str, sym: SymId, args: &[Ty]) -> Ty {
        let ty = match self.resolution.symbols[sym.0].kind {
            SymKind::Record => Ty::Record(sym),
            SymKind::Enum => Ty::Enum(sym),
            _ => return self.bad(file, pos, format!("`{name}` 不是类型")),
        };
        if args.is_empty() { ty } else { self.bad(file, pos, format!("`{name}` 不接受类型参数")) }
    }

    fn intrinsic(&mut self, file: usize, pos: Pos, name: &str, mut args: Vec<Ty>) -> Ty {
        let arity = match name {
            "Map" | "OrderedMap" => 2,
            "Set" | "Wrap" | "Sat" | "Array" => 1,
            _ => 0,
        };
        if args.len() != arity {
            return self.bad(file, pos, format!("`{name}` 需要 {arity} 个类型参数，这里给了 {}", args.len()));
        }
        let mut next = || Box::new(args.remove(0));
        match name {
            "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" => {
                Ty::Int { bits: name[1..].parse().unwrap(), signed: name.starts_with('i') }
            }
            "f32" => Ty::F32,
            "f64" => Ty::F64,
            "fix" => Ty::Fix,
            "bool" => Ty::Bool,
            "Text" => Ty::Text,
            "Entity" => Ty::Entity,
            "Map" => Ty::Map(next(), next()),
            "OrderedMap" => Ty::OrderedMap(next(), next()),
            "Set" => Ty::Set(next()),
            "Array" => Ty::Array(next()),
            "Wrap" | "Sat" => match *next() {
                int @ Ty::Int { .. } if name == "Wrap" => Ty::Wrap(Box::new(int)),
                int @ Ty::Int { .. } => Ty::Sat(Box::new(int)),
                Ty::Error => Ty::Error,
                _ => self.bad(file, pos, format!("`{name}` 的参数必须是整数类型")),
            },
            _ => self.bad(file, pos, format!("`{name}` 不是类型")),
        }
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Ty::Int { bits, signed } => write!(f, "{}{bits}", if *signed { 'i' } else { 'u' }),
            Ty::Wrap(inner) => write!(f, "Wrap<{inner}>"),
            Ty::Sat(inner) => write!(f, "Sat<{inner}>"),
            Ty::F32 => write!(f, "f32"),
            Ty::F64 => write!(f, "f64"),
            Ty::Fix => write!(f, "fix"),
            Ty::Bool => write!(f, "bool"),
            Ty::Text => write!(f, "Text"),
            Ty::Unit => write!(f, "()"),
            Ty::Entity => write!(f, "Entity"),
            Ty::Record(_) | Ty::Enum(_) | Ty::Id(_) => write!(f, "{self:?}"),
            Ty::Array(element) => write!(f, "[{element}]"),
            Ty::FixedArray(element, length) => write!(f, "[{element}; {length}]"),
            Ty::Length(length) => write!(f, "{length}"),
            Ty::NumericConst(_, value) => write!(f, "{value}"),
            Ty::Tuple(items) => {
                let items: Vec<String> = items.iter().map(Ty::to_string).collect();
                write!(f, "({})", items.join(", "))
            }
            Ty::Optional(inner) => write!(f, "{inner}?"),
            Ty::Map(k, v) => write!(f, "Map<{k}, {v}>"),
            Ty::OrderedMap(k, v) => write!(f, "OrderedMap<{k}, {v}>"),
            Ty::Set(element) => write!(f, "Set<{element}>"),
            Ty::Range(element) => write!(f, "{element}..{element}"),
            Ty::Param(name) => write!(f, "{name}"),
            Ty::Associated(owner, _, name) => write!(f, "{owner}.{name}"),
            Ty::Function { params, result, sim, escaping } => {
                if *escaping { write!(f, "escaping ")?; }
                if *sim { write!(f, "sim ")?; }
                write!(f, "fn(")?;
                for (index, (mode, ty)) in params.iter().enumerate() {
                    if index != 0 { write!(f, ", ")?; }
                    let prefix = match mode { Mode::Value => "", Mode::Ref => "ref ", Mode::Inout => "inout ", Mode::Own => "own " };
                    write!(f, "{prefix}{ty}")?;
                }
                write!(f, ") -> {result}")
            }
            Ty::Var(_) => write!(f, "_"),
            Ty::Never => write!(f, "!"),
            Ty::Error => write!(f, "?"),
        }
    }
}
