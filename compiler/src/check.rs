//! 函数体的类型检查。
//!
//! 每个表达式得到一个类型，以及它是不是一个位置、能不能写。字面量的类型在它所在的
//! 那条语句里确定：先记成一个待定的类型，语句里的其他部分给出依据就用依据，
//! 语句结束时还没有依据就取默认值。
//!
//! 先检查没打补丁的本体和模组里的普通函数，再定每个补丁落在本体的哪个节点上，
//! 并对照那个节点检查补丁体。检查的结果连同每次调用的安排一起交给后面的阶段。

use crate::ast::*;
use crate::effects::{self, Alias, Effect};
use crate::lexer::Pos;
use crate::number::{fixed, integer, num};
use crate::code::{Float, Num, Value};
use crate::resolve::{Diagnostic, INTRINSIC_TYPES, LocalId, Owner, Program, Resolution, Selector, SymId, SymKind, Target};
use crate::types::{Signatures, Ty};
use std::collections::{HashMap, HashSet};

// 只有声明本身写作不逃逸的函数类型，才承诺不保留实参。
// T、Self 和关联类型即使实例化成这样的函数，仍可作为普通值被保存。
fn borrows_callback(ty: &Ty) -> bool {
    matches!(ty, Ty::Function { escaping: false, .. })
}

/// 一个表达式是不是位置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Access {
    /// 一个值，没有可以指回去的地方。
    Value,
    /// 只读的位置。
    Read,
    /// 可写的位置。
    Write,
}

/// 一次调用怎样把实参交给被调函数。
#[derive(Clone, Debug)]
pub struct CallPlan {
    pub target: SymId,
    /// 实参在这里求值，函数体交给后续工作。
    pub queued: bool,
    pub method: Option<(SymId, Name, Ty)>,
    pub names: Vec<Name>,
    pub types: Vec<Ty>,
    /// 被调函数的各个参数，按声明的顺序。`x.f(…)` 的 x 是第一个。
    pub slots: Vec<Slot>,
}

#[derive(Clone, Debug)]
pub struct Slot {
    pub ty: Ty,
    pub mode: Mode,
    /// 这个参数取自哪里。
    pub from: Source,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    /// `x.f(…)` 里的 x。
    Receiver,
    /// 源码里的第几个实参。实参按源码的顺序求值，与参数的顺序无关。
    Arg(usize),
    /// 没写，用参数的默认值。
    Default,
}

/// 一个补丁落在了哪里。
pub struct Binding {
    pub patch: SymId,
    pub target: SymId,
    /// `None` 表示整个声明。
    pub node: Option<NodeId>,
    /// 包住的是整个表达式（`next()` 重新求值它），而不是参数求好之后的那一步。
    pub whole: bool,
    /// 声明调用和函数值调用都在求完实参后进入这一层。
    pub call: bool,
    /// 绑定整句的包围通知必须在线性检查后才可执行。
    pub(crate) binds: bool,
    /// 节点处可见的宿主变量，内层的在后。
    pub captures: Vec<(Name, LocalId)>,
    /// 节点收到的各个参数和它交出的类型。
    pub params: Vec<(Ty, Mode)>,
    pub result: Ty,
}

/// `x.f(…)` 按 x 的类型选中的目标，记在 `x.f` 上。名称解析时还不知道 x 的类型。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MemberCall {
    /// 类型上的函数。
    Method(SymId),
    /// 接口声明的方法，来自实现或泛型约束。
    Interface(SymId, Name),
    /// 保存函数值的字段。
    Field(SymId, Name),
}

pub struct Checked {
    pub(crate) has_transfers: bool,
    pub(crate) member_calls: HashMap<(usize, NodeId), MemberCall>,
    /// 被调表达式所在的调用。被调者自身没有类型时，由调用的结果说明它的含义。
    pub(crate) callees: HashMap<(usize, NodeId), NodeId>,
    /// `x.n`、`x.f(…)` 中的 `x.f` 和 `x[i]` → x。
    pub(crate) receivers: HashMap<(usize, NodeId), NodeId>,
    /// 补丁中的 `host.x` 实际指向的宿主变量。
    pub(crate) host_reads: HashMap<(usize, NodeId), LocalId>,
    /// 显式读写或构造的扩展字段。初始化表达式可能会在发射时折叠成值。
    pub(crate) extension_fields: HashSet<(usize, SymId, Name)>,
    /// 读写扩展字段的位置。成员表达式记在接收者上，构造记在写出的值上。
    pub(crate) extension_sites: HashMap<(usize, NodeId), (SymId, Name)>,
    pub(crate) propagations: HashMap<(usize, NodeId), SymId>,
    pub(crate) stores: HashMap<(usize, NodeId), Expr>,
    columns: HashMap<(usize, NodeId), (SymId, bool)>,
    pub(crate) store_roots: HashMap<(usize, NodeId), Target>,
    pub state_args: HashMap<(usize, NodeId), Ty>,
    pub instances: Vec<(SymId, crate::core::Ty)>,
    pub(crate) action_instances: Vec<(crate::core::Id, Vec<crate::core::Ty>)>,
    pub(crate) closure_instances: Vec<(crate::core::Id, Vec<crate::core::Ty>)>,
    /// 含临时快照的签名只能在当前执行段内调用。
    pub(crate) snapshot_functions: HashSet<SymId>,
    pub locals: HashMap<LocalId, (Ty, Access)>,
    pub types: HashMap<(usize, NodeId), Ty>,
    pub access: HashMap<(usize, NodeId), Access>,
    pub calls: HashMap<(usize, NodeId), CallPlan>,
    /// 每次 next 按源码顺序求值的实参各自对应的下游形参序号。
    pub(crate) next_slots: HashMap<(usize, NodeId), Vec<usize>>,
    pub bindings: Vec<Binding>,
    pub(crate) host_writes: HashMap<(usize, NodeId), HashSet<Name>>,
    pub effects: HashMap<SymId, Effect>,
    pub(crate) literals: HashMap<(usize, NodeId), Value>,
    pub diagnostics: Vec<Diagnostic>,
}

impl Checked {
    // 同一张列的两种投影：键[类型] 与 容器<类型>[键]。
    pub(crate) fn column<'a>(&self, file: usize, expr: &'a Expr) -> Option<(&'a Expr, SymId)> {
        let ExprKind::Index { base, index } = &expr.kind else { return None };
        let &(component, explicit) = self.columns.get(&(file, index.id))?;
        Some((if explicit { index } else { base }, component))
    }
    pub(crate) fn index<'a>(&'a self, file: usize, base: &'a Expr, index: &'a Expr) -> (&'a Expr, &'a Expr) {
        self.stores.get(&(file, index.id)).map_or((base, index), |store| (store, base))
    }
}

fn new_checker<'a>(
    program: &'a Program,
    resolution: &'a Resolution,
    sigs: &'a Signatures,
    rules: &'a [crate::instances::Rule],
) -> Checker<'a> {
    Checker {
        extension_fields: HashSet::new(),
        extension_sites: HashMap::new(),
        member_calls: HashMap::new(),
        callees: HashMap::new(),
        receivers: HashMap::new(),
        host_reads: HashMap::new(),
        program,
        res: resolution,
        sigs,
        rules,
        vars: vec![],
        types: HashMap::new(),
        access: HashMap::new(),
        calls: HashMap::new(),
        next_slots: HashMap::new(),
        locals: HashMap::new(),
        moved: HashSet::new(),
        has_transfers: false,
        shared: vec![],
        origins: HashMap::new(),
        owned_collections: HashSet::new(),
        diagnostics: vec![],
        file: 0,
        result: Ty::Unit,
        loops: vec![],
        patch: None,
        host_writes: HashMap::new(),
        advice_writes: HashSet::new(),
        extended: false,
        placed: HashSet::new(),
        uniques: vec![],
        held: HashSet::new(),
        bindings: vec![],
        aliases: HashMap::new(),
        position_params: HashSet::new(),
        borrowed_function_use: None,
        literals: HashMap::new(),
        skippable: HashSet::new(),
        routine_owner: None,
        state_args: HashMap::new(),
        stores: HashMap::new(),
        columns: HashMap::new(),
        store_roots: HashMap::new(),
        node_counts: program.files.iter().map(|(_, file)| file.nodes).collect(),
        bounds: vec![],
        projections: vec![],
        propagations: HashMap::new(),
    }
}

/// 存档按实参确定后的类型校验。复用调用检查时的实现选择和关联类型投影，
/// 不把泛型声明中的 T.Item 当作任意值。
pub(crate) fn concrete_types<'a>(
    program: &'a Program,
    resolution: &'a Resolution,
    sigs: &'a Signatures,
    rules: &'a [crate::instances::Rule],
) -> impl Fn(&Ty, &[(Name, Ty)]) -> Ty + 'a {
    let checker = std::cell::OnceCell::new();
    move |ty, args| {
        checker.get_or_init(|| new_checker(program, resolution, sigs, rules))
            .resolve(&instantiate(ty, args))
    }
}

pub fn check(program: &Program, resolution: &Resolution, sigs: &Signatures) -> Checked {
    let rules: Vec<_> = sigs.instance_rules.iter().map(|(_, rule)| rule.clone()).collect();
    let checker = || new_checker(program, resolution, sigs, &rules);
    let mut c = checker();
    for file in 0..program.files.len() {
        c.file = file;
        c.file_decls();
    }
    // 本体的每个节点都有类型了，现在可以定补丁落在哪里，并检查补丁体。
    // 子句未织入的体先取得类型，之后才能绑定以它为目标的下一份变更。
    // 此顺序仅供检查与发射，组合的先后仍由原模块序和显式约束确定。
    let mut pending = resolution.patch_targets.keys().copied().collect::<Vec<_>>();
    pending.sort_unstable();
    let mut checked_targets = HashSet::new();
    while !pending.is_empty() {
        let start = pending.len();
        pending.retain(|&(file, index)| {
            let target = resolution.patch_targets[&(file, index)];
            if resolution.symbols[target.0].kind == SymKind::Patch && !checked_targets.contains(&target) {
                return true;
            }
            c.file = file;
            c.file_patch(index, target);
            checked_targets.insert(resolution.decl_syms[&(file, index)]);
            false
        });
        if start == pending.len() {
            for (file, index) in pending {
                c.file = file;
                c.error(program.files[file].1.decls[index].pos, "补丁目标成环");
            }
            break;
        }
    }
    if c.diagnostics.is_empty() && !c.skippable.is_empty() {
        let mut woven = checker();
        woven.skippable = std::mem::take(&mut c.skippable);
        // 被跳过的 return 也可能在一层通知里。它的接口和可见局部来自
        // 其他文件的宿主，按首轮的词法依赖顺序重新检查整条链。
        for file in 0..program.files.len() {
            woven.file = file;
            woven.file_decls();
        }
        for binding in &c.bindings {
            let patch = &resolution.symbols[binding.patch.0];
            woven.file = patch.file;
            woven.file_patch(patch.decl, binding.target);
        }
        woven.check_projections();
        for mut diagnostic in woven.diagnostics {
            diagnostic.message = format!("织入后：{}", diagnostic.message);
            c.diagnostics.push(diagnostic);
        }
    }
    c.check_projections();
    for (file, pos, caller, iface, ty) in std::mem::take(&mut c.bounds) {
        let ty = c.resolve(&ty);
        let satisfied = ty == Ty::Error || source_terms(c.res, &ty).is_some_and(|terms| {
            !terms.iter().any(|(term, _)| matches!(term, crate::core::Ty::Var { .. }))
                || crate::instances::satisfies(&c.interface_id(iface), &terms[0].0, &c.assumptions(caller), c.rules)
        });
        if !satisfied {
            c.file = file;
            let symbol = &c.res.symbols[iface.0];
            c.error(pos, format!("`{}` 不满足接口约束 `{}.{}`", c.show(&ty), symbol.module, symbol.name));
        }
    }
    for (file, node, pos) in std::mem::take(&mut c.uniques) {
        let ty = &c.types[&(file, node)];
        if c.contains_unique(ty) && !c.placed.contains(&(file, node)) && !c.held.contains(&(file, node)) {
            c.file = file;
            c.error(pos, "`unique struct` 值不能复制或存入容器；用 `with` 持有签发的值，用 `move` 把它交给 `own` 参数");
        }
    }
    let types = c.types.iter().map(|(key, ty)| (*key, c.resolve(ty))).collect();
    let mut literals = HashMap::new();
    for (&(file, node), (pos, text)) in &c.literals {
        let ty = c.resolve(&c.types[&(file, node)]);
        let digits = text.replace('_', "");
        let value = match num(&ty) {
            Some(Num::Int { bits, signed, .. }) => integer(&digits, bits, signed).map(Value::Int),
            Some(Num::Fix) => fixed(&digits).map(Value::Fix),
            Some(Num::F32) => digits.parse::<f32>().ok().map(|value| Value::Float(Float(value as f64))),
            Some(Num::F64) => digits.parse().ok().map(|value| Value::Float(Float(value))),
            None => continue,
        };
        if let Some(value) = value {
            literals.insert((file, node), value);
        } else {
            c.diagnostics.push(Diagnostic { file, pos: *pos, message: format!("字面量 `{text}` 超出 `{ty}` 的范围") });
        }
    }
    let calls = c
        .calls
        .iter()
        .map(|(key, plan)| {
            let slots = plan.slots.iter().map(|slot| Slot { ty: c.resolve(&slot.ty), ..slot.clone() }).collect();
            (*key, CallPlan { slots, types: plan.types.iter().map(|ty| c.resolve(ty)).collect(), ..plan.clone() })
        })
        .collect();
    let locals = c.locals.iter().map(|(id,local)| (*id,(c.resolve(&local.ty),local.access))).collect();
    let mut checked = Checked { has_transfers: c.has_transfers, propagations: c.propagations, columns: c.columns, stores: c.stores, store_roots: c.store_roots, state_args: c.state_args,
        instances: vec![], action_instances: vec![], closure_instances: vec![], snapshot_functions: HashSet::new(), locals, types, access: c.access, calls, bindings: c.bindings, host_writes: c.host_writes,
        next_slots: c.next_slots, extension_fields: c.extension_fields, extension_sites: c.extension_sites, member_calls: c.member_calls, callees: c.callees, receivers: c.receivers, host_reads: c.host_reads, effects: HashMap::new(), literals, diagnostics: c.diagnostics };
    if checked.diagnostics.is_empty() {
        effects::infer(program, resolution, &mut checked, c.aliases);
    }
    checked.diagnostics.sort_by_key(|d| (d.file, d.pos.line, d.pos.col));
    checked
}

/// 待定类型能取哪些值。
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Any,
    /// 整数字面量：任何数值类型。
    Int,
    /// 小数字面量：定点或浮点。
    Decimal,
}

struct Var {
    kind: Kind,
    pos: Pos,
    bound: Option<Ty>,
}

#[derive(Clone)]
struct Local {
    ty: Ty,
    access: Access,
    /// 声明它的地方在几层循环里。
    depth: usize,
}

/// 循环或解构时一个模式要对上的东西。
#[derive(Clone)]
enum Item {
    Leaf(Ty, Access),
    /// 查询的一行：各项的访问方式不同。
    Row(Vec<Item>),
}

/// 被包节点对补丁呈现的样子：收到什么，交出什么，周围有哪些变量。
#[derive(Clone)]
struct Interface {
    node: Option<NodeId>,
    whole: bool,
    call: bool,
    params: Vec<(Ty, Mode)>,
    /// 直接调用使用原声明的参数名，函数值签名没有参数名。
    names: Vec<Name>,
    result: Ty,
    /// 节点处可见的宿主变量，内层的在后。
    slots: Vec<(Name, LocalId)>,
    queued: bool,
    /// 这些实参可能被保留下来。around 可转交已经检查过的值，不能换入借用回调。
    retained_inputs: Vec<usize>,
    ready: Vec<LocalId>,
    /// 节点是一个匹配时，被匹配的值的类型。
    matched: Option<(Ty, Vec<Vec<Pat>>)>,
    /// 这段补丁里能不能用 `next`、能不能用 `return` 交出节点的结果。
    has_next: bool,
    may_return: bool,
    statement: bool,
    binds: bool,
}

struct Checker<'a> {
    extension_fields: HashSet<(usize, SymId, Name)>,
    extension_sites: HashMap<(usize, NodeId), (SymId, Name)>,
    member_calls: HashMap<(usize, NodeId), MemberCall>,
    callees: HashMap<(usize, NodeId), NodeId>,
    receivers: HashMap<(usize, NodeId), NodeId>,
    host_reads: HashMap<(usize, NodeId), LocalId>,
    stores: HashMap<(usize, NodeId), Expr>,
    columns: HashMap<(usize, NodeId), (SymId, bool)>,
    store_roots: HashMap<(usize, NodeId), Target>,
    node_counts: Vec<u32>,
    state_args: HashMap<(usize, NodeId), Ty>,
    skippable: HashSet<(usize, NodeId)>,
    routine_owner: Option<SymId>,
    bounds: Vec<(usize, Pos, Option<SymId>, SymId, Ty)>,
    program: &'a Program,
    res: &'a Resolution,
    sigs: &'a Signatures,
    rules: &'a [crate::instances::Rule],
    vars: Vec<Var>,
    types: HashMap<(usize, NodeId), Ty>,
    access: HashMap<(usize, NodeId), Access>,
    calls: HashMap<(usize, NodeId), CallPlan>,
    next_slots: HashMap<(usize, NodeId), Vec<usize>>,
    locals: HashMap<LocalId, Local>,
    aliases: HashMap<LocalId, Alias>,
    position_params: HashSet<LocalId>,
    borrowed_function_use: Option<NodeId>,
    literals: HashMap<(usize, NodeId), (Pos, String)>,
    /// 已经用 `move` 交出去的变量。
    moved: HashSet<LocalId>,
    has_transfers: bool,
    shared: Vec<(Vec<String>, Pos)>,
    origins: HashMap<LocalId, Vec<Vec<String>>>,
    owned_collections: HashSet<LocalId>,
    diagnostics: Vec<Diagnostic>,
    file: usize,
    /// 正在检查的函数（或补丁）用 `return` 交出的类型。
    result: Ty,
    /// 所在的各层循环；值表示里面有没有 `break`。
    loops: Vec<bool>,
    /// 正在检查补丁体时：被包节点的接口。
    patch: Option<Interface>,
    host_writes: HashMap<(usize, NodeId), HashSet<Name>>,
    advice_writes: HashSet<Name>,
    /// 算覆盖时把模组加的变体也算进去。
    extended: bool,
    /// 被当作位置来用的表达式：赋值的左边、取别名的、取字段或下标的、交出去的。
    placed: HashSet<(usize, NodeId)>,
    /// 类型不可复制的位置表达式。检查完后，其中没被当作位置用的就是一次复制。
    uniques: Vec<(usize, NodeId, Pos)>,
    held: HashSet<(usize, NodeId)>,
    bindings: Vec<Binding>,
    projections: Vec<(usize, Pos, Ty, Ty)>,
    propagations: HashMap<(usize, NodeId), SymId>,
}

#[derive(Clone, Copy, PartialEq)]
enum Domain {
    Sim,
    View,
    /// `gpu` 与 `any`：这里没有世界。
    Other,
}

impl<'a> Checker<'a> {
    fn error(&mut self, pos: Pos, message: impl Into<String>) {
        self.diagnostics.push(Diagnostic { file: self.file, pos, message: message.into() });
    }

    fn bad(&mut self, pos: Pos, message: impl Into<String>) -> (Ty, Access) {
        self.error(pos, message);
        (Ty::Error, Access::Value)
    }

    fn domain(&self) -> Domain {
        match self.program.files[self.file].1.domain.as_str() {
            "sim" => Domain::Sim,
            "view" => Domain::View,
            _ => Domain::Other,
        }
    }

    /// 世界里的东西在这个域里能怎么用。
    fn world(&mut self, pos: Pos) -> Access {
        match self.domain() {
            Domain::Sim => Access::Write,
            Domain::View => Access::Read,
            Domain::Other => {
                self.error(pos, "这个域里没有世界");
                Access::Value
            }
        }
    }

    /// 改变世界的操作（生成、销毁、发事件……）只能在模拟域里做。
    fn mutates(&mut self, pos: Pos, what: &str) {
        if self.domain() != Domain::Sim {
            self.error(pos, format!("{what}只能在模拟域里做"));
        }
    }

    fn target(&self, expr: &Expr) -> Option<&'a Target> {
        self.res.refs.get(&(self.file, expr.id))
    }

    fn kind(&self, id: SymId) -> SymKind {
        self.res.symbols[id.0].kind
    }

    /// 一个结构声明成了哪一种：普通结构、组件、资源、事件。
    fn flavor(&self, id: SymId) -> Option<&'a Record> {
        let symbol = &self.res.symbols[id.0];
        match &self.program.files[symbol.file].1.decls[symbol.decl].kind {
            DeclKind::Record { flavor, .. } => Some(flavor),
            _ => None,
        }
    }

    fn routine(&self, id: SymId) -> Option<&'a Routine> {
        let symbol = &self.res.symbols[id.0];
        match &self.program.files[symbol.file].1.decls[symbol.decl].kind {
            DeclKind::Routine(routine) => Some(routine),
            _ => None,
        }
    }

    fn declare(&mut self, binder: &Binder, ty: Ty, access: Access) {
        let local = self.res.binders[&(self.file, binder.id)];
        self.locals.insert(local, Local { ty, access, depth: self.loops.len() });
    }

    // ---- 待定类型 ----

    fn fresh(&mut self, kind: Kind, pos: Pos) -> Ty {
        self.vars.push(Var { kind, pos, bound: None });
        Ty::Var(self.vars.len() as u32 - 1)
    }

    /// 顺着已经确定的待定类型走到头，只看最外层。
    fn shallow(&self, ty: &Ty) -> Ty {
        match ty {
            Ty::Var(v) => match &self.vars[*v as usize].bound {
                Some(bound) => self.shallow(bound),
                None => ty.clone(),
            },
            Ty::Associated(owner, iface, name) => {
                let owner = self.resolve(owner);
                // 类型形参的接口由每个实参单独选择，不能在泛型定义中提前固定为兜底实现。
                if matches!(owner, Ty::Param(_)) {
                    return Ty::Associated(Box::new(owner), *iface, name.clone());
                }
                self.implementations(&owner).into_iter().find(|(implementation, _)| implementation.iface == *iface)
                    .and_then(|(implementation, types)| implementation.assoc.iter().find(|(item, _)| item == name).map(|(_, ty)| instantiate(ty, &types)))
                    .map_or_else(|| Ty::Associated(Box::new(owner), *iface, name.clone()), |ty| self.shallow(&ty))
            }
            _ => ty.clone(),
        }
    }

    fn interface_id(&self, iface: SymId) -> crate::core::Id {
        let symbol = &self.res.symbols[iface.0];
        crate::core::Id::named(symbol.module.clone(), symbol.name.clone())
    }

    fn assumptions(&self, caller: Option<SymId>) -> Vec<crate::instances::Proof> {
        caller.into_iter().flat_map(|caller| self.sigs.routines[&caller].bounds.iter()).map(|(name, iface)| {
            (self.interface_id(*iface), crate::core::Ty::Var { name: name.clone() })
        }).collect()
    }

    fn implementations(&self, ty: &Ty) -> Vec<(&'a crate::types::Implementation, Vec<(Name, Ty)>)> {
        let Some(terms) = source_terms(self.res, ty) else { return vec![]; };
        let assumptions = self.assumptions(self.routine_owner);
        self.sigs.instance_rules.iter().zip(self.rules).filter_map(|((id, _), rule)| {
            let bindings = crate::instances::matches(rule, &terms[0].0, &assumptions, self.rules)?;
            let types = bindings.into_iter().map(|(name, ty)| {
                (name, terms.iter().find(|(wire, _)| wire == &ty).unwrap().1.clone())
            }).collect();
            Some((&self.sigs.implementations[id], types))
        }).collect()
    }

    fn resolve(&self, ty: &Ty) -> Ty {
        let re = |inner: &Ty| Box::new(self.resolve(inner));
        match self.shallow(ty) {
            Ty::Wrap(t) => Ty::Wrap(re(&t)),
            Ty::Sat(t) => Ty::Sat(re(&t)),
            Ty::Array(t) => Ty::Array(re(&t)),
            Ty::FixedArray(t, n) => Ty::FixedArray(re(&t), re(&n)),
            Ty::Optional(t) => Ty::Optional(re(&t)),
            Ty::Set(t) => Ty::Set(re(&t)),
            Ty::Range(t) => Ty::Range(re(&t)),
            Ty::Map(k, v) => Ty::Map(re(&k), re(&v)),
            Ty::OrderedMap(k, v) => Ty::OrderedMap(re(&k), re(&v)),
            Ty::Tuple(items) => Ty::Tuple(items.iter().map(|item| self.resolve(item)).collect()),
            Ty::Function { params, result, sim, escaping } => Ty::Function {
                params: params.into_iter().map(|(mode, ty)| (mode, self.resolve(&ty))).collect(),
                result: re(&result), sim, escaping,
            },
            other => other,
        }
    }

    fn unify(&mut self, a: &Ty, b: &Ty) -> bool {
        match (self.shallow(a), self.shallow(b)) {
            (Ty::Never | Ty::Error, _) | (_, Ty::Never | Ty::Error) => true,
            (Ty::Var(x), Ty::Var(y)) if x == y => true,
            (Ty::Var(x), other) | (other, Ty::Var(x)) => self.bind_var(x, other),
            (Ty::Wrap(a), Ty::Wrap(b))
            | (Ty::Sat(a), Ty::Sat(b))
            | (Ty::Array(a), Ty::Array(b))
            | (Ty::Optional(a), Ty::Optional(b))
            | (Ty::Set(a), Ty::Set(b))
            | (Ty::Range(a), Ty::Range(b)) => self.unify(&a, &b),
            (Ty::FixedArray(a, n), Ty::FixedArray(b, m)) => self.unify(&n, &m) && self.unify(&a, &b),
            (Ty::Map(ak, av), Ty::Map(bk, bv)) | (Ty::OrderedMap(ak, av), Ty::OrderedMap(bk, bv)) => {
                self.unify(&ak, &bk) && self.unify(&av, &bv)
            }
            (Ty::Tuple(a), Ty::Tuple(b)) => a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| self.unify(a, b)),
            (Ty::Function { params, result, sim, escaping }, Ty::Function { params: other_params, result: other_result, sim: other_sim, escaping: other_escaping }) => {
                sim == other_sim && escaping == other_escaping && params.len() == other_params.len()
                    && params.iter().zip(&other_params).all(|((mode, ty), (other_mode, other_ty))| mode == other_mode && self.unify(ty, other_ty))
                    && self.unify(&result, &other_result)
            }
            (a, b) => a == b,
        }
    }

    fn bind_var(&mut self, var: u32, ty: Ty) -> bool {
        let kind = self.vars[var as usize].kind;
        match &ty {
            // 两个待定类型合成一个，取要求更严的那一种。
            Ty::Var(other) => {
                let theirs = &mut self.vars[*other as usize].kind;
                if kind == Kind::Decimal || *theirs == Kind::Any {
                    *theirs = kind;
                }
            }
            Ty::Int { .. } | Ty::Wrap(_) | Ty::Sat(_) if kind == Kind::Decimal => return false,
            Ty::Int { .. } | Ty::Wrap(_) | Ty::Sat(_) | Ty::Fix | Ty::F32 | Ty::F64 => {}
            _ if kind != Kind::Any => return false,
            _ => {}
        }
        self.vars[var as usize].bound = Some(ty);
        true
    }

    /// 一条语句结束：其中还没有依据的字面量取默认类型。
    fn settle(&mut self, from: usize) {
        for index in from..self.vars.len() {
            if self.vars[index].bound.is_some() {
                continue;
            }
            let pos = self.vars[index].pos;
            let default = match (self.vars[index].kind, self.domain()) {
                (Kind::Int, _) => Ty::Int { bits: 32, signed: true },
                (Kind::Decimal, Domain::Sim) => Ty::Fix,
                (Kind::Decimal, Domain::View) => Ty::F32,
                // 域无关的代码里，小数按调用它的域取类型，所以这里不能替它选。
                (Kind::Decimal, Domain::Other) | (Kind::Any, _) => self.bad(pos, "这里的类型定不下来，请写出类型").0,
            };
            self.vars[index].bound = Some(default);
        }
    }

    /// 还没有任何依据的类型（如 `none` 里面的类型）。
    fn open(&self, ty: &Ty) -> bool {
        matches!(self.shallow(ty), Ty::Var(v) if self.vars[v as usize].kind == Kind::Any)
    }

    fn optional(&self, ty: &Ty) -> bool {
        matches!(self.shallow(ty), Ty::Optional(_))
    }

    /// 要求一个值能用在需要 `want` 的地方。需要 `T?` 的地方可以直接给 `T`。
    fn expect(&mut self, got: &Ty, want: &Ty, pos: Pos) {
        // 能活过这次调用的函数值，当然也能只在这次调用里用。
        if let (Ty::Function { params, result, sim, escaping: true }, Ty::Function { escaping: false, .. }) = (self.shallow(got), self.shallow(want)) {
            let local = Ty::Function { params, result, sim, escaping: false };
            if !self.unify(&local, want) { self.mismatch(got, want, pos); }
            return;
        }
        let plain = !self.optional(got) && !self.open(got) && !matches!(self.shallow(got), Ty::Never | Ty::Error);
        let ok = match self.shallow(want) {
            Ty::Optional(inner) if plain => self.unify(got, &inner),
            _ => self.unify(got, want),
        };
        if !ok {
            self.mismatch(got, want, pos);
        }
    }

    /// 要求两个类型完全相同。位置的类型不能像值那样放宽。
    fn same(&mut self, got: &Ty, want: &Ty, pos: Pos) {
        if !self.unify(got, want) {
            self.mismatch(got, want, pos);
        }
    }

    fn check_projections(&mut self) {
        for (file, pos, got, want) in std::mem::take(&mut self.projections) {
            self.file = file;
            if !self.unify(&got, &want) {
                let (got, want) = (self.show(&got), self.show(&want));
                self.error(pos, format!("这里需要 `{want}`，实际是 `{got}`"));
            }
        }
    }

    fn mismatch(&mut self, got: &Ty, want: &Ty, pos: Pos) {
        // 例如 f(1) 返回 T.Item，字面量到语句结束才定型，届时才能选择具体实现。
        if [got, want].iter().any(|ty| matches!(self.shallow(ty), Ty::Associated(owner, ..)
            if matches!(self.shallow(&owner), Ty::Var(_)))) {
            self.projections.push((self.file, pos, got.clone(), want.clone()));
            return;
        }
        let (got, want) = (self.show(got), self.show(want));
        self.error(pos, format!("这里需要 `{want}`，实际是 `{got}`"));
    }

    fn show(&self, ty: &Ty) -> String {
        let name = |id: &SymId| self.res.symbols[id.0].name.clone();
        match self.resolve(ty) {
            Ty::Record(id) | Ty::Enum(id) => name(&id),
            Ty::Id(id) => format!("Id<{}>", name(&id)),
            Ty::Array(t) => format!("[{}]", self.show(&t)),
            Ty::FixedArray(t, n) => format!("[{}; {}]", self.show(&t), self.show(&n)),
            Ty::Optional(t) => format!("{}?", self.show(&t)),
            Ty::Map(k, v) => format!("Map<{}, {}>", self.show(&k), self.show(&v)),
            Ty::OrderedMap(k, v) => format!("OrderedMap<{}, {}>", self.show(&k), self.show(&v)),
            Ty::Tuple(items) => {
                let items: Vec<String> = items.iter().map(|item| self.show(item)).collect();
                format!("({})", items.join(", "))
            }
            Ty::Var(v) => match self.vars[v as usize].kind {
                Kind::Int => "整数".into(),
                Kind::Decimal => "小数".into(),
                Kind::Any => "_".into(),
            },
            other => other.to_string(),
        }
    }

    fn numeric(&self, ty: &Ty) -> bool {
        match self.shallow(ty) {
            Ty::Int { .. } | Ty::Wrap(_) | Ty::Sat(_) | Ty::Fix | Ty::F32 | Ty::F64 | Ty::Error | Ty::Never => true,
            Ty::Var(v) => self.vars[v as usize].kind != Kind::Any,
            _ => false,
        }
    }

    fn integer(&self, ty: &Ty) -> bool {
        match self.shallow(ty) {
            Ty::Int { .. } | Ty::Wrap(_) | Ty::Sat(_) | Ty::Error | Ty::Never => true,
            Ty::Var(v) => self.vars[v as usize].kind == Kind::Int,
            _ => false,
        }
    }

    // ---- 声明 ----

    fn file_decls(&mut self) {
        let program = self.program;
        let sigs = self.sigs;
        for (index, decl) in program.files[self.file].1.decls.iter().enumerate() {
            let sym = self.res.decl_syms.get(&(self.file, index)).copied();
            self.result = Ty::Unit;
            let from = self.vars.len();
            match &decl.kind {
                DeclKind::Const { value, .. } => self.check(value, &sigs.consts[&sym.unwrap()]),
                DeclKind::State { value, .. } => {
                    if self.domain() != Domain::Sim { self.error(decl.pos, "只能在模拟域声明状态根"); }
                    if let Some(value) = value { self.check(value, &sigs.states[&sym.unwrap()]); }
                }
                DeclKind::Define(define) => {
                    self.define(define, decl.pos);
                }
                DeclKind::Generate { body, .. } => {
                    self.block(body);
                }
                DeclKind::Record { fields, .. } => self.defaults(sym.unwrap(), fields, decl.pos),
                DeclKind::Enum { variants, .. } => self.fallbacks(sym.unwrap(), variants),
                DeclKind::Extend { fields, variants, .. } => {
                    let Some(&target) = self.res.extends.get(&(self.file, index)) else { continue };
                    self.defaults(target, fields, decl.pos);
                    self.fallbacks(target, variants);
                }
                DeclKind::Routine(routine) => {
                    self.routine_owner = sym;
                    let sig = &sigs.routines[&sym.unwrap()];
                    for (param, declared) in routine.params.iter().zip(&sig.params) {
                        if matches!(routine.flavor, RoutineKind::Task | RoutineKind::Action) && matches!(param.mode, Mode::Ref | Mode::Inout) {
                            self.error(decl.pos, "任务和动作的参数必须是值，不能是位置");
                        }
                        if let Some(default) = &param.default {
                            self.check(default, &declared.ty);
                        }
                        self.declare(&param.binder, declared.ty.clone(), access_of(declared.mode));
                        if matches!(declared.mode, Mode::Ref | Mode::Inout) {
                            self.position_params.insert(self.res.binders[&(self.file, param.binder.id)]);
                        }
                        if declared.mode == Mode::Own { self.owned_collections.insert(self.res.binders[&(self.file, param.binder.id)]); }
                    }
                    self.result = sig.result.clone();
                    if let Some(body) = &routine.body {
                        if self.contains_unique(&sig.result) {
                            self.error(decl.pos, "票据等 `unique struct` 值不能由有函数体的函数返回");
                        }
                        self.body_gives(body, &sig.result, decl.pos);
                    }
                    self.routine_owner = None;
                }
                // 补丁在本体检查完之后另行处理。
                _ => {}
            }
            self.settle(from);
        }
    }

    /// 字段的默认值要和字段的类型相符。
    fn defaults(&mut self, record: SymId, fields: &[Field], pos: Pos) {
        let sigs = self.sigs;
        for field in fields {
            let declared = sigs.fields[&record].iter().find(|f| f.name == field.name);
            if declared.is_some_and(|field| self.contains_unique(&field.ty)) {
                self.error(pos, format!("字段 `{}` 不能存放 `unique struct` 值", field.name));
            }
            if let (Some(default), Some(declared)) = (&field.default, declared) {
                self.check(default, &declared.ty);
                self.require_independent(default);
            }
        }
    }

    /// 新变体的回退：用它的负载算出一个同一枚举的值。
    fn fallbacks(&mut self, owner: SymId, variants: &[Variant]) {
        for variant in variants {
            let payload = self.payload(owner, &variant.name);
            for ((binder, _), ty) in variant.payload.iter().zip(payload) {
                if let Some(binder) = binder {
                    self.declare(binder, ty, Access::Read);
                }
            }
            if let Some(fallback) = &variant.fallback {
                let previous = std::mem::replace(&mut self.result, Ty::Enum(owner));
                self.check(fallback, &Ty::Enum(owner));
                self.result = previous;
                self.fallback_exit(owner, &variant.name, fallback);
                crate::walk::expr(fallback, &mut |stmt| {
                    if let StmtKind::Return(Some(value)) = &stmt.kind {
                        self.fallback_exit(owner, &variant.name, value);
                    }
                }, &mut |_| {});
            }
        }
    }

    fn fallback_exit(&mut self, owner: SymId, variant: &str, expr: &Expr) {
        match &expr.kind {
            ExprKind::If { then, otherwise: Some(otherwise), .. } => {
                self.fallback_block(owner, variant, then, expr.pos);
                self.fallback_exit(owner, variant, otherwise);
            }
            ExprKind::Block(block) => self.fallback_block(owner, variant, block, expr.pos),
            ExprKind::Match { arms, .. } => {
                for arm in arms { self.fallback_exit(owner, variant, &arm.body); }
            }
            ExprKind::Labeled { inner, .. } => self.fallback_exit(owner, variant, inner),
            _ => {
                let constructor = match &expr.kind { ExprKind::Call { callee, .. } => callee, _ => expr };
                if let Some(Target::Variant(target, tag)) = self.target(constructor)
                    && *target == owner && self.sigs.variants[&owner].iter().take_while(|item| item.name != variant).any(|item| &item.name == tag) { return; }
                self.error(expr.pos, "回退的每个出口必须直接构造更早的变体");
            }
        }
    }

    fn fallback_block(&mut self, owner: SymId, variant: &str, block: &Block, pos: Pos) {
        match block.stmts.last().map(|stmt| &stmt.kind) {
            Some(StmtKind::Expr(value)) => self.fallback_exit(owner, variant, value),
            Some(StmtKind::Return(Some(_))) => (),
            _ => self.error(pos, "回退块缺少构造变体的出口"),
        }
    }

    /// `define R.name = v` 或 `define R[text] = v`：登记一项内容，值是它的编号。
    fn define(&mut self, define: &Define, pos: Pos) -> Ty {
        let registry = match &define.target.kind {
            ExprKind::Field { base, .. } => base,
            ExprKind::Index { base, index } => {
                self.check(index, &Ty::Text);
                base
            }
            _ => return self.bad(pos, "`define` 的目标应当是 `注册表.名字` 或 `注册表[文本]`").0,
        };
        match self.target(registry) {
            Some(Target::Sym(id)) if self.kind(*id) == SymKind::Registry => {
                self.check(&define.value, &self.sigs.registries[id].clone());
                Ty::Id(*id)
            }
            _ => self.bad(pos, "`define` 的目标应当是一个注册表").0,
        }
    }

    /// 一段代码交出的值要是 `want`。不交出值的（`want` 是 `()`）不管它最后一句是什么。
    fn body_gives(&mut self, body: &Block, want: &Ty, pos: Pos) {
        let got = self.block_expected(body, Some(want));
        if *want != Ty::Unit {
            if let Some(StmtKind::Expr(value)) = body.stmts.last().map(|stmt| &stmt.kind) { self.require_independent(value); }
            let at = body.stmts.last().map_or(pos, |stmt| stmt.pos);
            self.expect(&got, want, at);
        }
    }

    // ---- 语句 ----

    /// 块的类型是最后一个表达式的类型。走不到末尾的块（中途 `return` 了）不产生值。
    fn block(&mut self, block: &Block) -> Ty {
        self.block_expected(block, None)
    }

    fn block_expected(&mut self, block: &Block, want: Option<&Ty>) -> Ty {
        let scope = self.shared.len();
        let mut last = Ty::Unit;
        let mut diverged = false;
        for (index, stmt) in block.stmts.iter().enumerate() {
            let from = self.vars.len();
            last = if let (true, StmtKind::Expr(expr), Some(want)) = (index + 1 == block.stmts.len() && stmt.label.is_none(), &stmt.kind, want)
                && *want != Ty::Unit
            {
                self.check(expr, want);
                self.types[&(self.file, expr.id)].clone()
            } else { self.stmt(stmt) };
            if self.skippable.contains(&(self.file, stmt.id)) { last = Ty::Unit; }
            diverged |= last == Ty::Never;
            // 块末尾的表达式是块的值，它的类型由用到这个值的地方决定。
            let is_value = index + 1 == block.stmts.len() && stmt.label.is_none() && matches!(stmt.kind, StmtKind::Expr(_));
            if !is_value {
                self.settle(from);
            }
        }
        self.shared.truncate(scope);
        let result = if diverged { Ty::Never } else { last };
        self.types.insert((self.file, block.id), result.clone());
        result
    }

    fn stmt(&mut self, stmt: &Stmt) -> Ty {
        let pos = stmt.pos;
        match &stmt.kind {
            StmtKind::Let { mutable, pattern, ty, value } => {
                let declared = ty.as_ref().map(|ty| self.lower(ty, pos));
                let ty = match (declared, value) {
                    (Some(declared), Some(value)) => {
                        self.check(value, &declared);
                        declared
                    }
                    (None, Some(value)) => self.infer(value).0,
                    // 没有初值的变量可能在赋值之前被读到。
                    (declared, None) => {
                        self.error(pos, "变量要有初值");
                        declared.unwrap_or(Ty::Error)
                    }
                };
                if let (Pattern::Bind(_), Some(value)) = (pattern, value)
                    && matches!(peel(value).kind, ExprKind::Record { .. })
                    && matches!(self.shallow(&ty), Ty::Record(id) if self.flavor(id) == Some(&Record::Unique))
                {
                    self.held.insert((self.file, value.id));
                    self.held.insert((self.file, peel(value).id));
                }
                if !irrefutable(pattern) {
                    self.error(pos, "这个模式可能对不上；请写成 `if let` 或 `guard let`");
                }
                let access = if *mutable { Access::Write } else { Access::Read };
                self.pattern(pattern, &Item::Leaf(ty, access), pos);
                if let Some(value) = value {
                    if *mutable {
                        self.require_independent(value);
                        if let Pattern::Bind(binder) = pattern { self.owned_collections.insert(self.res.binders[&(self.file, binder.id)]); }
                    }
                    else if let Pattern::Bind(binder) = pattern {
                        for (path, at) in self.collection_reads(value) {
                            self.shared.push((path.clone(), at));
                            self.origins.entry(self.res.binders[&(self.file, binder.id)]).or_default().push(path);
                        }
                    }
                }
            }
            StmtKind::Alias { binder, place } => {
                if matches!(peel(place).kind, ExprKind::Try(_)) {
                    self.error(pos, "这个位置可能不存在，请写成 `guard alias … else` 或 `if alias …`");
                }
                let (ty, access) = self.place(place, pos);
                self.declare(binder, ty, access);
                self.note_alias(binder, Alias::Place(self.file, place.id));
                self.origins.insert(self.res.binders[&(self.file, binder.id)], self.storage_paths(place));
            }
            StmtKind::Assign { place, op, value } => self.assign(place, *op, value, pos),
            StmtKind::Guard { conds, otherwise } => {
                let scope = self.shared.len();
                self.conds(conds, pos);
                let acquired = self.shared.split_off(scope);
                // `else` 块走不到后面，它交出去的东西不影响后面。
                let kept = self.moved.clone();
                if self.block(otherwise) != Ty::Never {
                    self.error(pos, "`guard` 的 `else` 块必须以 `return`、`break` 或 `continue` 结束");
                }
                self.moved = kept;
                self.shared.extend(acquired);
            }
            // 条件每一圈都要再算一遍，所以它也在循环里面。
            StmtKind::While { conds, body } => {
                let scope = self.shared.len();
                self.loops.push(false);
                self.conds(conds, pos);
                self.block(body);
                self.loops.pop();
                self.shared.truncate(scope);
            }
            StmtKind::Loop(body) => {
                // 没有 `break` 的 `loop` 不会走到它后面。
                if !self.loop_(body) {
                    return Ty::Never;
                }
            }
            StmtKind::Defer(body) => {
                crate::walk::block(body, &mut |stmt| {
                    let forbidden = match stmt.kind {
                        StmtKind::Return(_) => "return",
                        StmtKind::Break => "break",
                        StmtKind::Continue => "continue",
                        StmtKind::Yield { .. } => "yield",
                        _ => return,
                    };
                    self.error(stmt.pos, format!("`defer` 块里不能写 `{forbidden}`"));
                }, &mut |_| {});
                let outer = std::mem::replace(&mut self.result, Ty::Unit);
                self.block(body);
                self.result = outer;
            }
            StmtKind::For { pattern, iter, body } => {
                let item = self.iterate(iter);
                self.pattern(pattern, &item, pos);
                let origin = match &iter.kind {
                    ExprKind::Call { callee, .. } if self.res.intrinsic_name(self.file, callee)
                        .is_some_and(|name| crate::framework::query(name).is_some() || name == "pairs") => Alias::World,
                    _ => Alias::Place(self.file, iter.id),
                };
                self.iter_aliases(pattern, &item, origin);
                self.loop_(body);
            }
            StmtKind::With { binder, source, body } => {
                let (ty, access) = self.infer(source);
                if access == Access::Value && matches!(self.shallow(&ty), Ty::Record(id) if self.flavor(id) == Some(&Record::Unique)) {
                    self.held.insert((self.file, source.id));
                }
                self.declare(binder, ty, Access::Write);
                self.block(body);
            }
            StmtKind::Return(value) => {
                if matches!(&self.patch, Some(interface) if !interface.may_return) {
                    self.error(pos, "`before` 和 `after` 里不能 `return`：它们不交出节点的结果");
                }
                let want = self.result.clone();
                match value {
                    Some(value) => { self.check(value, &want); self.require_independent(value); }
                    None if want != Ty::Unit => self.error(pos, format!("这里要返回 `{}`", self.show(&want))),
                    None => {}
                }
                return Ty::Never;
            }
            StmtKind::Break | StmtKind::Continue => {
                match self.loops.last_mut() {
                    Some(broke) => *broke |= matches!(stmt.kind, StmtKind::Break),
                    None => self.error(pos, "这里不在循环里"),
                }
                return Ty::Never;
            }
            StmtKind::Yield { .. } => {}
            StmtKind::Start(call) => {
                self.mutates(pos, "启动任务");
                self.infer(call);
                if !self.queue_call(call, RoutineKind::Task) {
                    self.error(pos, "`start` 后面应当是对一个任务的调用");
                }
            }
            StmtKind::Expr(expr) => {
                let ty = self.infer(expr).0;
                if stmt.label.is_none() || ty == Ty::Never { return ty; }
            }
        }
        Ty::Unit
    }

    /// 检查一个循环体。返回里面有没有 `break`。
    fn loop_(&mut self, body: &Block) -> bool {
        self.loops.push(false);
        self.block(body);
        self.loops.pop().unwrap()
    }

    fn queue_call(&mut self, call: &Expr, flavor: RoutineKind) -> bool {
        let key = (self.file, peel(call).id);
        if !self.calls.get(&key).and_then(|plan| self.routine(plan.target)).is_some_and(|r| r.flavor == flavor) {
            return false;
        }
        // 入队把参数保留到当前调用返回以后。转交一个借来的回调会让
        // 其环境（含当前段的快照）从不逃逸的参数中泄出。
        for slot in &self.calls[&key].slots {
            if let Some(argument) = effects::argument(peel(call), slot.from)
                && self.borrowed_argument(argument, &[])
            {
                self.error(argument.pos, "不能将不逃逸的函数值交给排队工作，请声明 `escaping` 参数");
                break;
            }
        }
        self.calls.get_mut(&key).unwrap().queued = true;
        true
    }

    /// 记下一个表达式在这里是当作位置用的。`#名` 标的是同一个东西。
    fn mark(&mut self, expr: &Expr) {
        self.placed.insert((self.file, expr.id));
        if let ExprKind::Labeled { inner, .. } = &expr.kind {
            self.mark(inner);
        }
    }

    /// 一个必须是位置的表达式。
    fn place(&mut self, expr: &Expr, pos: Pos) -> (Ty, Access) {
        self.mark(expr);
        let (ty, access) = self.infer(expr);
        if access == Access::Value && self.shallow(&ty) != Ty::Error {
            self.error(pos, "这里应当是一个位置");
        }
        (ty, access)
    }

    fn assign(&mut self, place: &Expr, op: Option<BinOp>, value: &Expr, pos: Pos) {
        // 给 Map 的下标赋值是插入或覆盖：位置只是一条路径，写的时候键不在就插入。
        let _ = op;
        self.mark(place);
        let (ty, access) = self.infer(place);
        if access != Access::Write && self.shallow(&ty) != Ty::Error {
            self.error(pos, "这里不能写：左边不是一个可写的位置");
        }
        self.check(value, &ty);
        self.require_independent(value);
        self.check_shared_write(place);
        if op.is_some() && !self.numeric(&ty) {
            self.error(pos, format!("`{}` 不能做这种运算", self.show(&ty)));
        }
    }

    fn conds(&mut self, conds: &[Cond], pos: Pos) {
        for cond in conds {
            match cond {
                Cond::Test(test) => self.check(test, &Ty::Bool),
                Cond::Let { pattern, value } => {
                    let ty = self.infer(value).0;
                    // 可选值取出里面的；其他类型直接和模式比。
                    let inner = match self.shallow(&ty) {
                        Ty::Optional(inner) => *inner,
                        other => other,
                    };
                    self.pattern(pattern, &Item::Leaf(inner.clone(), Access::Read), pos);
                    if self.collection(&inner) && let Pattern::Bind(binder) = pattern {
                        let paths = self.storage_paths(value);
                        self.shared.extend(paths.iter().cloned().map(|path| (path, value.pos)));
                        if !paths.is_empty() { self.origins.insert(self.res.binders[&(self.file, binder.id)], paths); }
                    }
                }
                // `alias x = e?`：e 存在时 x 就是那个位置。
                Cond::Alias { binder, place } => match &peel(place).kind {
                    ExprKind::Try(inner) => {
                        let (ty, access) = self.place(inner, pos);
                        self.types.insert((self.file, place.id), ty.clone());
                        self.declare(binder, ty, access);
                        self.note_alias(binder, Alias::Place(self.file, inner.id));
                        self.origins.insert(self.res.binders[&(self.file, binder.id)], self.storage_paths(inner));
                    }
                    _ => {
                        self.error(pos, "条件里的 `alias` 用于可能不存在的位置，右边应当以 `?` 结尾");
                        let (ty, access) = self.place(place, pos);
                        self.declare(binder, ty, access);
                    }
                },
            }
        }
    }

    fn note_alias(&mut self, binder: &Binder, alias: Alias) {
        self.aliases.insert(self.res.binders[&(self.file, binder.id)], alias);
    }

    fn iter_aliases(&mut self, pattern: &Pattern, item: &Item, alias: Alias) {
        match (pattern, item) {
            (Pattern::Bind(binder), Item::Leaf(_, Access::Write)) => self.note_alias(binder, alias),
            (Pattern::Tuple(patterns), Item::Row(items)) => {
                for (pattern, item) in patterns.iter().zip(items) { self.iter_aliases(pattern, item, alias); }
            }
            _ => {}
        }
    }

    fn pattern(&mut self, pattern: &Pattern, item: &Item, pos: Pos) {
        match (pattern, item) {
            (Pattern::Wildcard, _) => {}
            (Pattern::Bind(binder), Item::Leaf(ty, access)) => self.declare(binder, ty.clone(), *access),
            (Pattern::Bind(binder), Item::Row(_)) => {
                let ty = item_type(item);
                self.declare(binder, ty, Access::Read);
            }
            (Pattern::Tuple(patterns), Item::Row(items)) if patterns.len() == items.len() => {
                for (pattern, item) in patterns.iter().zip(items) {
                    self.pattern(pattern, item, pos);
                }
            }
            (Pattern::Tuple(patterns), Item::Leaf(ty, access)) => match self.shallow(ty) {
                Ty::Tuple(items) if items.len() == patterns.len() => {
                    for (pattern, item) in patterns.iter().zip(items) {
                        self.pattern(pattern, &Item::Leaf(item, *access), pos);
                    }
                }
                other => self.error(pos, format!("模式有 {} 项，对不上 `{}`", patterns.len(), self.show(&other))),
            },
            (Pattern::Tuple(patterns), Item::Row(items)) => {
                self.error(pos, format!("模式有 {} 项，这里每一轮得到 {} 项", patterns.len(), items.len()));
            }
            (Pattern::Literal(literal), _) => self.check(literal, &item_type(item)),
            (Pattern::Variant { id, args, .. }, _) => {
                let Some(Target::Variant(owner, variant)) = self.res.refs.get(&(self.file, *id)) else { return };
                self.same(&Ty::Enum(*owner), &item_type(item), pos);
                let payload = self.payload(*owner, variant);
                if payload.len() != args.len() {
                    return self.error(pos, format!("`{variant}` 带 {} 项数据，这里写了 {} 项", payload.len(), args.len()));
                }
                for (arg, ty) in args.iter().zip(payload) {
                    self.pattern(arg, &Item::Leaf(ty, Access::Read), pos);
                }
            }
        }
    }

    fn payload(&self, owner: SymId, variant: &str) -> Vec<Ty> {
        self.sigs.variants[&owner].iter().find(|v| v.name == variant).map_or(vec![], |v| v.payload.clone())
    }

    /// `for … in e` 里每一轮得到什么。
    fn iterate(&mut self, iter: &Expr) -> Item {
        let pos = iter.pos;
        if let ExprKind::Call { callee, .. } = &iter.kind
            && let Some(name) = self.res.intrinsic_name(self.file, callee)
        {
            match (name.as_str(), crate::framework::arguments(iter)) {
                (name, terms) if crate::framework::query(name).is_some() => {
                    if crate::framework::query(name) != Some(terms.len()) { self.error(pos, "查询列数不符"); }
                    return self.query(terms, pos);
                }
                ("events", [Arg { label: None, value }]) => {
                    self.world(pos);
                    return match self.target(value) {
                        Some(Target::Sym(id)) if self.flavor(*id) == Some(&Record::Event) => Item::Leaf(Ty::Record(*id), Access::Read),
                        _ => Item::Leaf(self.bad(pos, "`events` 的参数应当是一个事件类型").0, Access::Value),
                    };
                }
                ("pairs", [Arg { label: None, value }]) => {
                    // 只有标准查询提供行游标。普通数组和同名用户函数保留自己的调用语义。
                    if !matches!(&value.kind, ExprKind::Call { callee, .. }
                        if self.res.intrinsic_name(self.file, callee).is_some_and(|name| crate::framework::query(name).is_some()))
                    {
                        return Item::Leaf(self.bad(value.pos, "`pairs` 的参数应当是一个组件查询").0, Access::Value);
                    }
                    let item = self.iterate(value);
                    return Item::Row(vec![item.clone(), item]);
                }
                ("inputs", [Arg { value, .. }]) => {
                    return match self.target(value) {
                        Some(Target::Sym(id)) if self.kind(*id) == SymKind::Enum => Item::Leaf(Ty::Enum(*id), Access::Read),
                        Some(Target::Sym(id)) if self.kind(*id) == SymKind::Record => Item::Leaf(Ty::Record(*id), Access::Read),
                        _ => Item::Leaf(self.bad(pos, "`inputs` 的参数应当是一个类型").0, Access::Value),
                    };
                }
                _ => {}
            }
        }
        if let Some(Target::Sym(id)) = self.target(iter)
            && self.kind(*id) == SymKind::Registry
        {
            let entry = self.sigs.registries[id].clone();
            return Item::Row(vec![Item::Leaf(Ty::Id(*id), Access::Read), Item::Leaf(entry, Access::Read)]);
        }

        let (ty, access) = self.infer(iter);
        let element = if access == Access::Value { Access::Read } else { access };
        match self.shallow(&ty) {
            Ty::Range(element) => Item::Leaf(*element, Access::Read),
            Ty::Array(inner) | Ty::FixedArray(inner, _) => Item::Leaf(*inner, element),
            Ty::Set(inner) => Item::Leaf(*inner, Access::Read),
            Ty::OrderedMap(key, value) => Item::Row(vec![Item::Leaf(*key, Access::Read), Item::Leaf(*value, element)]),
            Ty::Map(..) => Item::Leaf(self.bad(pos, "`Map` 只能查找，不能遍历；要遍历请用 `OrderedMap`").0, Access::Value),
            Ty::Error => Item::Leaf(Ty::Error, Access::Value),
            other => Item::Leaf(self.bad(pos, format!("`{}` 不能用 `for` 遍历", self.show(&other))).0, Access::Value),
        }
    }

    /// `query(C, &D, E?, not F)`：每一轮得到实体和各项组件。
    fn query(&mut self, terms: &[Arg], pos: Pos) -> Item {
        let world = self.world(pos);
        let mut items = vec![Item::Leaf(Ty::Entity, Access::Read)];
        for term in terms {
            let (inner, writes, optional) = match &term.value.kind {
                ExprKind::Unary { op: UnOp::Not, operand } => {
                    self.component(operand);
                    continue;
                }
                ExprKind::Unary { op: UnOp::Place, operand } => (operand.as_ref(), true, false),
                ExprKind::Try(inner) => (inner.as_ref(), false, true),
                _ => (&term.value, false, false),
            };
            let Some(component) = self.component(inner) else { continue };
            if writes && world != Access::Write {
                self.error(term.value.pos, "这个域里不能写模拟的状态");
            }
            let ty = Ty::Record(component);
            items.push(match (optional, writes) {
                (true, _) => Item::Leaf(Ty::Optional(Box::new(ty)), Access::Read),
                (false, true) => Item::Leaf(ty, Access::Write),
                (false, false) => Item::Leaf(ty, Access::Read),
            });
        }
        Item::Row(items)
    }

    fn component(&mut self, expr: &Expr) -> Option<SymId> {
        match self.target(expr) {
            Some(Target::Sym(id)) if self.flavor(*id) == Some(&Record::Component) => Some(*id),
            _ => {
                self.error(expr.pos, "这里应当是一个组件");
                None
            }
        }
    }

    fn lower(&mut self, ty: &Type, pos: Pos) -> Ty {
        crate::types::lower(self.program, self.res, self.file, ty, pos, &mut self.diagnostics)
    }

    // ---- 表达式 ----

    fn check(&mut self, expr: &Expr, want: &Ty) {
        if let Some(got) = self.contextual_value(expr, want) {
            self.expect(&got, want, expr.pos);
            return;
        }
        let got = self.infer(expr).0;
        self.expect(&got, want, expr.pos);
    }

    fn contextual_value(&mut self, expr: &Expr, want: &Ty) -> Option<Ty> {
        if let ExprKind::Labeled { inner, .. } = &expr.kind {
            let ty = self.contextual_value(inner, want)?;
            self.types.insert((self.file, expr.id), ty.clone());
            self.access.insert((self.file, expr.id), Access::Value);
            return Some(ty);
        }
        let context = match self.shallow(want) {
            Ty::Optional(inner) => self.shallow(&inner),
            ty => ty,
        };
        if let (ExprKind::Lambda { params, result, body }, Ty::Function { result: expected, sim, escaping, .. }) = (&expr.kind, &context) {
            let ty = self.lambda(expr, params, result.as_ref(), body, Some(expected), *sim, *escaping);
            self.types.insert((self.file, expr.id), ty.clone());
            self.access.insert((self.file, expr.id), Access::Value);
            return Some(ty);
        }
        if let Ty::Function { sim, escaping, .. } = context
            && let Some(Target::Sym(id) | Target::Method(id)) = self.target(expr)
            && self.kind(*id) == SymKind::Routine
        {
            let ty = self.routine_value(*id, expr.pos, sim, escaping);
            self.types.insert((self.file, expr.id), ty.clone());
            self.access.insert((self.file, expr.id), Access::Value);
            return Some(ty);
        }
        if let (ExprKind::Tuple(items), Ty::Tuple(types)) = (&expr.kind, &context)
            && items.len() == types.len()
        {
            for (item, ty) in items.iter().zip(types) {
                self.check(item, ty);
            }
            let ty = context.clone();
            self.types.insert((self.file, expr.id), ty.clone());
            self.access.insert((self.file, expr.id), Access::Value);
            return Some(ty);
        }
        if let (ExprKind::Array(items), Ty::Array(element) | Ty::FixedArray(element, _)) = (&expr.kind, &context) {
            for item in items {
                self.check(item, element);
                self.require_independent(item);
            }
            if let Ty::FixedArray(_, size) = &context && !self.unify(size, &Ty::Length(items.len() as u64)) {
                let want = self.show(size);
                self.error(expr.pos, format!("这个数组定长 {want}，这里写了 {} 个元素", items.len()));
            }
            self.types.insert((self.file, expr.id), context.clone());
            self.access.insert((self.file, expr.id), Access::Value);
            return Some(context);
        }
        None
    }

    fn contains_unique(&self, ty: &Ty) -> bool {
        self.contains_unique_in(ty, &mut HashSet::new())
    }

    fn contains_unique_in(&self, ty: &Ty, seen: &mut HashSet<SymId>) -> bool {
        match self.shallow(ty) {
            Ty::Record(id) => self.flavor(id) == Some(&Record::Unique),
            // 和型的可复制性取决于全部分支，包含扩展和相互递归的负载。
            Ty::Enum(id) => seen.insert(id) && self.sigs.variants[&id].iter().flat_map(|v| &v.payload)
                .any(|item| self.contains_unique_in(item, seen)),
            Ty::Array(inner) | Ty::FixedArray(inner, _) | Ty::Optional(inner) | Ty::Set(inner) => self.contains_unique_in(&inner, seen),
            Ty::Tuple(items) => items.iter().any(|item| self.contains_unique_in(item, seen)),
            Ty::Map(key, value) | Ty::OrderedMap(key, value) => self.contains_unique_in(&key, seen) || self.contains_unique_in(&value, seen),
            _ => false,
        }
    }

    fn collection(&self, ty: &Ty) -> bool {
        matches!(self.shallow(ty), Ty::Array(_) | Ty::Map(..) | Ty::OrderedMap(..) | Ty::Set(_))
    }

    fn storage_paths(&self, expr: &Expr) -> Vec<Vec<String>> {
        let expr = peel(expr);
        match self.target(expr) {
            Some(Target::Local(id)) => return self.origins.get(id).cloned().unwrap_or_else(|| vec![vec![format!("local:{}", id.0)]]),
            Some(Target::Sym(id)) => return vec![vec![format!("decl:{}", id.0)]],
            Some(Target::Host(name)) => return vec![vec![format!("host:{name}")]],
            _ => (),
        }
        let (base, part) = match &expr.kind {
            ExprKind::Field { base, name } => (base, format!("field:{name}")),
            ExprKind::Index { base, index } => (base, match &index.kind {
                ExprKind::Int(text) | ExprKind::Str(text) => format!("index:{text}"), _ => "index:*".into(),
            }),
            ExprKind::Force(base) | ExprKind::Try(base) | ExprKind::Unary { operand: base, .. } => return self.storage_paths(base),
            _ => return vec![],
        };
        self.storage_paths(base).into_iter().map(|mut path| {path.push(part.clone()); path}).collect()
    }

    fn collection_reads(&self, expr: &Expr) -> Vec<(Vec<String>, Pos)> {
        let tail = |block: &Block| match block.stmts.last().map(|stmt| &stmt.kind) {
            Some(StmtKind::Expr(value)) => self.collection_reads(value), _ => vec![],
        };
        let expr = peel(expr);
        match &expr.kind {
            ExprKind::Block(block) => tail(block),
            ExprKind::If { then, otherwise, .. } => tail(then).into_iter().chain(otherwise.iter().flat_map(|value| self.collection_reads(value))).collect(),
            ExprKind::Match { arms, .. } => arms.iter().flat_map(|arm| self.collection_reads(&arm.body)).collect(),
            _ if self.types.get(&(self.file, expr.id)).is_some_and(|ty| self.collection(ty)) && self.access.get(&(self.file, expr.id)).is_some_and(|access| *access != Access::Value) => self.storage_paths(expr).into_iter().map(|path| (path, expr.pos)).collect(),
            _ => vec![],
        }
    }

    fn require_independent(&mut self, value: &Expr) {
        for (_, at) in self.collection_reads(value) { self.error(at, "这里要保存独立的集合；请在读出处写 `.clone()` 或移交来源"); }
    }

    fn check_shared_write(&mut self, place: &Expr) {
        let paths = self.storage_paths(place);
        if self.patch.is_some() {
            self.advice_writes.extend(paths.iter().filter_map(|path| path[0].strip_prefix("host:").map(str::to_owned)));
        }
        if let Some((_, at)) = self.shared.iter().find(|(shared, _)| paths.iter().any(|path| overlaps(shared, path))) {
            self.error(*at, format!("共享的集合来源在第 {} 行被修改；请在读出处写 `.clone()`", place.pos.line));
        }
    }

    fn infer(&mut self, expr: &Expr) -> (Ty, Access) {
        self.receiver(expr);
        let (ty, access) = self.infer_kind(expr);
        if matches!(self.shallow(&ty), Ty::Record(_) | Ty::Enum(_) | Ty::Var(_) | Ty::Optional(_) | Ty::Array(_) | Ty::FixedArray(..)
            | Ty::Tuple(_) | Ty::Set(_) | Ty::Map(..) | Ty::OrderedMap(..))
        {
            self.uniques.push((self.file, expr.id, expr.pos));
        }
        self.types.insert((self.file, expr.id), ty.clone());
        self.access.insert((self.file, expr.id), access);
        (ty, access)
    }

    fn infer_kind(&mut self, expr: &Expr) -> (Ty, Access) {
        let pos = expr.pos;
        let value = |ty| (ty, Access::Value);
        match &expr.kind {
            ExprKind::Int(text) | ExprKind::Decimal(text) => {
                self.literals.insert((self.file, expr.id), (pos, text.clone()));
                let kind = if matches!(expr.kind, ExprKind::Int(_)) { Kind::Int } else { Kind::Decimal };
                value(self.fresh(kind, pos))
            }
            ExprKind::Str(_) => value(Ty::Text),
            ExprKind::Bool(_) => value(Ty::Bool),
            ExprKind::None => {
                let inner = self.fresh(Kind::Any, pos);
                value(Ty::Optional(Box::new(inner)))
            }
            ExprKind::Name(name) => self.name(expr, name),
            ExprKind::Field { base, name } => self.field(expr, base, name),
            ExprKind::Index { base, index } => {
                self.mark(base);
                let (base_ty, access) = self.registry_or(base);
                if let Some(Target::Sym(root)) = self.target(base)
                    && self.res.runner.store == Some(*root)
                    && let Some(Ty::Record(component)) = self.state_args.remove(&(self.file, base.id))
                {
                    self.columns.insert((self.file, index.id), (component, true));
                }
                self.index_into(&base_ty, access, index, pos)
            }
            ExprKind::Call { callee, args, .. } => value(self.call(expr, callee, args)),
            ExprKind::Tuple(items) => value(Ty::Tuple(items.iter().map(|item| self.infer(item).0).collect())),
            ExprKind::Array(items) => {
                let element = self.fresh(Kind::Any, pos);
                for item in items {
                    self.check(item, &element);
                    self.require_independent(item);
                }
                value(Ty::Array(Box::new(element)))
            }
            ExprKind::Record { fields, .. } => value(self.record(expr, fields)),
            ExprKind::Update { base, fields } => {
                let ty = self.infer(base).0;
                match self.shallow(&ty) {
                    Ty::Record(id) => self.record_fields(id, fields, false, pos),
                    Ty::Error => {}
                    _ => self.error(pos, "`with` 的左边应当是一个结构"),
                }
                value(ty)
            }
            ExprKind::Unary { op, operand } => self.unary(*op, operand, expr),
            ExprKind::Binary { op, left, right } => value(self.binary(*op, left, right, pos)),
            // 下标和注册表仍然做存在性探测。和类型在 Ok 时解包，其余分支原值提前返回。
            ExprKind::Try(inner) => {
                if matches!(peel(inner).kind, ExprKind::Index { .. }) || matches!(self.target(inner), Some(Target::Entry(..) | Target::MissingEntry(_))) {
                    self.mark(inner);
                    let ty = self.infer(inner).0;
                    value(Ty::Optional(Box::new(ty)))
                } else {
                    let ty = self.infer(inner).0;
                    let Ty::Enum(owner) = self.shallow(&ty) else {
                        return self.bad(pos, "`?` 只能跟在下标、注册表条目或带 Ok 负载的结果值后面");
                    };
                    let ok = self.payload(owner, "Ok");
                    if ok.len() != 1 || self.sigs.variants[&owner].len() < 2 {
                        return self.bad(pos, "传播需要一个 Ok(T) 和至少一个错误变体");
                    }
                    if !self.unify(&ty, &self.result.clone()) {
                        return self.bad(pos, "传播错误需要返回同一结果类型的函数或子句");
                    }
                    self.require_independent(inner);
                    self.propagations.insert((self.file, expr.id), owner);
                    value(ok.into_iter().next().unwrap())
                }
            }
            ExprKind::Force(inner) => {
                self.mark(inner);
                let (ty, access) = self.infer(inner);
                match self.shallow(&ty) {
                    Ty::Optional(inner) => (*inner, access),
                    Ty::Error => (Ty::Error, Access::Value),
                    _ => self.bad(pos, "`!` 只能用在可选值上"),
                }
            }
            ExprKind::Labeled { inner, .. } => self.infer(inner),
            ExprKind::If { conds, then, otherwise } => {
                let scope = self.shared.len();
                self.conds(conds, pos);
                // 两个分支各自从同一个起点出发；之后，任何一支交出去的值都算交出去了。
                let before = self.moved.clone();
                let then_ty = self.block(then);
                self.shared.truncate(scope);
                let after_then = std::mem::replace(&mut self.moved, before);
                let ty = match otherwise {
                    Some(otherwise) => {
                        let other = self.infer(otherwise).0;
                        // 走不到后面的那一支不算。
                        if other == Ty::Never && then_ty != Ty::Never {
                            self.moved.clear();
                        }
                        self.join(&then_ty, &other, pos)
                    }
                    None => Ty::Unit,
                };
                if then_ty != Ty::Never {
                    self.moved.extend(after_then);
                }
                value(ty)
            }
            ExprKind::Match { scrutinee, arms } => value(self.match_(scrutinee, arms, pos)),
            ExprKind::Block(block) => value(self.block(block)),
            ExprKind::Lambda { params, result, body } => value(self.lambda(expr, params, result.as_ref(), body, None, false, true)),
            ExprKind::Define(define) => value(self.define(define, pos)),
        }
    }

    fn lambda(&mut self, expr: &Expr, params: &[Param], annotation: Option<&Type>, body: &Block, expected: Option<&Ty>, sim: bool, escaping: bool) -> Ty {
        let pos = expr.pos;
        let captures = &self.res.lambda_captures[&(self.file, expr.id)];
        for capture in captures {
            if self.position_params.contains(capture) || self.aliases.contains_key(capture) {
                return self.bad(pos, "匿名函数不能捕获位置").0;
            }
            if self.moved.contains(capture) {
                return self.bad(pos, "匿名函数不能捕获已经用 `move` 交出去的值").0;
            }
            let Some(local) = self.locals.get(capture) else {
                return self.bad(pos, "匿名函数捕获的变量在这里还没有值").0;
            };
            if self.contains_unique(&local.ty) {
                return self.bad(pos, "匿名函数不能捕获票据或 `unique struct` 值").0;
            }
            if matches!(self.shallow(&local.ty), Ty::Function { escaping: false, .. }) {
                return self.bad(pos, "匿名函数不能捕获不逃逸的函数值").0;
            }
        }
        let types: Vec<_> = params.iter().map(|param| (param.mode, self.lower(&param.ty, pos))).collect();
        let result = match (annotation, expected) {
            (Some(ty), _) => self.lower(ty, pos),
            (None, Some(ty)) => ty.clone(),
            (None, None) => self.fresh(Kind::Any, pos),
        };
        let outer_result = std::mem::replace(&mut self.result, result.clone());
        let outer_loops = std::mem::take(&mut self.loops);
        let outer_shared = std::mem::take(&mut self.shared);
        let outer_moved = std::mem::take(&mut self.moved);
        let outer_patch = self.patch.take();
        let mut capture_access = Vec::new();
        for capture in captures {
            let local = self.locals.get_mut(capture).unwrap();
            capture_access.push((*capture, std::mem::replace(&mut local.access, Access::Read)));
        }
        for (param, (mode, ty)) in params.iter().zip(&types) {
            self.declare(&param.binder, ty.clone(), access_of(*mode));
            let local = self.res.binders[&(self.file, param.binder.id)];
            match mode {
                Mode::Ref | Mode::Inout => { self.position_params.insert(local); }
                Mode::Own => { self.owned_collections.insert(local); }
                Mode::Value => {}
            }
        }
        self.body_gives(body, &result, pos);
        if self.contains_unique(&result) {
            self.error(pos, "匿名函数不能返回 `unique struct` 值");
        }
        for (capture, access) in capture_access {
            self.locals.get_mut(&capture).unwrap().access = access;
        }
        self.result = outer_result;
        self.loops = outer_loops;
        self.shared = outer_shared;
        self.moved = outer_moved;
        self.patch = outer_patch;
        Ty::Function { params: types, result: Box::new(result), sim, escaping }
    }

    /// 两个分支的类型合成一个，与分支的先后无关。不产生值的分支不参与；
    /// 一个分支是 `T?`、另一个是 `T` 时合成 `T?`。
    fn join(&mut self, a: &Ty, b: &Ty, pos: Pos) -> Ty {
        match (self.shallow(a), self.shallow(b)) {
            (Ty::Never, other) | (other, Ty::Never) => other,
            _ if self.optional(b) && !self.optional(a) => {
                self.expect(a, b, pos);
                b.clone()
            }
            _ => {
                self.expect(b, a, pos);
                a.clone()
            }
        }
    }

    fn state(&mut self, expr: &Expr, id: SymId) -> (Ty, Access) {
        let owner = &self.res.symbols[id.0];
        let decl = &self.program.files[owner.file].1.decls[owner.decl];
        let DeclKind::State { param, .. } = &decl.kind else { unreachable!() };
        let ty = &self.sigs.states[&id];
        let argument = self.program.files[self.file].1.state_args.get(&expr.id);
        let ty = match (param, argument) {
            (None, None) => ty.clone(),
            (Some((name, _)), Some(arg)) => {
                let arg = crate::types::lower(self.program, self.res, self.file, arg, expr.pos, &mut self.diagnostics);
                for (_, iface) in self.res.bounds.get(&(owner.file, decl.pos)).into_iter().flatten() {
                    self.bounds.push((self.file, expr.pos, self.routine_owner, *iface, arg.clone()));
                }
                self.state_args.insert((self.file, expr.id), arg.clone());
                instantiate(ty, &[(name.clone(), arg)])
            }
            _ => return self.bad(expr.pos, "状态根的类型实参数量不符"),
        };
        (ty, self.world(expr.pos))
    }

    // host.x 和原体的 x 指向同一绑定。用最近的同名绑定检查其函数值寿命。
    fn local_slot(&self, expr: &Expr) -> Option<LocalId> {
        match self.target(expr)? {
            Target::Local(id) => Some(*id),
            Target::Host(name) => self.patch.as_ref()?.slots.iter().rev()
                .find(|(n, _)| n == name).map(|(_, id)| *id),
            _ => None,
        }
    }

    fn borrowed_callback(&self, id: LocalId) -> bool {
        self.locals.get(&id).is_some_and(|local|
            matches!(self.shallow(&local.ty), Ty::Function { escaping: false, .. }))
    }

    fn borrowed_argument(&self, expr: &Expr, ready: &[LocalId]) -> bool {
        self.local_slot(peel(expr)).is_some_and(|id| self.borrowed_callback(id) && !ready.contains(&id))
    }

    // host.x 的移交顺序取决于织入位置，交给组合后的所有权分析。
    // 这里的 moved 是检查当前词法体时的状态，不能用宿主体末尾的状态判断捕获。
    fn read_local(&mut self, expr: &Expr, name: &Name, id: LocalId) -> (Ty, Access) {
        match self.locals.get(&id) {
            Some(_) if self.borrowed_callback(id) && self.borrowed_function_use != Some(expr.id) =>
                self.bad(expr.pos, "不逃逸的函数值只能调用或传给不逃逸的形参"),
            Some(local) => (local.ty.clone(), local.access),
            None => self.bad(expr.pos, format!("`{name}` 在这里还没有值")),
        }
    }

    fn name(&mut self, expr: &Expr, name: &Name) -> (Ty, Access) {
        match self.target(expr) {
            Some(Target::ConstGeneric) => (self.sigs.routines[&self.routine_owner.unwrap()].const_generics[name].clone(), Access::Value),
            Some(Target::Local(id)) if self.moved.contains(id) =>
                self.bad(expr.pos, format!("`{name}` 已经用 `move` 交出去了")),
            Some(Target::Local(id)) => self.read_local(expr, name, *id),
            Some(Target::Sym(id)) if self.kind(*id) == SymKind::Const => (self.sigs.consts[id].clone(), Access::Read),
            Some(Target::Sym(id)) if self.kind(*id) == SymKind::State => self.state(expr, *id),
            Some(Target::Sym(id) | Target::Method(id)) if self.kind(*id) == SymKind::Routine =>
                (self.routine_value(*id, expr.pos, false, true), Access::Value),
            Some(Target::Intrinsic) if name == "todo" => (Ty::Never, Access::Value),
            _ => self.bad(expr.pos, format!("`{name}` 不能当作值来用")),
        }
    }

    fn routine_value(&mut self, id: SymId, pos: Pos, sim: bool, escaping: bool) -> Ty {
        let routine = self.routine(id).unwrap();
        let signature = &self.sigs.routines[&id];
        if routine.flavor != RoutineKind::Fn || routine.body.is_none() || !signature.generics.is_empty() {
            return self.bad(pos, "只有非泛型且有函数体的普通函数可以作为函数值").0;
        }
        Ty::Function { params: signature.params.iter().map(|param| (param.mode, param.ty.clone())).collect(),
            result: Box::new(signature.result.clone()), sim, escaping }
    }

    fn field(&mut self, expr: &Expr, base: &Expr, name: &Name) -> (Ty, Access) {
        let pos = expr.pos;
        match self.target(expr) {
            Some(Target::Variant(owner, variant)) => {
                if !self.payload(*owner, variant).is_empty() {
                    self.error(pos, format!("`{variant}` 带数据，要写成 `{variant}(…)`"));
                }
                return (Ty::Enum(*owner), Access::Value);
            }
            Some(Target::Entry(registry, _) | Target::MissingEntry(registry)) => return (Ty::Id(*registry), Access::Value),
            Some(Target::Sym(id)) if self.kind(*id) == SymKind::State => return self.state(expr, *id),
            Some(Target::Sym(id)) if self.kind(*id) == SymKind::Const => {
                return (self.sigs.consts[id].clone(), Access::Read);
            }
            Some(Target::Sym(id) | Target::Method(id)) if self.kind(*id) == SymKind::Routine => {
                return (self.routine_value(*id, pos, false, true), Access::Value);
            }
            Some(Target::Host(name)) => {
                return match self.local_slot(expr) {
                    Some(id) => {
                        self.host_reads.insert((self.file, expr.id), id);
                        self.read_local(expr, name, id)
                    }
                    None => self.bad(pos, format!("被包的位置上没有变量 `{name}`")),
                };
            }
            Some(_) => return self.bad(pos, format!("`{name}` 不能当作值来用")),
            None => {}
        }

        self.mark(base);
        let (base_ty, access) = self.infer(base);
        match self.shallow(&base_ty) {
            Ty::Record(id) => match self.sigs.fields[&id].iter().find(|field| &field.name == name) {
                Some(field) => {
                    if field.added_by.is_some() {
                        self.extension_fields.insert((self.file, id, name.clone()));
                        self.extension_sites.insert((self.file, base.id), (id, name.clone()));
                    }
                    (field.ty.clone(), access)
                }
                None => self.bad(pos, format!("`{}` 没有字段 `{name}`", self.show(&base_ty))),
            },
            Ty::Wrap(inner) | Ty::Sat(inner) if name == "value" => (*inner, Access::Value),
            Ty::Id(_) if name == "name" => (Ty::Text, Access::Value),
            Ty::Error => (Ty::Error, Access::Value),
            _ => self.bad(pos, format!("`{}` 没有字段 `{name}`", self.show(&base_ty))),
        }
    }

    /// 下标的左边：注册表本身不是值，其余照常求类型。
    fn registry_or(&mut self, base: &Expr) -> (Ty, Access) {
        match self.target(base) {
            Some(Target::Sym(id)) if self.kind(*id) == SymKind::Registry => (Ty::Id(*id), Access::Value),
            _ => self.infer(base),
        }
    }

    fn type_index(&mut self, owner: Ty, index: &Expr, arg: Ty, pos: Pos) -> (Ty, Access) {
        let pair = Ty::Tuple(vec![owner, arg]);
        let mut candidates = self.implementations(&pair).into_iter().filter_map(|(i, types)| Some((i.store.as_ref()?, types)));
        let Some((path, types)) = candidates.next() else { return self.bad(pos, "找不到满足接口约束的 TypeIndex 实现"); };
        if candidates.next().is_some() { return self.bad(pos, "TypeIndex 实现冲突"); }
        let access = self.world(pos);
        let mut store = None;
        if self.res.runner.store == Some(path.root) {
            // 实体键映射由列原语实现，保留组件身份作为布局键。
            return match self.component(index) {
                Some(component) => {
                    self.columns.insert((self.file, index.id), (component, false));
                    (Ty::Record(component), access)
                }
                None => (Ty::Error, Access::Value),
            };
        }
        for (name, ty) in &path.steps {
            let Some(next) = self.node_counts[self.file].checked_add(1) else {
                return self.bad(pos, "节点号耗尽");
            };
            self.node_counts[self.file] = next;
            let id = NodeId(next);
            let key = (self.file, id);
            let kind = if let Some(base) = store {
                ExprKind::Field { base: Box::new(base), name: name.clone() }
            } else {
                self.store_roots.insert(key, Target::Sym(path.root));
                if let Some(arg) = &path.argument { self.state_args.insert(key, instantiate(arg, &types)); }
                ExprKind::Name(name.clone())
            };
            self.types.insert(key, instantiate(ty, &types));
            self.access.insert(key, access);
            store = Some(Expr { pos, id, kind });
        }
        let store = store.unwrap();
        let element = match &self.types[&(self.file, store.id)] {
            Ty::Array(t) | Ty::FixedArray(t, _) | Ty::Map(_, t) | Ty::OrderedMap(_, t) => *t.clone(),
            _ => unreachable!(),
        };
        self.stores.insert((self.file, index.id), store);
        (element, access)
    }

    /// `base[index]`。`base` 的类型和访问方式已经求出。
    fn index_into(&mut self, base_ty: &Ty, access: Access, index: &Expr, pos: Pos) -> (Ty, Access) {
        if let Some(path) = crate::resolve::as_path(index)
            && match self.target(index) {
                Some(Target::Sym(id)) => matches!(self.kind(*id), SymKind::Record | SymKind::Enum),
                Some(Target::Generic) => true,
                Some(Target::Intrinsic) => path.last().is_some_and(|name| INTRINSIC_TYPES.contains(&name.as_str())),
                _ => false,
            }
        {
            let arg = self.lower(&Type::Named { id: index.id, pos: index.pos, path, args: vec![] }, pos);
            return self.type_index(self.resolve(base_ty), index, arg, pos);
        }
        match self.shallow(base_ty) {
            // `注册表[编号]`：`registry_or` 把注册表记成了它的编号类型。
            Ty::Id(registry) if access == Access::Value && self.kind(registry) == SymKind::Registry => {
                self.check(index, &Ty::Id(registry));
                (self.sigs.registries[&registry].clone(), Access::Read)
            }
            Ty::Array(element) | Ty::FixedArray(element, _) => {
                let index_ty = self.infer(index).0;
                if !self.integer(&index_ty) {
                    self.error(index.pos, "数组的下标应当是整数");
                }
                (*element, access)
            }
            Ty::Map(key, value) | Ty::OrderedMap(key, value) => {
                self.check(index, &key);
                (*value, access)
            }
            Ty::Error => (Ty::Error, Access::Value),
            other => self.bad(pos, format!("`{}` 不能取下标", self.show(&other))),
        }
    }

    fn unary(&mut self, op: UnOp, operand: &Expr, expr: &Expr) -> (Ty, Access) {
        let pos = expr.pos;
        let ty = self.infer(operand).0;
        if op == UnOp::Neg && matches!(operand.kind, ExprKind::Int(_) | ExprKind::Decimal(_)) {
            let (_, text) = self.literals.remove(&(self.file, operand.id)).unwrap();
            self.literals.insert((self.file, expr.id), (pos, format!("-{text}")));
        }
        match op {
            UnOp::Neg if self.numeric(&ty) => (ty, Access::Value),
            UnOp::Neg => self.bad(pos, format!("`{}` 不能取负", self.show(&ty))),
            UnOp::Not => {
                self.same(&ty, &Ty::Bool, pos);
                (Ty::Bool, Access::Value)
            }
            UnOp::Move if self.collection(&ty) => {
                self.check_shared_write(operand);
                match self.target(peel(operand)).cloned() {
                    Some(Target::Local(id)) if self.owned_collections.contains(&id) => {
                        self.mark_moved(id, pos);
                        (ty, Access::Value)
                    }
                    _ => self.bad(pos, "只能移交整个自有集合槽；要复制请写 `.clone()`"),
                }
            }
            UnOp::Place | UnOp::Move => self.bad(pos, "`&` 和 `move` 只能写在实参前面"),
        }
    }

    fn binary(&mut self, op: BinOp, left: &Expr, right: &Expr, pos: Pos) -> Ty {
        let l = self.infer(left).0;
        match op {
            BinOp::And | BinOp::Or => {
                self.same(&l, &Ty::Bool, left.pos);
                self.check(right, &Ty::Bool);
                Ty::Bool
            }
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let r = self.infer(right).0;
                self.same(&r, &l, right.pos);
                Ty::Bool
            }
            BinOp::Else => match self.shallow(&l) {
                Ty::Optional(inner) => {
                    self.check(right, &inner);
                    *inner
                }
                Ty::Error => Ty::Error,
                _ => self.bad(pos, "`??` 的左边应当是可选值").0,
            },
            BinOp::Range => {
                let r = self.infer(right).0;
                self.same(&r, &l, right.pos);
                if !self.integer(&l) {
                    self.error(pos, "区间的两端应当是整数");
                }
                Ty::Range(Box::new(l))
            }
            BinOp::Shl | BinOp::Shr => {
                // 移多少位是单独的一个整数，和左边的类型无关。
                let count = self.infer(right).0;
                if !self.integer(&l) || !self.integer(&count) {
                    self.error(pos, "移位的两边都应当是整数");
                }
                l
            }
            BinOp::Add if self.shallow(&l) == Ty::Text => {
                self.check(right, &Ty::Text);
                Ty::Text
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                let r = self.infer(right).0;
                self.same(&r, &l, right.pos);
                if !self.numeric(&l) {
                    self.error(pos, format!("`{}` 不能做算术", self.show(&l)));
                }
                l
            }
        }
    }

    fn record(&mut self, expr: &Expr, fields: &[(Name, Expr)]) -> Ty {
        match self.target(expr) {
            Some(Target::Sym(id)) if self.kind(*id) == SymKind::Record => {
                self.record_fields(*id, fields, true, expr.pos);
                Ty::Record(*id)
            }
            _ => self.bad(expr.pos, "这不是一个结构").0,
        }
    }

    /// 核对写出的字段。`complete` 时没有默认值的字段必须都写上。
    fn record_fields(&mut self, id: SymId, fields: &[(Name, Expr)], complete: bool, pos: Pos) {
        let sigs = self.sigs;
        let declared = &sigs.fields[&id];
        for (index, (name, value)) in fields.iter().enumerate() {
            if fields[..index].iter().any(|(earlier, _)| earlier == name) {
                self.error(value.pos, format!("字段 `{name}` 写了两次"));
            }
            match declared.iter().find(|field| &field.name == name) {
                Some(field) => {
                    if field.added_by.is_some() {
                        self.extension_fields.insert((self.file, id, name.clone()));
                        self.extension_sites.insert((self.file, value.id), (id, name.clone()));
                    }
                    self.check(value, &field.ty);
                    self.require_independent(value);
                }
                None => self.error(value.pos, format!("`{}` 没有字段 `{name}`", self.res.symbols[id.0].name)),
            }
        }
        if complete {
            for field in declared.iter().filter(|f| !f.has_default && !fields.iter().any(|(name, _)| name == &f.name)) {
                self.error(pos, format!("缺少字段 `{}`", field.name));
            }
        }
    }

    fn match_(&mut self, scrutinee: &Expr, arms: &[Arm], pos: Pos) -> Ty {
        let subject = self.infer(scrutinee).0;
        let mut result = Ty::Never;
        let mut rows: Vec<Vec<Pat>> = vec![];
        let before = self.moved.clone();
        let mut after = before.clone();
        for arm in arms {
            self.moved = before.clone();
            self.pattern(&arm.pattern, &Item::Leaf(subject.clone(), Access::Read), pos);
            let row = vec![self.pat(&arm.pattern)];
            if !self.useful(&rows, &row, std::slice::from_ref(&subject)) {
                self.error(arm.body.pos, "这个分支永远走不到：前面的分支已经覆盖了它");
            }
            rows.push(row);
            let body = self.infer(&arm.body).0;
            result = self.join(&result, &body, arm.body.pos);
            if body == Ty::Never {
                self.moved.clear();
            }
            after.extend(self.moved.drain());
        }
        self.moved = after;
        if self.useful(&rows, &[Pat::Any], std::slice::from_ref(&subject)) {
            self.error(pos, format!("这个匹配没有覆盖 `{}` 的所有情况", self.show(&subject)));
        }
        result
    }

    // ---- 调用 ----

    fn call(&mut self, call: &Expr, callee: &Expr, args: &[Arg]) -> Ty {
        let pos = call.pos;
        self.callees.insert((self.file, callee.id), call.id);
        self.receiver(callee);
        let target = self.target(callee).cloned();
        if matches!(&call.kind, ExprKind::Call { const_args: Some(_), .. })
            && !(target == Some(Target::Intrinsic) && crate::framework::column_args(callee))
            && matches!(&target, Some(Target::Variant(..) | Target::Intrinsic | Target::Next))
        {
            return self.bad(pos, "这次调用不能写显式常量实参").0;
        }
        let result = match target {
            Some(Target::Sym(id)) if self.kind(id) == SymKind::Routine => self.apply(call, id, None, args),
            Some(Target::Method(id)) => self.apply(call, id, None, args),
            Some(Target::Variant(owner, variant)) => {
                let payload = self.payload(owner, &variant);
                if payload.len() != args.len() {
                    self.error(pos, format!("`{variant}` 带 {} 项数据，这里给了 {} 项", payload.len(), args.len()));
                }
                for (arg, ty) in args.iter().zip(&payload) {
                    self.check(&arg.value, ty);
                    self.require_independent(&arg.value);
                }
                Ty::Enum(owner)
            }
            Some(Target::Intrinsic) => {
                let name = self.res.intrinsic_name(self.file, callee).unwrap();
                self.intrinsic(name, args, pos)
            }
            Some(Target::Next) => self.next(call, args),
            Some(Target::Local(_) | Target::Host(_)) => self.call_value(callee, args, pos),
            Some(_) => self.bad(pos, "这不是一个可以调用的东西").0,
            // 没有解析到声明：`值.函数(…)`。
            None => match &callee.kind {
                ExprKind::Field { base, name } => self.method(call, callee, base, name, args),
                _ => self.call_value(callee, args, pos),
            },
        };
        if matches!(&call.kind, ExprKind::Call { const_args: Some(_), .. })
            && !self.calls.contains_key(&(self.file, call.id)) && result != Ty::Error
            && !matches!(&callee.kind, ExprKind::Field { base, .. }
                if crate::framework::column_method(callee) &&
                   self.types.get(&(self.file, base.id)).is_some_and(|ty| self.shallow(ty) == Ty::Entity))
        {
            return self.bad(pos, "这次调用不能写显式常量实参").0;
        }
        result
    }

    fn call_value(&mut self, callee: &Expr, args: &[Arg], pos: Pos) -> Ty {
        let (ty, _) = self.borrowed_function(callee);
        self.call_function_type(&ty, args, pos)
    }

    fn call_function_type(&mut self, ty: &Ty, args: &[Arg], pos: Pos) -> Ty {
        if *ty == Ty::Error { return Ty::Error; }
        let Ty::Function { params, result, .. } = self.shallow(ty) else {
            return self.bad(pos, "这不是一个可以调用的东西").0;
        };
        if params.len() != args.len() {
            self.error(pos, format!("函数值需要 {} 个参数，这里给了 {} 个", params.len(), args.len()));
        }
        let mut places = vec![];
        for (arg, (mode, want)) in args.iter().zip(&params) {
            if arg.label.is_some() {
                self.error(arg.value.pos, "调用函数值时不能写参数名");
            }
            let (ty, access) = self.argument(&arg.value, *mode, want, borrows_callback(want));
            self.pass(*mode, &arg.value, &ty, access, want);
            if *mode == Mode::Inout {
                places.extend(place_path(&arg.value).map(|path| (path, arg.value.pos)));
            }
        }
        self.disjoint(&places, args, None);
        *result
    }

    fn borrowed_function(&mut self, expr: &Expr) -> (Ty, Access) {
        let previous = self.borrowed_function_use.replace(peel(expr).id);
        let value = self.infer(expr);
        self.borrowed_function_use = previous;
        value
    }

    fn receiver(&mut self, expr: &Expr) {
        if let ExprKind::Field { base, .. } | ExprKind::Index { base, .. } = &expr.kind {
            self.receivers.insert((self.file, expr.id), base.id);
        }
    }

    /// `x.f(…)`：在 x 的类型上找函数 f，x 作它的 `self`。
    fn method(&mut self, call: &Expr, callee: &Expr, base: &Expr, name: &Name, args: &[Arg]) -> Ty {
        let pos = call.pos;
        self.mark(base);
        let (base_ty, access) = self.infer(base);
        if name == "clone" && self.collection(&base_ty) {
            if !args.is_empty() { self.error(pos, "集合的 `.clone()` 不带参数"); }
            return base_ty;
        }
        let concrete = self.resolve(&base_ty);
        if name == "insert" && let Ty::Map(key, item) | Ty::OrderedMap(key, item) = &concrete {
            if access != Access::Write {
                self.error(pos, "映射位置不可写，不能插入");
            }
            self.check_shared_write(base);
            if args.len() != 2 || args.iter().any(|arg| arg.label.is_some()) {
                return self.bad(pos, "映射的 `insert` 要求两个不带标签的实参").0;
            }
            for (arg, ty) in args.iter().zip([key, item]) {
                self.check(&arg.value, ty);
                self.require_independent(&arg.value);
            }
            return Ty::Bool;
        }
        let owner = match &concrete {
            Ty::Entity => return self.entity_method(name, crate::framework::arguments(call), pos),
            Ty::Array(_) | Ty::FixedArray(..) => Some(Owner::Intrinsic("Array".into())),
            Ty::Map(..) => Some(Owner::Intrinsic("Map".into())),
            Ty::OrderedMap(..) => Some(Owner::Intrinsic("OrderedMap".into())),
            Ty::Set(..) => Some(Owner::Intrinsic("Set".into())),
            Ty::Record(id) | Ty::Enum(id) => Some(Owner::Sym(*id)),
            Ty::Int { .. } | Ty::Fix | Ty::F32 | Ty::F64 | Ty::Bool | Ty::Text => Some(Owner::Intrinsic(self.show(&concrete))),
            Ty::Error => return Ty::Error,
            _ => None,
        };
        if let Some(id) = owner.and_then(|owner| self.res.methods.get(&(owner, name.clone())))
            && self.res.symbols[id.0].visible_from(self.file)
        {
            self.member_calls.insert((self.file, callee.id), MemberCall::Method(*id));
            return self.apply(call, *id, Some((base_ty, access, base)), args);
        }
        if let Ty::Param(parameter) = &concrete && let Some(caller) = self.routine_owner {
            let mut methods = self.sigs.routines[&caller].bounds.iter().filter(|(param, _)| param == parameter)
                .filter_map(|(_, iface)| self.sigs.interfaces[iface].iter().find(|(method, _)| method == name).map(|(_, sig)| (*iface, sig)));
            if let Some((iface, signature)) = methods.next() {
                if methods.next().is_some() { return self.bad(pos, format!("接口方法 `{name}` 不唯一")).0; }
                self.member_calls.insert((self.file, callee.id), MemberCall::Interface(iface, name.clone()));
                let result = self.apply_signature(call, iface, signature, Some((base_ty, access, base)), args, Some(&concrete));
                if let Some(plan) = self.calls.get_mut(&(self.file, call.id)) { plan.method = Some((iface, name.clone(), concrete)); }
                return result;
            }
        }
        let methods = self.implementations(&concrete);
        let mut seen = HashSet::new();
        let mut methods = methods.iter().map(|(implementation, _)| implementation)
            .filter(|implementation| self.res.symbols[implementation.iface.0].visible_from(self.file))
            .filter_map(|implementation| implementation.methods.iter().find(|(method, _)| method == name)
                .map(|(_, target)| (implementation.iface, *target)))
            .filter(|(iface, _)| seen.insert(*iface));
        match (methods.next(), methods.next()) {
            (Some((iface, target)), None) => {
                self.member_calls.insert((self.file, callee.id), MemberCall::Interface(iface, name.clone()));
                let signature = &self.sigs.interfaces[&iface].iter().find(|(method, _)| method == name).unwrap().1;
                let result = self.apply_signature(call, target, signature, Some((base_ty, access, base)), args, Some(&concrete));
                if let Some(plan) = self.calls.get_mut(&(self.file, call.id)) {
                    plan.method = Some((iface, name.clone(), concrete));
                }
                result
            }
            (None, _) => {
                if let Ty::Record(id) = concrete
                    && let Some(field) = self.sigs.fields[&id].iter().find(|field| &field.name == name)
                    && matches!(self.shallow(&field.ty), Ty::Function { .. })
                {
                    if field.added_by.is_some() {
                        self.extension_fields.insert((self.file, id, name.clone()));
                        self.extension_sites.insert((self.file, callee.id), (id, name.clone()));
                    }
                    self.member_calls.insert((self.file, callee.id), MemberCall::Field(id, name.clone()));
                    let ty = field.ty.clone();
                    self.types.insert((self.file, callee.id), ty.clone());
                    self.access.insert((self.file, callee.id), access);
                    return self.call_function_type(&ty, args, pos);
                }
                self.bad(pos, format!("`{}` 上没有函数 `{name}`", self.show(&base_ty))).0
            }
            _ => self.bad(pos, format!("`{}` 上的接口方法 `{name}` 不唯一", self.show(&base_ty))).0,
        }
    }

    fn entity_method(&mut self, name: &str, args: &[Arg], pos: Pos) -> Ty {
        match (name, args) {
            ("add", [component]) => {
                self.mutates(pos, "增删组件");
                let ty = self.infer(&component.value).0;
                let ok = matches!(self.shallow(&ty), Ty::Record(id) if self.flavor(id) == Some(&Record::Component));
                if !ok && self.shallow(&ty) != Ty::Error {
                    self.error(pos, "`add` 的参数应当是一个组件");
                }
                Ty::Unit
            }
            ("remove", [component]) => {
                self.mutates(pos, "增删组件");
                self.component(&component.value);
                Ty::Unit
            }
            ("has", [component]) => {
                self.world(pos);
                self.component(&component.value);
                Ty::Bool
            }
            _ => self.bad(pos, format!("实体上没有函数 `{name}`，或者参数个数不对")).0,
        }
    }

    /// 按签名检查一次调用，并记下实参怎样对到参数上。`receiver` 是 `x.f(…)` 里的 x。
    fn apply(&mut self, call: &Expr, id: SymId, receiver: Option<(Ty, Access, &Expr)>, args: &[Arg]) -> Ty {
        self.apply_signature(call, id, &self.sigs.routines[&id], receiver, args, None)
    }

    fn apply_signature(&mut self, call: &Expr, id: SymId, sig: &crate::types::Signature, receiver: Option<(Ty, Access, &Expr)>, args: &[Arg], self_type: Option<&Ty>) -> Ty {
        let pos = call.pos;
        // 每次调用给类型参数各取一个新的待定类型。
        let mut explicit = if let ExprKind::Call { const_args: Some(explicit), .. } = &call.kind {
            if explicit.is_empty() || explicit.len() != sig.const_generics.len() {
                self.error(pos, format!("需要 {} 个常量实参，这里给了 {} 个", sig.const_generics.len(), explicit.len()));
            }
            explicit.iter()
        } else { [].iter() };
        let generics: Vec<(Name, Ty)> = sig.generics.iter().map(|name| {
            let argument = if sig.const_generics.contains_key(name) { explicit.next() } else { None };
            let ty = match argument {
                Some(arg) => self.const_argument(&arg.value, &sig.const_generics[name]),
                None => self.fresh(Kind::Any, pos),
            };
            (name.clone(), ty)
        }).collect();
        let mut substitutions = generics.clone();
        if let Some(self_type) = self_type { substitutions.push(("Self".into(), self_type.clone())); }
        let inst = |ty: &Ty| instantiate(ty, &substitutions);

        let mut slots: Vec<Slot> =
            sig.params.iter().map(|p| Slot { ty: inst(&p.ty), mode: p.mode, from: Source::Default }).collect();
        let mut first = 0;
        let mut places: Vec<(Vec<String>, Pos)> = vec![];
        let mut borrowed = None;
        if let Some((ty, access, base)) = receiver {
            let at = base.pos;
            match sig.params.first() {
                Some(this) if this.name == "self" => {
                    self.same(&ty, &slots[0].ty, at);
                    if this.mode == Mode::Value && self.contains_unique(&ty) {
                        self.error(at, "`unique struct` 不能按值复制给 `self`；请借位置或移交所有权");
                    }
                    if this.mode == Mode::Own {
                        self.check_shared_write(base);
                        self.transfer(base, &ty, access, at);
                    }
                    if matches!(this.mode, Mode::Ref | Mode::Inout) { borrowed = Some(base); }
                    if this.mode == Mode::Inout && access != Access::Write {
                        self.error(at, "这个函数要修改它的对象，但这里不是可写的位置");
                    }
                    if this.mode == Mode::Inout {
                        self.check_shared_write(base);
                        places.extend(place_path(base).map(|path| (path, at)));
                    }
                    slots[0].from = Source::Receiver;
                    first = 1;
                }
                _ => return self.bad(pos, "这个函数没有 `self`，要用 `类型.函数(…)` 来调用").0,
            }
        }

        let mut positional = first;
        for (index, arg) in args.iter().enumerate() {
            let slot = match &arg.label {
                Some(label) => sig.params.iter().skip(first).position(|p| &p.name == label).map(|i| i + first),
                None => {
                    positional += 1;
                    Some(positional - 1).filter(|slot| *slot < slots.len())
                }
            };
            let Some(slot) = slot else {
                self.arg(&arg.value);
                self.error(arg.value.pos, "多出来的参数，或者没有这个名字的参数");
                continue;
            };
            if slots[slot].from != Source::Default {
                self.error(arg.value.pos, format!("参数 `{}` 给了两次", sig.params[slot].name));
            }
            slots[slot].from = Source::Arg(index);
            let (want, mode) = (slots[slot].ty.clone(), slots[slot].mode);
            let (ty, access) = self.argument(&arg.value, mode, &want, borrows_callback(&sig.params[slot].ty));
            self.pass(mode, &arg.value, &ty, access, &want);
            let symbol = &self.res.symbols[id.0];
            if slot == 1 && saves_element(&symbol.module, &symbol.name)
                && crate::standard::source(self.program, self.res, self.sigs, id)
            {
                self.require_independent(&arg.value);
            }
            if mode == Mode::Inout {
                places.extend(place_path(&arg.value).map(|path| (path, arg.value.pos)));
            }
        }
        self.disjoint(&places, args, borrowed);
        for (slot, param) in slots.iter().zip(&sig.params) {
            if slot.from == Source::Default && !param.has_default {
                self.error(pos, format!("缺少参数 `{}`", param.name));
            }
        }
        for (name, ty) in &generics {
            if sig.const_generics.contains_key(name) && matches!(self.shallow(ty), Ty::Length(size) if size > i32::MAX as u64) {
                self.error(pos, format!("常量形参 `{name}` 的实参超出 `i32` 范围"));
            }
            for (_, iface) in sig.bounds.iter().filter(|(param, _)| param == name) {
                self.bounds.push((self.file, pos, self.routine_owner, *iface, ty.clone()));
            }
        }
        self.calls.insert((self.file, call.id), CallPlan { target: id, queued: false, method: None, names: sig.params.iter().map(|param| param.name.clone()).collect(), slots, types: generics.iter().map(|(_, ty)| ty.clone()).collect() });
        inst(&sig.result)
    }

    fn const_argument(&mut self, arg: &Expr, ty: &Ty) -> Ty {
        // 解析时还不知道 has/remove 的接收者。普通方法在选定签名后仍须检查常量实参。
        if let ExprKind::Name(name) = &arg.kind
            && self.target(arg) == Some(&Target::ConstGeneric)
            && let Some(actual) = self.routine_owner.and_then(|owner| self.sigs.routines[&owner].const_generics.get(name))
        {
            if actual != ty {
                return self.bad(arg.pos, format!("常量实参 `{name}` 的类型不相同，需要 `{ty}`")).0;
            }
            return Ty::Param(name.clone());
        }
        let Some(text) = crate::number::literal_text(arg) else {
            return self.bad(arg.pos, "常量实参必须是数值字面值或常量形参").0;
        };
        let text = text.replace('_', "");
        let value = match ty {
            Ty::Int { bits, signed } => integer(&text, *bits, *signed).map(|value| serde_json::json!(value)),
            Ty::Fix => fixed(&text).map(crate::number::fixed_json),
            Ty::F32 => text.parse::<f32>().ok().filter(|value| value.is_finite()).map(|value| serde_json::json!({"bits": value.to_bits()})),
            Ty::F64 => text.parse::<f64>().ok().filter(|value| value.is_finite()).map(|value| serde_json::json!({"bits": value.to_bits()})),
            _ => unreachable!(),
        };
        match value {
            Some(value) if *ty == (Ty::Int { bits: 32, signed: true }) && value.is_u64() => Ty::Length(value.as_u64().unwrap()),
            Some(value) => Ty::NumericConst(Box::new(ty.clone()), value),
            None => self.bad(arg.pos, format!("常量实参超出 `{ty}` 范围或不是该类型的值")).0,
        }
    }

    /// 一个实参。前面的 `&` 或 `move` 说的是怎么交出去，不改变它是什么。
    fn arg(&mut self, arg: &Expr) -> (Ty, Access) {
        let ExprKind::Unary { op: UnOp::Place | UnOp::Move, operand } = &arg.kind else { return self.infer(arg) };
        self.mark(operand);
        let (ty, access) = self.infer(operand);
        self.types.insert((self.file, arg.id), ty.clone());
        self.access.insert((self.file, arg.id), access);
        (ty, access)
    }

    fn argument(&mut self, expr: &Expr, mode: Mode, ty: &Ty, borrow_callback: bool) -> (Ty, Access) {
        if mode == Mode::Value && matches!(expr.kind, ExprKind::Unary { op: UnOp::Move, .. }) {
            self.infer(expr)
        } else if mode == Mode::Value && let Some(value) = self.contextual_value(expr, ty) {
            (value, Access::Value)
        } else if mode == Mode::Value && borrow_callback {
            self.borrowed_function(expr)
        } else {
            self.arg(expr)
        }
    }

    /// 同一次施用里，两个可写的实参不能指向同一个位置或互相包含。
    fn disjoint(&mut self, places: &[(Vec<String>, Pos)], args: &[Arg], receiver: Option<&Expr>) {
        for (index, (path, at)) in places.iter().enumerate() {
            if places[..index].iter().any(|(earlier, _)| earlier.starts_with(path) || path.starts_with(earlier)) {
                self.error(*at, "这个位置和前面一个可写的实参重叠");
            }
        }
        // 位置实参要一直借到真正调用。后求值的实参（包括嵌套调用）不能移交它的根。
        if self.moved.is_empty() { return; }
        for expr in receiver.into_iter().chain(args.iter().filter_map(|arg| match &arg.value.kind {
            ExprKind::Unary { op: UnOp::Place, operand } => Some(operand.as_ref()),
            _ => None,
        })) {
            let mut root = peel(expr);
            while let ExprKind::Field { base, .. } | ExprKind::Index { base, .. } | ExprKind::Force(base) = &root.kind {
                root = peel(base);
            }
            if let Some(Target::Local(id)) = self.target(root) && self.moved.contains(id) {
                self.error(expr.pos, "求值实参时不能移交本次调用仍在借用的位置");
            }
        }
    }

    /// 把一个实参交给一个参数：写法要和传递方式相符，类型要对得上。
    fn pass(&mut self, mode: Mode, arg: &Expr, ty: &Ty, access: Access, want: &Ty) {
        if matches!(mode, Mode::Inout | Mode::Own) { self.check_shared_write(arg); }
        let marker = match &arg.kind {
            ExprKind::Unary { op: op @ (UnOp::Place | UnOp::Move), .. } => Some(*op),
            _ => None,
        };
        // 值可以从 `T` 放宽到 `T?`；位置交出去的是那个槽本身，类型必须相同。
        match mode {
            Mode::Value => self.expect(ty, want, arg.pos),
            _ => self.same(ty, want, arg.pos),
        }
        let problem = match (mode, marker) {
            (Mode::Value, Some(UnOp::Move)) if self.collection(ty) && access == Access::Value => None,
            (Mode::Value, None) | (Mode::Own, Some(UnOp::Move)) => None,
            (Mode::Ref, Some(UnOp::Place)) if access != Access::Value => None,
            (Mode::Inout, Some(UnOp::Place)) if access == Access::Write => None,
            (Mode::Inout, Some(UnOp::Place)) => Some("这个参数要可写的位置，但这里不能写"),
            (Mode::Ref, Some(UnOp::Place)) => Some("`&` 后面应当是一个位置"),
            (Mode::Ref | Mode::Inout, _) => Some("这个参数要的是位置，请在实参前写 `&`"),
            (Mode::Own, _) => Some("这个参数要接管这个值，请在实参前写 `move`"),
            (Mode::Value, Some(_)) => Some("这个参数要的是值，不需要 `&` 或 `move`"),
        };
        if let Some(problem) = problem {
            self.error(arg.pos, problem);
        }
        if mode == Mode::Own && let ExprKind::Unary { op: UnOp::Move, operand } = &arg.kind {
            self.transfer(operand, ty, access, arg.pos);
        }
    }

    // 方法的 own self 和显式 move 必须交出同一个槽。临时值没有其他持有者。
    fn transfer(&mut self, operand: &Expr, ty: &Ty, access: Access, pos: Pos) {
        if access == Access::Value { return; }
        let target = self.target(peel(operand));
        if self.collection(ty) && !matches!(target, Some(Target::Local(id)) if self.owned_collections.contains(id)) {
            self.error(operand.pos, "只能移交整个自有集合槽；要复制请写 `.clone()`");
            return;
        }
        match target {
            Some(Target::Host(_)) =>
                self.error(pos, "不能用 `move` 拿走宿主的变量；要接管它，就包住接收它的那次调用"),
            Some(Target::Local(id)) if self.position_params.contains(id) || self.aliases.contains_key(id) =>
                self.error(pos, "不能移交借入的位置或别名"),
            Some(Target::Local(id)) => self.mark_moved(*id, pos),
            _ => self.error(pos, "只能移交整个自有槽"),
        }
    }

    fn mark_moved(&mut self, id: LocalId, pos: Pos) {
        let Some(local) = self.locals.get(&id) else { return; };
        if local.depth < self.loops.len() {
            self.error(pos, "循环里不能交出循环外面的值");
        }
        self.has_transfers = true;
        self.moved.insert(id);
        // 取得别名时记录的是最终根，移交后字段别名和再取的别名也不能使用。
        if !self.aliases.is_empty() {
            let root = format!("local:{}", id.0);
            for alias in self.aliases.keys() {
                if self.origins.get(alias).is_some_and(|paths| paths.iter().any(|path| path.first() == Some(&root))) {
                    self.moved.insert(*alias);
                }
            }
        }
    }

    fn intrinsic(&mut self, name: &str, args: &[Arg], pos: Pos) -> Ty {
        if INTRINSIC_TYPES.contains(&name) {
            return self.construct(name, args, pos);
        }
        match name {
            "snapshot" => {
                self.world(pos);
                if !args.is_empty() { self.error(pos, "`snapshot()` 不带参数"); }
                match self.res.symbols.iter().position(|s| s.module == "std.shell" && s.name == "WorldSnapshot") {
                    Some(index) => Ty::Record(SymId(index)),
                    None => self.bad(pos, "取快照需要标准库的 `std.shell`").0,
                }
            }
            "emit" => {
                self.mutates(pos, "发事件");
                if let [event] = args {
                    let ty = self.infer(&event.value).0;
                    if !matches!(self.shallow(&ty), Ty::Record(id) if self.flavor(id) == Some(&Record::Event)) {
                        self.error(pos, "`emit` 的参数应当是一个事件");
                    }
                } else { self.error(pos, "需要一个事件"); }
                Ty::Unit
            }
            "spawn" => {
                self.mutates(pos, "生成实体");
                for arg in args {
                    let ty = self.infer(&arg.value).0;
                    let ok = matches!(self.shallow(&ty), Ty::Record(id) if self.flavor(id) == Some(&Record::Component));
                    if !ok && self.shallow(&ty) != Ty::Error {
                        self.error(arg.value.pos, "`spawn` 的参数应当是组件");
                    }
                }
                Ty::Entity
            }
            "destroy" => {
                self.mutates(pos, "销毁实体");
                match args {
                    [entity] => self.check(&entity.value, &Ty::Entity),
                    _ => self.error(pos, "`destroy` 要一个实体"),
                }
                Ty::Unit
            }
            // `schedule(动作(…), frames: n)`：动作连同已经求好的参数留到以后执行。
            "schedule" => {
                self.mutates(pos, "安排动作");
                match args {
                    [action, Arg { label: Some(label), value: frames }] if label == "frames" => {
                        self.infer(&action.value);
                        if !self.queue_call(&action.value, RoutineKind::Action) {
                            self.error(action.value.pos, "这里应当是对一个动作的调用");
                        }
                        let ty = self.infer(frames).0;
                        if !self.integer(&ty) {
                            self.error(frames.pos, "帧数应当是整数");
                        }
                    }
                    _ => self.error(pos, "写法是 `schedule(动作(…), frames: 帧数)`"),
                }
                Ty::Unit
            }
            _ => self.bad(pos, format!("`{name}` 只能用在 `for … in` 的右边")).0,
        }
    }

    /// 类型名作被调者：构造一个空集合，或者把一个数转成另一种数。
    fn construct(&mut self, name: &str, args: &[Arg], pos: Pos) -> Ty {
        let var = |c: &mut Self| Box::new(c.fresh(Kind::Any, pos));
        let ty = match name {
            "Map" => Ty::Map(var(self), var(self)),
            "OrderedMap" => Ty::OrderedMap(var(self), var(self)),
            "Set" => Ty::Set(var(self)),
            "f32" => Ty::F32,
            "f64" => Ty::F64,
            "fix" => Ty::Fix,
            "bool" | "Text" | "Entity" | "Id" | "Wrap" | "Sat" | "Array" => {
                return self.bad(pos, format!("`{name}` 不能这样构造")).0;
            }
            _ => Ty::Int { bits: name[1..].parse().unwrap(), signed: name.starts_with('i') },
        };
        let collection = matches!(ty, Ty::Map(..) | Ty::OrderedMap(..) | Ty::Set(_));
        match args {
            [] if collection => {}
            [number] if !collection => {
                let from = self.infer(&number.value).0;
                if !self.numeric(&from) {
                    self.error(number.value.pos, format!("`{}` 不能转成 `{name}`", self.show(&from)));
                }
            }
            _ if collection => self.error(pos, format!("`{name}()` 不带参数")),
            _ => self.error(pos, format!("`{name}(…)` 要一个数")),
        }
        ty
    }

    /// `next(…)`：进入被包住的那部分。实参与节点收到的东西一一对应。
    fn next(&mut self, call: &Expr, args: &[Arg]) -> Ty {
        let pos = call.pos;
        let Some(interface) = self.patch.clone().filter(|interface| interface.has_next) else {
            return self.bad(pos, "`next` 只能用在 `around` 里").0;
        };
        if args.len() != interface.params.len() {
            self.error(pos, format!("`next` 需要 {} 个参数，这里给了 {} 个", interface.params.len(), args.len()));
        }
        let mut places = vec![];
        let mut slots = Vec::with_capacity(args.len());
        let mut positional = 0;
        let mut given = vec![false; interface.params.len()];
        for arg in args {
            let index = match &arg.label {
                Some(label) => interface.names.iter().position(|name| name == label),
                None => {
                    positional += 1;
                    Some(positional - 1).filter(|&index| index < interface.params.len())
                }
            };
            let Some(index) = index else {
                self.arg(&arg.value);
                self.error(arg.value.pos, "`next` 多出参数，或者下游没有这个名字的参数");
                continue;
            };
            if given[index] {
                self.error(arg.value.pos, "`next` 给同一个下游参数传了两次值");
            }
            given[index] = true;
            slots.push(index);
            let (want, mode) = &interface.params[index];
            let (ty, access) = self.argument(&arg.value, *mode, want, borrows_callback(want));
            self.pass(*mode, &arg.value, &ty, access, want);
            if interface.retained_inputs.contains(&index) && self.borrowed_argument(&arg.value, &interface.ready) {
                self.error(arg.value.pos, if interface.queued {
                    "不能通过 `next` 将不逃逸的函数值交给排队工作"
                } else {
                    "不能通过 `next` 将不逃逸的函数值交给泛型形参"
                });
            }
            if *mode == Mode::Inout {
                places.extend(place_path(&arg.value).map(|path| (path, arg.value.pos)));
            }
        }
        self.disjoint(&places, args, None);
        self.next_slots.insert((self.file, call.id), slots);
        interface.result
    }
}

// ---- 匹配覆盖了哪些情况 ----

/// 模式的骨架：只留下和"覆盖了哪些情况"有关的部分。
#[derive(Clone, PartialEq)]
enum Pat {
    Any,
    Make(Ctor, Vec<Pat>),
}

/// 一个值可能的构成方式。
#[derive(Clone, PartialEq)]
enum Ctor {
    Variant(Name),
    Bool(bool),
    None,
    /// 可选值里有东西。没有专门的模式写法，只会由通配的模式覆盖。
    Some,
    Tuple,
    /// 数、文本这类取值无穷的字面量。
    Literal(String),
}

impl<'a> Checker<'a> {
    fn pat(&self, pattern: &Pattern) -> Pat {
        match pattern {
            Pattern::Wildcard | Pattern::Bind(_) => Pat::Any,
            Pattern::Tuple(items) => Pat::Make(Ctor::Tuple, items.iter().map(|item| self.pat(item)).collect()),
            Pattern::Variant { name, args, .. } => {
                Pat::Make(Ctor::Variant(name.last().unwrap().clone()), args.iter().map(|arg| self.pat(arg)).collect())
            }
            Pattern::Literal(literal) => match &literal.kind {
                ExprKind::Bool(value) => Pat::Make(Ctor::Bool(*value), vec![]),
                ExprKind::None => Pat::Make(Ctor::None, vec![]),
                other => Pat::Make(Ctor::Literal(format!("{other:?}")), vec![]),
            },
        }
    }

    /// 一个类型的值有哪几种构成方式，各带什么。取值无穷的类型返回 `None`。
    fn ctors(&self, ty: &Ty) -> Option<Vec<(Ctor, Vec<Ty>)>> {
        match self.shallow(ty) {
            Ty::Bool => Some(vec![(Ctor::Bool(true), vec![]), (Ctor::Bool(false), vec![])]),
            Ty::Optional(inner) => Some(vec![(Ctor::None, vec![]), (Ctor::Some, vec![*inner])]),
            Ty::Tuple(items) => Some(vec![(Ctor::Tuple, items)]),
            // 模组加的变体带着回退，匹配不必写出它们。
            Ty::Enum(id) => Some(
                self.sigs.variants[&id]
                    .iter()
                    .filter(|v| self.extended || v.added_by.is_none())
                    .map(|v| (Ctor::Variant(v.name.clone()), v.payload.clone()))
                    .collect(),
            ),
            _ => None,
        }
    }

    fn payload_of(&self, ctor: &Ctor, ty: &Ty) -> Vec<Ty> {
        match (ctor, self.shallow(ty)) {
            (Ctor::Variant(name), Ty::Enum(id)) => self.payload(id, name),
            (Ctor::Tuple, Ty::Tuple(items)) => items,
            (Ctor::Some, Ty::Optional(inner)) => vec![*inner],
            _ => vec![],
        }
    }

    /// 有没有一个值，`rows` 里的每一行都对不上，而 `row` 对得上。
    /// 匹配穷尽，就是"通配的一行"不再有用；一个分支走得到，就是它相对前面的分支有用。
    fn useful(&self, rows: &[Vec<Pat>], row: &[Pat], types: &[Ty]) -> bool {
        let Some((head, rest)) = row.split_first() else { return rows.is_empty() };
        let (ty, rest_types) = (&types[0], &types[1..]);
        let narrow = |ctor: &Ctor, fields: &[Ty]| -> bool {
            let narrowed: Vec<Vec<Pat>> = rows.iter().filter_map(|r| specialize(r, ctor, fields.len())).collect();
            let row = specialize(row, ctor, fields.len()).unwrap();
            self.useful(&narrowed, &row, &[fields, rest_types].concat())
        };
        match head {
            Pat::Make(ctor, _) => narrow(ctor, &self.payload_of(ctor, ty)),
            Pat::Any => {
                let seen = |ctor: &Ctor| rows.iter().any(|r| matches!(&r[0], Pat::Make(c, _) if c == ctor));
                match self.ctors(ty) {
                    // 每种构成方式都有人写了：逐个看下去。
                    Some(all) if all.iter().all(|(ctor, _)| seen(ctor)) => all.iter().any(|(ctor, fields)| narrow(ctor, fields)),
                    // 有没人写的构成方式：只有通配的那些行还挡得住。
                    _ => {
                        let wild: Vec<Vec<Pat>> =
                            rows.iter().filter(|r| r[0] == Pat::Any).map(|r| r[1..].to_vec()).collect();
                        self.useful(&wild, rest, rest_types)
                    }
                }
            }
        }
    }
}

/// 假定第一个位置是 `ctor` 构成的，把一行展开成它里面的各项加上其余的。对不上则没有这一行。
fn specialize(row: &[Pat], ctor: &Ctor, arity: usize) -> Option<Vec<Pat>> {
    let inner = match &row[0] {
        Pat::Any => vec![Pat::Any; arity],
        Pat::Make(c, args) if c == ctor => args.clone(),
        Pat::Make(..) => return None,
    };
    Some([inner.as_slice(), &row[1..]].concat())
}

/// 一定对得上的模式：普通的 `let` 只能用这种。
fn irrefutable(pattern: &Pattern) -> bool {
    match pattern {
        Pattern::Wildcard | Pattern::Bind(_) => true,
        Pattern::Tuple(items) => items.iter().all(irrefutable),
        Pattern::Literal(_) | Pattern::Variant { .. } => false,
    }
}

// ---- 补丁 ----

impl<'a> Checker<'a> {
    fn file_patch(&mut self, index: usize, target: SymId) {
        let decl = &self.program.files[self.file].1.decls[index];
        let DeclKind::Patch(patch) = &decl.kind else { unreachable!() };
        if let Some(when) = &patch.when {
            self.result = Ty::Unit;
            let from = self.vars.len();
            self.check(when, &Ty::Bool);
            self.settle(from);
        }
        let named = self.res.selectors.get(&(self.file, index));
        let structural = self.res.structural_selectors.get(&(self.file, index));
        let Some(interface) = self.interface(target, &patch.site, named, structural, decl.pos) else { return };
        let patch_sym = self.res.decl_syms[&(self.file, index)];
        self.bindings.push(Binding {
            patch: patch_sym,
            target,
            node: interface.node,
            whole: interface.whole,
            call: interface.call,
            binds: interface.binds,
            captures: interface.slots.clone(),
            params: interface.params.clone(),
            result: interface.result.clone(),
        });
        let host = self.res.symbols[target.0].file;
        let mut capture_access = Vec::new();
        if let Some(lambda) = interface.node.and_then(|node| self.res.lambda_sites.get(&(host, node))) {
            for capture in &self.res.lambda_captures[&(host, *lambda)] {
                let local = self.locals.get_mut(capture).unwrap();
                capture_access.push((*capture, std::mem::replace(&mut local.access, Access::Read)));
            }
        }
        for advice in &patch.advice {
            self.advice(advice, &interface, decl.pos);
            if let Advice::Around { body, linear, .. } = advice
                && (linear.is_some() || interface.binds)
                && !crate::linear::verify(body, |expr| self.target(expr) == Some(&Target::Next),
                    |expr| self.propagations.contains_key(&(self.file, expr.id)))
            {
                if let Some(pos) = linear {
                    self.error(*pos, "无法证明 `linear`：正常路径必须恰好进入下游一次，且不能再次进入");
                } else {
                    self.error(decl.pos, "不能证明每条正常路径恰好执行一次 `next()`；请改用 `at init 名字` 包住初值");
                }
            }
            if interface.statement && !interface.binds && let Advice::Around { body, .. } | Advice::Replace { body, .. } = advice
                && !matches!(&patch.when, Some(expr) if matches!(expr.kind, ExprKind::Bool(false)))
            {
                let mut entered = false;
                for stmt in &body.stmts {
                    if matches!(&stmt.kind, StmtKind::Expr(expr) if matches!(&expr.kind, ExprKind::Call { callee, .. } if self.target(callee) == Some(&Target::Next))) {
                        entered = true;
                        break;
                    }
                    let mut exits = false;
                    crate::walk::stmt(stmt, &mut |inner| exits |= matches!(inner.kind, StmtKind::Return(_)), &mut |_| {});
                    if exits { break; }
                }
                if !entered { self.skippable.insert((self.res.symbols[target.0].file, interface.node.unwrap())); }
            }
        }
        for (capture, access) in capture_access {
            self.locals.get_mut(&capture).unwrap().access = access;
        }
    }

    /// 找到选择器选中的节点，读出它的接口。
    fn interface(&mut self, target: SymId, site: &Site, named: Option<&Selector>, structural: Option<&HashMap<String, Selector>>, pos: Pos) -> Option<Interface> {
        let symbol = &self.res.symbols[target.0];
        let host = symbol.file;
        let program = self.program;
        let decl = &program.files[host].1.decls[symbol.decl];
        let sigs = self.sigs;
        let res = self.res;

        let base = Interface {
            node: None,
            whole: false,
            call: false,
            params: vec![],
            names: vec![],
            result: Ty::Unit,
            slots: vec![],
            queued: false,
            retained_inputs: vec![],
            ready: vec![],
            matched: None,
            has_next: false,
            may_return: true,
            statement: false,
            binds: false,
        };
        if matches!(site, Site::Boundary | Site::Clause(_)) {
            if matches!(site, Site::Clause(_)) && !matches!(decl.kind, DeclKind::Patch(_)) {
                self.error(pos, "子句入口只能选择已有的通知");
                return None;
            }
            return Some(match &decl.kind {
                DeclKind::Patch(patch) => {
                    let ordinal = if let Site::Clause(ordinal) = site { *ordinal } else { 0 };
                    let Some(advice) = patch.advice.get(ordinal) else {
                        self.error(pos, "目标通知不存在");
                        return None;
                    };
                    let Some(body) = advice.body() else {
                        self.error(pos, "数值调整没有独立通知体，请直接修订调整量");
                        return None;
                    };
                    let parent = self.bindings.iter().find(|binding| binding.patch == target)?;
                    let result = if matches!(advice, Advice::Before(_) | Advice::After { .. }) {
                        Ty::Unit
                    } else { parent.result.clone() };
                    Interface {
                        node: Some(body.id),
                        whole: true,
                        result,
                        slots: res.visible[&(host, body.id)].clone(),
                        ..base
                    }
                }
                DeclKind::Routine(routine) => {
                    let sig = &sigs.routines[&target];
                    let slots = routine.params.iter().map(|p| (p.binder.name.clone(), res.binders[&(host, p.binder.id)]));
                    Interface {
                        params: sig.params.iter().map(|p| (p.ty.clone(), p.mode)).collect(),
                        names: sig.params.iter().map(|p| p.name.clone()).collect(),
                        result: sig.result.clone(),
                        slots: slots.collect(),
                        ..base
                    }
                }
                DeclKind::Const { .. } => Interface { result: sigs.consts[&target].clone(), ..base },
                DeclKind::State { .. } => Interface { result: sigs.states[&target].clone(), ..base },
                DeclKind::Generate { .. } => base,
                _ => {
                    self.error(pos, "这种声明目前还不能打补丁");
                    return None;
                }
            });
        }

        // 候选节点：(节点, 查可见变量用的节点, 是不是整个表达式)。
        // 语句和表达式两个回调都要往里记，所以放在 RefCell 里。
        let hits: std::cell::RefCell<Vec<(&Expr, NodeId, bool)>> = Default::default();
        let mut statement = None;
        let mut on_stmt = |stmt: &'a Stmt| {
            if matches!(site, Site::Anchor { name, .. } if stmt.label.as_ref() == Some(name)) {
                statement = Some(stmt);
            }
            if let (Site::Init { local }, StmtKind::Let { pattern: Pattern::Bind(binder), value: Some(value), .. }) =
                (site, &stmt.kind)
                && &binder.name == local
            {
                hits.borrow_mut().push((value, stmt.id, true));
            }
        };
        let mut on_expr = |expr: &'a Expr| match (site, &expr.kind) {
            (Site::Node { id, whole }, _) if *id == expr.id => hits.borrow_mut().push((expr, expr.id, *whole)),
            (Site::Anchor { name, whole }, ExprKind::Labeled { label, inner }) if name == label => {
                hits.borrow_mut().push((inner, expr.id, *whole));
            }
            (Site::Call { .. }, ExprKind::Call { .. }) | (Site::Match { .. }, ExprKind::Match { .. }) => {
                hits.borrow_mut().push((expr, expr.id, false));
            }
            _ => {}
        };
        match &decl.kind {
            DeclKind::Routine(routine) => {
                // 省略实参时才在调用处求值。选择器仍在声明内绑定一次，
                // 默认表达式的环境只含前面的形参。
                for default in routine.params.iter().filter_map(|p| p.default.as_ref()) {
                    crate::walk::expr(default, &mut on_stmt, &mut on_expr);
                }
                if let Some(body) = &routine.body {
                    crate::walk::block(body, &mut on_stmt, &mut on_expr);
                }
            }
            DeclKind::Patch(patch) => {
                for body in patch.advice.iter().filter_map(Advice::body) {
                    crate::walk::block(body, &mut on_stmt, &mut on_expr);
                }
                if let Some(when) = &patch.when {
                    crate::walk::expr(when, &mut on_stmt, &mut on_expr);
                }
            },
            DeclKind::Generate { body, .. } => crate::walk::block(body, &mut on_stmt, &mut on_expr),
            DeclKind::Extend { .. } | DeclKind::Enum { .. } => if let Some(expr) = symbol.fallback(program) {
                crate::walk::expr(expr, &mut on_stmt, &mut on_expr);
            },
            DeclKind::Const { value, .. } | DeclKind::State { value: Some(value), .. } => crate::walk::expr(value, &mut on_stmt, &mut on_expr),
            _ => {}
        }
        if let Some(stmt) = statement {
            return Some(Interface {
                node: Some(stmt.id),
                whole: true,
                slots: res.visible[&(host, stmt.id)].clone(),
                statement: true,
                binds: matches!(stmt.kind, StmtKind::Let { .. } | StmtKind::Alias { .. }),
                ..base
            });
        }
        let mut hits = hits.into_inner();
        // `at call f`：调的是 f。`at match E`：被匹配的值是 E。
        hits.retain(|(expr, _, _)| match (site, &expr.kind) {
            (Site::Call { .. }, _) => self.calls.get(&(host, expr.id)).is_some_and(|plan| match named {
                Some(Selector::Decl(target)) => plan.target == *target,
                Some(Selector::InterfaceMethod(iface, name)) => plan.method.as_ref().is_some_and(|(owner, method, _)| owner == iface && method == name),
                None => false,
            }),
            (Site::Match { .. }, ExprKind::Match { scrutinee, .. }) => {
                let subject = self.types.get(&(host, scrutinee.id)).map(|ty| self.resolve(ty));
                matches!(named, Some(Selector::Decl(target)) if subject == Some(Ty::Enum(*target)))
            }
            _ => true,
        });

        let found = hits.len();
        let nth = match site {
            Site::Call { nth, .. } => *nth,
            _ => None,
        };
        let enum_id = |subject: &Expr| match self.types.get(&(host, subject.id)).map(|ty| self.resolve(ty)) {
            Some(Ty::Enum(id)) => Some(id),
            _ => None,
        };
        let tree = || {
            let mut nodes = crate::selector::tree(decl, symbol.fallback(program), &|subject| {
                enum_id(subject).map_or_else(|| "_".into(), |id| res.symbols[id.0].name.clone())
            });
            crate::selector::identify(&mut nodes, &|expr| match &expr.kind {
                ExprKind::Call { .. } => self.calls.get(&(host, expr.id)).map(|plan| match &plan.method {
                    Some((owner, method, _)) => Selector::InterfaceMethod(*owner, method.clone()),
                    None => Selector::Decl(plan.target),
                }),
                ExprKind::Match { scrutinee, .. } => enum_id(scrutinee).map(Selector::Decl),
                _ => None,
            });
            nodes
        };
        let (expr, at, whole) = if matches!(site, Site::Structure(_) | Site::Position(_))
            || found == 0 && matches!(site, Site::Node { whole: true, .. }) {
            let tree = tree();
            let empty = HashMap::new();
            let mut candidates = crate::selector::select(&tree, site, structural.unwrap_or(&empty));
            if matches!(site, Site::Position(_)) {
                candidates.retain(|(node, _)| node.stmt.is_some() || node.block.is_some()
                    || node.expr.is_some_and(|expr| self.types.contains_key(&(host, expr.id))));
            }
            if candidates.len() != 1 {
                let paths = candidates.iter().map(|(_, path)| path.as_str()).collect::<Vec<_>>().join("；");
                let summary = format!("选择器应当恰好选中一处，实际选中 {} 处", candidates.len());
                self.error(pos, if paths.is_empty() { summary } else { format!("{summary}：{paths}") });
                return None;
            }
            let (node, path) = &candidates[0];
            if let Some(block) = node.block {
                let Some(ty) = self.types.get(&(host, block.id)).map(|ty| self.resolve(ty)) else {
                    self.error(pos, format!("路径 `{path}` 没有可织入的块"));
                    return None;
                };
                return Some(Interface {
                    node: Some(block.id),
                    whole: true,
                    slots: res.visible[&(host, block.id)].clone(),
                    result: if ty == Ty::Never { Ty::Unit } else { ty.clone() },
                    statement: ty == Ty::Never,
                    ..base
                });
            }
            if let Some(stmt) = node.stmt {
                return Some(Interface {
                    node: Some(stmt.id),
                    whole: true,
                    slots: res.visible[&(host, stmt.id)].clone(),
                    statement: true,
                    binds: matches!(stmt.kind, StmtKind::Let { .. } | StmtKind::Alias { .. }),
                    ..base
                });
            }
            let Some(expr) = node.expr else {
                self.error(pos, format!("路径 `{path}` 不是可打补丁的值节点，请继续选择其子节点"));
                return None;
            };
            if !self.types.contains_key(&(host, expr.id)) {
                self.error(pos, format!("路径 `{path}` 没有可织入的值"));
                return None;
            }
            (expr, expr.id, node.name == "when" || node.name.starts_with("init "))
        } else {
            match nth {
                Some(n) if n >= 1 && n as usize <= found => hits.swap_remove(n as usize - 1),
                None if found == 1 => hits.pop().unwrap(),
                _ => {
                    let paths = crate::selector::paths(&tree(), &hits.iter().map(|(expr, _, _)| expr.id).collect::<Vec<_>>());
                    let summary = match nth {
                        Some(n) => format!("要第 {n} 处，但只有 {found} 处"),
                        None => format!("选择器应当恰好选中一处，实际选中 {found} 处"),
                    };
                    self.error(pos, if paths.is_empty() { summary } else { format!("{summary}：{paths}") });
                    return None;
                }
            }
        };

        // 源码中的编号也可能指向直接调用的被调者名等无独立求值步骤的节点。
        if matches!(site, Site::Node { .. }) && !self.types.contains_key(&(host, expr.id)) {
            self.error(pos, format!("节点 {} 没有可织入的值", expr.id.0));
            return None;
        }

        // 节点收到什么：一次调用（不是取整个表达式时）收到被调函数的各个参数；其余什么也不收。
        let mut retained_inputs = vec![];
        let mut parameter = |index: usize, ty: &Ty, mode, borrow: bool| {
            let ty = self.resolve(ty);
            if !borrow && matches!(ty, Ty::Function { escaping: false, .. }) {
                retained_inputs.push(index);
            }
            (ty, mode)
        };
        let call = if whole {
            None
        } else if let Some(plan) = self.calls.get(&(host, expr.id)) {
            let signature = match &plan.method {
                Some((iface, name, _)) =>
                    &self.sigs.interfaces[iface].iter().find(|(method, _)| method == name).unwrap().1,
                None => &self.sigs.routines[&plan.target],
            };
            Some(plan.slots.iter().zip(&signature.params).enumerate().map(|(i, (slot, decl))|
                parameter(i, &slot.ty, slot.mode, !plan.queued && borrows_callback(&decl.ty))).collect())
        } else if let ExprKind::Call { callee, .. } = &expr.kind
            && let Some(Ty::Function { params, .. }) = self.types.get(&(host, callee.id)).map(|ty| self.shallow(ty)) {
            Some(params.iter().enumerate().map(|(i, (mode, ty))|
                parameter(i, ty, *mode, borrows_callback(ty))).collect())
        } else {
            None
        };
        let matched = match &expr.kind {
            ExprKind::Match { scrutinee, arms } => self.types.get(&(host, scrutinee.id)).map(|ty| {
                (self.resolve(ty), arms.iter().map(|arm| vec![self.pat(&arm.pattern)]).collect())
            }),
            _ => None,
        };
        // 补丁交回的是一个值。节点原本是个被写入或被取位置的东西时，值顶替不了它。
        if self.placed.contains(&(host, expr.id)) && call.is_none() {
            self.error(pos, "选中的是一个位置，目前只能给产生值的节点打补丁");
            return None;
        }
        let queued = self.calls.get(&(host, expr.id)).is_some_and(|plan| plan.queued);
        Some(Interface {
            node: Some(expr.id),
            // next、构造器和内建运算虽然写成调用，只有整式这个可选位置。
            whole: call.is_none(),
            call: call.is_some(),
            params: call.unwrap_or_default(),
            names: self.calls.get(&(host, expr.id)).filter(|_| !whole).map(|p| p.names.clone()).unwrap_or_default(),
            queued,
            retained_inputs,
            // 任务和动作完成时的返回值属于后续工作。
            result: if queued {
                Ty::Unit
            } else { self.types.get(&(host, expr.id)).map_or(Ty::Error, |ty| self.resolve(ty)) },
            slots: res.visible.get(&(host, at)).cloned().unwrap_or_default(),
            matched,
            ..base
        })
    }

    fn advice(&mut self, advice: &Advice, interface: &Interface, pos: Pos) {
        if interface.statement && !matches!(advice, Advice::Before(_) | Advice::After { result: None, .. }
            | Advice::Around { result: None, .. } | Advice::Replace { .. })
        {
            self.error(pos, "语句不交出值，只能使用不绑定结果的 `before`、`after`、`around` 或 `replace`");
            return;
        }
        if interface.binds && matches!(advice, Advice::Replace { .. }) {
            self.error(pos, "绑定整句不能使用 `replace`");
            return;
        }
        let from = self.vars.len();
        let result = interface.result.clone();
        let exits = !matches!(advice, Advice::Before(_) | Advice::After { .. });
        self.patch = Some(Interface {
            has_next: matches!(advice, Advice::Around { .. }),
            may_return: exits,
            ..interface.clone()
        });
        self.result = if exits { result.clone() } else { Ty::Unit };
        self.loops.clear();

        let bind_params = |c: &mut Self, binders: &[Binder]| {
            if binders.len() != interface.params.len() {
                c.error(pos, format!("被包的节点收到 {} 个参数，这里写了 {} 个", interface.params.len(), binders.len()));
            }
            for (i, (binder, (ty, mode))) in binders.iter().zip(&interface.params).enumerate() {
                c.declare(binder, ty.clone(), access_of(*mode));
                let local = c.res.binders[&(c.file, binder.id)];
                if interface.retained_inputs.contains(&i) {
                    c.patch.as_mut().unwrap().ready.push(local);
                }
                if matches!(mode, Mode::Ref | Mode::Inout) { c.position_params.insert(local); }
                if *mode == Mode::Own { c.owned_collections.insert(local); }
            }
        };
        match advice {
            Advice::Around { params, result: declared, body, .. } => {
                bind_params(self, params);
                if let Some(declared) = declared {
                    let declared = self.lower(declared, pos);
                    self.same(&declared, &result, pos);
                }
                self.body_gives(body, &result, pos);
            }
            Advice::Replace { params, body } => {
                bind_params(self, params);
                self.body_gives(body, &result, pos);
            }
            Advice::Before(body) => {
                self.block(body);
            }
            Advice::After { result: binder, body } => {
                if let Some(binder) = binder {
                    self.declare(binder, result, Access::Read);
                }
                self.block(body);
            }
            Advice::Map { result: binder, body } => {
                self.declare(binder, result.clone(), Access::Read);
                self.body_gives(body, &result, pos);
            }
            Advice::Case { pattern, body } => match &interface.matched {
                Some((subject, arms)) => {
                    self.pattern(pattern, &Item::Leaf(subject.clone(), Access::Read), pos);
                    // 原有的分支先比；加的分支只接得到它们没接住的情况，比如模组加的变体。
                    self.extended = true;
                    if !self.useful(arms, &[self.pat(pattern)], std::slice::from_ref(subject)) {
                        self.error(pos, "这个分支永远走不到：原有的分支已经覆盖了它");
                    }
                    self.extended = false;
                    self.body_gives(body, &result, pos);
                }
                None => self.error(pos, "`case` 只能加在一个匹配上"),
            },
            Advice::Adjust { amount, .. } => {
                if !self.numeric(&result) {
                    self.error(pos, format!("这类修改只能用在数值上，这里是 `{}`", self.show(&result)));
                }
                // 这类修改的结果与模组的先后无关，所以量不能依赖运行时的状态。
                if !self.constant(amount) {
                    self.error(amount.pos, "这里的量应当是常量：字面量、常量的名字，以及它们的算术");
                }
                self.check(amount, &result);
            }
        }
        self.settle(from);
        match advice {
            Advice::Before(body) | Advice::After { body, .. } | Advice::Map { body, .. }
            | Advice::Around { body, .. } | Advice::Replace { body, .. } | Advice::Case { body, .. } => {
                self.host_writes.insert((self.file, body.id), std::mem::take(&mut self.advice_writes));
            }
            Advice::Adjust { .. } => (),
        }
        self.patch = None;
    }

    fn constant(&self, expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::Int(_) | ExprKind::Decimal(_) => true,
            ExprKind::Name(_) | ExprKind::Field { .. } => {
                matches!(self.target(expr), Some(Target::Sym(id)) if self.kind(*id) == SymKind::Const)
            }
            ExprKind::Unary { op: UnOp::Neg, operand } => self.constant(operand),
            ExprKind::Binary { op, left, right } => {
                matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div) && self.constant(left) && self.constant(right)
            }
            _ => false,
        }
    }
}

fn access_of(mode: Mode) -> Access {
    match mode {
        Mode::Value | Mode::Ref => Access::Read,
        Mode::Inout | Mode::Own => Access::Write,
    }
}

fn item_type(item: &Item) -> Ty {
    match item {
        Item::Leaf(ty, _) => ty.clone(),
        Item::Row(items) => Ty::Tuple(items.iter().map(item_type).collect()),
    }
}


pub(crate) fn overlaps(a: &[String], b: &[String]) -> bool {
    a.iter().zip(b).all(|(left, right)| left == right || left == "index:*" || right == "index:*")
}

pub(crate) fn saves_element(module: &str, name: &str) -> bool {
    module == "std.core" && matches!(name, "Array.push" | "Set.insert")
}

/// 去掉 `#名`：标记不改变被标记的是什么。
pub(crate) fn peel(expr: &Expr) -> &Expr {
    match &expr.kind {
        ExprKind::Labeled { inner, .. } => peel(inner),
        _ => expr,
    }
}

/// 一个实参指向的位置，写成从根开始的名字路径。只认变量和字段；
/// 下标要到运行时才知道是不是同一个，这里不判断。
fn place_path(arg: &Expr) -> Option<Vec<String>> {
    match &peel(arg).kind {
        ExprKind::Unary { op: UnOp::Place, operand } => place_path(operand),
        ExprKind::Name(name) => Some(vec![name.clone()]),
        ExprKind::Field { base, name } => {
            let mut path = place_path(base)?;
            path.push(name.clone());
            Some(path)
        }
        _ => None,
    }
}

/// 把签名里的类型参数换成这次调用的待定类型。
pub(crate) fn source_terms(res: &Resolution, ty: &Ty) -> Option<Vec<(crate::core::Ty, Ty)>> {
    fn add(res: &Resolution, ty: &Ty, out: &mut Vec<(crate::core::Ty, Ty)>) -> Option<()> {
        match ty {
            Ty::Error | Ty::Var(_) => return None,
            Ty::Array(inner) | Ty::Optional(inner) | Ty::Set(inner) | Ty::Wrap(inner) | Ty::Sat(inner)
            | Ty::Range(inner) | Ty::Associated(inner, ..) | Ty::NumericConst(inner, _) => add(res, inner, out)?,
            Ty::Map(left, right) | Ty::OrderedMap(left, right) | Ty::FixedArray(left, right) => {
                add(res, left, out)?; add(res, right, out)?;
            }
            Ty::Tuple(items) => for item in items { add(res, item, out)?; },
            Ty::Function { params, result, .. } => {
                for (_, param) in params { add(res, param, out)?; }
                add(res, result, out)?;
            }
            _ => (),
        }
        out.push((crate::emit::core_type(res, ty), ty.clone()));
        Some(())
    }
    let mut terms = vec![];
    add(res, ty, &mut terms)?;
    terms.reverse();
    Some(terms)
}

pub(crate) fn instantiate(ty: &Ty, generics: &[(Name, Ty)]) -> Ty {
    let re = |inner: &Ty| Box::new(instantiate(inner, generics));
    match ty {
        Ty::Param(name) => generics.iter().find(|(g, _)| g == name).map_or(ty.clone(), |(_, var)| var.clone()),
        Ty::Associated(owner, iface, name) => Ty::Associated(re(owner), *iface, name.clone()),
        Ty::Wrap(t) => Ty::Wrap(re(t)),
        Ty::Sat(t) => Ty::Sat(re(t)),
        Ty::Array(t) => Ty::Array(re(t)),
        Ty::FixedArray(t, n) => Ty::FixedArray(re(t), re(n)),
        Ty::Optional(t) => Ty::Optional(re(t)),
        Ty::Set(t) => Ty::Set(re(t)),
        Ty::Range(t) => Ty::Range(re(t)),
        Ty::Map(k, v) => Ty::Map(re(k), re(v)),
        Ty::OrderedMap(k, v) => Ty::OrderedMap(re(k), re(v)),
        Ty::Tuple(items) => Ty::Tuple(items.iter().map(|item| instantiate(item, generics)).collect()),
        Ty::Function { params, result, sim, escaping } => Ty::Function {
            params: params.iter().map(|(mode, ty)| (*mode, instantiate(ty, generics))).collect(),
            result: re(result), sim: *sim, escaping: *escaping,
        },
        other => other.clone(),
    }
}
