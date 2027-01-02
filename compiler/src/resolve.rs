//! 名字解析：每个名字指向哪个声明或哪个局部变量。
//!
//! 分两遍。第一遍收集所有模块的声明、类型上的函数、枚举的变体（含扩展加的）、
//! 注册表的条目；第二遍走函数体。补丁落在本体的哪个节点上要等类型检查之后才能定，
//! 不在这里做；这里只把补丁体当作普通代码解析，`host.x` 留给后面核对。

use crate::ast::*;
use crate::lexer::Pos;
use std::collections::{HashMap, HashSet};

pub(crate) mod default_fields;

pub struct Program {
    pub files: Vec<(String, File)>,
}

pub(crate) fn fallback_name(decl: &DeclKind, index: usize, tag: &str) -> String {
    match decl {
        DeclKind::Enum { name, .. } => format!("$variant.{name}.{tag}"),
        DeclKind::Extend { .. } => format!("$extend.{index}.{tag}"),
        _ => unreachable!(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SymId(pub usize);

/// 一次局部绑定。同名的两次绑定是两个不同的变量。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LocalId(pub u32);

#[derive(Debug)]
pub struct Symbol {
    pub module: String,
    pub name: String,
    pub kind: SymKind,
    pub file: usize,
    pub decl: usize,
    pub private: bool,
}

impl Symbol {
    // 每个模块恰有一份源文件，重复模块在收集声明时即被拒绝。
    pub(crate) fn visible_from(&self, file: usize) -> bool {
        !self.private || self.file == file
    }

    pub(crate) fn fallback<'a>(&self, program: &'a Program) -> Option<&'a Expr> {
        let SymKind::Fallback(index) = self.kind else { return None };
        let (DeclKind::Enum { variants, .. } | DeclKind::Extend { variants, .. }) =
            &program.files[self.file].1.decls[self.decl].kind else { return None };
        variants[index].fallback.as_ref()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SymKind {
    Record,
    Interface,
    Impl,
    Enum,
    Registry,
    Stage,
    Phase,
    Const,
    State,
    Routine,
    Patch,
    Generate,
    /// 枚举或扩展内第几项变体的回退体。只用作词法作用域，不是独立的可调用函数。
    Fallback(usize),
}

/// 一个名字解析出来的结果。
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Local(LocalId),
    Sym(SymId),
    Module(String),
    /// 内建类型和外部原语。
    Intrinsic,
    Variant(SymId, Name),
    Entry(SymId, Name),
    MissingEntry(SymId),
    /// 类型上的函数，如 `Color.mix`。
    Method(SymId),
    /// 所在函数的类型参数。
    Generic,
    ConstGeneric,
    Associated(SymId, Name),
    ImplSelf(SymId),
    ImplAssociated(SymId),
    /// 补丁里的 `host.x`：被包节点处名为 x 的宿主变量。
    Host(Name),
    Next,
}

/// 类型上的函数挂在谁身上：一个声明的类型，或者内建类型（`Array`）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Owner {
    Sym(SymId),
    Intrinsic(Name),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Selector {
    Decl(SymId),
    InterfaceMethod(SymId, Name),
}

#[derive(Debug)]
pub struct Diagnostic {
    pub file: usize,
    pub pos: Pos,
    pub message: String,
}

#[derive(Default)]
pub struct Resolution {
    pub(crate) runner: crate::framework::Bindings,
    pub(crate) claims: std::collections::BTreeMap<usize, SourceClaim>,
    pub symbols: Vec<Symbol>,
    /// （文件，声明序号）对应的声明。
    pub decl_syms: HashMap<(usize, usize), SymId>,
    pub refs: HashMap<(usize, NodeId), Target>,
    pub methods: HashMap<(Owner, Name), SymId>,
    pub impls: HashMap<SymId, (SymId, Vec<(Name, SymId)>)>,
    pub bounds: HashMap<(usize, Pos), Vec<(Name, SymId)>>,
    /// 每个补丁（文件，声明序号）改的是哪个声明。
    pub patch_targets: HashMap<(usize, usize), SymId>,
    /// 补丁的选择器里写的那个名字：`at call f` 的 f，`at match E` 的 E。
    pub selectors: HashMap<(usize, usize), Selector>,
    pub structural_selectors: HashMap<(usize, usize), HashMap<String, Selector>>,
    /// 每个 `extend` 声明扩展的是哪个类型。
    pub extends: HashMap<(usize, usize), SymId>,
    /// 每个引入名字的地方（文件，节点）对应的局部变量。
    pub binders: HashMap<(usize, NodeId), LocalId>,
    pub lambda_captures: HashMap<(usize, NodeId), Vec<LocalId>>,
    pub lambda_ids: HashMap<(usize, NodeId), crate::core::Id>,
    pub lambda_owners: HashMap<(usize, NodeId), SymId>,
    pub lambda_sites: HashMap<(usize, NodeId), NodeId>,
    /// 同一声明的多条通知共用一份条件和一组语义位置。
    pub(crate) condition_sites: HashMap<(usize, NodeId), NodeId>,
    /// 可能被补丁选中的节点处可见的局部变量，内层的在后。
    pub visible: HashMap<(usize, NodeId), Vec<(Name, LocalId)>>,
    /// 每个声明写的先后约束：（是不是 `after`，目标）。不在场的可选目标不记。
    pub orders: HashMap<SymId, Vec<(bool, SymId)>>,
    /// 原声明、约束在源码中的序号、解析到的目标。缺席的可选项不挤占后续位置。
    /// 生成器按这里的阶段声明排序，运行顺序图中的一条约束可以展开成多条边。
    pub order_targets: Vec<(SymId, usize, SymId)>,
    pub(crate) patch_orders: HashMap<SymId, Vec<crate::core::PatchOrder>>,
    /// 每个系统或生成器所在的阶段。
    pub phases: HashMap<SymId, SymId>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Default)]
pub(crate) struct SourceClaim {
    pub pure: bool,
    pub touches: Option<Vec<SymId>>,
}

impl Resolution {
    /// 显式 touches 声明所引用的状态，按书写顺序保留。
    pub fn declared_touches(&self) -> impl Iterator<Item = (SymId, &[SymId])> {
        self.claims.iter().filter_map(|(&owner, claim)| {
            claim.touches.as_deref().map(|roots| (SymId(owner), roots))
        })
    }

    /// 短名、模块名和完整路径都先绑定到声明，再取得原语的末段名字。
    pub(crate) fn intrinsic_name<'a>(&self, file: usize, expr: &'a Expr) -> Option<&'a Name> {
        if self.refs.get(&(file, expr.id)) != Some(&Target::Intrinsic) { return None; }
        match &expr.kind {
            ExprKind::Name(name) | ExprKind::Field { name, .. } => Some(name),
            _ => None,
        }
    }
}

pub const INTRINSIC_TYPES: &[&str] = &[
    "i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64", "f32", "f64", "fix", "bool", "Text", "Entity", "Map",
    "OrderedMap", "Set", "Id", "Wrap", "Sat", "Array",
];
const INTRINSIC_VALUES: &[&str] = &["todo"];

/// 所有模块自动引入的模块。
const PRELUDE: &str = "std.core";

impl Resolution {
    // 用已绑定的声明身份找先后约束。结构化编辑可以使多个声明拥有相同的行列。
    pub(crate) fn order_edges(&self, symbols: &[SymId]) -> Vec<(usize, usize)> {
        let indices: HashMap<_, _> = symbols.iter().enumerate().map(|(i, &sym)| (sym, i)).collect();
        let mut edges = vec![];
        for (index, sym) in symbols.iter().enumerate() {
            for (after, other) in self.orders.get(sym).into_iter().flatten() {
                if let Some(&other) = indices.get(other) {
                    edges.push(if *after { (other, index) } else { (index, other) });
                }
            }
        }
        edges
    }
}

pub fn resolve(program: &Program) -> Resolution {
    let mut r = declarations(program);
    if !r.out.diagnostics.is_empty() { return r.out; }
    r.imports = (0..program.files.len()).map(|file| r.imports_of(file)).collect();
    r.members();
    r.bodies();
    r.out.diagnostics.sort_by_key(|d| (d.file, d.pos.line, d.pos.col));
    r.out
}

/// 声明形式展开后，需先按正常的名字查找规则确定每条登记实际写入的表。
/// 随后降级会替换或删除条目，最终的声明编号和诊断仍由 resolve 生成。
pub(crate) fn top_level(program: &Program) -> impl Fn(usize, &Path) -> Option<(usize, usize)> {
    let names = TopLevel::new(program);
    move |file, path| names.declaration(file, path)
}

pub(crate) struct TopLevel<'a>(Resolver<'a>);

impl<'a> TopLevel<'a> {
    pub(crate) fn new(program: &'a Program) -> Self {
        let mut r = declarations(program);
        r.imports = (0..program.files.len()).map(|file| r.imports_of(file)).collect();
        Self(r)
    }

    pub(crate) fn declaration(&self, file: usize, path: &Path) -> Option<(usize, usize)> {
        let Target::Sym(id) = self.0.lookup_path(&Ctx::new(file), path)? else { return None };
        let sym = &self.0.out.symbols[id.0];
        Some((sym.file, sym.decl))
    }

    pub(crate) fn module(&self, file: usize, path: &Path) -> Option<Path> {
        match self.0.lookup_path(&Ctx::new(file), path) {
            Some(Target::Module(name)) => Some(name.split('.').map(str::to_owned).collect()),
            None if self.0.modules.contains_key(&path.join(".")) => Some(path.clone()),
            _ => None,
        }
    }
}

fn declarations(program: &Program) -> Resolver<'_> {
    let mut r = Resolver {
        program,
        out: Resolution::default(),
        modules: HashMap::new(),
        variants: HashMap::new(),
        fallbacks: HashMap::new(),
        entries: HashMap::new(),
        entry_values: HashMap::new(),
        imports: vec![],
        locals: 0,
        structural_sites: program.files.iter().any(|(_, file)| file.decls.iter().any(|decl| {
            matches!(&decl.kind, DeclKind::Patch(Patch { site: Site::Structure(_) | Site::Position(_) | Site::Node { .. }, .. }))
        })),
    };
    r.declare();
    r.out.runner = crate::framework::Bindings::collect(program, &r.out);
    r
}

struct Resolver<'a> {
    program: &'a Program,
    out: Resolution,
    /// 模块名到它声明的名字。
    modules: HashMap<String, HashMap<Name, SymId>>,
    variants: HashMap<SymId, Vec<Name>>,
    fallbacks: HashMap<(SymId, Name), SymId>,
    entries: HashMap<SymId, HashSet<Name>>,
    /// 每个条目的内容由哪个函数算出。
    entry_values: HashMap<(SymId, Name), SymId>,
    imports: Vec<Imports>,
    locals: u32,
    structural_sites: bool,
}

#[derive(Default)]
struct Imports {
    named: HashMap<Name, Target>,
    globs: Vec<String>,
}

/// 走一个函数体时的上下文。
struct Ctx {
    file: usize,
    scopes: Vec<Vec<(Name, LocalId)>>,
    generics: Vec<Name>,
    const_generics: Vec<Name>,
    length_generics: HashSet<Name>,
    associated: Option<(SymId, Vec<Name>)>,
    bounds: Vec<(Name, SymId)>,
    implementation: Option<SymId>,
    /// 在类型上的函数里，可以写 `Self`。
    has_self: bool,
    /// 在补丁里：`Some(这里能不能用 next)`。
    patch: Option<bool>,
    condition: Option<NodeId>,
    anchors: HashSet<Name>,
    in_lambda: bool,
    owner: Option<crate::core::Id>,
    owner_sym: Option<SymId>,
    lambda: Option<NodeId>,
}

impl Ctx {
    fn new(file: usize) -> Ctx {
        Ctx { file, scopes: vec![vec![]], generics: vec![], const_generics: vec![], length_generics: HashSet::new(), associated: None, bounds: vec![], implementation: None, has_self: false, patch: None, condition: None, anchors: HashSet::new(), in_lambda: false, owner: None, owner_sym: None, lambda: None }
    }

    fn visible(&self) -> Vec<(Name, LocalId)> {
        self.scopes.concat()
    }
}

impl<'a> Resolver<'a> {
    fn error(&mut self, file: usize, pos: Pos, message: impl Into<String>) {
        self.out.diagnostics.push(Diagnostic { file, pos, message: message.into() });
    }

    fn module_name(&self, file: usize) -> String {
        self.program.files[file].1.module.join(".")
    }

    fn kind(&self, id: SymId) -> SymKind {
        self.out.symbols[id.0].kind
    }

    fn bind(&mut self, ctx: &mut Ctx, binder: &Binder) {
        self.locals += 1;
        let local = LocalId(self.locals);
        self.out.binders.insert((ctx.file, binder.id), local);
        ctx.scopes.last_mut().unwrap().push((binder.name.clone(), local));
    }

    fn scoped<T>(&mut self, ctx: &mut Ctx, f: impl FnOnce(&mut Self, &mut Ctx) -> T) -> T {
        ctx.scopes.push(vec![]);
        let result = f(self, ctx);
        ctx.scopes.pop();
        result
    }

    // ---- 第一遍：声明 ----

    fn declare(&mut self) {
        let program = self.program;
        for (file, (_, ast)) in program.files.iter().enumerate() {
            let module = ast.module.join(".");
            if self.modules.contains_key(&module) {
                let mut duplicate = false;
                for decl in &ast.decls {
                    if let DeclKind::Routine(routine) = &decl.kind {
                        let name = routine.name.join(".");
                        if self.out.symbols.iter().any(|symbol| symbol.module == module && symbol.name == name) {
                            self.error(file, routine.name_pos, format!("`{name}` 声明了两次"));
                            duplicate = true;
                        }
                    }
                }
                if !duplicate { self.error(file, Pos { line: 1, col: 1 }, format!("模块 `{module}` 已经在别的文件里声明过")); }
                continue;
            }
            let mut names = HashMap::new();
            for (index, decl) in ast.decls.iter().enumerate() {
                if decl.private && matches!(decl.kind, DeclKind::Define(_) | DeclKind::Extend { .. }
                    | DeclKind::Patch(_) | DeclKind::Impl { .. } | DeclKind::Phase { .. })
                {
                    self.error(file, decl.pos, "`private` 只修饰具名的普通声明");
                }
                let (name, kind) = match &decl.kind {
                    DeclKind::Record { name, .. } => (name.clone(), SymKind::Record),
                    DeclKind::Enum { name, .. } => (name.clone(), SymKind::Enum),
                    DeclKind::Interface { name, .. } => (name.clone(), SymKind::Interface),
                    DeclKind::Impl { name, .. } => (name.clone(), SymKind::Impl),
                    DeclKind::Registry { name, .. } => (name.clone(), SymKind::Registry),
                    DeclKind::Stage { name, .. } => (name.clone(), SymKind::Stage),
                    DeclKind::Phase { name, .. } => (name.clone(), SymKind::Phase),
                    DeclKind::Const { name, .. } => (name.clone(), SymKind::Const),
                    DeclKind::State { name, .. } => (name.clone(), SymKind::State),
                    DeclKind::Generate { name, .. } => (name.clone(), SymKind::Generate),
                    DeclKind::Patch(patch) => (patch.name.clone(), SymKind::Patch),
                    DeclKind::Routine(routine) => (routine.name.join("."), SymKind::Routine),
                    DeclKind::Define(_) | DeclKind::Extend { .. } | DeclKind::Removed => continue,
                };
                let id = SymId(self.out.symbols.len());
                self.out.symbols.push(Symbol { module: module.clone(), name: name.clone(), kind, file, decl: index, private: decl.private });
                self.out.decl_syms.insert((file, index), id);

                let on_type = matches!(&decl.kind, DeclKind::Routine(routine) if routine.name.len() > 1);
                if on_type {
                    // 挂到类型上要先知道那个类型是谁，等引入表建好再做。
                } else if INTRINSIC_TYPES.contains(&name.as_str()) && name != "Entity" || INTRINSIC_VALUES.contains(&name.as_str()) {
                    self.error(file, decl.pos, format!("`{name}` 是内建的名字，不能另行声明"));
                } else if names.insert(name.clone(), id).is_some() {
                    self.error(file, decl.pos, format!("`{name}` 在这个模块里声明了两次"));
                }
                if let DeclKind::Enum { variants, .. } = &decl.kind {
                    let mut seen = vec![];
                    for variant in variants {
                        self.add_member(&mut seen, &variant.name, file, decl.pos, "变体");
                    }
                    self.variants.insert(id, seen);
                }
            }
            self.modules.insert(module, names);
        }
    }

    fn add_member(&mut self, members: &mut Vec<Name>, name: &Name, file: usize, pos: Pos, what: &str) {
        if members.contains(name) {
            self.error(file, pos, format!("{what} `{name}` 已经存在"));
        } else {
            members.push(name.clone());
        }
    }

    fn fallback_scopes(&mut self, file: usize, decl: usize, owner: SymId, variants: &[Variant]) {
        let ast = &self.program.files[file].1;
        for (at, variant) in variants.iter().enumerate().filter(|(_, v)| v.fallback.is_some()) {
            let scope = SymId(self.out.symbols.len());
            let name = fallback_name(&ast.decls[decl].kind, decl, &variant.name);
            self.out.symbols.push(Symbol {
                module: ast.module.join("."), name, kind: SymKind::Fallback(at), file, decl, private: true,
            });
            self.fallbacks.insert((owner, variant.name.clone()), scope);
        }
    }

    /// 类型上的函数、扩展加的变体、`define` 登记的条目。它们要用到名字查找。
    fn members(&mut self) {
        let program = self.program;
        for (file, (_, ast)) in program.files.iter().enumerate() {
            let ctx = Ctx::new(file);
            for (index, decl) in ast.decls.iter().enumerate() {
                match &decl.kind {
                    DeclKind::Routine(Routine { name, .. }) if name.len() > 1 => {
                        let (method, owner_path) = name.split_last().unwrap();
                        let owner = match self.lookup_path(&ctx, &owner_path.to_vec()) {
                            Some(Target::Sym(id)) if matches!(self.kind(id), SymKind::Record | SymKind::Enum) => {
                                Owner::Sym(id)
                            }
                            Some(Target::Intrinsic) if owner_path.last().is_some_and(|name| INTRINSIC_TYPES.contains(&name.as_str())) => {
                                Owner::Intrinsic(owner_path.last().unwrap().clone())
                            }
                            _ => {
                                self.error(file, decl.pos, format!("找不到类型 `{}`", owner_path.join(".")));
                                continue;
                            }
                        };
                        let id = self.out.decl_syms[&(file, index)];
                        if self.out.methods.insert((owner, method.clone()), id).is_some() {
                            self.error(file, decl.pos, format!("`{}` 声明了两次", name.join(".")));
                        }
                    }
                    DeclKind::Enum { variants, .. } => self.fallback_scopes(file, index, self.out.decl_syms[&(file, index)], variants),
                    DeclKind::Extend { target, variants, .. } => match self.lookup_path(&ctx, target) {
                        Some(Target::Sym(id)) if matches!(self.kind(id), SymKind::Record | SymKind::Enum) => {
                            self.out.extends.insert((file, index), id);
                            if self.kind(id) == SymKind::Enum {
                                let mut all = self.variants.remove(&id).unwrap();
                                for variant in variants {
                                    self.add_member(&mut all, &variant.name, file, decl.pos, "变体");
                                }
                                self.fallback_scopes(file, index, id, variants);
                                self.variants.insert(id, all);
                            }
                        }
                        _ => self.error(file, decl.pos, format!("找不到要扩展的类型 `{}`", target.join("."))),
                    },
                    DeclKind::Define(define) => {
                        if let ExprKind::Field { base, name } = &define.target.kind
                            && let Some(registry) = as_path(base)
                            && let Some(Target::Sym(id)) = self.lookup_path(&ctx, &registry)
                        {
                            if !self.entries.entry(id).or_default().insert(name.clone()) {
                                self.error(file, decl.pos, format!("`{}.{name}` 已经定义过", registry.join(".")));
                            } else if let ExprKind::Call { callee, .. } = &define.value.kind
                                && let ExprKind::Name(value) = &callee.kind
                                && value.starts_with('$')
                                && let Some(symbol) = self.modules[&ast.module.join(".")].get(value)
                            {
                                self.entry_values.insert((id, name.clone()), *symbol);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn imports_of(&mut self, file: usize) -> Imports {
        let mut imports = Imports::default();
        let program = self.program;
        for use_ in &program.files[file].1.uses {
            let pos = use_.pos;
            let path = use_.path.join(".");
            match &use_.names {
                Imported::All => {
                    if self.modules.contains_key(&path) {
                        imports.globs.push(path);
                    } else {
                        self.error(file, pos, format!("找不到模块 `{path}`"));
                    }
                }
                Imported::Some(names) => match self.modules.get(&path) {
                    Some(module) => {
                        let found: Vec<_> = names.iter().map(|n| (n.clone(), module.get(n).copied())).collect();
                        for (name, sym) in found {
                            match sym {
                                Some(id) if !self.out.symbols[id.0].visible_from(file) =>
                                    self.error(file, pos, format!("`{path}.{name}` 是模块私有声明")),
                                Some(id) => {
                                    imports.named.insert(name, Target::Sym(id));
                                }
                                None => self.error(file, pos, format!("模块 `{path}` 里没有 `{name}`")),
                            }
                        }
                    }
                    None => self.error(file, pos, format!("找不到模块 `{path}`")),
                },
                Imported::Itself => {
                    let (last, parent) = use_.path.split_last().unwrap();
                    let in_parent = self.modules.get(&parent.join(".")).and_then(|m| m.get(last)).copied();
                    if self.modules.contains_key(&path) {
                        imports.named.insert(last.clone(), Target::Module(path));
                    } else if let Some(id) = in_parent {
                        if self.out.symbols[id.0].visible_from(file) {
                            imports.named.insert(last.clone(), Target::Sym(id));
                        } else {
                            self.error(file, pos, format!("`{path}` 是模块私有声明"));
                        }
                    } else {
                        self.error(file, pos, format!("找不到 `{path}`"));
                    }
                }
            }
        }
        imports
    }

    // ---- 查找 ----

    fn lookup(&self, ctx: &Ctx, name: &str) -> Option<Target> {
        let local = ctx.scopes.iter().rev().flat_map(|scope| scope.iter().rev()).find(|(n, _)| n == name);
        if let Some((_, id)) = local {
            return Some(Target::Local(*id));
        }
        if ctx.const_generics.iter().any(|param| param == name) {
            return Some(Target::ConstGeneric);
        }
        if name == "next" && ctx.patch == Some(true) {
            return Some(Target::Next);
        }
        let own = self.module_name(ctx.file);
        let imports = self.imports.get(ctx.file);
        if let Some(target) = imports.and_then(|i| i.named.get(name)) {
            if let Target::Sym(id) = target {
                if self.out.runner.primitives.contains(id) {
                    return Some(Target::Intrinsic);
                }
            }
            return Some(target.clone());
        }
        let globs = imports.into_iter().flat_map(|i| i.globs.iter().map(String::as_str));
        for module in std::iter::once(own.as_str()).chain(globs).chain([PRELUDE]) {
            if let Some(id) = self.modules.get(module).and_then(|m| m.get(name)) {
                if !self.out.symbols[id.0].visible_from(ctx.file) { continue; }
                if self.out.runner.primitives.contains(id) {
                    return Some(Target::Intrinsic);
                }
                return Some(Target::Sym(*id));
            }
        }
        let intrinsic = INTRINSIC_TYPES.contains(&name) && name != "Entity" || INTRINSIC_VALUES.contains(&name);
        intrinsic.then_some(Target::Intrinsic)
    }

    /// 名字链 `a.b.c`：先解析开头，再逐段取成员。开头是一个可见的名字，
    /// 或者一个整段写出的模块名（不必先引入）。
    fn lookup_path(&self, ctx: &Ctx, path: &Path) -> Option<Target> {
        let (first, rest) = path.split_first()?;
        if let Some(target) = self.lookup(ctx, first) {
            return self.chain(ctx.file, target, first, rest);
        }
        let split = (1..path.len()).rev().find(|&split| self.modules.contains_key(&path[..split].join(".")))?;
        self.chain(ctx.file, Target::Module(path[..split].join(".")), &path[split - 1], &path[split..])
    }

    fn chain<'p>(&self, file: usize, mut target: Target, mut name: &'p Name, rest: &'p [Name]) -> Option<Target> {
        for member in rest {
            target = self.member(file, &target, name, member).ok()??;
            name = member;
        }
        Some(target)
    }

    /// `base.member`。`Ok(None)` 表示 base 是一个值，member 是它的字段，留给类型检查。
    fn member(&self, file: usize, base: &Target, base_name: &str, member: &str) -> Result<Option<Target>, String> {
        match base {
            Target::Sym(id) => match self.kind(*id) {
                SymKind::Enum if self.variants[id].iter().any(|v| v == member) => {
                    Ok(Some(Target::Variant(*id, member.into())))
                }
                SymKind::Registry if self.entries.get(id).is_some_and(|e| e.contains(member)) => {
                    Ok(Some(Target::Entry(*id, member.into())))
                }
                SymKind::Impl => {
                    let symbol = &self.out.symbols[id.0];
                    let DeclKind::Impl { methods, .. } = &self.program.files[symbol.file].1.decls[symbol.decl].kind else { unreachable!() };
                    Ok(methods.iter().find(|(name, _)| name == member)
                        .map(|(_, name)| Target::Method(self.modules[&symbol.module][name])))
                }
                SymKind::Record | SymKind::Enum => match self.out.methods.get(&(Owner::Sym(*id), member.into())) {
                    Some(method) if self.out.symbols[method.0].visible_from(file) => Ok(Some(Target::Method(*method))),
                    Some(_) => Err(format!("`{base_name}.{member}` 是模块私有声明")),
                    None if self.kind(*id) == SymKind::Enum => Err(format!("枚举 `{base_name}` 没有变体 `{member}`")),
                    None => Err(format!("`{base_name}` 上没有函数 `{member}`")),
                },
                SymKind::Registry => Err(format!("注册表 `{base_name}` 里没有 `{member}`")),
                _ => Ok(None),
            },
            Target::Module(module) => match self.modules[module].get(member) {
                Some(id) if !self.out.symbols[id.0].visible_from(file) => Err(format!("`{module}.{member}` 是模块私有声明")),
                Some(id) if self.out.runner.primitives.contains(id) => Ok(Some(Target::Intrinsic)),
                Some(id) => Ok(Some(Target::Sym(*id))),
                None => Err(format!("模块 `{module}` 里没有 `{member}`")),
            },
            _ => Ok(None),
        }
    }

    // ---- 第二遍：函数体 ----

    fn bodies(&mut self) {
        let program = self.program;
        for (file, (_, ast)) in program.files.iter().enumerate() {
            for (index, decl) in ast.decls.iter().enumerate() {
                let ctx = &mut Ctx::new(file);
                ctx.owner_sym = self.out.decl_syms.get(&(file, index)).copied();
                ctx.owner = ctx.owner_sym.map(|id| {
                    let symbol = &self.out.symbols[id.0];
                    crate::core::Id::named(symbol.module.clone(), symbol.name.clone())
                });
                if let Some(owner) = &mut ctx.owner {
                    default_fields::restore_scope(owner);
                }
                let pos = decl.pos;
                match &decl.kind {
                    DeclKind::Record { fields, .. } => self.fields(ctx, fields, pos),
                    DeclKind::Enum { variants, .. } => self.variants(ctx, variants),
                    DeclKind::Interface { assoc, methods, .. } => {
                        let mut names = vec![];
                        for name in assoc {
                            if name == "Self" { self.error(file, pos, "关联类型不能叫 `Self`"); }
                            self.add_member(&mut names, name, file, pos, "关联类型");
                        }
                        ctx.associated = Some((self.out.decl_syms[&(file, index)], assoc.clone()));
                        ctx.has_self = true;
                        let mut names = vec![];
                        for method in methods {
                            self.add_member(&mut names, &method.name[0], file, method.name_pos, "接口方法");
                            let mut params = vec![];
                            for param in &method.params {
                                self.add_member(&mut params, &param.binder.name, file, method.name_pos, "参数");
                                self.type_(ctx, &param.ty);
                            }
                            if let Some(ty) = &method.result { self.type_(ctx, ty); }
                        }
                    }
                    DeclKind::Impl { generics, iface, for_type, assoc, methods, store, .. } => {
                        let names = generics.iter().map(|(name, _, _)| name.clone()).collect::<Vec<_>>();
                        let constants = generics.iter().filter_map(|(name, ty, _)| Some((name.clone(), ty.clone()?))).collect::<Vec<_>>();
                        let bounds = generics.iter().flat_map(|(name, _, bounds)| bounds.iter().map(move |bound| (name.clone(), bound.clone()))).collect::<Vec<_>>();
                        self.generic_params(ctx, &names, &constants, &bounds, pos);
                        self.type_(ctx, for_type);
                        if let Some(store) = store { self.expr(ctx, store); }
                        let mut names = vec![];
                        for (name, ty) in assoc {
                            self.add_member(&mut names, name, file, pos, "关联类型绑定");
                            self.type_(ctx, ty);
                        }
                        let mut names = vec![];
                        for (name, _) in methods { self.add_member(&mut names, name, file, pos, "实现方法"); }
                        if let Some(Target::Sym(iface)) = self.lookup_path(ctx, iface) && self.kind(iface) == SymKind::Interface {
                            let implementation = self.out.decl_syms[&(file, index)];
                            let interface = &self.out.symbols[iface.0];
                            if (interface.name == "TypeIndex" && interface.module == PRELUDE) != store.is_some() {
                                self.error(file, pos, "关联位置需要 TypeIndex<T> 接口");
                            }
                            let methods = methods.iter().map(|(name, symbol)| (name.clone(), self.modules[&self.module_name(file)][symbol])).collect();
                            self.out.impls.insert(implementation, (iface, methods));
                        } else {
                            self.error(file, pos, format!("找不到接口 `{}`", iface.join(".")));
                        }
                    }
                    DeclKind::Registry { entry, .. } => self.type_(ctx, entry),
                    DeclKind::Stage { order, .. } => self.orders(ctx, order, SymKind::Stage, pos),
                    DeclKind::Phase { order, .. } => self.orders(ctx, order, SymKind::Phase, pos),
                    DeclKind::Define(define) => self.define(ctx, define),
                    DeclKind::Generate { stage, order, body, .. } => {
                        self.expect(ctx, stage, SymKind::Stage, "数据阶段", pos);
                        if let Some(Target::Sym(id)) = self.lookup_path(ctx, stage) {
                            self.out.phases.insert(ctx.owner_sym.unwrap(), id);
                        }
                        self.stage_orders(ctx, order, pos);
                        self.block(ctx, body);
                    }
                    DeclKind::State { ty, param, value, .. } => {
                        if let Some((name, bounds)) = param {
                            let bounds = bounds.iter().map(|b| (name.clone(), b.clone())).collect::<Vec<_>>();
                            self.generic_params(ctx, std::slice::from_ref(name), &[], &bounds, pos);
                        }
                        self.type_(ctx, ty);
                        if let Some(value) = value { self.expr(ctx, value); }
                    }
                    DeclKind::Const { ty, value, .. } => {
                        self.type_(ctx, ty);
                        self.expr(ctx, value);
                    }
                    DeclKind::Routine(routine) => self.routine(ctx, routine, pos),
                    DeclKind::Extend { fields, variants, .. } => {
                        // 扩展的匿名函数由引入该成员的模块持有，不能借用被扩展类型所在的包。
                        if let Some(target) = self.out.extends.get(&(file, index)) {
                            ctx.owner_sym = Some(*target);
                            ctx.owner = Some(crate::core::Id::named(ast.module.join("."), format!("$extend.{index}")));
                        }
                        self.fields(ctx, fields, pos);
                        self.variants(ctx, variants);
                    }
                    DeclKind::Patch(patch) => self.patch(ctx, patch, pos, index),
                    DeclKind::Removed => {}
                }
            }
        }
        // 等所有生成器都确定阶段后再连边。按阶段声明匹配，不能混用其他模块
        // 的同名阶段。已安装模块没有相应贡献时，optional 也不能忽略（W-3）。
        let mut contributors = HashMap::<_, Vec<SymId>>::new();
        for (index, symbol) in self.out.symbols.iter().enumerate() {
            if symbol.kind == SymKind::Generate && let Some(&stage) = self.out.phases.get(&SymId(index)) {
                let module = program.files[symbol.file].1.module.as_slice();
                contributors.entry((module, stage)).or_default().push(SymId(index));
            }
        }
        for &(owner, index, stage) in &self.out.order_targets {
            let symbol = &self.out.symbols[owner.0];
            let decl = &program.files[symbol.file].1.decls[symbol.decl];
            let DeclKind::Generate { order, .. } = &decl.kind else { continue };
            let constraint = &order[index];
            let (_, module) = constraint.target.split_last().unwrap();
            if let Some(targets) = contributors.get(&(module, stage)) {
                self.out.orders.entry(owner).or_default()
                    .extend(targets.iter().map(|&id| (constraint.after, id)));
            } else {
                self.out.diagnostics.push(Diagnostic {
                    file: symbol.file,
                    pos: decl.pos,
                    message: format!("先后约束里找不到数据生成器 `{}`", constraint.target.join(".")),
                });
            }
        }
    }

    fn fields(&mut self, ctx: &mut Ctx, fields: &[Field], pos: Pos) {
        let mut seen = vec![];
        for field in fields {
            self.add_member(&mut seen, &field.name, ctx.file, pos, "字段");
            self.type_(ctx, &field.ty);
            if let Some(default) = &field.default {
                self.expr(ctx, default);
            }
        }
    }

    fn variants(&mut self, ctx: &mut Ctx, variants: &[Variant]) {
        for variant in variants {
            self.scoped(ctx, |r, ctx| {
                for (name, ty) in &variant.payload {
                    r.type_(ctx, ty);
                    if let Some(name) = name {
                        r.bind(ctx, name);
                    }
                }
                if let Some(fallback) = &variant.fallback {
                    r.expr(ctx, fallback);
                }
            });
        }
    }

    fn expect(&mut self, ctx: &Ctx, path: &Path, kind: SymKind, what: &str, pos: Pos) {
        let found = matches!(self.lookup_path(ctx, path), Some(Target::Sym(id)) if self.kind(id) == kind);
        if !found {
            self.error(ctx.file, pos, format!("找不到{what} `{}`", path.join(".")));
        }
    }

    fn is_system(&self, id: SymId) -> bool {
        let symbol = &self.out.symbols[id.0];
        matches!(&self.program.files[symbol.file].1.decls[symbol.decl].kind,
            DeclKind::Routine(Routine { flavor: RoutineKind::System, .. }))
    }

    /// 先后约束的目标。`optional` 的目标所在的模块没装时，这条约束不生效。
    fn orders(&mut self, ctx: &Ctx, orders: &[Order], kind: SymKind, pos: Pos) {
        for (index, order) in orders.iter().enumerate() {
            // 函数里只有系统排先后。
            let target = match self.lookup_path(ctx, &order.target) {
                Some(Target::Sym(id)) if self.kind(id) == kind && (kind != SymKind::Routine || self.is_system(id)) => Some(id),
                _ => None,
            };
            let found = target.is_some();
            if let Some(id) = target {
                let owner = ctx.owner_sym.unwrap();
                self.out.order_targets.push((owner, index, id));
                self.out.orders.entry(owner).or_default().push((order.after, id));
            }
            let module = order.target[..order.target.len() - 1].join(".");
            // use corp.rules 后写 optional rules.missing 仍指向已安装的模块。
            let absent = order.target.len() > 1 && !self.modules.contains_key(&module)
                && self.lookup(ctx, &order.target[0]).is_none();
            if kind == SymKind::Patch {
                let name = target.map(|id| {
                    let sym = &self.out.symbols[id.0];
                    crate::core::Id::named(sym.module.clone(), sym.name.clone())
                }).unwrap_or_else(|| crate::core::Id::named(module, order.target.last().unwrap().clone()));
                self.out.patch_orders.entry(ctx.owner_sym.unwrap()).or_default().push(crate::core::PatchOrder {
                    after: order.after, optional: order.optional, target: name,
                });
            }
            if !(found || order.optional && absent) {
                self.error(ctx.file, pos, format!("先后约束里找不到 `{}`", order.target.join(".")));
            }
        }
    }

    /// 数据生成器的先后约束写作 `模块.阶段`：那个模块在该阶段的全部贡献。
    fn stage_orders(&mut self, ctx: &Ctx, orders: &[Order], pos: Pos) {
        for (index, order) in orders.iter().enumerate() {
            let (stage, module) = order.target.split_last().unwrap();
            if self.modules.contains_key(&module.join(".")) {
                match self.lookup(ctx, stage) {
                    Some(Target::Sym(id)) if self.kind(id) == SymKind::Stage => {
                        self.out.order_targets.push((ctx.owner_sym.unwrap(), index, id));
                    }
                    _ => self.error(ctx.file, pos, format!("找不到数据阶段 `{stage}`")),
                }
            } else if !order.optional {
                self.error(ctx.file, pos, format!("找不到模块 `{}`", module.join(".")));
            }
        }
    }

    fn routine(&mut self, ctx: &mut Ctx, routine: &Routine, pos: Pos) {
        let mut assertion = SourceClaim::default();
        for claim in &routine.claims {
            match claim {
                Claim::Pure => assertion.pure = true,
                Claim::Touches(paths) => {
                    let roots = assertion.touches.get_or_insert_with(Vec::new);
                    for path in paths {
                        match self.lookup_path(ctx, path) {
                            Some(Target::Sym(id)) if matches!(self.kind(id), SymKind::State | SymKind::Record) => roots.push(id),
                            _ => self.error(ctx.file, pos, format!("`touches` 找不到状态 `{}`", path.join("."))),
                        }
                    }
                }
                Claim::NoSuspend => (),
            }
        }
        if assertion.pure || assertion.touches.is_some() {
            self.out.claims.insert(ctx.owner_sym.unwrap().0, assertion);
        }
        ctx.implementation = routine.implementation.as_ref().map(|name| self.modules[&self.module_name(ctx.file)][name]);
        self.generic_params(ctx, &routine.generics, &routine.const_generics, &routine.bounds, routine.name_pos);
        ctx.has_self = routine.name.len() > 1;
        if let Some(phase) = &routine.phase {
            self.expect(ctx, &vec![phase.clone()], SymKind::Phase, "阶段", pos);
            if let Some(Target::Sym(id)) = self.lookup(ctx, phase) {
                self.out.phases.insert(ctx.owner_sym.unwrap(), id);
            }
        }
        self.orders(ctx, &routine.order, SymKind::Routine, pos);
        for param in &routine.params {
            self.type_(ctx, &param.ty);
            if let Some(default) = &param.default {
                self.expr(ctx, default);
            }
            self.bind(ctx, &param.binder);
        }
        if let Some(result) = &routine.result {
            self.type_(ctx, result);
        }
        if let Some(body) = &routine.body {
            self.block(ctx, body);
        }
    }

    fn generic_params(&mut self, ctx: &mut Ctx, generics: &[Name], constants: &[(Name, std::sync::Arc<Type>)], bounds: &[(Name, Path)], pos: Pos) {
        ctx.const_generics = constants.iter().map(|(name, _)| name.clone()).collect();
        ctx.length_generics = constants.iter().filter_map(|(name, ty)| {
            matches!(&**ty, Type::Named { path, args, .. } if path.as_slice() == ["i32"] && args.is_empty()).then(|| name.clone())
        }).collect();
        ctx.generics = generics.iter().filter(|name| !ctx.const_generics.contains(name)).cloned().collect();
        let mut names = HashSet::new();
        for name in generics {
            if !names.insert(name) {
                self.error(ctx.file, pos, format!("泛型形参 `{name}` 重复"));
            }
        }
        for (_, ty) in constants { self.type_(ctx, ty); }
        for (name, bound) in bounds {
            if let Some(Target::Sym(iface)) = self.lookup_path(ctx, bound) && self.kind(iface) == SymKind::Interface {
                if ctx.bounds.contains(&(name.clone(), iface)) {
                    self.error(ctx.file, pos, format!("泛型形参 `{name}` 的接口约束 `{}` 重复", bound.join(".")));
                    continue;
                }
                self.out.bounds.entry((ctx.file, pos)).or_default().push((name.clone(), iface));
                ctx.bounds.push((name.clone(), iface));
            } else {
                self.error(ctx.file, pos, format!("找不到约束指定的接口 `{}`", bound.join(".")));
            }
        }
    }

    fn type_(&mut self, ctx: &Ctx, ty: &Type) {
        match ty {
            Type::Array(element) | Type::Optional(element) => self.type_(ctx, element),
            Type::FixedArray(element, length) => {
                self.type_(ctx, element);
                if let ExprKind::Name(name) = &length.kind && ctx.const_generics.contains(name) {
                    if ctx.length_generics.contains(name) {
                        self.out.refs.insert((ctx.file, length.id), Target::ConstGeneric);
                    } else {
                        self.error(ctx.file, length.pos, "数组长度的常量形参必须是 `i32`");
                    }
                }
            }
            Type::Tuple(items) => items.iter().for_each(|item| self.type_(ctx, item)),
            Type::Function { params, result, .. } => {
                params.iter().for_each(|(_, ty)| self.type_(ctx, ty));
                self.type_(ctx, result);
            }
            Type::EntryOf { id, registry } => {
                if let Some(target) = self.lookup_path(ctx, registry) { self.out.refs.insert((ctx.file, *id), target); }
            }
            Type::Named { id, pos, path, args } => {
                let name = path.join(".");
                if let Some(implementation) = ctx.implementation {
                    let symbol = &self.out.symbols[implementation.0];
                    let DeclKind::Impl { assoc, .. } = &self.program.files[symbol.file].1.decls[symbol.decl].kind else { unreachable!() };
                    let target = if path.len() == 1 && name == "Self" {
                        Some(Target::ImplSelf(implementation))
                    } else if (path.len() == 1 || (path.len() == 2 && path[0] == "Self"))
                        && assoc.iter().any(|(name, _)| name == path.last().unwrap())
                    {
                        Some(Target::ImplAssociated(implementation))
                    } else { None };
                    if let Some(target) = target {
                        if !args.is_empty() { self.error(ctx.file, *pos, "实现类型不能带额外的类型实参"); }
                        self.out.refs.insert((ctx.file, *id), target);
                        return;
                    }
                }
                if let Some((iface, assoc)) = &ctx.associated
                    && (path.len() == 1 || (path.len() == 2 && path[0] == "Self"))
                    && assoc.contains(path.last().unwrap())
                {
                    if !args.is_empty() { self.error(ctx.file, *pos, "关联类型不能带类型实参"); }
                    self.out.refs.insert((ctx.file, *id), Target::Associated(*iface, "Self".into()));
                    return;
                }
                if let [parameter, item] = path.as_slice() && ctx.generics.contains(parameter) {
                    let mut matches = ctx.bounds.iter().filter(|(name, _)| name == parameter).filter_map(|(_, iface)| {
                        let symbol = &self.out.symbols[iface.0];
                        let DeclKind::Interface { assoc, .. } = &self.program.files[symbol.file].1.decls[symbol.decl].kind else { unreachable!() };
                        assoc.contains(item).then_some(*iface)
                    });
                    match (matches.next(), matches.next()) {
                        (Some(iface), None) if args.is_empty() => { self.out.refs.insert((ctx.file, *id), Target::Associated(iface, parameter.clone())); }
                        (Some(_), Some(_)) => self.error(ctx.file, *pos, format!("关联类型 `{name}` 不唯一")),
                        _ => self.error(ctx.file, *pos, format!("找不到不带类型实参的关联类型 `{name}`")),
                    }
                    return;
                }
                let generic = path.len() == 1 && (ctx.generics.contains(&path[0]) || (ctx.has_self && path[0] == "Self"));
                let target = if generic { Some(Target::Generic) } else { self.lookup_path(ctx, path) };
                match &target {
                    Some(Target::Generic) if !args.is_empty() => {
                        self.error(ctx.file, *pos, format!("类型参数 `{name}` 不能再带类型参数"))
                    }
                    Some(Target::Generic) => {}
                    Some(Target::Intrinsic) if path.last().is_some_and(|name| INTRINSIC_TYPES.contains(&name.as_str())) => {}
                    Some(Target::Sym(sym)) if matches!(self.kind(*sym), SymKind::Record | SymKind::Enum) => {}
                    Some(_) => return self.error(ctx.file, *pos, format!("`{name}` 不是类型")),
                    None => return self.error(ctx.file, *pos, format!("找不到类型 `{name}`")),
                }
                let is_id = target == Some(Target::Intrinsic) && name == "Id";
                self.out.refs.insert((ctx.file, *id), target.unwrap());
                if is_id {
                    self.registry_arg(ctx, args, *pos);
                } else {
                    args.iter().for_each(|arg| self.type_(ctx, arg));
                }
            }
        }
    }

    /// `Id<R>` 的参数是一个注册表，不是类型。
    fn registry_arg(&mut self, ctx: &Ctx, args: &[Type], pos: Pos) {
        if let [Type::Named { id, path, args, .. }] = args
            && args.is_empty()
            && let Some(Target::Sym(sym)) = self.lookup_path(ctx, path)
            && self.kind(sym) == SymKind::Registry
        {
            self.out.refs.insert((ctx.file, *id), Target::Sym(sym));
        } else {
            self.error(ctx.file, pos, "`Id<…>` 的参数应当是一个注册表");
        }
    }

    fn define(&mut self, ctx: &mut Ctx, define: &Define) {
        // `R.name` 是在登记新条目，不是引用已有的；只解析注册表本身。
        match &define.target.kind {
            ExprKind::Field { base, .. } => self.expr(ctx, base),
            _ => self.expr(ctx, &define.target),
        }
        self.expr(ctx, &define.value);
    }

    fn record_scope(&mut self, ctx: &Ctx, node: NodeId) {
        if let Some(lambda) = ctx.lambda {
            self.out.lambda_sites.insert((ctx.file, node), lambda);
        } else if let Some(root) = ctx.condition {
            self.out.condition_sites.insert((ctx.file, node), root);
        }
    }

    fn block(&mut self, ctx: &mut Ctx, block: &Block) {
        self.record_scope(ctx, block.id);
        if self.structural_sites || ctx.patch.is_some() {
            self.out.visible.insert((ctx.file, block.id), ctx.visible());
        }
        self.scoped(ctx, |r, ctx| block.stmts.iter().for_each(|stmt| r.stmt(ctx, stmt)));
    }

    fn stmt(&mut self, ctx: &mut Ctx, stmt: &Stmt) {
        self.record_scope(ctx, stmt.id);
        if let Some(label) = &stmt.label {
            if !ctx.anchors.insert(label.clone()) {
                self.error(ctx.file, stmt.pos, format!("锚点 `#{label}` 在同一声明中出现了两次"));
            }
        }
        if stmt.label.is_some() || self.structural_sites {
            self.out.visible.insert((ctx.file, stmt.id), ctx.visible());
        }
        match &stmt.kind {
            StmtKind::Let { pattern, ty, value, .. } => {
                if let Some(ty) = ty {
                    self.type_(ctx, ty);
                }
                if let Some(value) = value {
                    self.expr(ctx, value);
                }
                self.out.visible.insert((ctx.file, stmt.id), ctx.visible());
                self.pattern(ctx, pattern, stmt.pos);
            }
            StmtKind::Alias { binder, place } => {
                self.expr(ctx, place);
                self.bind(ctx, binder);
            }
            StmtKind::Assign { place, value, .. } => {
                self.expr(ctx, place);
                self.expr(ctx, value);
            }
            StmtKind::Guard { conds, otherwise } => {
                // 条件里绑定的名字在 guard 之后可见，在 else 块里不可见。
                self.block(ctx, otherwise);
                self.conds(ctx, conds, stmt.pos);
            }
            StmtKind::While { conds, body } => self.scoped(ctx, |r, ctx| {
                r.conds(ctx, conds, stmt.pos);
                r.block(ctx, body);
            }),
            StmtKind::Loop(body) | StmtKind::Defer(body) => self.block(ctx, body),
            StmtKind::For { pattern, iter, body } => {
                self.expr(ctx, iter);
                self.scoped(ctx, |r, ctx| {
                    r.pattern(ctx, pattern, stmt.pos);
                    r.block(ctx, body);
                });
            }
            StmtKind::With { binder, source, body } => {
                self.expr(ctx, source);
                self.scoped(ctx, |r, ctx| {
                    r.bind(ctx, binder);
                    r.block(ctx, body);
                });
            }
            StmtKind::Return(value) => value.iter().for_each(|value| self.expr(ctx, value)),
            StmtKind::Start(expr) | StmtKind::Expr(expr) => self.expr(ctx, expr),
            StmtKind::Yield { .. } if ctx.in_lambda => self.error(ctx.file, stmt.pos, "匿名函数不能 `yield`"),
            StmtKind::Break | StmtKind::Continue | StmtKind::Yield { .. } => {}
        }
    }

    fn conds(&mut self, ctx: &mut Ctx, conds: &[Cond], pos: Pos) {
        for cond in conds {
            match cond {
                Cond::Test(expr) => self.expr(ctx, expr),
                Cond::Let { pattern, value } => {
                    self.expr(ctx, value);
                    self.pattern(ctx, pattern, pos);
                }
                Cond::Alias { binder, place } => {
                    self.expr(ctx, place);
                    self.bind(ctx, binder);
                }
            }
        }
    }

    fn pattern(&mut self, ctx: &mut Ctx, pattern: &Pattern, pos: Pos) {
        match pattern {
            Pattern::Wildcard => {}
            Pattern::Bind(binder) => self.bind(ctx, binder),
            Pattern::Literal(expr) => self.expr(ctx, expr),
            Pattern::Tuple(items) => items.iter().for_each(|item| self.pattern(ctx, item, pos)),
            Pattern::Variant { id, name, args } => {
                match self.lookup_path(ctx, name) {
                    Some(target @ Target::Variant(..)) => {
                        self.out.refs.insert((ctx.file, *id), target);
                    }
                    _ => self.error(ctx.file, pos, format!("`{}` 不是枚举的变体", name.join("."))),
                }
                args.iter().for_each(|arg| self.pattern(ctx, arg, pos));
            }
        }
    }

    fn expr(&mut self, ctx: &mut Ctx, expr: &Expr) {
        let key = (ctx.file, expr.id);
        if let Some(ty) = self.program.files[ctx.file].1.state_args.get(&expr.id) {
            self.type_(ctx, ty);
            if !as_path(expr).and_then(|p| self.lookup_path(ctx, &p)).is_some_and(|t| matches!(t, Target::Sym(id) if self.kind(id) == SymKind::State)) {
                self.error(ctx.file, expr.pos, "类型实参需要泛型状态根");
            }
        }
        self.record_scope(ctx, expr.id);
        if self.structural_sites {
            self.out.visible.insert(key, ctx.visible());
        }
        match &expr.kind {
            ExprKind::Int(_) | ExprKind::Decimal(_) | ExprKind::Str(_) | ExprKind::Bool(_) | ExprKind::None => {}
            ExprKind::Name(name) => match self.lookup(ctx, name) {
                Some(target) => {
                    self.out.refs.insert(key, target);
                }
                // 旧定时器只在表达式找不到同名绑定时可见，不占用模块名或声明名。
                None if name == "schedule" => {
                    self.out.refs.insert(key, Target::Intrinsic);
                }
                None if ctx.patch.is_some() && (name == "host" || name == "next") => {
                    self.error(ctx.file, expr.pos, format!("`{name}` 不能用在这里"))
                }
                None if name == "default" =>
                    self.error(ctx.file, expr.pos, "`default` 只能写在模块变量的初值里；这里请写出值，结构体有默认值的字段可以省略"),
                None => {
                    let mut modules: Vec<_> = self.out.symbols.iter()
                        .filter(|s| s.kind == SymKind::State && s.name == *name)
                        .map(|s| s.module.as_str()).collect();
                    modules.sort_unstable();
                    let message = if modules.is_empty() { format!("找不到名字 `{name}`") }
                        else { format!("没有引入资源 `{name}`；它在模块 `{}` 中", modules.join("`、`")) };
                    self.error(ctx.file, expr.pos, message);
                }
            },
            ExprKind::Field { base, name } => self.field(ctx, expr, base, name),
            ExprKind::Tuple(items) | ExprKind::Array(items) => items.iter().for_each(|item| self.expr(ctx, item)),
            ExprKind::Record { ty, fields } => {
                match self.lookup_path(ctx, ty) {
                    Some(target @ Target::Sym(_)) => {
                        self.out.refs.insert(key, target);
                    }
                    _ => self.error(ctx.file, expr.pos, format!("找不到类型 `{}`", ty.join("."))),
                }
                fields.iter().for_each(|(_, value)| self.expr(ctx, value));
            }
            ExprKind::Update { base, fields } => {
                self.expr(ctx, base);
                fields.iter().for_each(|(_, value)| self.expr(ctx, value));
            }
            ExprKind::Index { base, index } => {
                self.expr(ctx, base);
                if let ExprKind::Name(name) = &index.kind {
                    let generic = ctx.generics.contains(name);
                    let ty = self.lookup(&Ctx::new(ctx.file), name).is_some_and(|t| match t {
                        Target::Sym(id) => matches!(self.kind(id), SymKind::Record | SymKind::Enum),
                        Target::Intrinsic => INTRINSIC_TYPES.contains(&name.as_str()),
                        _ => false,
                    });
                    if (generic || ty) && matches!(self.lookup(ctx, name), Some(Target::Local(_) | Target::ConstGeneric)) {
                        self.error(ctx.file, index.pos, format!("下标 `{name}` 既是类型又是值"));
                    }
                    if generic {
                        self.out.refs.insert((ctx.file, index.id), Target::Generic);
                        return;
                    }
                }
                self.expr(ctx, index);
            }
            ExprKind::Call { callee, const_args, args } => {
                self.out.visible.insert(key, ctx.visible());
                self.expr(ctx, callee);
                let columns = match self.out.refs.get(&(ctx.file, callee.id)) {
                    Some(Target::Intrinsic) => crate::framework::column_args(callee),
                    None => crate::framework::column_method(callee),
                    _ => false,
                };
                for Arg { value: arg, .. } in const_args.iter().flatten() {
                    if columns {
                        self.expr(ctx, arg);
                        continue;
                    }
                    match &arg.kind {
                        ExprKind::Int(_) | ExprKind::Decimal(_) => (),
                        ExprKind::Unary { op: UnOp::Neg, operand } if matches!(operand.kind, ExprKind::Int(_) | ExprKind::Decimal(_)) => (),
                        ExprKind::Name(name) if ctx.const_generics.contains(name) => {
                            self.out.refs.insert((ctx.file, arg.id), Target::ConstGeneric);
                        }
                        _ => self.error(ctx.file, arg.pos, "常量实参必须是数值字面值或常量形参"),
                    }
                }
                args.iter().for_each(|arg| self.expr(ctx, &arg.value));
            }
            ExprKind::Unary { operand, .. } => self.expr(ctx, operand),
            ExprKind::Binary { left, right, .. } => {
                self.expr(ctx, left);
                self.expr(ctx, right);
            }
            ExprKind::Try(inner) if matches!(inner.kind, ExprKind::Field { .. }) => {
                if let ExprKind::Field { base, name } = &inner.kind
                    && let Some(path) = as_path(base)
                    && let Some(Target::Sym(id)) = self.lookup_path(ctx, &path)
                    && self.kind(id) == SymKind::Registry
                    && !self.entries.get(&id).is_some_and(|items| items.contains(name))
                {
                    self.out.refs.insert((ctx.file, inner.id), Target::MissingEntry(id));
                } else { self.expr(ctx, inner); }
            }
            ExprKind::Try(inner) | ExprKind::Force(inner) => self.expr(ctx, inner),
            ExprKind::Labeled { label, inner } => {
                if !ctx.anchors.insert(label.clone()) {
                    self.error(ctx.file, expr.pos, format!("锚点 `#{label}` 在同一声明中出现了两次"));
                }
                self.out.visible.insert(key, ctx.visible());
                self.expr(ctx, inner);
            }
            ExprKind::If { conds, then, otherwise } => {
                self.scoped(ctx, |r, ctx| {
                    r.conds(ctx, conds, expr.pos);
                    r.block(ctx, then);
                });
                if let Some(otherwise) = otherwise {
                    self.expr(ctx, otherwise);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.out.visible.insert(key, ctx.visible());
                self.expr(ctx, scrutinee);
                for arm in arms {
                    self.scoped(ctx, |r, ctx| {
                        r.pattern(ctx, &arm.pattern, expr.pos);
                        r.expr(ctx, &arm.body);
                    });
                }
            }
            ExprKind::Block(block) => self.block(ctx, block),
            ExprKind::Lambda { params, result, body } => {
                let Some(owner) = ctx.owner.clone() else {
                    return self.error(ctx.file, expr.pos, "匿名函数需要所属声明的身份");
                };
                let id = crate::core::Id::derived(owner, format!("e{}", expr.id.0));
                self.out.lambda_ids.insert(key, id.clone());
                self.out.lambda_owners.insert(key, ctx.owner_sym.unwrap());
                let outer: HashSet<_> = ctx.scopes.iter().flatten().map(|(_, local)| *local).collect();
                self.scoped(ctx, |resolver, ctx| {
                    for param in params {
                        resolver.type_(ctx, &param.ty);
                        resolver.bind(ctx, &param.binder);
                    }
                    if let Some(result) = result { resolver.type_(ctx, result); }
                    let in_lambda = std::mem::replace(&mut ctx.in_lambda, true);
                    let owner = ctx.owner.replace(id);
                    let lambda = ctx.lambda.replace(expr.id);
                    resolver.block(ctx, body);
                    ctx.lambda = lambda;
                    ctx.owner = owner;
                    ctx.in_lambda = in_lambda;
                });
                let mut seen = HashSet::new();
                let mut captures = vec![];
                crate::walk::block(body, &mut |_| {}, &mut |value| {
                    if let Some(Target::Local(local)) = self.out.refs.get(&(ctx.file, value.id))
                        && outer.contains(local) && seen.insert(*local)
                    {
                        captures.push(*local);
                    }
                });
                if self.structural_sites {
                    for (site, locals) in &mut self.out.visible {
                        if site.0 == ctx.file && self.out.lambda_sites.get(site) == Some(&expr.id) {
                            locals.retain(|(_, local)| !outer.contains(local) || seen.contains(local));
                        }
                    }
                }
                self.out.lambda_captures.insert(key, captures);
            }
            ExprKind::Define(define) => self.define(ctx, define),
        }
    }

    fn field(&mut self, ctx: &mut Ctx, expr: &Expr, base: &Expr, name: &Name) {
        let key = (ctx.file, expr.id);
        if ctx.patch.is_some() && matches!(&base.kind, ExprKind::Name(host) if host == "host") {
            self.out.refs.insert(key, Target::Host(name.clone()));
            return;
        }

        // 整段写出的模块名开头的链，如 `lib.sub.f`。
        if let Some(path) = as_path(expr)
            && self.lookup(ctx, &path[0]).is_none()
            && !self.program.files[ctx.file].1.state_args.contains_key(&base.id)
            && let Some(target) = self.lookup_path(ctx, &path)
        {
            self.out.refs.insert(key, target);
            return;
        }

        self.expr(ctx, base);
        let Some(target) = self.out.refs.get(&(ctx.file, base.id)).cloned() else { return };
        let base_name = match &base.kind {
            ExprKind::Name(name) | ExprKind::Field { name, .. } => name.as_str(),
            _ => return,
        };
        match self.member(ctx.file, &target, base_name, name) {
            Ok(Some(member)) => {
                self.out.refs.insert(key, member);
            }
            Ok(None) => {}
            Err(message) => self.error(ctx.file, expr.pos, message),
        }
    }

    fn interface_selector(&self, ctx: &Ctx, path: &Path) -> Option<Selector> {
        let (name, prefix) = path.split_last()?;
        let Target::Sym(iface) = self.lookup_path(ctx, &prefix.to_vec())? else { return None; };
        let symbol = &self.out.symbols[iface.0];
        let DeclKind::Interface { methods, .. } = &self.program.files[symbol.file].1.decls[symbol.decl].kind else { return None; };
        methods.iter().any(|method| &method.name[0] == name).then(|| Selector::InterfaceMethod(iface, name.clone()))
    }

    fn named_selector(&self, host: &Ctx, path: &Path, wanted: SymKind) -> Option<Selector> {
        match self.lookup_path(host, path) {
            Some(Target::Sym(found) | Target::Method(found)) if self.kind(found) == wanted => {
                Some(Selector::Decl(found))
            }
            _ if wanted == SymKind::Routine => self.interface_selector(host, path),
            _ => None,
        }
    }

    fn missing_selector(&mut self, host: &Ctx, path: &Path, file: usize, pos: Pos) {
        let name = path.join(".");
        let message = if self.lookup_path(host, path) == Some(Target::Intrinsic) { runner_only(&name) }
            else { format!("选择器里找不到 `{name}`") };
        self.error(file, pos, message);
    }

    /// 补丁。目标必须存在；落在目标的哪个节点上、`host.x` 是否成立，由后面的阶段核对。
    fn patch(&mut self, ctx: &mut Ctx, patch: &Patch, pos: Pos, decl: usize) {
        // 对注册表条目打补丁，就是对算出这一项内容的函数打补丁。
        // on 的完整定义名是编辑地址。既不把内部名字引入补丁模块，也不放宽通知体的名字查找。
        // 结构化编辑的完整地址可区分同名方法与变体。字段默认值已在
        // default_fields 中解析。普通表达式和文本选择器仍按原来的作用域查找。
        let address = match patch.target.as_slice() {
            [pkg @ .., name] if !pkg.is_empty() && name.starts_with('$') => {
                self.modules.get(&pkg.join(".")).and_then(|names| names.get(name)).copied().map(Target::Sym)
            }
            [pkg @ .., marker, name] if marker == "#method" => {
                let module = pkg.join(".");
                self.out.methods.values().find_map(|&id| {
                    let symbol = &self.out.symbols[id.0];
                    (symbol.module == module && symbol.name == *name).then_some(Target::Method(id))
                })
            }
            [pkg @ .., ty, marker, member] if marker == "#member" => {
                self.modules.get(&pkg.join(".")).and_then(|names| names.get(ty))
                    .and_then(|id| self.fallbacks.get(&(*id, member.clone())))
                    .copied().map(Target::Sym)
            }
            _ => self.lookup_path(ctx, &patch.target),
        }.or_else(|| {
            let name = patch.target.join(".");
            if let Some((tag, prefix)) = patch.target.split_last() {
                let owner = prefix.join(".");
                for ((id, member), scope) in &self.fallbacks {
                    let sym = &self.out.symbols[id.0];
                    if sym.private && member == tag && owner == format!("{}.{}", sym.module, sym.name) {
                        return Some(Target::Sym(*scope));
                    }
                }
            }
            let mut matches = self.out.symbols.iter().enumerate().filter_map(|(index, sym)| {
                (sym.private && name.strip_prefix(&sym.module)?.strip_prefix('.')? == sym.name)
                    .then_some(SymId(index))
            });
            let id = matches.next()?;
            if matches.next().is_some() { return None; }
            Some(if self.out.runner.primitives.contains(&id) { Target::Intrinsic } else { Target::Sym(id) })
        });
        let target = match address {
            Some(Target::Entry(registry, key)) => self.entry_values.get(&(registry, key)).map(|id| Target::Sym(*id)),
            Some(Target::Variant(owner, tag)) => self.fallbacks.get(&(owner, tag)).copied().map(Target::Sym),
            target => target,
        };
        match target {
            Some(Target::Intrinsic) => self.error(ctx.file, pos, runner_only(&patch.target.join("."))),
            Some(Target::Sym(id) | Target::Method(id)) if matches!(self.kind(id), SymKind::Routine
                | SymKind::Const | SymKind::State | SymKind::Patch | SymKind::Generate | SymKind::Fallback(_)) => {
                // 选择器描述的是本体的代码，其中的名字按本体那个模块的视角查找。
                self.out.patch_targets.insert((ctx.file, decl), id);
                let host = Ctx::new(self.out.symbols[id.0].file);
                let named = match &patch.site {
                    Site::Call { callee, .. } => Some((callee, SymKind::Routine)),
                    Site::Match { scrutinee } => Some((scrutinee, SymKind::Enum)),
                    _ => None,
                };
                if let Some((path, wanted)) = named {
                    if let Some(selector) = self.named_selector(&host, path, wanted) {
                        self.out.selectors.insert((ctx.file, decl), selector);
                    } else {
                        self.missing_selector(&host, path, ctx.file, pos);
                    }
                }
                if let Site::Structure(steps) = &patch.site {
                    let mut selectors = HashMap::new();
                    for step in steps {
                        let Some((kind, name)) = step.name.split_once(' ') else { continue };
                        let wanted = match kind {
                            "call" => SymKind::Routine,
                            "match" => SymKind::Enum,
                            _ => continue,
                        };
                        let path: Path = name.split('.').map(str::to_owned).collect();
                        if let Some(selector) = self.named_selector(&host, &path, wanted) {
                            selectors.insert(step.name.clone(), selector);
                        } else {
                            self.missing_selector(&host, &path, ctx.file, pos);
                        }
                    }
                    self.out.structural_selectors.insert((ctx.file, decl), selectors);
                }
            }
            _ => self.error(ctx.file, pos, format!("找不到可以打补丁的 `{}`", patch.target.join("."))),
        }
        self.orders(ctx, &patch.order, SymKind::Patch, pos);
        let statement = matches!(patch.site, Site::Anchor { ref name, .. } if self.out.patch_targets.get(&(ctx.file, decl))
            .is_some_and(|target| {
                let target = &self.out.symbols[target.0];
                let mut found = false;
                let mut scan = |body: &Block| {
                    crate::walk::block(body, &mut |stmt| found |= stmt.label.as_ref() == Some(name), &mut |_| {});
                };
                match &self.program.files[target.file].1.decls[target.decl].kind {
                    DeclKind::Routine(Routine { body: Some(body), .. }) => scan(body),
                    DeclKind::Patch(patch) => patch.advice.iter().filter_map(Advice::body).for_each(scan),
                    DeclKind::Extend { .. } | DeclKind::Enum { .. } => if let Some(expr) = target.fallback(self.program) {
                        crate::walk::expr(expr, &mut |stmt| found |= stmt.label.as_ref() == Some(name), &mut |_| {});
                    },
                    _ => (),
                }
                found
            }));
        if let Some(when) = &patch.when {
            ctx.condition = Some(when.id);
            self.expr(ctx, when);
            ctx.condition = None;
        }
        for advice in &patch.advice {
            ctx.patch = Some(matches!(advice, Advice::Around { .. }) || statement && matches!(advice, Advice::Replace { .. }));
            self.scoped(ctx, |r, ctx| match advice {
                Advice::Around { params, result, body, .. } => {
                    params.iter().for_each(|param| r.bind(ctx, param));
                    if let Some(result) = result {
                        r.type_(ctx, result);
                    }
                    r.block(ctx, body);
                }
                Advice::Replace { params, body } => {
                    params.iter().for_each(|param| r.bind(ctx, param));
                    r.block(ctx, body);
                }
                Advice::Before(body) => r.block(ctx, body),
                Advice::After { result, body } => {
                    result.iter().for_each(|result| r.bind(ctx, result));
                    r.block(ctx, body);
                }
                Advice::Map { result, body } => {
                    r.bind(ctx, result);
                    r.block(ctx, body);
                }
                Advice::Case { pattern, body } => {
                    r.pattern(ctx, pattern, pos);
                    r.block(ctx, body);
                }
                Advice::Adjust { amount, .. } => r.expr(ctx, amount),
            });
        }
    }
}

/// `a.b.c` 这样只由名字组成的表达式。
pub(crate) fn as_path(expr: &Expr) -> Option<Path> {
    match &expr.kind {
        ExprKind::Name(name) => Some(vec![name.clone()]),
        ExprKind::Field { base, name } => {
            let mut path = as_path(base)?;
            path.push(name.clone());
            Some(path)
        }
        _ => None,
    }
}

fn runner_only(name: &str) -> String {
    format!("`{name}` 由运行器直接执行，补丁包不住它；请给调用它的函数打补丁，或在调用它的语句上加标记再选那条语句")
}
