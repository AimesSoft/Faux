//! 世界效果沿调用和织入关系传播。位置形参上的写，等传到实参时再判断是否写世界。

use crate::ast::*;
use crate::check::{Binding, CallPlan, Checked, Source};
use crate::resolve::{Diagnostic, LocalId, Program, Resolution, SymId, SymKind, Target};
use crate::types::Ty;
use crate::walk;
use std::collections::{HashMap, HashSet};

mod claims;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Effect {
    pub reads_world: bool,
    pub writes_world: bool,
    pub suspends: bool,
    pub external: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Decl(SymId),
    Expr(usize, NodeId),
    Call(usize, NodeId),
    Defer(usize, NodeId),
}

#[derive(Clone, Copy)]
pub(crate) enum Alias {
    World,
    Local(LocalId),
    Place(usize, NodeId),
    Parameter(Parameter),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Parameter {
    Routine(LocalId),
    Call(usize, NodeId, usize),
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Summary {
    world: Effect,
    writes: HashSet<Parameter>,
}

#[derive(Default)]
struct Fragment {
    direct: Summary,
    yield_at: Option<(usize, crate::lexer::Pos)>,
    edges: Vec<Edge>,
}

struct Edge {
    key: Key,
    /// 调用时把位置形参换成实参；织入时沿用宿主的槽。
    args: Option<HashMap<Parameter, Alias>>,
}

impl Summary {
    fn write(&mut self, location: Alias) {
        match location {
            Alias::World => self.world.writes_world = true,
            Alias::Parameter(param) => { self.writes.insert(param); }
            Alias::Local(_) | Alias::Place(..) => unreachable!(),
        }
    }

    fn inherit(&mut self, other: &Self, edge: &Edge) {
        self.world.reads_world |= other.world.reads_world;
        self.world.writes_world |= other.world.writes_world;
        self.world.suspends |= other.world.suspends;
        self.world.external |= other.world.external;
        if let Some(args) = &edge.args {
            for &param in &other.writes {
                if let Some(&location) = args.get(&param) {
                    self.write(location);
                } else if let Key::Call(file, node) = edge.key
                    && !matches!(param, Parameter::Call(owner, site, _) if owner == file && site == node)
                {
                    self.writes.insert(param);
                }
            }
        } else {
            self.writes.extend(&other.writes);
        }
    }
}

#[derive(Clone, Copy)]
enum Part<'src> {
    Expr(&'src Expr),
    Block(&'src Block),
}

impl<'src> Part<'src> {
    fn walk(self, stmt: &mut dyn FnMut(&'src Stmt), expr: &mut dyn FnMut(&'src Expr), lambdas: bool) {
        match self {
            Self::Expr(value) => walk::expr_in(value, stmt, expr, lambdas),
            Self::Block(body) => walk::block_in(body, stmt, expr, lambdas),
        }
    }
}

struct Analysis<'src> {
    program: &'src Program,
    res: &'src Resolution,
    checked: &'src Checked,
    expressions: HashMap<(usize, NodeId), &'src Expr>,
    aliases: HashMap<LocalId, Alias>,
    parameters: HashSet<LocalId>,
    captures: HashMap<(usize, NodeId), LocalId>,
    wrapped_calls: HashSet<(usize, NodeId)>,
    defaults: HashMap<(SymId, &'src str), (usize, &'src Expr)>,
    fallbacks: HashMap<SymId, Vec<Key>>,
}

/// 不运行就能知道的条件：字面值、本模块的 `bool` 常量，以及它们的与、或、非。
// 条件内逐个记下常量的值。表内已有条目但尚无结果时，引用回到了正在求值的初值。
fn condition(program: &Program, res: &Resolution, checked: &Checked, file: usize, expr: &Expr) -> Result<Option<bool>, SymId> {
    // 命中条件内任何位置后，需要实际执行组合，不能在织入前折叠条件。
    if checked.bindings.iter().any(|b| res.symbols[b.target.0].file == file
        && b.node.is_some_and(|node| res.condition_sites.get(&(file, node)) == Some(&expr.id))) {
        return Ok(None);
    }
    // 常量也有开放的边界和内部节点。只有唯一、无条件、未再织入的
    // 单表达式替换可以直接代入。其他组合必须读取装载后求出的值。
    fn initializer<'a>(program: &'a Program, res: &Resolution, file: usize, id: SymId) -> Option<(usize, &'a Expr)> {
        let symbol = &res.symbols[id.0];
        if symbol.file != file { return None; }
        let DeclKind::Const { value, .. } = &program.files[file].1.decls[symbol.decl].kind else { return None; };
        let mut patches = res.patch_targets.iter().filter_map(|(at, target)| (*target == id).then_some(*at));
        let Some((file, index)) = patches.next() else { return Some((file, value)); };
        let DeclKind::Patch(patch) = &program.files[file].1.decls[index].kind else { return None; };
        if patches.next().is_some() || patch.when.is_some() || !matches!(patch.site, Site::Boundary)
            || res.patch_targets.values().any(|target| *target == res.decl_syms[&(file, index)]) {
            return None;
        }
        let [Advice::Replace { body, .. }] = patch.advice.as_slice() else { return None; };
        let [Stmt { kind: StmtKind::Expr(value), .. }] = body.stmts.as_slice() else { return None; };
        Some((file, value))
    }
    fn eval(program: &Program, res: &Resolution, file: usize, expr: &Expr,
            results: &mut HashMap<SymId, Option<Option<bool>>>) -> Result<Option<bool>, SymId> {
        Ok(match &expr.kind {
            ExprKind::Bool(value) => Some(*value),
            ExprKind::Unary { op: UnOp::Not, operand } => eval(program, res, file, operand, results)?.map(|v| !v),
            ExprKind::Binary { op: BinOp::And, left, right } => match eval(program, res, file, left, results)? {
                Some(true) => eval(program, res, file, right, results)?,
                other => other,
            },
            ExprKind::Binary { op: BinOp::Or, left, right } => match eval(program, res, file, left, results)? {
                Some(false) => eval(program, res, file, right, results)?,
                other => other,
            },
            _ => {
                let Some(Target::Sym(id)) = res.refs.get(&(file, expr.id)) else { return Ok(None) };
                let Some((file, value)) = initializer(program, res, file, *id) else { return Ok(None); };
                if let Some(value) = results.get(id) { return value.ok_or(*id); }
                results.insert(*id, None);
                let known = eval(program, res, file, value, results)?;
                results.insert(*id, Some(known));
                known
            }
        })
    }
    eval(program, res, file, expr, &mut HashMap::new())
}

pub(crate) fn known(program: &Program, res: &Resolution, checked: &Checked, file: usize, expr: &Expr) -> Option<bool> {
    condition(program, res, checked, file, expr).ok().flatten()
}

pub(crate) fn infer<'src>(program: &'src Program, res: &Resolution, checked: &mut Checked, aliases: HashMap<LocalId, Alias>) {
    let mut analysis = Analysis {
        program, res, checked, aliases, expressions: HashMap::new(), parameters: HashSet::new(),
        captures: HashMap::new(), wrapped_calls: HashSet::new(), defaults: HashMap::new(), fallbacks: HashMap::new(),
    };
    let mut graph = HashMap::<Key, Fragment>::new();
    let mut woven = vec![];
    let mut parts = Vec::new();
    let mut consts = Vec::new();
    let mut guards = Vec::new();
    let mut guard_diagnostics = Vec::new();
    let mut fallback_roots = Vec::new();
    let mut synchronous = Vec::new();

    for (file, (_, ast)) in program.files.iter().enumerate() {
        for (index, decl) in ast.decls.iter().enumerate() {
            let sym = || res.decl_syms[&(file, index)];
            let expr = |expr: &Expr| Key::Expr(file, expr.id);
            let mut fields_for = |owner, fields: &'src [Field]| {
                for field in fields {
                    if let Some(default) = &field.default {
                        analysis.defaults.insert((owner, field.name.as_str()), (file, default));
                        parts.push((expr(default), file, Part::Expr(default), None));
                    }
                }
            };
            match &decl.kind {
                DeclKind::Routine(routine) => {
                    if routine.claims.iter().any(|claim| matches!(claim, Claim::NoSuspend))
                        || ast.domain == "view"
                    {
                        synchronous.push((Key::Decl(sym()), file, decl.pos, "这个函数或表现域系统"));
                    }
                    let node = graph.entry(Key::Decl(sym())).or_default();
                    // 外部调用和会话状态是独立的效果。无 pure 契约的宿主操作不能借普通函数值隐藏。
                    node.direct.world.external = routine.body.is_none() &&
                        !res.claims.get(&sym().0).is_some_and(|claim| claim.pure);
                    for param in &routine.params {
                        if matches!(param.mode, Mode::Ref | Mode::Inout) {
                            let local = analysis.binder(file, &param.binder);
                            analysis.parameters.insert(local);
                            // 外部函数不直接读写世界；标准库的 push 会写调用者给的位置。
                            if ast.module == ["std", "core"] && routine.body.is_none() && param.mode == Mode::Inout {
                                node.direct.write(Alias::Parameter(Parameter::Routine(local)));
                            }
                        }
                        if let Some(default) = &param.default {
                            parts.push((expr(default), file, Part::Expr(default), None));
                        }
                    }
                    if let Some(body) = &routine.body {
                        parts.push((Key::Decl(sym()), file, Part::Block(body), None));
                    }
                }
                DeclKind::Const { value, .. } | DeclKind::State { value: Some(value), .. } => {
                    synchronous.push((Key::Decl(sym()), file, value.pos, "常量的初值"));
                    consts.push((sym(), file, value.pos));
                    parts.push((Key::Decl(sym()), file, Part::Expr(value), None));
                }
                DeclKind::Generate { body, .. } => {
                    synchronous.push((Key::Decl(sym()), file, decl.pos, "数据阶段的生成器"));
                    parts.push((Key::Decl(sym()), file, Part::Block(body), None));
                }
                DeclKind::Record { fields, .. } => fields_for(sym(), fields),
                DeclKind::Extend { variants, .. } | DeclKind::Enum { variants, .. } => {
                    if let Some(&owner) = res.extends.get(&(file, index)).or_else(|| res.decl_syms.get(&(file, index))) {
                        if let DeclKind::Extend { fields, .. } = &decl.kind { fields_for(owner, fields); }
                        for variant in variants {
                            if let Some(fallback) = &variant.fallback {
                                fallback_roots.push((expr(fallback), file, fallback.pos));
                                synchronous.push((expr(fallback), file, fallback.pos, "变体回退"));
                                analysis.fallbacks.entry(owner).or_default().push(expr(fallback));
                                parts.push((expr(fallback), file, Part::Expr(fallback), None));
                            }
                        }
                    }
                }
                DeclKind::Patch(patch) => {
                    let Some(binding) = checked.bindings.iter().find(|binding| binding.patch == sym()) else { continue };
                    let host = res.symbols[binding.target.0].file;
                    let key = if let Some(node) = binding.node && binding.call {
                        analysis.wrapped_calls.insert((host, node));
                        Key::Call(host, node)
                    } else if let Some(lambda) = binding.node.and_then(|node| res.lambda_sites.get(&(host, node))) {
                        Key::Expr(host, *lambda)
                    } else if let Some(condition) = binding.node.and_then(|node| res.condition_sites.get(&(host, node))) {
                        Key::Expr(host, *condition)
                    } else if let Some(default) = binding.node.and_then(|node| analysis.default_owner(binding.target, node)) {
                        default
                    } else if let Some(fallback) = res.symbols[binding.target.0].fallback(program) {
                        Key::Expr(host, fallback.id)
                    } else {
                        Key::Decl(binding.target)
                    };
                    // 以补丁声明为词法宿主的节点变更也必须向外传播。
                    graph.entry(key).or_default();
                    let enabled = patch.when.as_ref().and_then(|expr| {
                        condition(program, res, checked, file, expr).unwrap_or_else(|id| {
                            guard_diagnostics.push(Diagnostic { file, pos: expr.pos,
                                message: format!("补丁的 `when` 使用循环依赖的常量 `{}`", res.symbols[id.0].name) });
                            None
                        })
                    });
                    if enabled != Some(false) {
                        woven.push((key, Key::Decl(sym())));
                    }
                    graph.entry(Key::Decl(sym())).or_default();
                    if let Some(when) = &patch.when {
                        synchronous.push((expr(when), file, when.pos, "补丁的 `when`"));
                        guards.push((expr(when), file, when.pos));
                        woven.push((key, expr(when)));
                        parts.push((expr(when), file, Part::Expr(when), None));
                    }
                    for advice in &patch.advice {
                        let part = match advice {
                            Advice::Around { body, .. } | Advice::Replace { body, .. } | Advice::Before(body)
                            | Advice::After { body, .. } | Advice::Map { body, .. } | Advice::Case { body, .. } => Part::Block(body),
                            Advice::Adjust { amount, .. } => Part::Expr(amount),
                        };
                        parts.push((Key::Decl(sym()), file, part, Some(binding)));
                    }
                }
                _ => {}
            }
        }
    }

    let mut defer_parts = Vec::new();
    let mut lambda_parts = Vec::new();
    let mut pure_lambdas = Vec::new();
    for &(_, file, part, binding) in &parts {
        part.walk(&mut |stmt| {
            if let StmtKind::Defer(body) = &stmt.kind {
                let key = Key::Defer(file, stmt.id);
                synchronous.push((key, file, stmt.pos, "`defer` 块"));
                defer_parts.push((key, file, Part::Block(body), binding));
            }
        }, &mut |_| {}, true);
        part.walk(&mut |_| {}, &mut |expr| {
            analysis.expressions.insert((file, expr.id), expr);
            if let ExprKind::Lambda { params, body, .. } = &expr.kind
                && let Some(Ty::Function { sim, .. }) = checked.types.get(&(file, expr.id))
            {
                let key = Key::Expr(file, expr.id);
                if !*sim { pure_lambdas.push((key, file, expr.pos)); }
                synchronous.push((key, file, expr.pos, "匿名函数"));
                lambda_parts.push((key, file, Part::Block(body), None));
                for param in params {
                    if matches!(param.mode, Mode::Ref | Mode::Inout) {
                        analysis.parameters.insert(res.binders[&(file, param.binder.id)]);
                    }
                }
            }
            if let (Some(binding), Some(Target::Host(name))) = (binding, res.refs.get(&(file, expr.id)))
                && let Some((_, local)) = binding.captures.iter().rev().find(|(capture, _)| capture == name)
            {
                analysis.captures.insert((file, expr.id), *local);
            }
        }, true);
    }
    parts.extend(defer_parts);
    parts.extend(lambda_parts);
    for binding in &checked.bindings {
        analysis.bind_patch(binding);
    }
    for &(file, node) in &analysis.wrapped_calls {
        let Some(plan) = checked.calls.get(&(file, node)) else {
            // 函数值的实际目标由分派决定。把可能的写归给本次调用的参数，
            // 才能沿每次 next 的新实参追到它实际借用的位置。
            let ExprKind::Call { callee, .. } = &analysis.expressions[&(file, node)].kind else { unreachable!() };
            let Ty::Function { params, .. } = &checked.types[&(file, callee.id)] else { unreachable!() };
            let direct = &mut graph.entry(Key::Call(file, node)).or_default().direct;
            for (index, (mode, _)) in params.iter().enumerate() {
                if *mode == Mode::Inout { direct.writes.insert(Parameter::Call(file, node, index)); }
            }
            continue;
        };
        if plan.queued { continue; }
        for target in analysis.call_targets(plan) {
            let (owner, DeclKind::Routine(routine)) = analysis.declaration(target) else { unreachable!() };
            let args = routine.params.iter().enumerate().map(|(index, param)| {
                (analysis.parameter(owner, param), Alias::Parameter(Parameter::Call(file, node, index)))
            }).collect();
            graph.entry(Key::Call(file, node)).or_default().edges.push(Edge { key: Key::Decl(target), args: Some(args) });
        }
    }
    let verify = res.claims.keys().any(|&id| matches!(analysis.declaration(SymId(id)).1,
        DeclKind::Routine(r) if r.body.is_some()));
    let mut accesses = HashMap::<Key, claims::Accesses>::new();
    for (key, file, part, binding) in parts {
        let fragment = graph.entry(key).or_default();
        part.walk(&mut |stmt| match &stmt.kind {
            StmtKind::Assign { place, .. } => {
                if let Some(location) = analysis.place(file, place) { fragment.direct.write(location); }
            }
            StmtKind::Start(_) => fragment.direct.world.writes_world = true,
            StmtKind::Yield { .. } => {
                fragment.direct.world.suspends = true;
                fragment.yield_at = Some((file, stmt.pos));
            }
            _ => {}
        }, &mut |_| {}, false);
        let mut access = verify.then(|| accesses.entry(key).or_default());
        part.walk(&mut |_| {}, &mut |expr| {
            analysis.expression(fragment, file, expr, binding, access.as_deref_mut());
            if let Some(roots) = &mut access { roots.visit(&analysis, file, expr); }
        }, false);
    }

    let claim_diagnostics = claims::check(&analysis, &graph, &accesses);
    for (from, key) in woven {
        graph.get_mut(&from).unwrap().edges.push(Edge { key, args: None });
    }
    let mut summaries: HashMap<_, _> = graph.iter().map(|(&key, part)| (key, part.direct.clone())).collect();
    loop {
        let mut changed = false;
        for (&key, fragment) in &graph {
            let mut summary = fragment.direct.clone();
            for edge in &fragment.edges {
                summary.inherit(&summaries[&edge.key], edge);
            }
            let prior = summaries.get_mut(&key).unwrap();
            changed |= *prior != summary;
            *prior = summary;
        }
        if !changed { break; }
    }
    let mut function_diagnostics = vec![];
    for (&(file, node), ty) in &checked.types {
        if let Ty::Function { sim, .. } = ty
            && let Some(Target::Sym(id) | Target::Method(id)) = res.refs.get(&(file, node))
            && res.symbols[id.0].kind == SymKind::Routine
        {
            let effect = summaries[&Key::Decl(*id)].world;
            if effect.suspends {
                let pos = analysis.expressions[&(file, node)].pos;
                synchronous.push((Key::Decl(*id), file, pos, "具名函数超出函数值的效果上限，回调"));
            } else if !sim && (effect.reads_world || effect.writes_world || effect.external) {
                let pos = analysis.expressions[&(file, node)].pos;
                function_diagnostics.push(Diagnostic { file, pos, message: "具名函数超出函数值的效果上限".into() });
            }
        }
    }
    let mut suspension_diagnostics = vec![];
    for (key, file, pos, context) in synchronous {
        if !summaries[&key].world.suspends { continue; }
        let mut pending = std::collections::VecDeque::from([(key, vec![])]);
        let mut seen = HashSet::new();
        while let Some((key, mut path)) = pending.pop_front() {
            if !seen.insert(key) { continue; }
            match key {
                Key::Decl(id) => {
                    let sym = &res.symbols[id.0];
                    path.push(format!("{}.{}", sym.module, sym.name));
                }
                Key::Expr(file, node) | Key::Call(file, node) => {
                    let at = analysis.expressions[&(file, node)].pos;
                    path.push(format!("{}:{}:{}", program.files[file].0, at.line, at.col));
                }
                Key::Defer(..) => path.push("defer".into()),
            }
            let part = &graph[&key];
            if let Some((owner, at)) = part.yield_at {
                path.push(format!("yield（{}:{}:{}）", program.files[owner].0, at.line, at.col));
                suspension_diagnostics.push(Diagnostic { file, pos, message: format!("{context}不能让出：{}", path.join(" → ")) });
                break;
            }
            pending.extend(part.edges.iter().filter(|edge| summaries[&edge.key].world.suspends)
                .map(|edge| (edge.key, path.clone())));
        }
    }
    checked.effects = res.symbols.iter().enumerate().filter(|(_, symbol)| symbol.kind == SymKind::Routine)
        .map(|(index, _)| (SymId(index), summaries[&Key::Decl(SymId(index))].world)).collect();
    checked.diagnostics.extend(guard_diagnostics);
    checked.diagnostics.extend(suspension_diagnostics);
    checked.diagnostics.extend(function_diagnostics);
    checked.diagnostics.extend(claim_diagnostics);
    // 直接操作由类型检查器限制。沿调用、默认实参和子句传播后，还要复核入口所在域。
    for (index, symbol) in res.symbols.iter().enumerate() {
        if symbol.kind != SymKind::Routine { continue; }
        let file = symbol.file;
        let module = &program.files[file].1;
        let effect = checked.effects[&SymId(index)];
        if module.domain != "sim" && (effect.writes_world || effect.reads_world && module.domain != "view") {
            checked.diagnostics.push(Diagnostic {
                file,
                pos: module.decls[symbol.decl].pos,
                message: format!("域不允许效果：{}::{}", symbol.module, symbol.name),
            });
        }
    }
    for (key, file, pos) in pure_lambdas {
        let effect = summaries[&key].world;
        if effect.reads_world || effect.writes_world || effect.external {
            checked.diagnostics.push(Diagnostic { file, pos, message: "纯匿名函数不能读写世界或调用未声明 pure 的外部操作".into() });
        }
    }
    for (key, file, pos) in fallback_roots {
        let effect = summaries[&key].world;
        if effect.reads_world || effect.writes_world || effect.external {
            checked.diagnostics.push(Diagnostic { file, pos, message: "变体回退不能读写世界或调用未声明 pure 的外部操作".into() });
        }
    }
    for (key, file, pos) in guards {
        if summaries[&key].world.writes_world {
            checked.diagnostics.push(Diagnostic { file, pos, message: "补丁的 `when` 不能改世界".into() });
        }
    }
    for (id, file, pos) in consts {
        let effect = summaries[&Key::Decl(id)].world;
        if effect.reads_world || effect.writes_world || effect.external {
            checked.diagnostics.push(Diagnostic { file, pos, message: "常量的初值不能读写世界或调用未声明 pure 的外部操作".into() });
        }
    }
}

impl<'src> Analysis<'src> {
    /// 默认表达式的节点属于声明，但只有省略了该实参的调用才会执行其补丁。
    fn default_owner(&self, owner: SymId, node: NodeId) -> Option<Key> {
        let (file, DeclKind::Routine(routine)) = self.declaration(owner) else { return None };
        for default in routine.params.iter().filter_map(|p| p.default.as_ref()) {
            let mut found = false;
            walk::expr_in(default, &mut |_| {}, &mut |expr| found |= expr.id == node, false);
            if found { return Some(Key::Expr(file, default.id)); }
        }
        None
    }

    fn declaration(&self, id: SymId) -> (usize, &'src DeclKind) {
        let symbol = &self.res.symbols[id.0];
        (symbol.file, &self.program.files[symbol.file].1.decls[symbol.decl].kind)
    }

    fn binder(&self, file: usize, binder: &Binder) -> LocalId {
        self.res.binders[&(file, binder.id)]
    }

    fn parameter(&self, file: usize, param: &Param) -> Parameter {
        Parameter::Routine(self.binder(file, &param.binder))
    }

    fn local(&self, local: LocalId) -> Option<Alias> {
        match self.aliases.get(&local) {
            Some(Alias::Place(file, node)) => self.place(*file, self.expressions[&(*file, *node)]),
            Some(Alias::World) => Some(Alias::World),
            Some(Alias::Local(source)) => self.local(*source),
            Some(param @ Alias::Parameter(_)) => Some(*param),
            None => self.parameters.contains(&local).then_some(Alias::Parameter(Parameter::Routine(local))),
        }
    }

    fn place(&self, file: usize, expr: &Expr) -> Option<Alias> {
        if let ExprKind::Index { index, .. } = &expr.kind && self.checked.stores.contains_key(&(file, index.id)) { return Some(Alias::World); }
        match self.res.refs.get(&(file, expr.id)) {
            Some(Target::Local(local)) => return self.local(*local),
            Some(Target::Sym(id)) if self.res.symbols[id.0].kind == SymKind::State => return Some(Alias::World),
            Some(Target::Host(_)) => return self.captures.get(&(file, expr.id)).and_then(|local| self.local(*local)),
            _ => {}
        }
        match &expr.kind {
            ExprKind::Index { .. } if self.checked.column(file, expr).is_some() => Some(Alias::World),
            ExprKind::Field { base, .. } | ExprKind::Index { base, .. } | ExprKind::Force(base) | ExprKind::Try(base)
            | ExprKind::Labeled { inner: base, .. } | ExprKind::Unary { op: UnOp::Place, operand: base } => self.place(file, base),
            _ => None,
        }
    }

    fn call_expr(&self, binding: &Binding) -> Option<(usize, NodeId)> {
        let file = self.res.symbols[binding.target.0].file;
        binding.call.then_some((file, binding.node?))
    }

    fn bind_patch(&mut self, binding: &Binding) {
        let (file, DeclKind::Patch(patch)) = self.declaration(binding.patch) else { unreachable!() };
        for advice in &patch.advice {
            let (Advice::Around { params, .. } | Advice::Replace { params, .. }) = advice else { continue };
            if let Some((host_file, call)) = self.call_expr(binding) {
                for (index, (param, (_, mode))) in params.iter().zip(&binding.params).enumerate() {
                    if matches!(mode, Mode::Ref | Mode::Inout) {
                        let origin = Alias::Parameter(Parameter::Call(host_file, call, index));
                        self.aliases.insert(self.binder(file, param), origin);
                    }
                }
            } else if binding.node.is_none() {
                let (host_file, decl) = self.declaration(binding.target);
                if let DeclKind::Routine(routine) = decl {
                    for (param, host) in params.iter().zip(&routine.params) {
                        if matches!(host.mode, Mode::Ref | Mode::Inout) {
                            self.aliases.insert(self.binder(file, param), Alias::Local(self.binder(host_file, &host.binder)));
                        }
                    }
                }
            }
        }
    }

    fn call_targets(&self, plan: &CallPlan) -> Vec<SymId> {
        if let Some((iface, method, receiver)) = &plan.method && has_type_parameter(receiver) {
            self.res.impls.values().filter(|(implemented, _)| implemented == iface)
                .filter_map(|(_, methods)| methods.iter().find(|(name, _)| name == method).map(|(_, target)| *target))
                .collect()
        } else {
            vec![plan.target]
        }
    }

    fn expression(&self, part: &mut Fragment, file: usize, expr: &Expr, binding: Option<&Binding>,
        mut accesses: Option<&mut claims::Accesses>) {
        if matches!(self.place(file, expr), Some(Alias::World)) {
            part.direct.world.reads_world = true;
        }
        let target = self.res.refs.get(&(file, expr.id));
        if let Some(Target::Sym(id)) = target && self.res.symbols[id.0].kind == SymKind::Const {
            part.edges.push(Edge { key: Key::Decl(*id), args: None });
        }
        match &expr.kind {
            ExprKind::Call { callee, args, .. } => {
                let key = (file, expr.id);
                if let Some(plan) = self.checked.calls.get(&key) {
                    let wrapped = self.wrapped_calls.contains(&key);
                    if wrapped {
                        let positions = plan.slots.iter().enumerate().filter_map(|(index, slot)| {
                            self.place(file, argument(expr, slot.from)?).map(|place| (Parameter::Call(file, expr.id, index), place))
                        }).collect();
                        part.edges.push(Edge { key: Key::Call(file, expr.id), args: Some(positions) });
                    }
                    for target in self.call_targets(plan) {
                        let (owner, DeclKind::Routine(routine)) = self.declaration(target) else { unreachable!() };
                        let positions = routine.params.iter().zip(&plan.slots).filter_map(|(param, slot)| {
                            let arg = argument(expr, slot.from)?;
                            self.place(file, arg).map(|place| (self.parameter(owner, param), place))
                        }).collect::<HashMap<_, _>>();
                        for (param, slot) in routine.params.iter().zip(&plan.slots) {
                            if slot.from == Source::Default {
                                let default = param.default.as_ref().unwrap();
                                part.edges.push(Edge { key: Key::Expr(owner, default.id), args: Some(positions.clone()) });
                            }
                        }
                        // 排队时实参与默认值立即求值，任务体由后续工作调用。
                        if !wrapped && !plan.queued {
                            part.edges.push(Edge { key: Key::Decl(target), args: Some(positions) });
                        }
                    }
                } else if let Some(Ty::Function { params, sim, .. }) = self.checked.types.get(&(file, callee.id)) {
                    part.direct.world.reads_world |= *sim;
                    part.direct.world.writes_world |= *sim;
                    part.direct.world.external |= *sim;
                    if *sim && let Some(roots) = accesses { roots.record(None); }
                    if self.wrapped_calls.contains(&key) {
                        let positions = args.iter().enumerate().filter_map(|(index, arg)| {
                            self.place(file, &arg.value).map(|place| (Parameter::Call(file, expr.id, index), place))
                        }).collect();
                        part.edges.push(Edge { key: Key::Call(file, expr.id), args: Some(positions) });
                    } else {
                        for (arg, (mode, _)) in args.iter().zip(params) {
                            if *mode == Mode::Inout && let Some(location) = self.place(file, &arg.value) {
                                part.direct.write(location);
                            }
                        }
                    }
                } else if self.res.refs.get(&(file, callee.id)) == Some(&Target::Next) {
                    if !args.is_empty() && let Some(binding) = binding {
                        let slots = &self.checked.next_slots[&key];
                        if let Some((host, call)) = self.call_expr(binding) {
                            let positions = slots.iter().zip(args).filter_map(|(&index, arg)| {
                                self.place(file, &arg.value).map(|place| (Parameter::Call(host, call, index), place))
                            }).collect();
                            part.edges.push(Edge { key: Key::Call(host, call), args: Some(positions) });
                        } else if binding.node.is_none() {
                            let (owner, DeclKind::Routine(routine)) = self.declaration(binding.target) else { return };
                            let positions = slots.iter().zip(args).filter_map(|(&index, arg)| {
                                self.place(file, &arg.value).map(|place| (self.parameter(owner, &routine.params[index]), place))
                            }).collect();
                            part.edges.push(Edge { key: Key::Decl(binding.target), args: Some(positions) });
                        }
                    }
                } else if self.res.intrinsic_name(file, callee).is_some_and(|name| name == "schedule") {
                    part.direct.world.writes_world = true;
                } else if let Some(access) = crate::framework::call_access(self.res, self.checked, file, expr, |root| {
                    if let Some(roots) = &mut accesses { roots.record(root); }
                }) {
                    match access {
                        crate::framework::Access::Read => part.direct.world.reads_world = true,
                        crate::framework::Access::Write => part.direct.world.writes_world = true,
                    }
                } else if let ExprKind::Field { base, name } = &callee.kind
                    && name == "insert" && matches!(self.checked.types.get(&(file, base.id)), Some(Ty::Map(..) | Ty::OrderedMap(..)))
                    && let Some(location) = self.place(file, base)
                {
                    part.direct.write(location);
                }
            }
            ExprKind::Record { fields, .. } => {
                if let Some(Target::Sym(id)) = target {
                    for (&(owner, name), &(file, default)) in &self.defaults {
                        if owner == *id && !fields.iter().any(|(field, _)| field == name) {
                            part.edges.push(Edge { key: Key::Expr(file, default.id), args: None });
                        }
                    }
                }
            }
            ExprKind::Match { scrutinee, .. } => {
                if let Some(Ty::Enum(id)) = self.checked.types.get(&(file, scrutinee.id)) {
                    part.edges.extend(self.fallbacks.get(id).into_iter().flatten().map(|&key| Edge { key, args: None }));
                }
            }
            _ => {}
        }
    }
}

fn has_type_parameter(ty: &Ty) -> bool {
    match ty {
        Ty::Param(_) => true,
        Ty::Array(inner) | Ty::Optional(inner) | Ty::Set(inner) | Ty::Wrap(inner) | Ty::Sat(inner)
        | Ty::Range(inner) | Ty::Associated(inner, ..) => has_type_parameter(inner),
        Ty::Map(left, right) | Ty::OrderedMap(left, right) | Ty::FixedArray(left, right) => has_type_parameter(left) || has_type_parameter(right),
        Ty::Tuple(items) => items.iter().any(has_type_parameter),
        _ => false,
    }
}

pub(crate) fn argument(call: &Expr, source: Source) -> Option<&Expr> {
    let ExprKind::Call { callee, args, .. } = &call.kind else { unreachable!() };
    match source {
        Source::Receiver => {
            let ExprKind::Field { base, .. } = &callee.kind else { unreachable!() };
            Some(base)
        }
        Source::Arg(index) => Some(&args[index].value),
        Source::Default => None,
    }
}
