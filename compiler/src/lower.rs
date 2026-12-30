//! 把检查过的程序变成指令，同时把补丁织进去。
//!
//! 一个被补丁包住的节点展开成几层：最外层的补丁体直接排在节点原来的位置，
//! 其余各层和节点原本的代码排在后面，各自是函数内部的一小段。`next(…)` 把实参放进
//! 下一层的参数槽，跳进去，回来时结果在这个节点的结果槽里。所有层共用宿主函数的槽，
//! 所以 `host.x` 就是宿主的那个槽，补丁里的 `yield` 也和宿主自己写的没有区别。

use crate::ast::*;
use crate::check::{Access, Binding, Checked, Source as From, peel};
use crate::code::{DefaultSite, Func, Instr, InstructionSite, Num, Program as Code, RecordInfo, Slot, Source, System, Tag, Term, Value};
use crate::lexer::Pos;
use crate::number::num;
use crate::resolve::{Diagnostic, LocalId, Program, Resolution, SymId, SymKind, Target};
use crate::types::{Signatures, Ty};
use std::collections::HashMap;

/// `mods` 是属于模组的文件；其余是本体和标准库。
pub fn lower(
    program: &Program,
    res: &Resolution,
    sigs: &Signatures,
    checked: &Checked,
    mods: &[usize],
) -> Result<Code, Vec<Diagnostic>> {
    let mut l = prepare(program, res, sigs, checked, mods)?;
    l.declarations();
    for implementation in sigs.implementations.values() {
        for (_, method) in &implementation.methods {
            let symbol = &res.symbols[method.0];
            l.out.methods.insert((symbol.module.clone(), symbol.name.clone()), l.out.by_sym[method]);
        }
    }
    l.resource_initializers();
    l.extern_bodies();
    if l.diagnostics.is_empty() && !l.out.closures.is_empty() {
        // 直接调用 lower 和从文件构建时使用相同的闭包身份。只有能发射
        // 完整制品时才可与执行形互读，否则按当前检查过的语法图绑定。
        l.out.closure_origin = match crate::emit::artifacts(program, res, sigs, checked, false, None) {
            Ok(artifacts) => crate::save::closure_origin(&artifacts, &l.out.mods),
            Err(_) => crate::save::source_origin(program, &l.out.mods),
        }.into();
    }
    if l.diagnostics.is_empty() { Ok(l.out) } else { Err(l.diagnostics) }
}

/// 校验声明顺序和调度约束。生成可编辑的制品无需生成源码解释器的指令。
pub(crate) fn validate(program: &Program, res: &Resolution, sigs: &Signatures, checked: &Checked) -> Result<(), Vec<Diagnostic>> {
    let mut l = prepare(program, res, sigs, checked, &[])?;
    l.data_schedule();
    if l.diagnostics.is_empty() { Ok(()) } else { Err(l.diagnostics) }
}

fn prepare<'a>(program: &'a Program, res: &'a Resolution, sigs: &'a Signatures, checked: &'a Checked, mods: &[usize]) -> Result<Lower<'a>, Vec<Diagnostic>> {
    let mut l = Lower {
        program,
        res,
        sigs,
        checked,
        out: Code::default(),
        save_actions: HashMap::new(),
        woven: HashMap::new(),
        defaults: HashMap::new(),
        default_types: vec![],
        fallbacks: HashMap::new(),
        externs: Vec::new(),
        diagnostics: vec![],
        f: Body::default(),
        file: 0,
        pos: Pos { line: 0, col: 0 },
    };
    let rules: Vec<_> = sigs.instance_rules.iter().map(|(_, rule)| rule.clone()).collect();
    l.prepare(mods, &rules);
    l.out.implementations = rules;
    if res.symbols.iter().any(|s| s.kind == SymKind::Phase) { l.schedule(); }
    if !l.diagnostics.is_empty() { return Err(l.diagnostics); }
    Ok(l)
}

/// 包在一个节点外面的一层。
#[derive(Clone)]
struct Layer<'a> {
    notice: usize,
    file: usize,
    when: Option<&'a Expr>,
    advice: &'a Advice,
    binding: &'a Binding,
}

/// `return` 从哪里出去：把值放进 `result`，回到 `depth` 层内部跳转，跳到 `end`。
#[derive(Clone)]
struct Exit {
    result: Slot,
    depth: u32,
    end: usize,
    ty: Ty,
    defers: usize,
}

/// 只有源码解释器需要把前驱序号变成函数号。发布时沿用同一份顺序检查。
struct Generator<'a> {
    file: usize,
    sym: SymId,
    body: &'a Block,
    after: Vec<usize>,
}

struct Loop {
    brk: usize,
    cont: usize,
    depth: u32,
    defers: usize,
}

/// 补丁体里的 `next` 进到哪里。
struct Below<'a> {
    params: Vec<Slot>,
    enter: usize,
    result: Slot,
    binding: &'a Binding,
}

/// 正在生成的一个函数。
#[derive(Default)]
struct Body<'a> {
    code: Vec<Instr>,
    key: String,
    path: Vec<serde_json::Value>,
    default_site: Option<DefaultSite>,
    sites: Vec<InstructionSite>,
    origin: Vec<(usize, Pos)>,
    slots: u32,
    /// 标号指向的指令；跳转指令里先放标号，函数生成完再换成地址。
    labels: Vec<usize>,
    locals: HashMap<LocalId, Slot>,
    loops: Vec<Loop>,
    exits: Vec<Exit>,
    nexts: Vec<Below<'a>>,
    captures: Vec<&'a [(Name, LocalId)]>,
    depth: u32,
    defers: Vec<usize>,
    result: Option<Ty>,
}

/// 遍历每一轮得到的东西的形状。
enum Shape {
    Leaf,
    Row(Vec<Shape>),
}

impl Shape {
    fn leaves(&self) -> usize {
        match self {
            Shape::Leaf => 1,
            Shape::Row(items) => items.iter().map(Shape::leaves).sum(),
        }
    }
}

struct Lower<'a> {
    program: &'a Program,
    res: &'a Resolution,
    sigs: &'a Signatures,
    checked: &'a Checked,
    out: Code,
    save_actions: HashMap<SymId, crate::save::protocol::Action>,
    /// 每个节点（文件，节点；`None` 是整个声明，用声明的符号区分）上的补丁，外层在前。
    woven: HashMap<(SymId, Option<NodeId>), Vec<&'a Binding>>,
    /// 字段的默认值写在哪里。
    defaults: HashMap<(SymId, Name), (usize, &'a Expr)>,
    default_types: Vec<(String, crate::core::Ty)>,
    /// 每个被扩展过的枚举有一个函数，把新变体换成它的回退。
    fallbacks: HashMap<SymId, usize>,
    externs: Vec<(SymId, Ty, usize)>,
    diagnostics: Vec<Diagnostic>,
    f: Body<'a>,
    file: usize,
    pos: Pos,
}

pub(crate) fn patch_declarations<'a>(res: &Resolution, checked: &'a Checked) -> Vec<&'a Binding> {
    let mut bindings = checked.bindings.iter().collect::<Vec<_>>();
    bindings.sort_by_key(|binding| {
        let symbol = &res.symbols[binding.patch.0];
        (symbol.file, symbol.decl)
    });
    bindings
}

/// 按约束排序：`edges` 里的 (a, b) 表示 a 在 b 前面；没有约束的保持原来的先后。
pub(crate) fn ordered(count: usize, edges: &[(usize, usize)]) -> Result<Vec<usize>, Vec<usize>> {
    let mut placed = vec![false; count];
    let mut order = vec![];
    while order.len() < count {
        let ready = |i: &usize| !placed[*i] && edges.iter().all(|(a, b)| b != i || placed[*a]);
        let Some(next) = (0..count).find(ready) else {
            let mut path = vec![];
            let mut at = (0..count).find(|i| !placed[*i]).unwrap();
            loop {
                if let Some(start) = path.iter().position(|node| *node == at) {
                    return Err(path[start..].to_vec());
                }
                path.push(at);
                at = edges.iter().find(|(from, to)| *to == at && !placed[*from]).unwrap().0;
            }
        };
        placed[next] = true;
        order.push(next);
    }
    Ok(order)
}

impl<'a> Lower<'a> {
    fn order(&mut self, symbols: &[SymId], edges: &[(usize, usize)]) -> Vec<usize> {
        match ordered(symbols.len(), edges) {
            Ok(order) => order,
            Err(cycle) => {
                let names = cycle.iter().map(|index| self.qualified(symbols[*index])).collect::<Vec<_>>().join("、");
                for index in cycle {
                    let (file, decl) = self.symbol_decl(symbols[index]);
                    self.diagnostics.push(Diagnostic { file, pos: decl.pos, message: format!("先后约束成环：{names}") });
                }
                vec![]
            }
        }
    }
    fn error(&mut self, message: impl Into<String>) {
        self.diagnostics.push(Diagnostic { file: self.file, pos: self.pos, message: message.into() });
    }

    fn symbol_decl(&self, id: SymId) -> (usize, &'a Decl) {
        let symbol = &self.res.symbols[id.0];
        (symbol.file, &self.program.files[symbol.file].1.decls[symbol.decl])
    }

    fn qualified(&self, id: SymId) -> String {
        let symbol = &self.res.symbols[id.0];
        format!("{}.{}", symbol.module, symbol.name)
    }

    // ---- 准备：各种表 ----

    fn prepare(&mut self, mods: &[usize], rules: &[crate::instances::Rule]) {
        let program = self.program;
        let res = self.res;
        for (file, (path, ast)) in program.files.iter().enumerate() {
            let module = ast.module.join(".");
            if module == "std.shell" {
                self.save_actions = crate::save::protocol::bindings(file, ast, res, self.sigs);
            }
            if mods.contains(&file) && !self.out.mods.contains(&module) {
                self.out.mods.push(module.clone());
            }
            self.out.files.push((path.clone(), module));
            for (index, decl) in ast.decls.iter().enumerate() {
                let sym = res.decl_syms.get(&(file, index)).copied();
                match &decl.kind {
                    DeclKind::Record { fields, .. } => self.note_defaults(sym.unwrap(), file, fields),
                    DeclKind::Extend { fields, .. } => {
                        if let Some(&target) = res.extends.get(&(file, index)) {
                            self.note_defaults(target, file, fields);
                        }
                    }
                    // 每个有函数体的函数先占一个位置，这样调用可以指向还没生成的函数。
                    DeclKind::Routine(Routine { body: Some(_), .. }) => {
                        let func = self.reserve(self.qualified(sym.unwrap()), file);
                        self.out.by_sym.insert(sym.unwrap(), func);
                    }
                    _ => {}
                }
            }
        }
        let concrete = crate::check::concrete_types(program, res, self.sigs, rules);
        let terms: Vec<_> = if self.checked.instances.is_empty() && self.checked.action_instances.is_empty()
            && self.checked.closure_instances.is_empty()
        {
            vec![]
        } else {
            // 关联类型可能只出现在实现中，调用处和状态模板只提到了 T.Item。
            self.checked.state_args.values().chain(self.checked.calls.values().flat_map(|c| &c.types))
                .chain(self.sigs.instance_rules.iter().flat_map(|(id, _)| {
                    self.sigs.implementations[id].assoc.iter().map(|(_, ty)| ty)
                }))
                .filter_map(|ty| crate::check::source_terms(res, ty)).flatten().collect()
        };
        for (site, target) in &res.lambda_ids {
            let Some(ty @ Ty::Function { .. }) = self.checked.types.get(site) else { continue; };
            let captures = &res.lambda_captures[site];
            let names = self.sigs.routines.get(&res.lambda_owners[site])
                .map_or(&[][..], |owner| owner.generics.as_slice());
            let mut register = |actuals: &[crate::core::Ty]| {
                let types: Vec<_> = names.iter().cloned().zip(actuals.iter().cloned()).collect();
                let Some(args) = types.iter().map(|(name, ty)| {
                    Some((name.clone(), state_argument(ty, &terms)?))
                }).collect::<Option<Vec<_>>>() else { return; };
                let ty = concrete(ty, &args);
                self.out.closure_signatures.entry(target.clone()).or_default().push(crate::code::ClosureSignature {
                    layout: crate::save::closure_layout(crate::emit::core_type(res, &ty)),
                    types, ty,
                    captures: captures.iter().map(|local| concrete(&self.checked.locals[local].0, &args)).collect(),
                });
            };
            if names.is_empty() {
                register(&[]);
            } else {
                for (id, actuals) in &self.checked.closure_instances {
                    if id == target && actuals.len() == names.len() { register(actuals); }
                }
            }
        }
        for (id, symbol) in res.symbols.iter().enumerate() {
            if matches!(symbol.kind, SymKind::Fallback(_)) { continue; }
            let id = SymId(id);
            match &program.files[symbol.file].1.decls[symbol.decl].kind {
                DeclKind::State { transient, param: Some((param, _)), .. } => {
                    for (template, argument) in &self.checked.instances {
                        if *template != id { continue; }
                        let name = crate::core::Id::named(symbol.module.clone(), symbol.name.clone()).specialized(argument);
                        let root = SymId(res.symbols.len() + self.out.state_instances.len());
                        let actual = state_argument(argument, &terms);
                        let Some(actual) = actual else {
                            self.error(format!("不能还原状态实参 `{}`", name.name));
                            continue;
                        };
                        let ty = concrete(&self.sigs.states[&id], &[(param.clone(), actual)]);
                        self.out.qualified_names.insert(root, format!("{}.{}", symbol.module, name.name));
                        self.out.resources.push((root, name.name, self.zero(&ty)));
                        if *transient { self.out.transient.insert(root); }
                        self.out.state_types.insert(root, ty);
                        self.out.state_instances.push((id, argument.clone(), root));
                    }
                }
                DeclKind::State { transient, param: None, .. } => {
                    if *transient { self.out.transient.insert(id); }
                    let ty = &self.sigs.states[&id];
                    self.out.qualified_names.insert(id, self.qualified(id));
                    self.out.state_types.insert(id, ty.clone());
                    self.out.resources.push((id, symbol.name.clone(), self.zero(ty)));
                }
                DeclKind::Routine(routine) if routine.flavor == RoutineKind::Action
                    && routine.body.is_some() && !self.checked.snapshot_functions.contains(&id) =>
                {
                    let signature = &self.sigs.routines[&id];
                    let targets = self.out.timer_signatures.entry(self.out.by_sym[&id]).or_default();
                    if signature.generics.is_empty() {
                        targets.push(crate::code::TimerSignature {
                            types: vec![],
                            params: signature.params.iter().map(|p| p.ty.clone()).collect(),
                        });
                    } else {
                        for (action, actuals) in &self.checked.action_instances {
                            if action.pkg != symbol.module || action.name != symbol.name { continue; }
                            let types: Vec<_> = signature.generics.iter().cloned().zip(actuals.iter().cloned()).collect();
                            let Some(args) = types.iter().map(|(name, actual)| {
                                Some((name.clone(), state_argument(actual, &terms)?))
                            }).collect::<Option<Vec<_>>>() else {
                                self.error(format!("不能还原定时动作 `{}` 的泛型实参", symbol.name));
                                return;
                            };
                            targets.push(crate::code::TimerSignature {
                                types,
                                params: signature.params.iter().map(|p| concrete(&p.ty, &args)).collect(),
                            });
                        }
                    }
                }
                DeclKind::Record { flavor, .. } => {
                    self.out.qualified_names.insert(id, self.qualified(id));
                    let fields = self.sigs.fields[&id].iter().map(|f| f.name.clone()).collect();
                    let opaque = program.files[symbol.file].1.decls[symbol.decl].external && self.sigs.fields[&id].is_empty();
                    let info = RecordInfo { name: symbol.name.clone(), fields, component: *flavor == Record::Component, opaque };
                    self.out.records.insert(id, info);
                    self.out.field_types.insert(id, self.sigs.fields[&id].iter().map(|f| f.ty.clone()).collect());
                }
                DeclKind::Enum { .. } => {
                    self.out.qualified_names.insert(id, self.qualified(id));
                    let variants = self.sigs.variants[&id].iter().map(|v| v.name.clone()).collect();
                    self.out.enums.insert(id, (symbol.name.clone(), variants));
                    let payloads = self.sigs.variants[&id].iter().map(|v| v.payload.clone()).collect();
                    self.out.payload_types.insert(id, payloads);
                }
                DeclKind::Registry { .. } => {
                    self.out.qualified_names.insert(id, self.qualified(id));
                    if !crate::framework::scheduler_registry(&program.files[symbol.file].1, symbol.decl) {
                        self.out.registries.push((id, symbol.name.clone()));
                    }
                }
                _ => {}
            }
        }

        // 同一个节点上的补丁排成一串。没有约束时，模组列表里靠前的在外面；
        // `order after X` 表示排在 X 之后进入，也就是在 X 里面。
        let bindings = patch_declarations(res, self.checked);
        let patches: Vec<_> = bindings.iter().map(|binding| binding.patch).collect();
        let edges = res.order_edges(&patches);
        let order = self.order(&patches, &edges);
        if !self.diagnostics.is_empty() { return; }
        let mut groups: HashMap<(SymId, Option<NodeId>), Vec<&'a Binding>> = HashMap::new();
        let mut replacements = std::collections::HashSet::new();
        for index in order {
            let binding = bindings[index];
            let (file, decl) = self.symbol_decl(binding.patch);
            let DeclKind::Patch(patch) = &decl.kind else { unreachable!() };
            for advice in &patch.advice {
                // 整个调用表达式和实参求好后的调用是两个独立位置。
                if matches!(advice, Advice::Replace { .. })
                    && patch.when.as_ref().and_then(|expr| crate::effects::known(self.program, res, self.checked, file, expr)) != Some(false)
                    && !replacements.insert((binding.target, binding.node, binding.whole, matches!(patch.site, Site::Boundary | Site::Clause(_)))) {
                    self.diagnostics.push(Diagnostic { file, pos: decl.pos,
                        message: format!("互斥替换：{} @ {:?}", self.qualified(binding.target), patch.site) });
                }
            }
            groups.entry((binding.target, binding.node)).or_default().push(binding);
        }
        self.woven = groups;
    }

    fn note_defaults(&mut self, record: SymId, file: usize, fields: &'a [Field]) {
        for field in fields {
            if let Some(default) = &field.default {
                self.defaults.insert((record, field.name.clone()), (file, default));
            }
        }
    }

    fn reserve(&mut self, name: String, file: usize) -> usize {
        let module = self.program.files[file].1.module.join(".");
        self.out.funcs.push(Func { name, module, slots: 0, code: vec![], origin: vec![], sites: vec![] });
        self.out.funcs.len() - 1
    }

    /// 一个类型没有写初值时的值。
    fn zero(&self, ty: &Ty) -> Value {
        match ty {
            Ty::Int { .. } | Ty::Wrap(_) | Ty::Sat(_) => Value::Int(0),
            Ty::Fix => Value::Fix(0),
            Ty::F32 | Ty::F64 => Value::Float(crate::code::Float(0.0)),
            Ty::Bool => Value::Bool(false),
            Ty::Text => Value::Text(String::new()),
            Ty::Entity => Value::Entity(0),
            Ty::Id(registry) => Value::Id(*registry, 0),
            Ty::Record(id) => Value::Record(*id, self.sigs.fields[id].iter().map(|f| self.zero(&f.ty)).collect()),
            Ty::Enum(id) => {
                let first = &self.sigs.variants[id][0];
                Value::Variant(*id, 0, first.payload.iter().map(|ty| self.zero(ty)).collect())
            }
            Ty::Array(_) => Value::Array(Tag::default(), vec![]),
            Ty::FixedArray(inner, count) => {
                let Ty::Length(count) = &**count else { unreachable!("零值的数组长度尚未实例化") };
                Value::Array(Tag::default(), vec![(Tag::default(), self.zero(inner)); *count as usize])
            }
            Ty::Tuple(items) => Value::Tuple(items.iter().map(|ty| self.zero(ty)).collect()),
            Ty::Optional(_) => Value::Optional(Tag::default(), None),
            Ty::Map(..) | Ty::OrderedMap(..) => Value::Map(Tag::default(), Default::default()),
            Ty::Set(_) => Value::Set(Default::default()),
            Ty::Range(_) => Value::Range(0, 0),
            _ => Value::Unit,
        }
    }

    // ---- 生成一个函数 ----

    fn begin(&mut self, file: usize, params: u32, result: Ty) -> Body<'a> {
        self.file = file;
        std::mem::replace(&mut self.f, Body { key: "$entry".into(), slots: params, result: Some(result), ..Body::default() })
    }

    /// 结束当前函数，把它放进 `func` 这个位置，恢复之前在生成的那个。
    fn end(&mut self, func: usize, outer: Body<'a>, file: usize) {
        let mut body = std::mem::replace(&mut self.f, outer);
        self.file = file;
        for instr in &mut body.code {
            match instr {
                Instr::Jump(to) | Instr::JumpIf(_, to) | Instr::JumpUnless(_, to) | Instr::Sub(to)
                | Instr::Cleanup(to) | Instr::Next(_, _, to) => {
                    *to = body.labels[*to]
                }
                _ => {}
            }
        }
        let target = &mut self.out.funcs[func];
        target.slots = body.slots;
        target.code = body.code;
        target.origin = body.origin;
        target.sites = body.sites;
    }

    fn emit(&mut self, instr: Instr) {
        self.f.code.push(instr);
        self.f.origin.push((self.file, self.pos));
        self.f.sites.push(InstructionSite {
            key: self.f.key.clone(), path: self.f.path.clone(), default: self.f.default_site.clone(),
        });
    }

    fn slot(&mut self) -> Slot {
        self.f.slots += 1;
        self.f.slots - 1
    }

    fn label(&mut self) -> usize {
        self.f.labels.push(usize::MAX);
        self.f.labels.len() - 1
    }

    fn mark(&mut self, label: usize) {
        self.f.labels[label] = self.f.code.len();
    }

    fn constant(&mut self, value: Value) -> Slot {
        let dst = self.slot();
        self.emit(Instr::Const(dst, value));
        dst
    }

    fn declare(&mut self, binder: &Binder, slot: Slot) {
        let local = self.res.binders[&(self.file, binder.id)];
        self.f.locals.insert(local, slot);
    }

    fn ty(&self, expr: &Expr) -> Ty {
        self.checked.types.get(&(self.file, expr.id)).cloned().unwrap_or(Ty::Error)
    }

    fn target(&self, expr: &Expr) -> Option<&'a Target> {
        self.res.refs.get(&(self.file, expr.id))
    }

    fn kind(&self, id: SymId) -> SymKind {
        self.res.symbols[id.0].kind
    }

    /// 在另一个文件的上下文里生成一段代码（补丁体、默认值）。
    fn within<T>(&mut self, file: usize, f: impl FnOnce(&mut Self) -> T) -> T {
        let (outer, pos) = (std::mem::replace(&mut self.file, file), self.pos);
        let result = f(self);
        self.file = outer;
        self.pos = pos;
        result
    }

    // ---- 声明 ----

    fn declarations(&mut self) {
        let program = self.program;
        let mut defines = vec![];
        for (file, (_, ast)) in program.files.iter().enumerate() {
            for (index, decl) in ast.decls.iter().enumerate() {
                self.pos = decl.pos;
                let sym = self.res.decl_syms.get(&(file, index)).copied();
                match &decl.kind {
                    DeclKind::Routine(routine) => {
                        if let Some(body) = &routine.body {
                            self.routine(file, sym.unwrap(), routine, body);
                        }
                    }
                    DeclKind::Const { value, .. } | DeclKind::State { value: Some(value), .. } => {
                        let sym = sym.unwrap();
                        let state = self.sigs.states.get(&sym);
                        let ty = state.unwrap_or_else(|| &self.sigs.consts[&sym]).clone();
                        let func = self.reserve(self.qualified(sym), file);
                        let outer = self.begin(file, 0, ty.clone());
                        let result = self.node(sym, None, false, vec![], None, &mut |l, _| l.coerced(value, &ty));
                        self.emit(Instr::Ret(result));
                        self.end(func, outer, file);
                        if matches!(decl.kind, DeclKind::State { param: Some(_), .. }) {
                            for (template, _, root) in &self.out.state_instances {
                                if *template == sym { self.out.resource_initializers.push((*root, func)); }
                            }
                        } else if state.is_some() {
                            self.out.resource_initializers.push((sym, func));
                        } else {
                            self.out.consts.push((sym, func));
                        }
                    }
                    DeclKind::Define(define) => defines.push((file, define)),
                    _ => {}
                }
            }
        }

        // 直接写出来的内容先登记，然后是各个生成器。
        let func = self.reserve("define".into(), 0);
        let outer = self.begin(0, 0, Ty::Unit);
        // 先给全部静态条目编号；编号可前向引用，条目内容仍按登记顺序求值。
        for (file, define) in &defines {
            if let ExprKind::Field { base, name } = &define.target.kind
                && let Some(Target::Sym(registry)) = self.res.refs.get(&(*file, base.id))
            {
                self.out.entry_keys.entry(*registry).or_default().push(name.clone());
            }
        }
        for (file, define) in defines {
            self.within(file, |l| l.define(define));
        }
        let unit = self.constant(Value::Unit);
        self.emit(Instr::Ret(unit));
        self.end(func, outer, 0);
        self.out.stages.push((func, vec![]));

        let mut functions = vec![];
        for Generator { file, sym, body, after } in self.data_schedule() {
            let after = after.into_iter().map(|index| functions[index]).collect();
            let func = self.reserve(self.qualified(sym), file);
            let outer = self.begin(file, 0, Ty::Unit);
            let result = self.node(sym, None, true, vec![], None, &mut |l, _| l.block(body));
            self.emit(Instr::Ret(result));
            self.end(func, outer, file);
            self.out.stages.push((func, after));
            functions.push(func);
        }
    }

    fn data_schedule(&mut self) -> Vec<Generator<'a>> {
        let program = self.program;
        let mut generates = vec![];
        for (file, (_, ast)) in program.files.iter().enumerate() {
            for (index, decl) in ast.decls.iter().enumerate() {
                if let DeclKind::Generate { order, body, .. } = &decl.kind {
                    generates.push((file, self.res.decl_syms[&(file, index)], order, body));
                }
            }
        }
        let stage_of = |sym| self.res.phases[&sym];
        // `after m.stage`：排在模块 m 在该阶段的生成器后面。
        let module_of = |file: usize| &program.files[file].1.module;
        let mut edges = vec![];
        for (index, (_, _, order, _)) in generates.iter().enumerate() {
            for constraint in order.iter() {
                let module = &constraint.target[..constraint.target.len() - 1];
                for (other, (file, sym, ..)) in generates.iter().enumerate() {
                    if module_of(*file).as_slice() == module && self.res.symbols[stage_of(*sym).0].name == constraint.target[constraint.target.len() - 1] {
                        edges.push(if constraint.after { (other, index) } else { (index, other) });
                    }
                }
            }
        }
        let stages: Vec<_> = self.res.symbols.iter().enumerate().filter(|(_, sym)| sym.kind == SymKind::Stage)
            .map(|(index, _)| SymId(index)).collect();
        let stage_edges = self.res.order_edges(&stages);
        let generated_stages: Vec<_> = generates.iter().map(|(_, sym, ..)| stage_of(*sym)).collect();
        let stage_order = self.order(&stages, &stage_edges);
        if !self.diagnostics.is_empty() { return vec![]; }
        let ranks: Vec<_> = generated_stages.iter().map(|stage| stage_order.iter().position(|index| stages[*index] == *stage).unwrap()).collect();
        for (index, rank) in ranks.iter().enumerate() {
            for (other, later) in ranks.iter().enumerate() {
                if rank < later { edges.push((index, other)); }
            }
        }
        let order = self.order(&generates.iter().map(|(_, sym, ..)| *sym).collect::<Vec<_>>(), &edges);
        order.iter().enumerate().map(|(at, &index)| {
            let (file, sym, constraints, body) = generates[index];
            let after = order[..at].iter().enumerate().filter_map(|(slot, &prior)| {
                let (file, ..) = generates[prior];
                (ranks[prior] < ranks[index] || constraints.iter().any(|edge| edge.after &&
                    edge.target.split_last().is_some_and(|(stage, module)| module_of(file) == module && self.res.symbols[generated_stages[prior].0].name == *stage)))
                    .then_some(slot)
            }).collect();
            Generator { file, sym, body, after }
        }).collect()
    }

    fn resource_initializers(&mut self) {
        for (id, _, _) in self.out.resources.clone() {
            let root = id;
            let template = self.out.state_instances.iter().find(|(_, _, r)| *r == root).map_or(root, |(s, _, _)| *s);
            let (file, decl) = self.symbol_decl(template);
            if matches!(decl.kind, DeclKind::State { value: Some(_), .. }) { continue; }
            let id = match self.out.state_types.get(&root) {
                Some(Ty::Record(record)) => *record,
                Some(_) => continue,
                None => unreachable!(),
            };
            let fields = &self.sigs.fields[&id];
            if !fields.iter().any(|field| field.has_default) {
                continue;
            }
            let ty = Ty::Record(id);
            let func = self.reserve(format!("初始值 {}", self.qualified(id)), file);
            let outer_file = self.file;
            let outer = self.begin(file, 0, ty);
            let slots = fields.iter().map(|field| match self.defaults.get(&(id, field.name.clone())).copied() {
                Some((file, default)) => self.within(file, |lower| lower.coerced(default, &field.ty)),
                None => self.constant(self.zero(&field.ty)),
            }).collect();
            let result = self.slot();
            self.emit(Instr::Record(result, id, slots));
            self.emit(Instr::Ret(result));
            self.end(func, outer, outer_file);
            self.out.resource_initializers.push((root, func));
        }
    }

    fn routine(&mut self, file: usize, sym: SymId, routine: &'a Routine, body: &'a Block) {
        let func = self.out.by_sym[&sym];
        let signature = &self.sigs.routines[&sym];
        if !self.res.symbols[sym.0].private && routine.implementation.is_none() && signature.generics.is_empty()
            && signature.params.iter().all(|p| matches!(p.mode, Mode::Value | Mode::Own))
            && !self.checked.snapshot_functions.contains(&sym)
        {
            let symbol = &self.res.symbols[sym.0];
            self.out.entries.entry(symbol.module.clone()).or_default().insert(symbol.name.clone(), crate::code::Entry {
                func,
                params: signature.params.iter().map(|p| p.ty.clone()).collect(),
                synchronous_function: routine.flavor == RoutineKind::Fn && !self.checked.effects[&sym].suspends,
            });
        }
        let result_ty = signature.result.clone();
        let count = routine.params.len() as u32;
        let outer = self.begin(file, count, result_ty.clone());
        let incoming: Vec<Slot> = (0..count).collect();
        // 函数体从自己的一组槽里读参数：`next` 换了实参时写的是这一组。
        // 没有补丁时这一组就是传进来的那一组。
        let patched = self.woven.contains_key(&(sym, None));
        let own: Vec<Slot> = if patched { incoming.iter().map(|_| self.slot()).collect() } else { incoming.clone() };
        for (param, slot) in routine.params.iter().zip(&own) {
            self.declare(&param.binder, *slot);
        }
        if patched {
            for (slot, from) in own.iter().zip(&incoming) {
                self.emit(Instr::Bind(*slot, *from));
            }
        }
        let result = self.node(sym, None, true, incoming, Some(own), &mut |l, _| l.block_as(body, &result_ty));
        self.emit(Instr::Ret(result));
        self.end(func, outer, file);
    }

    /// 系统按阶段排，阶段内按它们写的先后约束排。
    fn schedule(&mut self) {
        let program = self.program;
        let res = self.res;
        let mut phases = vec![];
        let mut systems = vec![];
        for (file, (_, ast)) in program.files.iter().enumerate() {
            for (index, decl) in ast.decls.iter().enumerate() {
                let Some(&sym) = res.decl_syms.get(&(file, index)) else { continue };
                match &decl.kind {
                    DeclKind::Phase { .. } => phases.push(sym),
                    DeclKind::Routine(Routine { flavor: RoutineKind::System, .. }) => systems.push(sym),
                    _ => {}
                }
            }
        }
        let phase_order = self.order(&phases, &res.order_edges(&phases));
        let system_order = self.order(&systems, &res.order_edges(&systems));
        for phase in phase_order {
            for &index in &system_order {
                let sym = systems[index];
                if res.phases.get(&sym) != Some(&phases[phase]) {
                    continue;
                }
                let symbol = &res.symbols[sym.0];
                self.out.systems.push(System {
                    func: self.out.by_sym[&sym],
                    name: symbol.name.clone(),
                    module: symbol.module.clone(),
                    view: program.files[symbol.file].1.domain == "view",
                });
            }
        }
    }

    // ---- 织入 ----

    /// 生成一个可能被补丁包住的节点。`original` 生成节点原本的代码，参数在给它的那些槽里。
    /// `boundary` 表示节点是整个函数体：它里面的 `return` 交出的是节点的结果。
    fn node(
        &mut self,
        target: SymId,
        node: Option<NodeId>,
        boundary: bool,
        params: Vec<Slot>,
        own: Option<Vec<Slot>>,
        original: &mut dyn FnMut(&mut Self, &[Slot]) -> Slot,
    ) -> Slot {
        self.weave(target, node, None, boundary, params, own, original)
    }

    /// `whole` 限定只取包住整个表达式的补丁，或只取包住调用那一步的补丁。
    #[allow(clippy::too_many_arguments)]
    fn weave(
        &mut self,
        target: SymId,
        node: Option<NodeId>,
        whole: Option<bool>,
        boundary: bool,
        params: Vec<Slot>,
        own: Option<Vec<Slot>>,
        original: &mut dyn FnMut(&mut Self, &[Slot]) -> Slot,
    ) -> Slot {
        let program = self.program;
        let mut layers: Vec<Layer<'a>> = vec![];
        let mut adjusts = vec![];
        let chain = self.woven.get(&(target, node)).cloned().unwrap_or_default();
        for binding in chain.into_iter().filter(|b| whole.is_none_or(|whole| b.whole == whole)) {
            let symbol = &self.res.symbols[binding.patch.0];
            let DeclKind::Patch(patch) = &program.files[symbol.file].1.decls[symbol.decl].kind else { continue };
            // 通知入口和通知体的块共用一个语法编号。入口在外层，还要接收本体的早退。
            if node.is_some() && boundary != matches!(patch.site, Site::Boundary | Site::Clause(_)) { continue; }
            for (notice, advice) in patch.advice.iter().enumerate() {
                let layer = Layer { notice, file: symbol.file, when: patch.when.as_ref(), advice, binding };
                match advice {
                    Advice::Case { .. } => {}
                    Advice::Adjust { .. } => adjusts.push(layer),
                    _ => layers.push(layer),
                }
            }
        }
        let rank = |layer: &Layer| match layer.advice {
            Advice::Adjust { op: Adjust::Add, .. } => 0,
            Advice::Adjust { op: Adjust::Scale, .. } => 1,
            Advice::Adjust { op: Adjust::AtLeast, .. } => 2,
            _ => 3,
        };
        if layers.is_empty() && adjusts.is_empty() {
            return original(self, own.as_deref().unwrap_or(&params));
        }

        let ty = layers.first().or(adjusts.first()).unwrap().binding.result.clone();
        let result = self.slot();
        let count = layers.len();
        // 第 k 层的参数槽。第 0 层用传进来的；最里面是节点原本的代码。
        let mut slots = vec![params.clone()];
        for layer in 1..=count {
            let fresh = match (&own, layer == count) {
                (Some(own), true) => own.clone(),
                _ => params.iter().map(|_| self.slot()).collect(),
            };
            slots.push(fresh);
        }
        let enter: Vec<usize> = (0..=count).map(|_| self.label()).collect();
        let leave: Vec<usize> = (0..=count).map(|_| self.label()).collect();
        let done = self.label();
        let base = self.f.depth;

        for layer in 0..=count {
            self.mark(enter[layer]);
            self.f.depth = base + layer as u32;
            let exit = Exit { result, depth: self.f.depth, end: leave[layer], ty: ty.clone(), defers: self.f.defers.len() };
            if layer == count {
                let finish = self.label();
                if boundary {
                    self.f.exits.push(Exit { end: finish, ..exit });
                }
                let raw = original(self, &slots[layer]);
                self.emit(Instr::Copy(result, raw));
                self.mark(finish);
                let mut value = result;
                let meter = self.res.symbols[target.0].kind != SymKind::Const;
                let mut enabled: Vec<_> = adjusts.iter().map(|adjust| {
                    (adjust, self.prepare_adjustment(adjust, meter))
                }).collect();
                enabled.sort_by_key(|(adjust, _)| rank(adjust));
                for (adjust, test) in enabled {
                    value = self.adjust(adjust, test, value, &ty);
                }
                if let (Some(kind @ Num::Int { .. }), false) = (num(&ty), adjusts.is_empty()) {
                    let exact = value;
                    value = self.slot();
                    self.emit(Instr::FinishInt(value, exact, kind));
                } else if !adjusts.is_empty() {
                    let exact = value;
                    value = self.slot();
                    self.emit(Instr::FinishExact(value, exact, num(&ty).unwrap()));
                }
                self.emit(Instr::Copy(result, value));
                if boundary {
                    self.f.exits.pop();
                }
            } else {
                self.f.exits.push(exit);
                let below = Below { params: slots[layer + 1].clone(), enter: enter[layer + 1], result, binding: layers[layer].binding };
                let symbol = &self.res.symbols[layers[layer].binding.patch.0];
                let name = if layers[layer].notice == 0 { symbol.name.clone() } else { format!("{}@{}", symbol.name, layers[layer].notice + 1) };
                self.f.path.push(serde_json::json!({"patch":{"pkg":symbol.module,"name":name},"layer":layer}));
                self.layer(&layers[layer], &slots[layer], below, &ty);
                self.f.path.pop();
                self.f.exits.pop();
            }
            self.mark(leave[layer]);
            self.emit(if layer == 0 { Instr::Jump(done) } else { Instr::Back });
        }
        self.f.depth = base;
        self.mark(done);
        result
    }

    /// 一层补丁体。`mine` 是这一层收到的参数。
    fn layer(&mut self, layer: &Layer<'a>, mine: &[Slot], below: Below<'a>, ty: &Ty) {
        let (outer_file, outer_pos) = (std::mem::replace(&mut self.file, layer.file), self.pos);
        self.f.captures.push(&layer.binding.captures);
        let result = below.result;
        let (enter, params) = (below.enter, below.params.clone());
        // 原样进入下一层。
        let pass = |l: &mut Self| {
            for (to, from) in params.iter().zip(mine) {
                l.emit(Instr::Bind(*to, *from));
            }
            l.emit(Instr::Sub(enter));
        };
        // `when` 不成立时这一层不起作用。
        let skipped = layer.when.map(|when| {
            let test = self.expr(when);
            let (skip, after) = (self.label(), self.label());
            self.emit(Instr::JumpUnless(test, skip));
            (skip, after)
        });
        let bind = |l: &mut Self, binders: &[Binder]| {
            for (binder, slot) in binders.iter().zip(mine) {
                l.declare(binder, *slot);
            }
        };
        let loops = std::mem::take(&mut self.f.loops);
        match layer.advice {
            Advice::Around { params, body, .. } => {
                bind(self, params);
                self.f.nexts.push(below);
                let value = self.block_as(body, ty);
                self.f.nexts.pop();
                self.emit(Instr::Copy(result, value));
            }
            Advice::Replace { params, body } => {
                bind(self, params);
                self.f.nexts.push(below);
                let value = self.block_as(body, ty);
                self.f.nexts.pop();
                self.emit(Instr::Copy(result, value));
            }
            Advice::Before(body) => {
                self.block(body);
                pass(self);
            }
            Advice::After { result: binder, body } => {
                pass(self);
                if let Some(binder) = binder {
                    let seen = self.slot();
                    self.emit(Instr::Copy(seen, result));
                    self.declare(binder, seen);
                }
                self.block(body);
            }
            Advice::Map { result: binder, body } => {
                pass(self);
                let seen = self.slot();
                self.emit(Instr::Copy(seen, result));
                self.declare(binder, seen);
                let value = self.block_as(body, ty);
                self.emit(Instr::Copy(result, value));
            }
            Advice::Case { .. } | Advice::Adjust { .. } => unreachable!("这两种不单独成层"),
        }
        self.f.loops = loops;
        if let Some((skip, after)) = skipped {
            self.emit(Instr::Jump(after));
            self.mark(skip);
            pass(self);
            self.mark(after);
        }
        self.f.captures.pop();
        self.file = outer_file;
        self.pos = outer_pos;
    }

    /// 可交换的数值修改。所有加的先加，再乘，最后夹到上下限里；各模组谁先谁后结果一样，
    /// 因为这里先把同一类的排在一起。
    fn prepare_adjustment(&mut self, layer: &Layer<'a>, metered: bool) -> Option<Slot> {
        self.within(layer.file, |lower| {
            let test = layer.when.map(|when| lower.expr(when));
            if metered {
                let skip = test.map(|condition| {
                    let skip = lower.label();
                    lower.emit(Instr::JumpUnless(condition, skip));
                    skip
                });
                let symbol = &lower.res.symbols[layer.binding.patch.0];
                let name = if layer.notice == 0 { symbol.name.clone() } else { format!("{}@{}", symbol.name, layer.notice + 1) };
                let key = std::mem::replace(&mut lower.f.key, "$adjust".into());
                lower.f.path.push(serde_json::json!({"patch":{"pkg":symbol.module,"name":name}}));
                lower.pos = lower.program.files[symbol.file].1.decls[symbol.decl].pos;
                lower.emit(Instr::ChargeAdjustment);
                lower.f.path.pop();
                lower.f.key = key;
                if let Some(skip) = skip { lower.mark(skip); }
            }
            test
        })
    }

    fn adjust(&mut self, layer: &Layer<'a>, test: Option<Slot>, value: Slot, ty: &Ty) -> Slot {
        let Advice::Adjust { op, amount } = layer.advice else { unreachable!() };
        self.within(layer.file, |l| {
            let dst = l.slot();
            l.emit(Instr::Copy(dst, value));
            let after = test.map(|test| {
                let after = l.label();
                l.emit(Instr::JumpUnless(test, after));
                after
            });
            let literal = crate::number::literal_text(amount);
            let amount = l.coerced(amount, ty);
            // 整数的中间结果按精确值算，全部改完再看是否越界。
            let kind = num(ty);
            if matches!(kind, Some(Num::Int { .. })) {
                l.emit(Instr::AdjustInt(*op, dst, value, amount));
            } else {
                l.emit(Instr::AdjustExact(*op, dst, value, amount, kind.unwrap(), literal.map(|text| text.parse().unwrap())));
            }
            if let Some(after) = after {
                l.mark(after);
            }
            dst
        })
    }

    // ---- 语句 ----

    fn block(&mut self, block: &'a Block) -> Slot {
        self.block_node(block, None)
    }

    fn block_node(&mut self, block: &'a Block, want: Option<&Ty>) -> Slot {
        if let Some(target) = self.anchor_host(block.id) {
            let previous = std::mem::replace(&mut self.f.key, format!("b{}", block.id.0));
            let mut body = |lower: &mut Self, _: &[Slot]| {
                lower.node(target, Some(block.id), false, vec![], None, &mut |l, _| l.plain_block(block, want))
            };
            let value = if self.kind(target) == SymKind::Patch {
                self.node(target, Some(block.id), true, vec![], None, &mut body)
            } else {
                body(self, &[])
            };
            self.f.key = previous;
            value
        } else {
            self.plain_block(block, want)
        }
    }

    fn plain_block(&mut self, block: &'a Block, want: Option<&Ty>) -> Slot {
        if let Some(want) = want {
            return self.plain_block_as(block, want);
        }
        let defers = self.f.defers.len();
        let mut last = None;
        for stmt in &block.stmts {
            last = self.stmt(stmt);
        }
        self.run_defers(defers);
        self.f.defers.truncate(defers);
        last.unwrap_or_else(|| self.constant(Value::Unit))
    }

    /// 块的值要用在需要 `want` 的地方。
    fn block_as(&mut self, block: &'a Block, want: &Ty) -> Slot {
        self.block_node(block, Some(want))
    }

    fn plain_block_as(&mut self, block: &'a Block, want: &Ty) -> Slot {
        let Some((last, rest)) = block.stmts.split_last() else { return self.constant(Value::Unit) };
        let defers = self.f.defers.len();
        for stmt in rest {
            self.stmt(stmt);
        }
        let result = match &last.kind {
            StmtKind::Expr(expr) if last.label.is_none() => {
                self.pos = last.pos;
                self.coerced(expr, want)
            }
            _ => {
                self.stmt(last);
                self.constant(Value::Unit)
            }
        };
        self.run_defers(defers);
        self.f.defers.truncate(defers);
        result
    }

    /// 一条语句。是表达式语句时返回它的值所在的槽。
    fn stmt(&mut self, stmt: &'a Stmt) -> Option<Slot> {
        let previous = std::mem::replace(&mut self.f.key, stmt.label.clone().unwrap_or_else(|| format!("s{}", stmt.id.0)));
        let value = self.stmt_node(stmt);
        self.f.key = previous;
        value
    }

    fn stmt_node(&mut self, stmt: &'a Stmt) -> Option<Slot> {
        if let Some(target) = self.anchor_host(stmt.id) {
            if let StmtKind::Defer(body) = &stmt.kind {
                let registered = self.constant(Value::Bool(false));
                self.defer(body, Some(registered));
                self.node(target, Some(stmt.id), false, vec![], None, &mut |lower, _| {
                    lower.emit(Instr::Const(registered, Value::Bool(true)));
                    lower.constant(Value::Unit)
                });
                return None;
            }
            self.node(target, Some(stmt.id), false, vec![], None, &mut |lower, _| {
                lower.plain_stmt(stmt);
                lower.constant(Value::Unit)
            });
            return None;
        }
        let result = self.plain_stmt(stmt);
        if stmt.label.is_none() { result } else { None }
    }

    fn plain_stmt(&mut self, stmt: &'a Stmt) -> Option<Slot> {
        self.pos = stmt.pos;
        match &stmt.kind {
            StmtKind::Let { pattern, ty, value, .. } => {
                let Some(value) = value else { return None };
                let slot = match ty {
                    Some(ty) => {
                        let mut ignored = vec![];
                        let want = crate::types::lower(self.program, self.res, self.file, ty, stmt.pos, &mut ignored);
                        self.coerced(value, &want)
                    }
                    None => self.expr(value),
                };
                self.bind(pattern, &Shape::Leaf, &[slot], None);
            }
            StmtKind::Alias { binder, place } => {
                let place = self.place(place);
                self.declare(binder, place);
            }
            // 列也是映射：覆盖保留见证，第一次安装才分配序号。
            StmtKind::Assign { place, op: None, value }
                if self.checked.column(self.file, peel(place)).is_some() =>
            {
                let (key, component) = self.checked.column(self.file, peel(place)).unwrap();
                let entity = self.expr(key);
                let value = self.expr(value);
                let (present, dst) = (self.slot(), self.slot());
                let (insert, end) = (self.label(), self.label());
                self.pos = stmt.pos;
                self.emit(Instr::Has(present, entity, component));
                self.emit(Instr::JumpUnless(present, insert));
                self.emit(Instr::Component(dst, entity, component));
                self.emit(Instr::Store(dst, value));
                self.emit(Instr::Jump(end));
                self.mark(insert);
                self.emit(Instr::Attach(entity, value));
                self.mark(end);
            }
            // `表[键] = 值`：键不在就插入。
            StmtKind::Assign { place, op: None, value }
                if matches!(&peel(place).kind, ExprKind::Index { base, index } if matches!(self.ty(self.checked.index(self.file, base, index).0), Ty::Map(..) | Ty::OrderedMap(..))) =>
            {
                let ExprKind::Index { base, index } = &peel(place).kind else { unreachable!() };
                let (base, index) = self.checked.index(self.file, base, index);
                let want = self.ty(place);
                let table = self.place(base);
                let key = self.index_key(base, index);
                let value = self.coerced(value, &want);
                self.pos = stmt.pos;
                self.emit(Instr::Put(table, key, value));
            }
            StmtKind::Assign { place, op, value } => {
                let want = self.ty(place);
                let target = self.place(place);
                match op {
                    None => {
                        let value = self.coerced(value, &want);
                        self.emit(Instr::Store(target, value));
                    }
                    Some(op) => {
                        let (old, new) = (self.slot(), self.slot());
                        self.emit(Instr::Load(old, target));
                        let value = self.expr(value);
                        self.pos = stmt.pos;
                        self.emit(Instr::Bin(*op, num(&want), new, old, value));
                        self.emit(Instr::Store(target, new));
                    }
                }
            }
            StmtKind::Guard { conds, otherwise } => {
                let (fail, ok) = (self.label(), self.label());
                self.conds(conds, fail);
                self.emit(Instr::Jump(ok));
                self.mark(fail);
                self.block(otherwise);
                self.mark(ok);
            }
            StmtKind::While { conds, body } => {
                let (top, done) = (self.label(), self.label());
                self.mark(top);
                self.conds(conds, done);
                let back = self.label();
                self.loop_body(body, top, done, back);
            }
            StmtKind::Loop(body) => {
                let (top, done) = (self.label(), self.label());
                self.mark(top);
                let back = self.label();
                self.loop_body(body, top, done, back);
            }
            StmtKind::For { pattern, iter, body } => {
                let (source, shape) = self.source(iter);
                let state = self.slot();
                self.pos = stmt.pos;
                self.emit(Instr::Iter(state, source));
                let (top, done) = (self.label(), self.label());
                self.mark(top);
                let leaves: Vec<Slot> = (0..shape.leaves()).map(|_| self.slot()).collect();
                self.emit(Instr::Next(state, leaves.clone(), done));
                let back = self.label();
                self.bind(pattern, &shape, &leaves, Some(back));
                self.loop_body(body, top, done, back);
            }
            StmtKind::With { binder, source, body } => {
                let value = self.expr(source);
                self.declare(binder, value);
                self.block(body);
            }
            StmtKind::Return(value) => {
                let want = self.f.exits.last().map(|exit| exit.ty.clone()).or(self.f.result.clone()).unwrap_or(Ty::Unit);
                let value = match value {
                    Some(value) => self.coerced(value, &want),
                    None => self.constant(Value::Unit),
                };
                self.pos = stmt.pos;
                self.return_value(value);
            }
            StmtKind::Break | StmtKind::Continue => {
                let Loop { brk, cont, depth, defers } = self.f.loops.last()?;
                let (to, depth) = (if matches!(stmt.kind, StmtKind::Break) { *brk } else { *cont }, *depth);
                self.run_defers(*defers);
                self.leave(depth);
                self.emit(Instr::Jump(to));
            }
            StmtKind::Defer(body) => self.defer(body, None),
            StmtKind::Yield { .. } => self.emit(Instr::Yield),
            StmtKind::Start(call) => {
                self.enqueue(call, None);
            }
            StmtKind::Expr(expr) => return Some(self.expr(expr)),
        }
        None
    }

    /// 跳到 `depth` 层去之前，丢掉比它深的内部跳转。
    fn leave(&mut self, depth: u32) {
        if self.f.depth != depth {
            self.emit(Instr::Unwind(depth));
        }
    }

    fn defer(&mut self, body: &'a Block, registered: Option<Slot>) {
        let (enter, back, done) = (self.label(), self.label(), self.label());
        self.emit(Instr::Jump(done));
        self.mark(enter);
        self.f.depth += 1;
        if let Some(registered) = registered {
            self.emit(Instr::JumpUnless(registered, back));
        }
        self.block(body);
        self.f.depth -= 1;
        self.mark(back);
        self.emit(Instr::Back);
        self.mark(done);
        self.f.defers.push(enter);
    }

    fn return_value(&mut self, value: Slot) {
        match self.f.exits.last().cloned() {
            Some(exit) => {
                self.emit(Instr::Copy(exit.result, value));
                self.run_defers(exit.defers);
                self.leave(exit.depth);
                self.emit(Instr::Jump(exit.end));
            }
            None => {
                self.run_defers(0);
                self.emit(Instr::Ret(value));
            }
        }
    }

    fn run_defers(&mut self, from: usize) {
        for index in (from..self.f.defers.len()).rev() {
            self.emit(Instr::Cleanup(self.f.defers[index]));
        }
    }

    fn loop_body(&mut self, body: &'a Block, top: usize, done: usize, back: usize) {
        self.f.loops.push(Loop { brk: done, cont: back, depth: self.f.depth, defers: self.f.defers.len() });
        self.block(body);
        self.f.loops.pop();
        self.mark(back);
        self.emit(Instr::ChargeBack);
        self.emit(Instr::Jump(top));
        self.mark(done);
    }

    /// 依次检验各个条件，有一个不成立就跳到 `fail`。
    fn conds(&mut self, conds: &'a [Cond], fail: usize) {
        for cond in conds {
            match cond {
                Cond::Test(test) => {
                    let test = self.expr(test);
                    self.emit(Instr::JumpUnless(test, fail));
                }
                Cond::Let { pattern, value } => {
                    let optional = matches!(self.ty(value), Ty::Optional(_));
                    let mut slot = self.expr(value);
                    if optional {
                        let (some, inner) = (self.slot(), self.slot());
                        self.emit(Instr::IsSome(some, slot));
                        self.emit(Instr::JumpUnless(some, fail));
                        self.emit(Instr::Unwrap(inner, slot));
                        slot = inner;
                    }
                    self.test(pattern, slot, fail);
                }
                Cond::Alias { binder, place } => {
                    let inner = match &peel(place).kind {
                        ExprKind::Try(inner) => inner,
                        _ => place,
                    };
                    let place = self.probe_place(inner);
                    let exists = self.slot();
                    self.emit(Instr::Exists(exists, place));
                    self.emit(Instr::JumpUnless(exists, fail));
                    self.declare(binder, place);
                }
            }
        }
    }

    /// 一定对得上的模式：把名字对到各个槽上。名字就是那个槽，槽里是位置的话它就是那个位置的别名。
    fn bind(&mut self, pattern: &'a Pattern, shape: &Shape, leaves: &[Slot], miss: Option<usize>) {
        match (pattern, shape) {
            (Pattern::Wildcard, _) => {}
            (Pattern::Bind(binder), Shape::Leaf) => self.declare(binder, leaves[0]),
            (Pattern::Bind(binder), Shape::Row(_)) => {
                let items: Vec<Slot> = leaves
                    .iter()
                    .map(|leaf| {
                        let item = self.slot();
                        self.emit(Instr::Copy(item, *leaf));
                        item
                    })
                    .collect();
                let tuple = self.slot();
                self.emit(Instr::Tuple(tuple, items));
                self.declare(binder, tuple);
            }
            (Pattern::Tuple(patterns), Shape::Row(shapes)) => {
                let mut at = 0;
                for (pattern, shape) in patterns.iter().zip(shapes) {
                    let count = shape.leaves();
                    self.bind(pattern, shape, &leaves[at..at + count], miss);
                    at += count;
                }
            }
            (Pattern::Tuple(patterns), Shape::Leaf) => {
                let whole = self.slot();
                self.emit(Instr::Local(whole, leaves[0]));
                for (index, pattern) in patterns.iter().enumerate() {
                    let item = self.slot();
                    self.emit(Instr::Field(item, whole, index as u32));
                    self.bind(pattern, &Shape::Leaf, &[item], miss);
                }
            }
            (Pattern::Literal(_) | Pattern::Variant { .. }, Shape::Leaf) if miss.is_some() => self.test(pattern, leaves[0], miss.unwrap()),
            (Pattern::Literal(_) | Pattern::Variant { .. }, _) => self.error("这里的模式必须一定对得上"),
        }
    }

    /// 可能对不上的模式：对不上就跳到 `fail`。对上的名字得到值的副本。
    fn test(&mut self, pattern: &'a Pattern, value: Slot, fail: usize) {
        match pattern {
            Pattern::Wildcard => {}
            Pattern::Bind(binder) => {
                let copy = self.slot();
                self.emit(Instr::Copy(copy, value));
                self.declare(binder, copy);
            }
            Pattern::Literal(literal) => {
                let hit = self.slot();
                if matches!(literal.kind, ExprKind::None) {
                    self.emit(Instr::IsSome(hit, value));
                    self.emit(Instr::JumpIf(hit, fail));
                } else {
                    let literal = self.expr(literal);
                    self.emit(Instr::Bin(BinOp::Eq, None, hit, value, literal));
                    self.emit(Instr::JumpUnless(hit, fail));
                }
            }
            Pattern::Tuple(patterns) => {
                for (index, pattern) in patterns.iter().enumerate() {
                    let item = self.slot();
                    self.emit(Instr::Part(item, value, index as u32));
                    self.test(pattern, item, fail);
                }
            }
            Pattern::Variant { id, args, .. } => {
                let Some(Target::Variant(owner, name)) = self.res.refs.get(&(self.file, *id)) else { return };
                let index = self.variant_index(*owner, name);
                let hit = self.slot();
                self.emit(Instr::Is(hit, value, index));
                self.emit(Instr::JumpUnless(hit, fail));
                for (at, pattern) in args.iter().enumerate() {
                    let item = self.slot();
                    self.emit(Instr::Part(item, value, at as u32));
                    self.test(pattern, item, fail);
                }
            }
        }
    }

    fn variant_index(&self, owner: SymId, name: &str) -> u32 {
        self.sigs.variants[&owner].iter().position(|v| v.name == name).unwrap() as u32
    }

    /// `for … in e` 的 e。
    fn source(&mut self, iter: &'a Expr) -> (Source, Shape) {
        let row = |count: usize| Shape::Row((0..count).map(|_| Shape::Leaf).collect());
        if let ExprKind::Call { callee, .. } = &iter.kind
            && let Some(name) = self.res.intrinsic_name(self.file, callee)
        {
            match (name.as_str(), crate::framework::arguments(iter)) {
                (name, terms) if crate::framework::query(name).is_some() => {
                    let terms = self.terms(terms);
                    let count = 1 + terms.iter().filter(|(_, term)| *term != Term::Without).count();
                    return (Source::Query(terms), row(count));
                }
                ("pairs", [Arg { value, .. }]) => {
                    if let ExprKind::Call { callee, .. } = &value.kind
                        && self.res.intrinsic_name(self.file, callee).is_some_and(|name| crate::framework::query(name).is_some())
                    {
                        let terms = self.terms(crate::framework::arguments(value));
                        let count = 1 + terms.iter().filter(|(_, term)| *term != Term::Without).count();
                        return (Source::Pairs(terms), Shape::Row(vec![row(count), row(count)]));
                    }
                    self.error("`pairs` 目前只能用在查询上");
                }
                ("inputs", [Arg { value, .. }]) => {
                    if let Some(Target::Sym(id)) = self.target(value) {
                        return (Source::Inputs(*id), Shape::Leaf);
                    }
                }
                ("events", [Arg { value, .. }]) => {
                    let Some(Target::Sym(id)) = self.target(value) else { unreachable!() };
                    return (Source::Events(*id), Shape::Leaf);
                }
                _ => {}
            }
        }
        if let Some(Target::Sym(id)) = self.target(iter)
            && self.kind(*id) == SymKind::Registry
        {
            return (Source::Registry(*id), row(2));
        }
        match self.ty(iter) {
            Ty::Range(_) => (Source::Range(self.expr(iter)), Shape::Leaf),
            Ty::OrderedMap(..) => (Source::Sequence(self.place(iter)), row(2)),
            _ => (Source::Sequence(self.place(iter)), Shape::Leaf),
        }
    }

    fn terms(&mut self, terms: &'a [Arg]) -> Vec<(SymId, Term)> {
        let mut out = vec![];
        for arg in terms {
            let (inner, term) = match &arg.value.kind {
                ExprKind::Unary { op: UnOp::Not, operand } => (operand.as_ref(), Term::Without),
                ExprKind::Unary { op: UnOp::Place, operand } => (operand.as_ref(), Term::Write),
                ExprKind::Try(inner) => (inner.as_ref(), Term::Optional),
                _ => (&arg.value, Term::Read),
            };
            if let Some(Target::Sym(id)) = self.target(inner) {
                out.push((*id, term));
            }
        }
        out
    }

    // ---- 表达式 ----

    /// 表达式的值要用在需要 `want` 的地方：需要 `T?` 而给的是 `T` 时包一层。
    fn coerced(&mut self, expr: &'a Expr, want: &Ty) -> Slot {
        let got = self.ty(expr);
        let value = self.expr(expr);
        if matches!(want, Ty::Optional(_)) && !matches!(got, Ty::Optional(_) | Ty::Never | Ty::Error) {
            let some = self.slot();
            self.emit(Instr::Some(some, value));
            return some;
        }
        value
    }

    /// `base[index]` 的下标：表的键按键类型接收，`K?` 的键可以直接写 `K` 的值。
    fn index_key(&mut self, base: &'a Expr, index: &'a Expr) -> Slot {
        match self.ty(base) {
            Ty::Map(key, _) | Ty::OrderedMap(key, _) => self.coerced(index, &key),
            _ => self.expr(index),
        }
    }

    /// 求值。返回的槽归这个表达式所有，里面是值，不是位置。
    fn expr(&mut self, expr: &'a Expr) -> Slot {
        let previous = std::mem::replace(&mut self.f.key, format!("e{}", expr.id.0));
        let value = self.expr_node(expr);
        self.f.key = previous;
        value
    }

    fn expr_node(&mut self, expr: &'a Expr) -> Slot {
        // 包住整个表达式的补丁。调用的"参数求好之后那一步"上的补丁在生成调用时处理。
        if let Some(host) = self.host_of(expr) {
            let whole = matches!(expr.kind, ExprKind::Call { .. }).then_some(true);
            return self.weave(host, Some(expr.id), whole, false, vec![], None, &mut |l, _| l.plain(expr));
        }
        self.plain(expr)
    }

    /// 这个表达式上有补丁的话，它在哪个声明里。
    fn host_of(&self, expr: &Expr) -> Option<SymId> {
        self.anchor_host(expr.id)
    }

    fn anchor_host(&self, id: NodeId) -> Option<SymId> {
        self.woven.keys().find(|(sym, node)| *node == Some(id) && self.res.symbols[sym.0].file == self.file).map(|key| key.0)
    }

    fn plain(&mut self, expr: &'a Expr) -> Slot {
        self.pos = expr.pos;
        match &expr.kind {
            ExprKind::Binary { op, left, right } => self.binary(expr, *op, left, right),
            _ => self.operand(expr),
        }
    }

    fn operand(&mut self, expr: &'a Expr) -> Slot {
        if let Some(value) = self.checked.literals.get(&(self.file, expr.id)) {
            return self.constant(value.clone());
        }
        let ty = self.ty(expr);
        if matches!(ty, Ty::Function { .. }) && let Some(Target::Sym(id) | Target::Method(id)) = self.target(expr)
            && self.kind(*id) == SymKind::Routine
        {
            let symbol = &self.res.symbols[id.0];
            let target = crate::core::Id::named(symbol.module.clone(), symbol.name.clone());
            self.out.closures.insert(target.clone(), self.out.by_sym[id]);
            let signatures = self.out.closure_signatures.entry(target.clone()).or_default();
            let signature = crate::code::ClosureSignature {
                layout: crate::save::closure_layout(crate::emit::core_type(self.res, &ty)),
                types: vec![], ty, captures: vec![],
            };
            if !signatures.contains(&signature) { signatures.push(signature); }
            let dst = self.slot();
            self.emit(Instr::MakeFn { target, types: vec![], captures: vec![], dst });
            return dst;
        }
        match &expr.kind {
            ExprKind::Int(_) | ExprKind::Decimal(_) => unreachable!(),
            ExprKind::Str(text) => self.constant(Value::Text(text.clone())),
            ExprKind::Bool(value) => self.constant(Value::Bool(*value)),
            ExprKind::None => self.constant(Value::Optional(Tag::default(), None)),
            // 读 `a.b.c`：取到 a 的位置，一次走完后面的字段。
            ExprKind::Field { .. } if self.is_place(expr) => {
                let (base, fields) = self.field_chain(expr);
                let place = self.raw_place(base);
                let dst = self.slot();
                self.pos = expr.pos;
                self.emit(if fields.is_empty() { Instr::Load(dst, place) } else { Instr::LoadField(dst, place, fields) });
                dst
            }
            ExprKind::Name(_) | ExprKind::Index { .. } | ExprKind::Force(_) if self.is_place(expr) => {
                let place = self.raw_place(expr);
                let dst = self.slot();
                self.emit(Instr::Load(dst, place));
                dst
            }
            ExprKind::Name(name) => match self.target(expr) {
                Some(Target::ConstGeneric) => {
                    let dst = self.slot();
                    let actual = self.in_default(crate::core::Ty::Var { name: name.clone() });
                    self.emit(Instr::ConstParam(dst, actual));
                    dst
                }
                Some(Target::Intrinsic) if name == "todo" => {
                    self.emit(Instr::Todo);
                    self.constant(Value::Unit)
                }
                _ => {
                    self.error(format!("`{name}` 还不能这样用"));
                    self.constant(Value::Unit)
                }
            },
            ExprKind::Field { base, name } => self.field_value(expr, base, name),
            ExprKind::Index { base, index } => match self.target(base) {
                Some(Target::Sym(id)) if self.kind(*id) == SymKind::Registry => {
                    let index = self.expr(index);
                    let dst = self.slot();
                    self.emit(Instr::Entry(dst, *id, index));
                    dst
                }
                // 一个临时值的下标：先把它放进槽里。
                _ => {
                    let whole = self.place(base);
                    let index = self.index_key(base, index);
                    let (place, dst) = (self.slot(), self.slot());
                    self.pos = expr.pos;
                    self.emit(Instr::Index(place, whole, index));
                    self.emit(Instr::Load(dst, place));
                    dst
                }
            },
            ExprKind::Force(inner) => {
                let value = self.expr(inner);
                let dst = self.slot();
                self.emit(Instr::Unwrap(dst, value));
                dst
            }
            ExprKind::Try(inner) if matches!(self.target(inner), Some(Target::MissingEntry(_))) =>
                self.constant(Value::Optional(Tag::default(), None)),
            ExprKind::Try(inner) if matches!(self.target(inner), Some(Target::Entry(..))) => {
                let id = self.expr(inner);
                let dst = self.slot();
                self.emit(Instr::Some(dst, id));
                dst
            }
            ExprKind::Try(inner) if self.checked.propagations.contains_key(&(self.file, expr.id)) => {
                let owner = self.checked.propagations[&(self.file, expr.id)];
                let source = self.expr(inner);
                let ok = self.slot();
                self.emit(Instr::Is(ok, source, self.variant_index(owner, "Ok")));
                let error = self.label();
                let done = self.label();
                self.emit(Instr::JumpUnless(ok, error));
                let result = self.slot();
                self.emit(Instr::Part(result, source, 0));
                self.emit(Instr::Jump(done));
                self.mark(error);
                self.return_value(source);
                self.mark(done);
                result
            }
            ExprKind::Try(inner) => {
                let place = self.probe_place(inner);
                let dst = self.slot();
                self.emit(Instr::TryLoad(dst, place));
                dst
            }
            ExprKind::Call { callee, args, .. } => self.call(expr, callee, args),
            ExprKind::Tuple(items) => {
                let Ty::Tuple(types) = ty else { unreachable!() };
                let items = items.iter().zip(&types).map(|(item, ty)| self.coerced(item, ty)).collect();
                let dst = self.slot();
                self.emit(Instr::Tuple(dst, items));
                dst
            }
            ExprKind::Array(items) => {
                let element = match &ty {
                    Ty::Array(element) | Ty::FixedArray(element, _) => (**element).clone(),
                    _ => Ty::Error,
                };
                let items = items.iter().map(|item| self.coerced(item, &element)).collect();
                let dst = self.slot();
                self.emit(Instr::Array(dst, items));
                dst
            }
            ExprKind::Record { fields, .. } => self.record(expr, fields),
            ExprKind::Update { base, fields } => {
                let value = self.expr(base);
                let Ty::Record(id) = ty else { return value };
                let whole = self.slot();
                self.emit(Instr::Local(whole, value));
                for (name, field) in fields {
                    let Some(index) = self.sigs.fields[&id].iter().position(|f| &f.name == name) else { continue };
                    let want = self.sigs.fields[&id][index].ty.clone();
                    let field = self.coerced(field, &want);
                    let place = self.slot();
                    self.emit(Instr::Field(place, whole, index as u32));
                    self.emit(Instr::Store(place, field));
                }
                value
            }
            ExprKind::Unary { op, operand } => {
                let value = self.expr(operand);
                let dst = self.slot();
                self.pos = expr.pos;
                match op {
                    UnOp::Neg => self.emit(Instr::Neg(num(&ty).unwrap_or(Num::F64), dst, value)),
                    UnOp::Not => self.emit(Instr::Not(dst, value)),
                    UnOp::Place | UnOp::Move => return value,
                }
                dst
            }
            ExprKind::Binary { .. } => unreachable!(),
            ExprKind::Labeled { label, inner } => {
                let previous = std::mem::replace(&mut self.f.key, label.clone());
                let value = self.expr_node(inner);
                self.f.key = previous;
                value
            }
            ExprKind::If { conds, then, otherwise } => {
                let (fail, done, dst) = (self.label(), self.label(), self.slot());
                self.conds(conds, fail);
                let value = self.block_as(then, &ty);
                self.emit(Instr::Copy(dst, value));
                self.emit(Instr::Jump(done));
                self.mark(fail);
                let value = match otherwise {
                    Some(otherwise) => self.coerced(otherwise, &ty),
                    None => self.constant(Value::Unit),
                };
                self.emit(Instr::Copy(dst, value));
                self.mark(done);
                dst
            }
            ExprKind::Match { scrutinee, arms } => self.match_(expr, scrutinee, arms),
            ExprKind::Block(block) => self.block_as(block, &ty),
            ExprKind::Lambda { params, body, .. } => self.lambda(expr, params, body, ty),
            ExprKind::Define(define) => self.define(define),
        }
    }

    fn lambda(&mut self, expr: &'a Expr, params: &'a [Param], body: &'a Block, ty: Ty) -> Slot {
        let Ty::Function { result, .. } = ty else { unreachable!() };
        let file = self.file;
        let key = (file, expr.id);
        let target = self.res.lambda_ids[&key].clone();
        let types = self.sigs.routines.get(&self.res.lambda_owners[&key]).into_iter().flat_map(|owner| &owner.generics)
            .map(|name| (name.clone(), self.in_default(crate::core::Ty::Var { name: name.clone() }))).collect();
        let captures = &self.res.lambda_captures[&key];
        let slots = captures.iter().map(|local| self.f.locals[local]).collect();
        if !self.out.closures.contains_key(&target) {
            let func = self.reserve(target.key_name(), file);
            self.out.closures.insert(target.clone(), func);
            let outer = self.begin(file, (captures.len() + params.len()) as Slot, (*result).clone());
            let defaults = std::mem::take(&mut self.default_types);
            for (index, local) in captures.iter().enumerate() {
                self.f.locals.insert(*local, index as Slot);
            }
            for (index, param) in params.iter().enumerate() {
                self.declare(&param.binder, (captures.len() + index) as Slot);
            }
            let value = self.block_as(body, &result);
            self.emit(Instr::Ret(value));
            self.end(func, outer, file);
            self.default_types = defaults;
        }
        self.pos = expr.pos;
        let dst = self.slot();
        self.emit(Instr::MakeFn { target, types, captures: slots, dst });
        dst
    }

    /// 能不能直接取位置。注册表里的条目只能读出值来。
    fn is_place(&self, expr: &Expr) -> bool {
        let entry = matches!(&expr.kind, ExprKind::Index { base, .. }
            if matches!(self.target(base), Some(Target::Sym(id)) if self.kind(*id) == SymKind::Registry));
        !entry && self.checked.access.get(&(self.file, expr.id)).is_some_and(|access| *access != Access::Value)
    }

    /// `a.b.c` 拆成最里面的 a 和它后面的字段序号。只拆结构的字段；别的留在 a 里。
    fn field_chain(&self, expr: &'a Expr) -> (&'a Expr, Vec<u32>) {
        if let ExprKind::Field { base, name } = &expr.kind
            && self.target(expr).is_none()
            && self.is_place(base)
            && self.host_of(base).is_none()
            && let Ty::Record(id) = self.ty(base)
            && let Some(index) = self.sigs.fields[&id].iter().position(|f| &f.name == name)
        {
            let (root, mut fields) = self.field_chain(base);
            fields.push(index as u32);
            return (root, fields);
        }
        (expr, vec![])
    }

    /// 不是位置的 `a.b`：变体、注册表的条目，或者一个临时值的字段。
    fn field_value(&mut self, expr: &'a Expr, base: &'a Expr, name: &Name) -> Slot {
        let dst = self.slot();
        match self.target(expr) {
            Some(Target::Variant(owner, variant)) => {
                let index = self.variant_index(*owner, variant);
                self.emit(Instr::Variant(dst, *owner, index, vec![]));
            }
            Some(Target::Entry(registry, entry)) => self.emit(Instr::EntryId(dst, *registry, entry.clone())),
            _ => {
                let base_ty = self.ty(base);
                let value = self.expr(base);
                self.pos = expr.pos;
                match base_ty {
                    Ty::Wrap(_) | Ty::Sat(_) => return value,
                    Ty::Id(_) => self.emit(Instr::IdName(dst, value)),
                    Ty::Record(id) => {
                        let index = self.sigs.fields[&id].iter().position(|f| &f.name == name).unwrap_or(0);
                        let (whole, place) = (self.slot(), self.slot());
                        self.emit(Instr::Local(whole, value));
                        self.emit(Instr::Field(place, whole, index as u32));
                        self.emit(Instr::Load(dst, place));
                    }
                    _ => self.error(format!("`.{name}` 还不能这样用")),
                }
            }
        }
        dst
    }

    /// 求一个位置。返回的槽里是位置。不是位置的表达式先求值放进一个槽，再取那个槽。
    fn place(&mut self, expr: &'a Expr) -> Slot {
        if !self.is_place(expr) || self.host_of(expr).is_some() {
            let value = self.expr(expr);
            let dst = self.slot();
            self.emit(Instr::Local(dst, value));
            return dst;
        }
        self.raw_place(expr)
    }

    fn raw_place(&mut self, expr: &'a Expr) -> Slot {
        let previous = std::mem::replace(&mut self.f.key, format!("e{}", expr.id.0));
        let dst = self.project(expr);
        if matches!(expr.kind, ExprKind::Field { .. } | ExprKind::Index { .. } | ExprKind::Force(_)) {
            self.pos = expr.pos;
            self.emit(Instr::Require(dst));
        }
        self.f.key = previous;
        dst
    }

    fn probe_place(&mut self, expr: &'a Expr) -> Slot {
        let expr = peel(expr);
        if !self.is_place(expr) || self.host_of(expr).is_some() { return self.place(expr); }
        let previous = std::mem::replace(&mut self.f.key, format!("e{}", expr.id.0));
        let dst = self.project(expr);
        self.f.key = previous;
        dst
    }

    fn project(&mut self, expr: &'a Expr) -> Slot {
        self.pos = expr.pos;
        let dst = self.slot();
        if let Some(arg) = self.checked.state_args.get(&(self.file, expr.id))
            && let Some(Target::Sym(id)) = self.target(expr)
        {
            let argument = self.in_default(crate::emit::core_type(self.res, arg));
            self.emit(Instr::StateInstance(dst, *id, argument));
            return dst;
        }
        match &expr.kind {
            ExprKind::Name(name) => match self.target(expr) {
                Some(Target::Local(id)) => match self.f.locals.get(id) {
                    Some(slot) => self.emit(Instr::Local(dst, *slot)),
                    None => self.error(format!("`{name}` 在这里没有槽")),
                },
                Some(Target::Sym(id)) if self.kind(*id) == SymKind::State => self.emit(Instr::Resource(dst, *id)),
                Some(Target::Sym(id)) => self.global(dst, *id),
                _ => self.error(format!("`{name}` 不是位置")),
            },
            ExprKind::Field { base, name } => match self.target(expr) {
                Some(Target::Sym(id)) if self.kind(*id) == SymKind::Const => self.global(dst, *id),
                Some(Target::Sym(id)) => self.emit(Instr::Resource(dst, *id)),
                Some(Target::Host(name)) => {
                    let captures = self.f.captures.last().copied().unwrap_or(&[]);
                    let slot = captures.iter().rev().find(|(n, _)| n == name).and_then(|(_, id)| self.f.locals.get(id));
                    match slot {
                        Some(slot) => self.emit(Instr::Local(dst, *slot)),
                        None => self.error(format!("被包的位置上没有变量 `{name}`")),
                    }
                }
                _ => {
                    let base_ty = self.ty(base);
                    let whole = self.place(base);
                    self.pos = expr.pos;
                    match base_ty {
                        Ty::Record(id) => {
                            let index = self.sigs.fields[&id].iter().position(|f| &f.name == name).unwrap_or(0);
                            self.emit(Instr::Field(dst, whole, index as u32));
                        }
                        // 回绕和饱和的整数，`.value` 就是它本身。
                        _ => return whole,
                    }
                }
            },
            ExprKind::Index { base, index } => {
                if let Some((key, component)) = self.checked.column(self.file, expr) {
                    let entity = self.expr(key);
                    self.emit(Instr::Component(dst, entity, component));
                } else {
                    let (base, index) = self.checked.index(self.file, base, index);
                    let whole = self.place(base);
                    let index = self.index_key(base, index);
                    self.pos = expr.pos;
                    self.emit(Instr::Index(dst, whole, index));
                }
            }
            ExprKind::Force(inner) => {
                let whole = self.place(inner);
                self.emit(Instr::Inner(dst, whole));
            }
            ExprKind::Labeled { inner, .. } => return self.place(inner),
            ExprKind::Unary { op: UnOp::Place | UnOp::Move, operand } => return self.place(operand),
            _ => {
                let value = self.expr(expr);
                self.emit(Instr::Local(dst, value));
            }
        }
        dst
    }

    /// 常量的值放进一个槽，再取那个槽作位置。
    fn global(&mut self, dst: Slot, id: SymId) {
        let value = self.slot();
        self.emit(Instr::Global(value, id));
        self.emit(Instr::Local(dst, value));
    }

    fn binary(&mut self, expr: &'a Expr, op: BinOp, left: &'a Expr, right: &'a Expr) -> Slot {
        let dst = self.slot();
        let left_ty = self.ty(left);
        let l = self.expr(left);
        match op {
            BinOp::And | BinOp::Or => {
                let done = self.label();
                self.emit(Instr::Copy(dst, l));
                self.emit(if op == BinOp::And { Instr::JumpUnless(l, done) } else { Instr::JumpIf(l, done) });
                let r = self.expr(right);
                self.emit(Instr::Copy(dst, r));
                self.mark(done);
            }
            BinOp::Else => {
                let (some, missing, done) = (self.slot(), self.label(), self.label());
                self.emit(Instr::IsSome(some, l));
                self.emit(Instr::JumpUnless(some, missing));
                self.emit(Instr::Unwrap(dst, l));
                self.emit(Instr::Jump(done));
                self.mark(missing);
                let want = self.ty(expr);
                let r = self.coerced(right, &want);
                self.emit(Instr::Copy(dst, r));
                self.mark(done);
            }
            BinOp::Range => {
                let r = self.expr(right);
                self.emit(Instr::Range(dst, l, r));
            }
            _ => {
                let r = self.expr(right);
                self.pos = expr.pos;
                self.emit(Instr::Bin(op, num(&left_ty), dst, l, r));
            }
        }
        dst
    }

    fn record(&mut self, expr: &'a Expr, fields: &'a [(Name, Expr)]) -> Slot {
        let Some(Target::Sym(id)) = self.target(expr) else { return self.constant(Value::Unit) };
        let sigs = self.sigs;
        let declared = &sigs.fields[id];
        // 写出来的字段按写的顺序求值，然后补上没写的默认值。
        let mut slots: Vec<Option<Slot>> = vec![None; declared.len()];
        for (name, value) in fields {
            if let Some(index) = declared.iter().position(|f| &f.name == name) {
                slots[index] = Some(self.coerced(value, &declared[index].ty));
            }
        }
        let slots = slots
            .into_iter()
            .zip(declared)
            .map(|(slot, field)| {
                slot.unwrap_or_else(|| match self.defaults.get(&(*id, field.name.clone())).copied() {
                    Some((file, default)) => self.within(file, |l| l.coerced(default, &field.ty)),
                    None => self.constant(Value::Unit),
                })
            })
            .collect();
        let dst = self.slot();
        self.pos = expr.pos;
        self.emit(Instr::Record(dst, *id, slots));
        dst
    }

    fn define(&mut self, define: &'a Define) -> Slot {
        let (registry, key) = match &define.target.kind {
            ExprKind::Field { base, name } => (base, self.constant(Value::Text(name.clone()))),
            ExprKind::Index { base, index } => (base, self.expr(index)),
            _ => return self.constant(Value::Unit),
        };
        let Some(Target::Sym(id)) = self.target(registry) else { return self.constant(Value::Unit) };
        let value = self.coerced(&define.value, &self.sigs.registries[id].clone());
        let dst = self.slot();
        self.pos = define.target.pos;
        self.emit(Instr::Define(dst, *id, key, value));
        dst
    }

    fn match_(&mut self, expr: &'a Expr, scrutinee: &'a Expr, arms: &'a [Arm]) -> Slot {
        let program = self.program;
        let ty = self.ty(expr);
        let subject_ty = self.ty(scrutinee);
        let value = self.expr(scrutinee);
        let (dst, done, retry) = (self.slot(), self.label(), self.label());
        self.mark(retry);
        for arm in arms {
            let fail = self.label();
            self.test(&arm.pattern, value, fail);
            let body = self.coerced(&arm.body, &ty);
            self.emit(Instr::Copy(dst, body));
            self.emit(Instr::Jump(done));
            self.mark(fail);
        }
        // 模组给这个匹配加的分支排在原有的后面。
        let cases: Vec<&'a Binding> = self
            .host_of(expr)
            .and_then(|host| self.woven.get(&(host, Some(expr.id))))
            .cloned()
            .unwrap_or_default();
        for binding in cases {
            let symbol = &self.res.symbols[binding.patch.0];
            let DeclKind::Patch(patch) = &program.files[symbol.file].1.decls[symbol.decl].kind else { continue };
            for advice in &patch.advice {
                let Advice::Case { pattern, body } = advice else { continue };
                let fail = self.label();
                let (outer_file, outer_pos) = (std::mem::replace(&mut self.file, symbol.file), self.pos);
                self.f.captures.push(&binding.captures);
                self.f.exits.push(Exit { result: dst, depth: self.f.depth, end: done, ty: ty.clone(), defers: self.f.defers.len() });
                let loops = std::mem::take(&mut self.f.loops);
                self.test(pattern, value, fail);
                if let Some(when) = &patch.when {
                    let enabled = self.expr(when);
                    self.emit(Instr::JumpUnless(enabled, fail));
                }
                let body = self.block_as(body, &ty);
                self.emit(Instr::Copy(dst, body));
                self.f.loops = loops;
                self.f.exits.pop();
                self.f.captures.pop();
                self.file = outer_file;
                self.pos = outer_pos;
                self.emit(Instr::Jump(done));
                self.mark(fail);
            }
        }
        // 都没对上：换成回退值再比一遍。
        match subject_ty {
            Ty::Enum(id) if self.sigs.variants[&id].iter().any(|v| v.has_fallback) => {
                let func = self.fallback(id);
                let replaced = self.slot();
                self.emit(Instr::Call { func, args: vec![value], types: vec![], dst: replaced });
                self.emit(Instr::Bind(value, replaced));
                self.emit(Instr::Jump(retry));
            }
            _ => self.emit(Instr::Todo),
        }
        self.mark(done);
        dst
    }

    /// 把带回退的变体换成回退值的函数。
    fn fallback(&mut self, owner: SymId) -> usize {
        if let Some(func) = self.fallbacks.get(&owner) {
            return *func;
        }
        let program = self.program;
        let func = self.reserve(format!("{}.fallback", self.qualified(owner)), self.res.symbols[owner.0].file);
        self.fallbacks.insert(owner, func);
        let (file, pos) = (self.file, self.pos);
        let outer = self.begin(file, 1, Ty::Enum(owner));
        for (at, (_, ast)) in program.files.iter().enumerate() {
            for (index, decl) in ast.decls.iter().enumerate() {
                let variants = match &decl.kind {
                    DeclKind::Enum { variants, .. } if self.res.decl_syms.get(&(at, index)) == Some(&owner) => variants,
                    DeclKind::Extend { variants, .. } if self.res.extends.get(&(at, index)) == Some(&owner) => variants,
                    _ => continue,
                };
                self.file = at;
                for variant in variants {
                    let Some(fallback) = &variant.fallback else { continue };
                    self.pos = fallback.pos;
                    let (hit, next) = (self.slot(), self.label());
                    self.emit(Instr::Is(hit, 0, self.variant_index(owner, &variant.name)));
                    self.emit(Instr::JumpUnless(hit, next));
                    for (part, (binder, _)) in variant.payload.iter().enumerate() {
                        if let Some(binder) = binder {
                            let item = self.slot();
                            self.emit(Instr::Part(item, 0, part as u32));
                            self.declare(binder, item);
                        }
                    }
                    let value = self.expr(fallback);
                    self.emit(Instr::Ret(value));
                    self.mark(next);
                }
            }
        }
        self.emit(Instr::Todo);
        self.end(func, outer, file);
        self.pos = pos;
        func
    }

    // ---- 调用 ----

    fn call(&mut self, call: &'a Expr, callee: &'a Expr, args: &'a [Arg]) -> Slot {
        if let Ty::Function { params, .. } = self.ty(callee) {
            let callee = self.expr(callee);
            let slots: Vec<_> = args.iter().zip(&params).map(|(arg, (mode, ty))| match mode {
                Mode::Value => self.coerced(&arg.value, ty),
                Mode::Ref | Mode::Inout => self.place(&arg.value),
                Mode::Own => {
                    let ExprKind::Unary { operand, .. } = &arg.value.kind else { unreachable!() };
                    self.expr(operand)
                }
            }).collect();
            self.pos = call.pos;
            self.disjoint(&slots, &params.iter().map(|(mode, _)| *mode).collect::<Vec<_>>());
            let mut invoke = |l: &mut Self, slots: &[Slot]| {
                let dst = l.slot();
                l.pos = call.pos;
                l.emit(Instr::CallFn { callee, args: slots.to_vec(), dst });
                dst
            };
            return match self.host_of(call) {
                Some(host) => self.weave(host, Some(call.id), Some(false), false, slots, None, &mut invoke),
                None => invoke(self, &slots),
            };
        }
        match self.target(callee) {
            Some(Target::Variant(owner, variant)) => {
                let payload = self.sigs.variants[owner].iter().find(|v| &v.name == variant).map(|v| v.payload.clone());
                let slots = args.iter().zip(payload.unwrap_or_default()).map(|(arg, ty)| self.coerced(&arg.value, &ty)).collect();
                let dst = self.slot();
                self.emit(Instr::Variant(dst, *owner, self.variant_index(*owner, variant), slots));
                dst
            }
            Some(Target::Intrinsic) => {
                let name = self.res.intrinsic_name(self.file, callee).unwrap();
                self.intrinsic(call, name, args)
            }
            Some(Target::Next) => self.next(call, args),
            Some(_) => self.apply(call, None, args),
            None => match &callee.kind {
                ExprKind::Field { base, name } => self.method(call, base, name, args),
                _ => self.constant(Value::Unit),
            },
        }
    }

    fn method(&mut self, call: &'a Expr, base: &'a Expr, name: &Name, args: &'a [Arg]) -> Slot {
        if name == "clone" && matches!(self.ty(base), Ty::Array(_) | Ty::Map(..) | Ty::OrderedMap(..) | Ty::Set(_)) { return self.expr(base); }
        let dst = self.slot();
        if name == "insert" && let Ty::Map(key_ty, item_ty) | Ty::OrderedMap(key_ty, item_ty) = self.ty(base) {
            let table = self.raw_place(base);
            let key = self.coerced(&args[0].value, &key_ty);
            let item = self.coerced(&args[1].value, &item_ty);
            self.pos = call.pos;
            self.emit(Instr::InsertKey(dst, table, key, item));
            return dst;
        }
        if self.ty(base) != Ty::Entity {
            return self.apply(call, Some(base), args);
        }
        let entity = self.expr(base);
        let args = crate::framework::arguments(call);
        let component = |l: &Self| match l.target(&args[0].value) {
            Some(Target::Sym(id)) => *id,
            _ => SymId(0),
        };
        match name.as_str() {
            "add" => {
                let value = self.expr(&args[0].value);
                self.pos = call.pos;
                self.emit(Instr::Attach(entity, value));
                self.emit(Instr::Const(dst, Value::Unit));
            }
            "remove" => {
                self.emit(Instr::Detach(entity, component(self)));
                self.emit(Instr::Const(dst, Value::Unit));
            }
            _ => self.emit(Instr::Has(dst, entity, component(self))),
        }
        dst
    }

    /// 按调用的安排求各个实参：实参按源码里的先后求值，放进参数的顺序里。
    fn arguments(&mut self, call: &'a Expr, receiver: Option<&'a Expr>, args: &'a [Arg]) -> Option<(SymId, Vec<Slot>)> {
        let plan = self.checked.calls.get(&(self.file, call.id))?;
        let mut slots: Vec<Option<Slot>> = vec![None; plan.slots.len()];
        let mut pass = |l: &mut Self, index: usize, value: &'a Expr| {
            let slot = &plan.slots[index];
            slots[index] = Some(match slot.mode {
                Mode::Value => l.coerced(value, &slot.ty),
                Mode::Ref | Mode::Inout => l.place(value),
                Mode::Own => match &value.kind {
                    ExprKind::Unary { op: UnOp::Move, operand } => l.expr(operand),
                    _ => l.expr(value),
                },
            });
        };
        if let (Some(receiver), Some(index)) = (receiver, plan.slots.iter().position(|s| s.from == From::Receiver)) {
            pass(self, index, receiver);
        }
        for (at, arg) in args.iter().enumerate() {
            if let Some(index) = plan.slots.iter().position(|s| s.from == From::Arg(at)) {
                pass(self, index, &arg.value);
            }
        }
        if plan.method.is_some() { return Some((plan.target, slots.into_iter().map(Option::unwrap).collect())); }
        // 没写的参数用被调函数声明里的默认值。
        let (file, decl) = self.symbol_decl(plan.target);
        let types = self.call_types(plan.target, &plan.types);
        let mut bound = Vec::new();
        let mut saved = Vec::new();
        for (index, slot) in slots.into_iter().enumerate() {
            let DeclKind::Routine(routine) = &decl.kind else { unreachable!() };
            let param = &routine.params[index];
            let slot = slot.unwrap_or_else(|| {
                let symbol = &self.res.symbols[plan.target.0];
                let site = self.f.default_site.replace(DefaultSite {
                    owner: crate::core::Id::named(symbol.module.clone(), symbol.name.clone()),
                    types: types.iter().map(|(_, ty)| ty.clone()).collect(),
                });
                let path = std::mem::take(&mut self.f.path);
                let previous = std::mem::replace(&mut self.default_types, types.clone());
                let value = self.within(file, |l| l.coerced(param.default.as_ref().unwrap(), &plan.slots[index].ty));
                self.default_types = previous;
                self.f.path = path;
                self.f.default_site = site;
                value
            });
            let local = self.res.binders[&(file, param.binder.id)];
            saved.push((local, self.f.locals.insert(local, slot)));
            bound.push(slot);
        }
        for (local, previous) in saved {
            if let Some(slot) = previous { self.f.locals.insert(local, slot); } else { self.f.locals.remove(&local); }
        }
        Some((plan.target, bound))
    }

    fn apply(&mut self, call: &'a Expr, receiver: Option<&'a Expr>, args: &'a [Arg]) -> Slot {
        let Some((target, slots)) = self.arguments(call, receiver, args) else {
            self.error("这次调用没有检查过");
            return self.constant(Value::Unit);
        };
        let pos = call.pos;
        let result = self.ty(call);
        let plan = &self.checked.calls[&(self.file, call.id)];
        let modes: Vec<Mode> = plan.slots.iter().map(|slot| slot.mode).collect();
        let dispatch = plan.method.as_ref().map(|(iface, method, receiver)| {
            let receiver = self.in_default(crate::emit::core_type(self.res, receiver));
            let symbol = &self.res.symbols[iface.0];
            (receiver, crate::core::Id::named(symbol.module.clone(), symbol.name.clone()), method.clone())
        });
        let types: Vec<_> = if dispatch.is_some() { vec![] } else {
            self.call_types(target, &plan.types)
        };
        self.disjoint(&slots, &modes);
        let mut invoke = |l: &mut Self, slots: &[Slot]| {
            let dst = l.slot();
            l.pos = pos;
            if let Some((receiver, iface, method)) = &dispatch {
                l.emit(Instr::CallMethod { receiver: receiver.clone(), iface: iface.clone(), method: method.clone(), args: slots.to_vec(), dst });
            } else if let Some(&func) = l.out.by_sym.get(&target) {
                l.emit(Instr::Call { func, args: slots.to_vec(), types: types.clone(), dst });
            } else if l.woven.contains_key(&(target, None)) {
                let func = l.extern_boundary(target, &result);
                l.emit(Instr::Call { func, args: slots.to_vec(), types: types.clone(), dst });
            } else {
                l.emit_extern(target, &result, slots, dst);
            }
            dst
        };
        match self.host_of(call) {
            Some(host) => self.weave(host, Some(call.id), Some(false), false, slots, None, &mut invoke),
            None => invoke(self, &slots),
        }
    }

    fn call_types(&self, target: SymId, actuals: &[Ty]) -> Vec<(String, crate::core::Ty)> {
        self.sigs.routines[&target].generics.iter().cloned().zip(actuals.iter().map(|ty| {
            self.in_default(crate::emit::core_type(self.res, ty))
        })).collect()
    }

    fn in_default(&self, ty: crate::core::Ty) -> crate::core::Ty {
        if self.default_types.is_empty() { ty } else { ty.instance(&self.default_types) }
    }

    fn emit_extern(&mut self, target: SymId, ty: &Ty, args: &[Slot], dst: Slot) {
        let result = num(ty).filter(|num| matches!(num, Num::Int { .. }));
        let unit = self.sigs.routines[&target].result == Ty::Unit;
        let standard = self.save_actions.contains_key(&target)
            || crate::standard::source(self.program, self.res, self.sigs, target);
        self.emit(Instr::Extern { name: self.qualified(target), standard, args: args.to_vec(), dst, result, unit });
    }

    fn extern_boundary(&mut self, target: SymId, ty: &Ty) -> usize {
        if let Some((_, _, func)) = self.externs.iter().find(|(sym, result, _)| *sym == target && result == ty) {
            return *func;
        }
        let file = self.res.symbols[target.0].file;
        let func = self.reserve(format!("外部边界 {}: {ty}", self.qualified(target)), file);
        self.externs.push((target, ty.clone(), func));
        func
    }

    /// 外部调用的边界链按结果类型共用；先占槽再生成，补丁里的递归调用也能指回同一条链。
    fn extern_bodies(&mut self) {
        let mut index = 0;
        while let Some((target, ty, func)) = self.externs.get(index).cloned() {
            index += 1;
            let file = self.res.symbols[target.0].file;
            let outer_file = self.file;
            let (_, decl) = self.symbol_decl(target);
            let DeclKind::Routine(routine) = &decl.kind else { unreachable!() };
            let count = routine.params.len() as u32;
            let outer = self.begin(file, count, ty.clone());
            let incoming: Vec<_> = (0..count).collect();
            let own = routine.params.iter().zip(&incoming).map(|(param, &from)| {
                let slot = self.slot();
                self.declare(&param.binder, slot);
                self.emit(Instr::Bind(slot, from));
                slot
            }).collect();
            let result = self.node(target, None, false, incoming, Some(own), &mut |lower, args| {
                let dst = lower.slot();
                lower.emit_extern(target, &ty, args, dst);
                dst
            });
            self.emit(Instr::Ret(result));
            self.end(func, outer, outer_file);
        }
    }

    /// 可写的实参不止一个时，运行时检查它们互不重叠。
    fn disjoint(&mut self, slots: &[Slot], modes: &[Mode]) {
        let writable: Vec<Slot> = slots.iter().zip(modes).filter(|(_, mode)| **mode == Mode::Inout).map(|(slot, _)| *slot).collect();
        if writable.len() > 1 {
            self.emit(Instr::Disjoint(writable));
        }
    }

    /// 整式包括实参、默认值和延迟。调用阶段只排队，每一次 next 复用同一延迟。
    fn enqueue(&mut self, call: &'a Expr, delay: Option<&'a Expr>) -> Slot {
        let call = peel(call);
        let host = self.host_of(call);
        let mut whole = |l: &mut Self, _: &[Slot]| {
            let ExprKind::Call { args, .. } = &call.kind else { unreachable!() };
            let Some((target, slots)) = l.arguments(call, None, args) else { return l.constant(Value::Unit) };
            let Some(&func) = l.out.by_sym.get(&target) else {
                l.error("这里要一个有函数体的任务或动作");
                return l.constant(Value::Unit);
            };
            let types = l.call_types(target, &l.checked.calls[&(l.file, call.id)].types);
            let frames = delay.map(|delay| l.expr(delay));
            let mut submit = |l: &mut Self, args: &[Slot]| {
                l.pos = call.pos;
                l.emit(match frames {
                    Some(frames) => Instr::Schedule(func, args.to_vec(), frames, types.clone()),
                    None => Instr::Start(func, args.to_vec(), types.clone()),
                });
                l.constant(Value::Unit)
            };
            match host {
                Some(host) => l.weave(host, Some(call.id), Some(false), false, slots, None, &mut submit),
                None => submit(l, &slots),
            }
        };
        match host {
            Some(host) => self.weave(host, Some(call.id), Some(true), false, vec![], None, &mut whole),
            None => whole(self, &[]),
        }
    }

    fn intrinsic(&mut self, call: &'a Expr, name: &str, args: &'a [Arg]) -> Slot {
        let dst = self.slot();
        match name {
            "Map" | "OrderedMap" => self.emit(Instr::Const(dst, Value::Map(Tag::default(), Default::default()))),
            "Set" => self.emit(Instr::Const(dst, Value::Set(Default::default()))),
            "snapshot" => self.emit(Instr::Snapshot(dst)),
            "emit" => {
                let event = self.expr(&args[0].value);
                self.emit(Instr::Emit(event));
                self.emit(Instr::Const(dst, Value::Unit));
            }
            "spawn" => {
                let components = args.iter().map(|arg| self.expr(&arg.value)).collect();
                self.pos = call.pos;
                self.emit(Instr::Spawn(dst, components));
            }
            "destroy" => {
                let entity = self.expr(&args[0].value);
                self.pos = call.pos;
                self.emit(Instr::Destroy(entity));
                self.emit(Instr::Const(dst, Value::Unit));
            }
            "schedule" => return self.enqueue(&args[0].value, Some(&args[1].value)),
            _ => match num(&self.ty(call)) {
                Some(to) => {
                    let value = self.expr(&args[0].value);
                    self.pos = call.pos;
                    self.emit(Instr::Convert(dst, value, to));
                }
                None => self.error(format!("`{name}` 还不能这样用")),
            },
        }
        dst
    }

    /// `next(…)`：实参放进下一层的参数槽，进去，回来取结果。
    fn next(&mut self, call: &Expr, args: &'a [Arg]) -> Slot {
        let Some(below) = self.f.nexts.last() else { return self.constant(Value::Unit) };
        let (params, enter, result, binding) = (below.params.clone(), below.enter, below.result, below.binding);
        // 先求完所有实参再放进去：后面的实参可能还要读前面的参数。
        let mut values = vec![0; params.len()];
        for (arg, &index) in args.iter().zip(&self.checked.next_slots[&(self.file, call.id)]) {
            let (ty, mode) = &binding.params[index];
            values[index] = match mode {
                Mode::Value => self.coerced(&arg.value, ty),
                Mode::Ref | Mode::Inout => self.place(&arg.value),
                Mode::Own => self.expr(&arg.value),
            };
        }
        // 换了实参就是一次新的调用，可写的实参要重新过一遍重叠检查。
        let modes: Vec<Mode> = binding.params.iter().map(|(_, mode)| *mode).collect();
        self.disjoint(&values, &modes);
        for (to, from) in params.iter().zip(values) {
            self.emit(Instr::Bind(*to, from));
        }
        self.emit(Instr::Sub(enter));
        let dst = self.slot();
        self.emit(Instr::Copy(dst, result));
        dst
    }
}

/// 去掉 `#名`。
// 泛型函数里写出的表<[T]>，实例化后可能没有任何一处源码直接写过 [i32]。
fn state_argument(ty: &crate::core::Ty, terms: &[(crate::core::Ty, Ty)]) -> Option<Ty> {
    use crate::core::Ty as Wire;
    if let Some((_, source)) = terms.iter().find(|(term, _)| term == ty) { return Some(source.clone()); }
    let mut head = ty;
    let mut args = vec![];
    while let Wire::App { head: left, arg } = head {
        args.push(state_argument(arg, terms)?);
        head = left;
    }
    let Wire::Prim { name } = head else { return None; };
    let mut next = || args.pop().map(Box::new);
    Some(match name.as_str() {
        "array" => Ty::Array(next()?),
        "optional" => Ty::Optional(next()?),
        "set" => Ty::Set(next()?),
        "Wrap" => Ty::Wrap(next()?),
        "Sat" => Ty::Sat(next()?),
        "map" => Ty::Map(next()?, next()?),
        "orderedMap" => Ty::OrderedMap(next()?, next()?),
        "fixedArray" => Ty::FixedArray(next()?, next()?),
        "tuple" => Ty::Tuple(args.into_iter().rev().collect()),
        _ => return None,
    })
}
