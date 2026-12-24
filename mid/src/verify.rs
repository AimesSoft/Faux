//! 校验 SSA 结构、类型、位点、帧状态和指令依赖的事实。
//!
//! 单个函数通过结构校验后，从最终优化形重算事实和凭据。凡是承载执行形槽的地方，平铺值按叶
//! 展开，和型是分支编号加载荷宽度个裸字。错误连同所在函数和位置一起报出。

mod debit;
mod facts;
mod range;

use crate::effects::{Family, effect, term_effect};
use crate::ir::*;
use crate::usage::{Usage, control, usage};
use faux_exec::{
    abi::{Id, Layout, Names, Ty},
    check::fits,
    ir::Op as ExecOp,
    number::{Number, Overflow},
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// 出错的地方。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spot {
    /// 函数头：区域头与整个函数。
    Head,
    /// 内联帧表的一项。
    Frame(FrameId),
    /// 块头与块参数。
    Block(BlockId),
    /// 块里的一条普通指令，从 0 数。
    Inst(BlockId, usize),
    /// 块的终结指令。
    End(BlockId),
}

/// 一处校验错误。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub function: Id,
    pub spot: Spot,
    pub message: String,
}

impl fmt::Display for Spot {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Head => out.write_str("函数头"),
            Self::Frame(frame) => write!(out, "内联帧 {frame}"),
            Self::Block(block) => write!(out, "块 {block}"),
            Self::Inst(block, index) => write!(out, "块 {block} 第 {index} 条指令"),
            Self::End(block) => write!(out, "块 {block} 的终结指令"),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            out,
            "函数 {} {}：{}",
            self.function, self.spot, self.message
        )
    }
}

/// 校验整个模块；有错时按函数名、块、指令的顺序报出全部错误。
pub fn verify(module: &Module) -> Result<(), Vec<Error>> {
    check_module(module, true)
}

/// 只校验结构，用于还没有建立事实的中间形或单独核对结构的样例。
pub fn verify_structure(module: &Module) -> Result<(), Vec<Error>> {
    check_module(module, false)
}

fn check_module(module: &Module, facts: bool) -> Result<(), Vec<Error>> {
    let functions: Vec<_> = module.functions.iter().collect();
    let errors: Vec<Error> = crate::parallel::map(module, &functions, |(name, function)| {
        check_function(module, name, function, facts)
    })
    .into_iter()
    .flatten()
    .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// 只校验一个函数（连同它的事实）；各遍试做一次变换后用它决定留不留。
pub fn verify_function(module: &Module, name: &Id) -> Result<(), Vec<Error>> {
    verify_candidate(module, name, &module.functions[name])
}

/// 校验 `function` 能否顶替模块里的函数 `name`；模块本身不动。
pub(crate) fn verify_candidate(
    module: &Module,
    name: &Id,
    function: &Function,
) -> Result<(), Vec<Error>> {
    let errors = check_function(module, name, function, true);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn check_function(module: &Module, name: &Id, function: &Function, facts: bool) -> Vec<Error> {
    let mut errors = vec![];
    let valid = Func::new(module, name, function, &mut errors).run(facts);
    if valid && crate::meter::is_localized(function) {
        errors.extend(crate::meter::verify_function(name, function));
    }
    errors
}

/// 一个没有账本观察者、算得出计费上界的循环：循环头、循环体各块、一次进入里三类计费次数的上界
/// （全部、强制加已归属、沿袭入口）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeteredLoop {
    pub header: BlockId,
    pub blocks: BTreeSet<BlockId>,
    pub bound: [u64; 3],
}

/// 一条「下标对长度」的检查：所在块与块内位置、长度值、下标在该处的区间。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexCheck {
    pub block: BlockId,
    pub index: usize,
    pub len: ValueId,
    pub low: i128,
    pub high: i128,
}

/// 循环版本化要用的事实，与校验器复核时用的是同一份分析：函数里最外层的可批量预检的循环，
/// 以及每条「下标对长度」检查处下标的区间。
pub fn loop_facts(module: &Module, name: &Id) -> (Vec<MeteredLoop>, Vec<IndexCheck>) {
    let mut errors = vec![];
    let function = &module.functions[name];
    let mut func = Func::new(module, name, function, &mut errors);
    if !func.prepare() {
        return (vec![], vec![]);
    }
    // 没有循环就没有可报告的东西，不必求事实。
    if !facts::loop_headers(&func).contains(&true) {
        return (vec![], vec![]);
    }
    let solution = facts::solve(&func);
    let id = |block: usize| function.blocks[block].id;
    let loops = debit::metered_loops(&func, &solution)
        .into_iter()
        .map(|found| MeteredLoop {
            header: id(found.header),
            blocks: found.body.into_iter().map(id).collect(),
            bound: found.bound,
        })
        .collect();
    let checks = facts::index_checks(&func, &solution)
        .into_iter()
        .map(|(block, index, len, range)| IndexCheck {
            block,
            index,
            len,
            low: range.lo,
            high: range.hi,
        })
        .collect();
    (loops, checks)
}

/// 逐函数收集检查的凭据：能由结构性恒真或同条件检查的支配证明的位点。
///
/// 事实传播与校验用的是同一份分析，删除检查不会建立另一套不一致的世界事实。
pub(crate) fn check_evidence(
    module: &Module,
    names: &BTreeSet<Id>,
) -> BTreeMap<(Id, BlockId, usize), Evidence> {
    let functions: Vec<_> = module
        .functions
        .iter()
        .filter(|(name, _)| names.contains(*name))
        .collect();
    crate::parallel::map(module, &functions, |(name, function)| {
        let mut errors = vec![];
        let mut func = Func::new(module, name, function, &mut errors);
        if !func.prepare() {
            return vec![];
        }
        facts::evidence(&func)
            .into_iter()
            .filter_map(|(spot, proof)| match spot {
                Spot::Inst(block, index) => Some((((*name).clone(), block, index), proof)),
                _ => None,
            })
            .collect()
    })
    .into_iter()
    .flatten()
    .collect()
}

type Check = Result<(), String>;

fn require(ok: bool, message: impl FnOnce() -> String) -> Check {
    if ok { Ok(()) } else { Err(message()) }
}

const BOOL: Type = Type::Word(Scalar::Bool);

fn number(ty: &Type) -> Option<Number> {
    match ty {
        Type::Word(Scalar::Number(number)) => Some(*number),
        _ => None,
    }
}
fn is_integer(ty: &Type) -> bool {
    matches!(number(ty), Some(Number::Integer { .. }))
}
fn is_float(ty: &Type) -> bool {
    matches!(number(ty), Some(Number::F32 | Number::F64))
}
fn is_i32(ty: &Type) -> bool {
    number(ty) == Some(Number::integer(32, true, Overflow::Check))
}
fn is_u64(ty: &Type) -> bool {
    matches!(
        number(ty),
        Some(Number::Integer {
            bits: 64,
            signed: false,
            ..
        })
    )
}
fn is_ledger(ty: &Type) -> bool {
    number(ty) == Some(Number::integer(64, false, Overflow::Check))
}
fn ledger_type() -> Type {
    Type::Word(Scalar::Number(Number::integer(64, false, Overflow::Check)))
}

/// 实参可以交给形参：类型相同，或可写位置交给只读形参。
fn assignable(actual: &Type, expected: &Type) -> bool {
    actual == expected
        || matches!((actual, expected),
            (Type::Place(Access::Inout, a), Type::Place(Access::ReadOnly, b)) if a == b)
}

/// 普通指令用到的值，按构造里出现的顺序。
pub fn op_uses(op: &Op) -> Vec<ValueId> {
    use Op::*;
    match op {
        Const(_) | Literal(..) | Charge(_) | ReadLedger | Resource(_) | Spawn | Snapshot | EnterInline(_)
        | LeaveInline(_) => vec![],
        FitI32(a)
        | NarrowI32(a)
        | BorrowRead(a)
        | Floor(a)
        | SinTurns(a)
        | Fconvert(a)
        | Valid(a)
        | CanTakeLocal(a)
        | Len(a)
        | Tag(a)
        | Load(a)
        | Pop(a)
        | Sort(a)
        | Clear(a)
        | TakeLocal(a)
        | Destroy(a)
        | Print(a)
        | Check(_, a)
        | IsCase(a, _)
        | Payload(a, ..)
        | Component(a, _)
        | Installed(a, _)
        | Alive(a)
        | ProjField(a, _)
        | ProjCase(a, _)
        | Detach(a, _) => vec![*a],
        Icmp(_, a, b)
        | Arith(_, _, a, b)
        | OvArith(_, a, b)
        | Min(a, b)
        | Max(a, b)
        | EqBits(a, b)
        | Fcmp(_, a, b)
        | TotalCmp(_, a, b)
        | Farith(_, a, b)
        | IndexInBounds(a, b, _)
        | HasKey(a, b)
        | ProjIndex(a, b)
        | ProjKey(a, b)
        | Erase(a, b)
        | Remove(a, b)
        | PanelText(a, b) => vec![*a, *b],
        Select(a, b, c) | Clamp(a, b, c) | MeterGuard(a, b, c) => vec![*a, *b, *c],
        WriteLedger(a, b) => vec![*a, *b],
        ChargeLocal(_, a, b) => vec![*a, *b],
        MeterGuardLocal(a, b, c, d, e) => vec![*a, *b, *c, *d, *e],
        DebitLocal(_, a, b, c) => vec![*a, *b, *c],
        Disjoint(values) | Local(values) | Emit(_, values) => values.clone(),
        PackOptional(values) => values.iter().flatten().copied().collect(),
        Assume(_, condition, evidence) => {
            let mut uses = vec![*condition];
            if let Evidence::Guard(guard) = evidence {
                uses.push(*guard);
            }
            uses
        }
        Store(a, values) | Push(a, values) | ArrayContains(a, values) | Attach(a, _, values) => {
            [*a].into_iter().chain(values.iter().copied()).collect()
        }
        Insert(a, b, values) | Put(a, b, values) | FillCell(a, b, values) => {
            [*a, *b].into_iter().chain(values.iter().copied()).collect()
        }
        Schedule { args, delay, .. } => args.values().flatten().copied().chain([*delay]).collect(),
        Start { args, .. } => args.values().flatten().copied().collect(),
        HostRequest(_, args) | ExternCall(_, args, _) => args.iter().flatten().copied().collect(),
        RawOp { raw, .. } => raw.inputs.values().flatten().copied().collect(),
    }
}

pub fn state_uses(state: &FrameState) -> impl Iterator<Item = ValueId> + '_ {
    state
        .slots
        .values()
        .chain(state.window.values())
        .flatten()
        .copied()
}

/// 终结指令用到的值。
pub fn term_uses(term: &Term) -> Vec<ValueId> {
    let targets = |targets: &[&Target]| -> Vec<ValueId> {
        targets
            .iter()
            .flat_map(|target| target.args.iter().copied())
            .collect()
    };
    match term {
        Term::Br(condition, yes, no) => [*condition]
            .into_iter()
            .chain(targets(&[yes, no]))
            .collect(),
        Term::Jump(target) => targets(&[target]),
        Term::Ret(values) => values.clone(),
        Term::Yield { state, next } => state_uses(state).chain(targets(&[next])).collect(),
        Term::Call {
            args, state, next, ..
        } => args
            .values()
            .flatten()
            .copied()
            .chain(state.iter().flat_map(state_uses))
            .chain(targets(&[next]))
            .collect(),
        Term::Next {
            window,
            state,
            next,
            ..
        } => window
            .values()
            .flatten()
            .copied()
            .chain(state.iter().flat_map(state_uses))
            .chain(targets(&[next]))
            .collect(),
        Term::RawTerm {
            raw,
            normal,
            exhausted,
        } => raw
            .inputs
            .values()
            .flatten()
            .copied()
            .chain(targets(&[&normal.target, &exhausted.target]))
            .collect(),
    }
}

/// 终结指令的各条出边：去向，以及接在后继前面的输出类型。
struct Edge<'a> {
    target: &'a Target,
    outputs: Vec<Type>,
}

/// 一个值的定义：类型、所在块、块内位置（参数是 0，第 i 条指令是 i + 1）。
struct Def {
    ty: Type,
    block: usize,
    position: usize,
}

struct Func<'a> {
    module: &'a Module,
    layouts: &'a Names<Layout>,
    name: &'a Id,
    function: &'a Function,
    errors: &'a mut Vec<Error>,
    index: BTreeMap<BlockId, usize>,
    defs: BTreeMap<ValueId, Def>,
    reachable: Vec<bool>,
    /// 支配树上的先序进入号与离开号：`a` 支配 `b` 当且仅当 `b` 的进入号落在 `a` 的区间里。
    tree: Vec<(usize, usize)>,
    /// 挂起点的后继块：挂起之后的代码只能用从帧状态来的值。
    resumes: Vec<usize>,
}

/// 支配树各块的先序区间：（进入号，子树之后的号）。`order` 是逆后序，直接支配者总排在前面；
/// 不可达的块得到空区间。
fn tree_spans(idom: &[usize], order: &[usize]) -> Vec<(usize, usize)> {
    let mut size = vec![1; idom.len()];
    for &block in order.iter().skip(1).rev() {
        size[idom[block]] += size[block];
    }
    let mut spans = vec![(0, 0); idom.len()];
    // 各块下一个子块的进入号。
    let mut next = vec![0; idom.len()];
    for (position, &block) in order.iter().enumerate() {
        let enter = if position == 0 {
            0
        } else {
            let parent = idom[block];
            let enter = next[parent];
            next[parent] += size[block];
            enter
        };
        spans[block] = (enter, enter + size[block]);
        next[block] = enter + 1;
    }
    spans
}

impl<'a> Func<'a> {
    fn new(
        module: &'a Module,
        name: &'a Id,
        function: &'a Function,
        errors: &'a mut Vec<Error>,
    ) -> Self {
        Self {
            module,
            layouts: &module.config.layouts,
            name,
            function,
            errors,
            index: BTreeMap::new(),
            defs: BTreeMap::new(),
            reachable: vec![],
            tree: vec![],
            resumes: vec![],
        }
    }

    fn report(&mut self, spot: Spot, message: String) {
        self.errors.push(Error {
            function: self.name.clone(),
            spot,
            message,
        });
    }

    fn check(&mut self, spot: Spot, result: Check) {
        if let Err(message) = result {
            self.report(spot, message);
        }
    }

    /// 建立块索引、定义表、可达块与支配关系，并逐块核对结构。
    /// 结构没有问题、可以进入事实分析时返回真。
    fn prepare(&mut self) -> bool {
        let before = self.errors.len();
        let function = self.function;
        if function.blocks.is_empty() {
            self.report(Spot::Head, "函数没有块".into());
            return false;
        }
        let head = self.head();
        self.check(Spot::Head, head);
        for index in 0..function.frames.len() {
            let frame = self.frame(index);
            self.check(Spot::Frame(FrameId(index as u32)), frame);
        }
        self.blocks();
        self.definitions();
        self.dominators();
        for (index, block) in function.blocks.iter().enumerate() {
            self.block(index, block);
        }
        self.errors.len() == before
    }

    fn run(mut self, facts: bool) -> bool {
        if !self.prepare() {
            return false;
        }
        if facts {
            let solution = facts::solve(&self);
            let mut found = facts::verify(&self, &solution);
            found.extend(debit::verify(&self, &solution));
            for (spot, message) in found {
                self.report(spot, message);
            }
        }
        true
    }

    // —— 布局与槽类型 ——

    /// 布局及其引用到的布局都在会话头里。
    fn known(&self, layout: &str) -> bool {
        fn walk(layouts: &Names<Layout>, layout: &str, seen: &mut BTreeSet<String>) -> bool {
            if !seen.insert(layout.to_owned()) {
                return true;
            }
            let Some(shape) = layouts.get(layout) else {
                return false;
            };
            let mut nested: Vec<&Id> = match shape {
                Layout::Record(_) | Layout::Sum(_) => shape.member_types(),
                Layout::Array(item) | Layout::Map(item) | Layout::FixedArray(item, _) => vec![item],
                Layout::RegistryMap(key, item) => vec![key, item],
                _ => vec![],
            };
            if let Layout::RegistryMap(key, _) = shape
                && !matches!(layouts.get(key), Some(Layout::RegistryId(_)))
            {
                return false;
            }
            nested.retain(|item| !seen.contains(*item));
            nested.into_iter().all(|item| walk(layouts, item, seen))
        }
        walk(self.layouts, layout, &mut BTreeSet::new())
    }

    /// 平铺布局的叶；不平铺时没有。调用者先确认布局已知。
    fn leaves(&self, layout: &str, open: &mut Vec<String>) -> Option<Vec<Type>> {
        if open.iter().any(|item| item == layout) {
            return None;
        }
        open.push(layout.to_owned());
        let word = |scalar| Some(vec![Type::Word(scalar)]);
        let shape = self.layouts.get(layout)?;
        let leaves = match shape {
            Layout::I32 | Layout::I64 | Layout::Number(_) => {
                word(Scalar::Number(Number::of(shape)?))
            }
            Layout::Bool => word(Scalar::Bool),
            Layout::Entity => word(Scalar::Entity),
            Layout::Text => word(Scalar::Text),
            Layout::Snapshot => word(Scalar::Snapshot),
            Layout::RegistryId(_) => word(Scalar::Registry(layout.to_owned())),
            Layout::Record(fields) => {
                let mut leaves = vec![];
                for item in fields.values() {
                    leaves.extend(self.leaves(item, open)?);
                }
                Some(leaves)
            }
            Layout::Sum(arms) => {
                let mut width = 0;
                for item in arms.values() {
                    width = width.max(self.leaves(item, open)?.len());
                }
                let mut leaves = vec![Type::Word(Scalar::Tag(layout.to_owned()))];
                leaves.resize(1 + width, Type::Bits);
                Some(leaves)
            }
            Layout::Array(_)
            | Layout::Map(_)
            | Layout::FixedArray(..)
            | Layout::RegistryMap(..)
            | Layout::SaveTicket => None,
        };
        open.pop();
        leaves
    }

    fn flat(&self, layout: &str) -> Option<Vec<Type>> {
        self.leaves(layout, &mut vec![])
    }

    /// 一个执行形槽在优化形里由哪些类型的值承载。
    fn carry(&self, ty: &Ty) -> Result<Vec<Type>, String> {
        let known = |layout: &Id| require(self.known(layout), || format!("未知布局 {layout}"));
        Ok(match ty {
            Ty::Value(layout) => {
                known(layout)?;
                self.flat(layout)
                    .unwrap_or_else(|| vec![Type::Opaque(ty.clone())])
            }
            Ty::Inout(layout) => {
                known(layout)?;
                vec![Type::Place(Access::Inout, layout.clone())]
            }
            Ty::ReadOnly(layout) => {
                known(layout)?;
                vec![Type::Place(Access::ReadOnly, layout.clone())]
            }
            _ => {
                self.opaque(ty)?;
                vec![Type::Opaque(ty.clone())]
            }
        })
    }

    /// 布局按值承载时的类型。
    fn value(&self, layout: &Id) -> Result<Vec<Type>, String> {
        self.carry(&Ty::Value(layout.clone()))
    }

    /// 不透明值的槽类型：引用的布局与组件都已知，且不是平铺值或位置。
    fn opaque(&self, ty: &Ty) -> Check {
        let known = |layout: &Id| require(self.known(layout), || format!("未知布局 {layout}"));
        let component = |name: &Id| {
            require(self.module.config.components.contains_key(name), || {
                format!("未知组件 {name}")
            })
        };
        match ty {
            Ty::Value(layout) => {
                known(layout)?;
                require(self.flat(layout).is_none(), || {
                    format!("平铺布局 {layout} 的值要按叶展开，不能是不透明值")
                })
            }
            Ty::Inout(_) | Ty::ReadOnly(_) => Err("位置不能是不透明值".into()),
            Ty::Maybe(layout) | Ty::InputCursor(layout) | Ty::FrozenCursor(layout) => known(layout),
            Ty::ArrayCursor(layout, _) => known(layout),
            Ty::Cursor(name) => component(name),
            Ty::EntityCursor(names) => names.iter().try_for_each(component),
            Ty::QueryCursor(terms, _) => terms.iter().try_for_each(|(name, _)| component(name)),
        }
    }

    /// 定义处写的类型本身是否成立。
    fn valid_type(&self, ty: &Type) -> Check {
        match ty {
            Type::Word(Scalar::Number(number)) => {
                require(number.valid(), || format!("整数宽度不合法：{ty}"))
            }
            Type::Word(Scalar::Registry(layout)) => require(
                matches!(self.layouts.get(layout), Some(Layout::RegistryId(_))),
                || format!("{layout} 不是注册表布局"),
            ),
            Type::Word(Scalar::Tag(layout)) => require(
                matches!(self.layouts.get(layout), Some(Layout::Sum(_))) && self.known(layout),
                || format!("{layout} 不是和型布局"),
            ),
            Type::Word(_) | Type::Bits => Ok(()),
            Type::Place(_, layout) => require(self.known(layout), || format!("未知布局 {layout}")),
            Type::Opaque(ty) => self.opaque(ty),
        }
    }

    /// 区域的槽表：槽与签名参数。
    fn slots(&self, region: &Id) -> Option<Names<Ty>> {
        let header = &self.module.functions.get(region)?.header;
        Some(
            header
                .slots
                .iter()
                .map(|(name, ty)| (name.clone(), ty.clone()))
                .chain(header.signature.params.iter().cloned())
                .collect(),
        )
    }

    fn signature(&self, region: &Id) -> Result<&'a faux_exec::abi::Signature, String> {
        self.module
            .functions
            .get(region)
            .map(|function| &function.header.signature)
            .ok_or_else(|| format!("模块里没有函数 {region}"))
    }

    // —— 函数头与内联帧 ——

    fn head(&self) -> Check {
        let header = &self.function.header;
        if let Some(lower) = &header.lower {
            self.signature(lower)?;
        }
        let mut expected = vec![];
        for (_, ty) in &header.signature.params {
            expected.extend(self.carry(ty)?);
        }
        self.value(&header.signature.result)?;
        let entry = &self.function.blocks[0];
        let actual: Vec<&Type> = entry.params.iter().map(|(_, ty)| ty).collect();
        require(actual == expected.iter().collect::<Vec<_>>(), || {
            format!(
                "入口块 {} 的参数应按签名展开为 {}",
                entry.id,
                list(&expected)
            )
        })
    }

    fn frame(&self, index: usize) -> Check {
        let frames = &self.function.frames;
        let frame = &frames[index];
        if index == 0 {
            require(
                frame.region == *self.name
                    && frame.caller.is_none()
                    && !frame.layer
                    && frame.owner == self.function.header.owner,
                || "f0 必须是函数本体：区域为函数名、没有调用者、不是层帧、归属同区域头".into(),
            )?;
            return Ok(());
        }
        let caller = frame.caller.as_ref().ok_or("内联帧缺调用者")?;
        require((caller.frame.0 as usize) < index, || {
            format!("调用者 {} 必须是排在前面的帧", caller.frame)
        })?;
        let parent = &frames[caller.frame.0 as usize];
        let header = &self
            .module
            .functions
            .get(&frame.region)
            .ok_or_else(|| format!("模块里没有函数 {}", frame.region))?
            .header;
        let owner = header.owner.clone().or(parent.owner.clone());
        require(frame.owner == owner, || {
            format!("归属应为 {owner:?}：区域头的归属，没有时沿袭调用者帧")
        })?;
        if frame.layer {
            let lower = self
                .module
                .functions
                .get(&parent.region)
                .and_then(|function| function.header.lower.as_ref());
            require(lower == Some(&frame.region), || {
                format!("层帧的区域应是调用者帧区域 {} 的下层", parent.region)
            })?;
        }
        Ok(())
    }

    // —— 块、定义、支配 ——

    fn blocks(&mut self) {
        let function = self.function;
        for (index, block) in function.blocks.iter().enumerate() {
            match self.index.entry(block.id) {
                std::collections::btree_map::Entry::Occupied(_) => {
                    self.report(Spot::Block(block.id), format!("块号 {} 重复", block.id))
                }
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(index);
                }
            }
        }
    }

    fn definitions(&mut self) {
        let function = self.function;
        for (index, block) in function.blocks.iter().enumerate() {
            let params = block
                .params
                .iter()
                .map(|value| (Spot::Block(block.id), 0, value));
            let results = block.body.iter().enumerate().flat_map(|(at, inst)| {
                inst.results
                    .iter()
                    .map(move |value| (Spot::Inst(block.id, at), at + 1, value))
            });
            for (spot, position, (value, ty)) in params.chain(results).collect::<Vec<_>>() {
                if let Err(message) = self.valid_type(ty) {
                    self.report(spot.clone(), format!("{value} 的类型不成立：{message}"));
                }
                if self.defs.contains_key(value) {
                    self.report(spot, format!("{value} 重复定义"));
                    continue;
                }
                self.defs.insert(
                    *value,
                    Def {
                        ty: ty.clone(),
                        block: index,
                        position,
                    },
                );
            }
        }
    }

    fn successors(&self, block: &Block) -> Vec<usize> {
        let targets: Vec<&Target> = match &block.end.term {
            Term::Br(_, yes, no) => vec![yes, no],
            Term::Jump(next)
            | Term::Yield { next, .. }
            | Term::Call { next, .. }
            | Term::Next { next, .. } => {
                vec![next]
            }
            Term::Ret(_) => vec![],
            Term::RawTerm {
                normal, exhausted, ..
            } => vec![&normal.target, &exhausted.target],
        };
        targets
            .into_iter()
            .filter_map(|target| self.index.get(&target.block).copied())
            .collect()
    }

    fn dominators(&mut self) {
        let function = self.function;
        let blocks = &function.blocks;
        let count = blocks.len();
        let successors: Vec<Vec<usize>> =
            blocks.iter().map(|block| self.successors(block)).collect();
        let mut order = vec![];
        let mut seen = vec![false; count];
        let mut stack = vec![(0, 0)];
        seen[0] = true;
        while let Some((block, next)) = stack.pop() {
            if let Some(&successor) = successors[block].get(next) {
                stack.push((block, next + 1));
                if !seen[successor] {
                    seen[successor] = true;
                    stack.push((successor, 0));
                }
            } else {
                order.push(block);
            }
        }
        order.reverse();
        let mut rank = vec![usize::MAX; count];
        for (position, block) in order.iter().enumerate() {
            rank[*block] = position;
        }
        let mut predecessors = vec![vec![]; count];
        for (block, targets) in successors.iter().enumerate() {
            if seen[block] {
                for target in targets {
                    predecessors[*target].push(block);
                }
            }
        }
        let mut idom = vec![usize::MAX; count];
        idom[0] = 0;
        let mut changed = true;
        while changed {
            changed = false;
            for &block in order.iter().skip(1) {
                let mut best = usize::MAX;
                for &predecessor in &predecessors[block] {
                    if idom[predecessor] == usize::MAX {
                        continue;
                    }
                    best = if best == usize::MAX {
                        predecessor
                    } else {
                        let (mut a, mut b) = (predecessor, best);
                        while a != b {
                            while rank[a] > rank[b] {
                                a = idom[a];
                            }
                            while rank[b] > rank[a] {
                                b = idom[b];
                            }
                        }
                        a
                    };
                }
                if idom[block] != best {
                    idom[block] = best;
                    changed = true;
                }
            }
        }
        self.tree = tree_spans(&idom, &order);
        self.reachable = seen;
        self.resumes = blocks
            .iter()
            .filter_map(|block| match &block.end.term {
                Term::Yield { next, .. }
                | Term::Call {
                    state: Some(_),
                    next,
                    ..
                }
                | Term::Next {
                    state: Some(_),
                    next,
                    ..
                } => self.index.get(&next.block).copied(),
                _ => None,
            })
            .collect();
    }

    /// 块 `a` 支配块 `b`。
    fn dominates(&self, a: usize, b: usize) -> bool {
        let (enter, leave) = self.tree[a];
        self.reachable[b] && enter <= self.tree[b].0 && self.tree[b].0 < leave
    }

    fn ty(&self, value: ValueId) -> Result<&Type, String> {
        self.defs
            .get(&value)
            .map(|def| &def.ty)
            .ok_or_else(|| format!("{value} 未定义"))
    }

    /// 用到的值都已定义、定义支配这里，且挂起点之后只用帧状态带来的值。
    fn uses(&mut self, spot: &Spot, block: usize, position: usize, values: &[ValueId]) -> bool {
        let mut defined = true;
        for value in values {
            let Some(def) = self.defs.get(value) else {
                self.report(spot.clone(), format!("使用未定义的值 {value}"));
                defined = false;
                continue;
            };
            let (from, at) = (def.block, def.position);
            if !self.reachable[block] {
                continue;
            }
            let available = if from == block {
                at < position
            } else {
                self.dominates(from, block)
            };
            if !available {
                self.report(spot.clone(), format!("{value} 的定义不支配这里"));
                continue;
            }
            if let Some(resume) = self
                .resumes
                .iter()
                .find(|resume| self.dominates(**resume, block) && !self.dominates(**resume, from))
            {
                let resume = self.function.blocks[*resume].id;
                self.report(
                    spot.clone(),
                    format!("{value} 定义在挂起点之前，挂起后继 {resume} 之后只能用帧状态带来的值"),
                );
            }
        }
        defined
    }

    // —— 块与指令 ——

    fn block(&mut self, index: usize, block: &'a Block) {
        let spot = Spot::Block(block.id);
        if !self.reachable[index] {
            self.report(spot, "块从入口不可达".into());
        }
        for (at, inst) in block.body.iter().enumerate() {
            let spot = Spot::Inst(block.id, at);
            let defined = self.uses(&spot, index, at + 1, &op_uses(&inst.op));
            let place = self.at(&inst.at, || {
                let effect = effect(&inst.op);
                effect.fails
                    || matches!(
                        effect.family,
                        Family::WorldWrite
                            | Family::SitedWrite
                            | Family::Outbox
                            | Family::External
                            | Family::Snapshot
                            | Family::Raw
                    )
                    || matches!(inst.op, Op::Assume(..))
            });
            self.check(spot.clone(), place);
            if defined {
                let results: Vec<Type> = inst.results.iter().map(|(_, ty)| ty.clone()).collect();
                let typed = self.op(&inst.op, &results, &inst.at);
                self.check(spot, typed);
            }
        }
        let spot = Spot::End(block.id);
        let position = block.body.len() + 1;
        let defined = self.uses(&spot, index, position, &term_uses(&block.end.term));
        let place = self.at(&block.end.at, || {
            let effect = term_effect(&block.end.term);
            effect.fails
                || effect.family == Family::Raw
                || matches!(block.end.term, Term::Yield { .. })
        });
        self.check(spot.clone(), place);
        if defined {
            let end = self.end(&block.end);
            self.check(spot, end);
        }
    }

    /// 位点与内联帧：该带的要带，帧号要在表里。
    fn at(&self, at: &Option<At>, needed: impl FnOnce() -> bool) -> Check {
        match at {
            None => require(!needed(), || {
                "缺位点：可失败指令、世界写、出箱、原样指令都要带位点与内联帧".into()
            }),
            Some(At { frame, .. }) => {
                require((frame.0 as usize) < self.function.frames.len(), || {
                    format!("内联帧 {frame} 不在帧表里")
                })
            }
        }
    }

    fn frame_of(&self, at: &Option<At>) -> Option<&'a InlineFrame> {
        let frame = at.as_ref().map_or(0, |at| at.frame.0 as usize);
        self.function.frames.get(frame)
    }

    fn group(&self, what: &str, values: &[ValueId], expected: &[Type], weaken: bool) -> Check {
        require(values.len() == expected.len(), || {
            format!(
                "{what}应有 {} 个值，实有 {} 个",
                expected.len(),
                values.len()
            )
        })?;
        for (value, expected) in values.iter().zip(expected) {
            let actual = self.ty(*value)?;
            require(
                actual == expected || weaken && assignable(actual, expected),
                || format!("{what}里 {value} 的类型是 {actual}，应为 {expected}"),
            )?;
        }
        Ok(())
    }

    /// 实参表与签名的参数逐个对上。
    fn arguments(&self, what: &str, args: &Names<Vec<ValueId>>, region: &Id) -> Check {
        let signature = self.signature(region)?;
        let names: BTreeSet<&Id> = signature.params.iter().map(|(name, _)| name).collect();
        require(names == args.keys().collect(), || {
            format!("{what}的实参应恰是 {region} 的参数 {names:?}")
        })?;
        for (name, ty) in &signature.params {
            self.group(
                &format!("{what}的实参 {name} "),
                &args[name],
                &self.carry(ty)?,
                true,
            )?;
        }
        Ok(())
    }

    fn results(results: &[Type], expected: &[Type]) -> Check {
        require(results == expected, || {
            format!("结果应为 {}，写的是 {}", list(expected), list(results))
        })
    }

    fn place(&self, value: ValueId) -> Result<(Access, &'a Layout, &Id), String> {
        match self.ty(value)? {
            Type::Place(access, layout) => {
                let shape = self
                    .layouts
                    .get(layout)
                    .ok_or_else(|| format!("未知布局 {layout}"))?;
                Ok((*access, shape, layout))
            }
            other => Err(format!("{value} 应是位置，类型是 {other}")),
        }
    }

    fn writable(&self, value: ValueId) -> Result<(&'a Layout, &Id), String> {
        let (access, shape, layout) = self.place(value)?;
        require(access == Access::Inout, || {
            format!("{value} 是只读位置，不能写")
        })?;
        Ok((shape, layout))
    }

    fn entity(&self, value: ValueId) -> Check {
        let ty = self.ty(value)?;
        require(*ty == Type::Word(Scalar::Entity), || {
            format!("{value} 应是实体，类型是 {ty}")
        })
    }

    fn component(&self, name: &Id) -> Result<&'a Id, String> {
        self.module
            .config
            .components
            .get(name)
            .ok_or_else(|| format!("未知组件 {name}"))
    }

    /// 投影的结果：同权限或降为只读，指向子布局。
    fn projected(&self, parent: Access, child: &Id, results: &[Type]) -> Check {
        let ok = match results {
            [Type::Place(access, layout)] => {
                layout == child && (*access == parent || *access == Access::ReadOnly)
            }
            _ => false,
        };
        require(ok, || {
            format!(
                "结果应是指向 {child} 的位置（权限不升级），写的是 {}",
                list(results)
            )
        })
    }

    fn optional_layout<'s>(&self, results: &'s [Type]) -> Result<(&'s Id, &'a Id), String> {
        let sum = match results.first() {
            Some(Type::Word(Scalar::Tag(sum)) | Type::Opaque(Ty::Value(sum))) => sum,
            _ => return Err("可选结果应是和型".into()),
        };
        let Some(Layout::Sum(arms)) = self.layouts.get(sum) else {
            return Err(format!("{sum} 不是可选布局"));
        };
        match (arms.get("some"), arms.get("none")) {
            (Some(item), Some(none))
                if arms.len() == 2
                    && (none == "unit"
                        || matches!(self.layouts.get(none), Some(Layout::Record(fields)) if fields.is_empty())) =>
            {
                Ok((sum, item))
            }
            _ => Err(format!("{sum} 不是可选布局")),
        }
    }

    /// 可选值结果：可以丢弃，也可以按值承载。
    fn optional(&self, item: &Id, results: &[Type]) -> Check {
        if results.is_empty() {
            return Ok(());
        }
        let (sum, payload) = self.optional_layout(results)?;
        require(payload == item, || {
            format!("{sum} 不是元素为 {item} 的可选布局")
        })?;
        Self::results(results, &self.value(sum)?)
    }

    fn constant(&self, ty: &Type, value: &Value) -> Check {
        let ok = match ty {
            Type::Word(Scalar::Number(number)) => number.valid() && number.fits(value),
            Type::Word(Scalar::Bool) => value.is_boolean(),
            Type::Word(Scalar::Entity) | Type::Bits => value.as_u64().is_some(),
            Type::Word(Scalar::Text) => value.is_string(),
            Type::Word(Scalar::Snapshot) => false,
            Type::Word(Scalar::Registry(layout)) => {
                matches!(self.layouts.get(layout), Some(Layout::RegistryId(entries))
                    if value.as_str().is_some_and(|name| entries.iter().any(|entry| entry == name)))
            }
            Type::Word(Scalar::Tag(layout)) => {
                matches!(self.layouts.get(layout), Some(Layout::Sum(arms))
                    if value.as_str().is_some_and(|name| arms.contains_key(name)))
            }
            Type::Opaque(Ty::Value(layout)) => {
                self.known(layout) && fits(value, layout, self.layouts)
            }
            Type::Opaque(_) | Type::Place(..) => false,
        };
        require(ok, || format!("常量 {value} 不合类型 {ty}"))
    }

    fn op(&self, op: &Op, results: &[Type], at: &Option<At>) -> Check {
        use Op::*;
        let same = |a: ValueId, b: ValueId| -> Result<&Type, String> {
            let (left, right) = (self.ty(a)?, self.ty(b)?);
            require(left == right, || {
                format!("{a} 与 {b} 类型不同：{left}、{right}")
            })?;
            Ok(left)
        };
        let int_or_fix = |ty: &Type| {
            require(
                matches!(number(ty), Some(Number::Integer { .. } | Number::Fix)),
                || format!("应是整数或 fix，类型是 {ty}"),
            )
        };
        let of = |value: ValueId, ok: fn(&Type) -> bool, what: &str| -> Result<(), String> {
            let ty = self.ty(value)?;
            require(ok(ty), || format!("{value} 应是{what}，类型是 {ty}"))
        };
        let none = || Self::results(results, &[]);
        match op {
            Const(value) => {
                require(results.len() == 1, || "常量恰有一个结果".into())?;
                self.constant(&results[0], value)
            }
            Literal(region, ..) => {
                require(matches!(results, [Type::Word(_)]), || "字面量恰有一个字结果".into())?;
                self.signature(region).map(|_| ())
            }
            Icmp(_, a, b) | Min(a, b) | Max(a, b) => {
                let ty = same(*a, *b)?;
                int_or_fix(ty)?;
                Self::results(
                    results,
                    &[if matches!(op, Icmp(..)) {
                        BOOL
                    } else {
                        ty.clone()
                    }],
                )
            }
            Clamp(x, low, high) => {
                let ty = same(*x, *low)?;
                same(*x, *high)?;
                int_or_fix(ty)?;
                Self::results(results, std::slice::from_ref(ty))
            }
            Arith(arith, _, a, b) | OvArith(arith, a, b) => {
                let ty = self.ty(*a)?;
                if matches!(arith, ArithOp::Shl | ArithOp::Shr) {
                    of(*a, is_integer, "整数")?;
                    of(*b, is_integer, "整数")?;
                } else {
                    same(*a, *b)?;
                    if matches!(op, Arith(..)) {
                        of(*a, is_integer, "整数")?;
                    } else {
                        int_or_fix(ty)?;
                    }
                }
                match op {
                    Arith(..) => Self::results(results, std::slice::from_ref(ty)),
                    _ => Self::results(results, &[ty.clone(), BOOL]),
                }
            }
            FitI32(a) => {
                of(*a, is_integer, "整数")?;
                Self::results(results, &[BOOL])
            }
            NarrowI32(a) => {
                of(*a, is_integer, "整数")?;
                require(matches!(results, [ty] if is_i32(ty)), || {
                    "收窄的结果应是 i32".into()
                })
            }
            IndexInBounds(index, len, _) => {
                of(*index, is_integer, "整数下标")?;
                of(*len, is_integer, "整数长度")?;
                Self::results(results, &[BOOL])
            }
            Select(condition, a, b) => {
                of(*condition, |ty| *ty == BOOL, "布尔")?;
                let ty = same(*a, *b)?;
                Self::results(results, std::slice::from_ref(ty))
            }
            BorrowRead(place) => {
                let (_, _, layout) = self.place(*place)?;
                self.projected(Access::ReadOnly, layout, results)
            }
            PackOptional(values) => {
                let item = if let [Type::Opaque(Ty::Maybe(item))] = results {
                    item
                } else {
                    let (sum, item) = self.optional_layout(results)?;
                    Self::results(results, &self.value(sum)?)?;
                    item
                };
                if let Some(values) = values {
                    self.group("可选载荷", values, &self.value(item)?, false)?;
                }
                Ok(())
            }
            IsCase(tag, branch) => {
                let Type::Word(Scalar::Tag(sum)) = self.ty(*tag)? else {
                    return Err(format!("{tag} 应是分支编号"));
                };
                require(
                    matches!(self.layouts.get(sum), Some(Layout::Sum(arms)) if arms.contains_key(branch)),
                    || format!("和型 {sum} 没有分支 {branch}"),
                )?;
                Self::results(results, &[BOOL])
            }
            Payload(bits, sum, branch, leaf) => {
                of(*bits, |ty| *ty == Type::Bits, "裸字")?;
                let (Some(Layout::Sum(arms)), true) = (self.layouts.get(sum), self.known(sum))
                else {
                    return Err(format!("{sum} 不是和型布局"));
                };
                let arm = arms
                    .get(branch)
                    .ok_or_else(|| format!("和型 {sum} 没有分支 {branch}"))?;
                let leaves = self
                    .flat(arm)
                    .ok_or_else(|| format!("分支 {branch} 的载荷不平铺"))?;
                let ty = leaves.get(*leaf as usize).ok_or_else(|| {
                    format!(
                        "分支 {branch} 的载荷只有 {} 个叶，没有第 {leaf} 个",
                        leaves.len()
                    )
                })?;
                Self::results(results, std::slice::from_ref(ty))
            }
            Floor(a) | SinTurns(a) => {
                of(*a, |ty| number(ty) == Some(Number::Fix), "fix")?;
                Self::results(results, &[Type::Word(Scalar::Number(Number::Fix))])
            }
            Disjoint(places) => {
                for place in places {
                    self.place(*place)?;
                }
                Self::results(results, &[BOOL])
            }
            EqBits(a, b) => {
                let ty = same(*a, *b)?;
                require(matches!(ty, Type::Word(_)), || {
                    format!("按位相等只比较字，类型是 {ty}")
                })?;
                Self::results(results, &[BOOL])
            }
            Fcmp(_, a, b) | TotalCmp(_, a, b) | Farith(_, a, b) => {
                let ty = same(*a, *b)?;
                require(is_float(ty), || format!("应是浮点，类型是 {ty}"))?;
                Self::results(
                    results,
                    &[if matches!(op, Farith(..)) {
                        ty.clone()
                    } else {
                        BOOL
                    }],
                )
            }
            Fconvert(a) => {
                let from = self.ty(*a)?;
                let [to] = results else {
                    return Err("转换恰有一个结果".into());
                };
                let (Some(source), Some(target)) = (number(from), number(to)) else {
                    return Err(format!("转换两端都应是数字：{from} → {to}"));
                };
                require(is_float(from) || is_float(to), || {
                    "不涉及浮点的转换不用这条指令".into()
                })?;
                require(
                    !(is_float(from)
                        && matches!(
                            target,
                            Number::Integer {
                                overflow: Overflow::Check,
                                ..
                            }
                        )),
                    || format!("{source:?} 转为带检查的整数可能失败，不能用这条指令"),
                )
            }
            Check(_, condition) | Assume(_, condition, _) => {
                of(*condition, |ty| *ty == BOOL, "布尔")?;
                if let Assume(_, _, Evidence::Guard(guard)) = op {
                    of(*guard, |ty| *ty == BOOL, "布尔守卫")?;
                }
                none()
            }
            Charge(class) => {
                let owner = self.frame_of(at).and_then(|frame| frame.owner.as_ref());
                require(
                    match class {
                        ChargeClass::Forced => true,
                        ChargeClass::Owned => owner.is_some(),
                        ChargeClass::Inherited => owner.is_none(),
                    },
                    || format!("计费类别 {class:?} 与所在内联帧的归属 {owner:?} 不符"),
                )?;
                none()
            }
            EnterInline(frame) | LeaveInline(frame) => {
                require(
                    self.function
                        .frames
                        .get(frame.0 as usize)
                        .is_some_and(|frame| frame.caller.is_some()),
                    || format!("内联帧 {frame} 应存在于帧表且有调用者"),
                )?;
                none()
            }
            ChargeLocal(class, budget, fuel) | DebitLocal(class, budget, fuel, _) => {
                if let DebitLocal(.., guard) = op {
                    of(*guard, |ty| *ty == BOOL, "布尔守卫")?;
                }
                let owner = self.frame_of(at).and_then(|frame| frame.owner.as_ref());
                require(
                    match class {
                        ChargeClass::Forced => true,
                        ChargeClass::Owned => owner.is_some(),
                        ChargeClass::Inherited => owner.is_none(),
                    },
                    || format!("计费类别 {class:?} 与所在内联帧的归属 {owner:?} 不符"),
                )?;
                of(*budget, is_ledger, "无符号 64 位预算")?;
                of(*fuel, is_ledger, "无符号 64 位燃料")?;
                Self::results(results, &[ledger_type(), ledger_type()])
            }
            MeterGuard(a, b, c) => {
                for value in [a, b, c] {
                    of(*value, is_u64, "无符号 64 位整数")?;
                }
                Self::results(results, &[BOOL])
            }
            MeterGuardLocal(a, b, c, budget, fuel) => {
                for value in [a, b, c] {
                    of(*value, is_u64, "无符号 64 位整数")?;
                }
                of(*budget, is_ledger, "无符号 64 位预算")?;
                of(*fuel, is_ledger, "无符号 64 位燃料")?;
                Self::results(results, &[BOOL])
            }
            ReadLedger => Self::results(results, &[ledger_type(), ledger_type()]),
            WriteLedger(budget, fuel) => {
                of(*budget, is_ledger, "无符号 64 位预算")?;
                of(*fuel, is_ledger, "无符号 64 位燃料")?;
                none()
            }
            Resource(name) => {
                let (layout, _) = self
                    .module
                    .config
                    .resources
                    .get(name)
                    .ok_or_else(|| format!("未知资源 {name}"))?;
                self.root(layout, results)
            }
            Component(entity, name) => {
                self.entity(*entity)?;
                self.root(self.component(name)?, results)
            }
            Local(init) => {
                let [Type::Place(_, layout)] = results else {
                    return Err("局部的结果应是一个位置".into());
                };
                self.group("初值", init, &self.value(layout)?, false)
            }
            Valid(place) => {
                self.place(*place)?;
                Self::results(results, &[BOOL])
            }
            CanTakeLocal(place) => {
                self.writable(*place)?;
                Self::results(results, &[BOOL])
            }
            Len(place) => {
                let (_, shape, _) = self.place(*place)?;
                require(
                    matches!(
                        shape,
                        Layout::Array(_)
                            | Layout::FixedArray(..)
                            | Layout::Map(_)
                            | Layout::RegistryMap(..)
                    ),
                    || format!("{place} 不是数组或表"),
                )?;
                require(matches!(results, [ty] if is_integer(ty)), || {
                    "长度的结果应是一个整数".into()
                })
            }
            Tag(place) => {
                let (_, shape, layout) = self.place(*place)?;
                require(matches!(shape, Layout::Sum(_)), || {
                    format!("{place} 不是和型")
                })?;
                Self::results(results, &[Type::Word(Scalar::Tag(layout.clone()))])
            }
            Installed(entity, name) => {
                self.entity(*entity)?;
                self.component(name)?;
                Self::results(results, &[BOOL])
            }
            Alive(entity) => {
                self.entity(*entity)?;
                Self::results(results, &[BOOL])
            }
            Load(place) => {
                let (_, _, layout) = self.place(*place)?;
                Self::results(results, &self.value(layout)?)
            }
            TakeLocal(place) => {
                let (_, layout) = self.writable(*place)?;
                Self::results(results, &self.value(layout)?)
            }
            ArrayContains(array, values) => {
                let (_, shape, _) = self.place(*array)?;
                let Layout::Array(item) = shape else {
                    return Err(format!("{array} 不是动态数组"));
                };
                self.group("元素", values, &self.value(item)?, false)?;
                Self::results(results, &[BOOL])
            }
            ProjField(place, field) => {
                let (access, shape, _) = self.place(*place)?;
                let Layout::Record(fields) = shape else {
                    return Err(format!("{place} 不是记录"));
                };
                let child = fields
                    .get(field)
                    .ok_or_else(|| format!("记录没有字段 {field}"))?;
                self.projected(access, child, results)
            }
            ProjCase(place, branch) => {
                let (access, shape, _) = self.place(*place)?;
                let Layout::Sum(arms) = shape else {
                    return Err(format!("{place} 不是和型"));
                };
                let child = arms
                    .get(branch)
                    .ok_or_else(|| format!("和型没有分支 {branch}"))?;
                self.projected(access, child, results)
            }
            ProjIndex(array, index) => {
                let (access, shape, _) = self.place(*array)?;
                let (Layout::Array(item) | Layout::FixedArray(item, _)) = shape else {
                    return Err(format!("{array} 不是数组"));
                };
                of(*index, is_integer, "整数下标")?;
                self.projected(access, item, results)
            }
            ProjKey(map, key) | HasKey(map, key) => {
                let (access, shape, _) = self.place(*map)?;
                let item = self.key(shape, *map, *key)?;
                if matches!(op, HasKey(..)) {
                    Self::results(results, &[BOOL])
                } else {
                    self.projected(access, item, results)
                }
            }
            Store(place, values) => {
                let (_, layout) = self.writable(*place)?;
                self.group("写入的值", values, &self.value(layout)?, false)?;
                none()
            }
            Push(array, values) | Insert(array, _, values) => {
                let (shape, _) = self.writable(*array)?;
                let Layout::Array(item) = shape else {
                    return Err(format!("{array} 不是动态数组"));
                };
                if let Insert(_, index, _) = op {
                    of(*index, is_i32, "i32 下标")?;
                }
                self.group("元素", values, &self.value(item)?, false)?;
                none()
            }
            Pop(array) => {
                let (shape, _) = self.writable(*array)?;
                let Layout::Array(item) = shape else {
                    return Err(format!("{array} 不是动态数组"));
                };
                self.optional(item, results)
            }
            Erase(array, index) => {
                let (shape, _) = self.writable(*array)?;
                require(matches!(shape, Layout::Array(_)), || {
                    format!("{array} 不是动态数组")
                })?;
                of(*index, is_i32, "i32 下标")?;
                none()
            }
            Sort(array) => {
                let (shape, _) = self.writable(*array)?;
                require(
                    matches!(shape, Layout::Array(item) if self.layouts.get(item) == Some(&Layout::I32)),
                    || format!("{array} 不是 i32 数组"),
                )?;
                none()
            }
            Clear(array) => {
                let (shape, _) = self.writable(*array)?;
                require(matches!(shape, Layout::Array(_)), || {
                    format!("{array} 不是动态数组")
                })?;
                none()
            }
            Put(map, key, values) => {
                let (shape, _) = self.writable(*map)?;
                let item = self.key(shape, *map, *key)?;
                self.group("写入的值", values, &self.value(item)?, false)?;
                none()
            }
            Remove(map, key) => {
                let (shape, _) = self.writable(*map)?;
                let item = self.key(shape, *map, *key)?;
                self.optional(item, results)
            }
            Destroy(entity) | Detach(entity, _) => {
                self.entity(*entity)?;
                if let Detach(_, name) = op {
                    self.component(name)?;
                }
                none()
            }
            Attach(entity, name, values) => {
                self.entity(*entity)?;
                let layout = self.component(name)?;
                self.group("组件的值", values, &self.value(layout)?, false)?;
                none()
            }
            Spawn => Self::results(results, &[Type::Word(Scalar::Entity)]),
            Snapshot => Self::results(results, &[Type::Word(Scalar::Snapshot)]),
            Schedule {
                target,
                args,
                delay,
            } => {
                self.arguments("定时任务", args, target)?;
                of(*delay, is_i32, "i32 延迟")?;
                none()
            }
            Start { target, args } => {
                self.arguments("启动任务", args, target)?;
                none()
            }
            Emit(layout, values) => {
                self.group("事件", values, &self.value(layout)?, false)?;
                none()
            }
            Print(text) => {
                of(*text, |ty| *ty == Type::Word(Scalar::Text), "文本")?;
                none()
            }
            FillCell(layer, index, color) => {
                of(*layer, is_integer, "整数")?;
                of(*index, is_integer, "整数")?;
                let f64 = Type::Word(Scalar::Number(Number::F64));
                self.group("颜色", color, &[f64.clone(), f64.clone(), f64], false)?;
                none()
            }
            PanelText(panel, text) => {
                of(*panel, |ty| matches!(ty, Type::Word(_)), "字")?;
                of(*text, |ty| *ty == Type::Word(Scalar::Text), "文本")?;
                none()
            }
            HostRequest(_, args) | ExternCall(_, args, _) => {
                for value in args.iter().flatten() {
                    require(!matches!(self.ty(*value)?, Type::Place(..)), || {
                        format!("外部调用只收值，{value} 是位置")
                    })?;
                }
                match op {
                    ExternCall(_, _, layout) => Self::results(results, &self.value(layout)?),
                    _ => none(),
                }
            }
            RawOp { raw, outputs } => {
                let usage = self.raw(raw, at, false)?;
                let expected = self.outputs(raw, at, outputs, &usage.writes, "输出")?;
                Self::results(results, &expected)
            }
        }
    }

    /// 根的结果：指向该布局的位置。
    fn root(&self, layout: &Id, results: &[Type]) -> Check {
        require(
            matches!(results, [Type::Place(_, result)] if result == layout),
            || format!("结果应是指向 {layout} 的位置"),
        )
    }

    /// 表的键：整数表用 i32，注册表用该注册表的编号。返回元素布局。
    fn key<'s>(&self, shape: &'s Layout, map: ValueId, key: ValueId) -> Result<&'s Id, String> {
        let ty = self.ty(key)?;
        match shape {
            Layout::Map(item) => {
                require(is_i32(ty), || format!("表键 {key} 应是 i32，类型是 {ty}"))?;
                Ok(item)
            }
            Layout::RegistryMap(registry, item) => {
                let expected = Type::Word(Scalar::Registry(registry.clone()));
                require(*ty == expected, || {
                    format!("表键 {key} 应是 {expected}，类型是 {ty}")
                })?;
                Ok(item)
            }
            _ => Err(format!("{map} 不是表")),
        }
    }

    /// 原样指令的输入：恰是原操作读的槽，值按槽类型承载。
    fn raw<'r>(&self, raw: &'r Raw, at: &Option<At>, terminal: bool) -> Result<Usage<'r>, String> {
        require(!control(&raw.op), || "控制操作不能作原样指令".into())?;
        let usage = usage(&raw.op);
        match (terminal, usage.second.is_some()) {
            (false, true) => return Err("有第二个出口的操作要用原样终结指令".into()),
            (true, false) => return Err("只有一个出口的操作要用原样指令".into()),
            _ => {}
        }
        let region = &self
            .frame_of(at)
            .ok_or("原样指令所在的帧不在帧表里")?
            .region;
        let slots = self
            .slots(region)
            .ok_or_else(|| format!("模块里没有函数 {region}，无从查槽表"))?;
        let reads: BTreeSet<&Id> = usage.reads.iter().copied().collect();
        require(raw.inputs.keys().collect::<BTreeSet<_>>() == reads, || {
            format!("输入应恰是原操作读的槽 {reads:?}")
        })?;
        for (slot, values) in &raw.inputs {
            let ty = slots
                .get(slot)
                .ok_or_else(|| format!("区域 {region} 没有槽 {slot}"))?;
            self.group(&format!("槽 {slot} "), values, &self.carry(ty)?, true)?;
        }
        Ok(usage)
    }

    /// 出口写的槽：恰是原操作在这条边上写的槽，返回承载它们的值的类型。
    fn outputs(
        &self,
        raw: &Raw,
        at: &Option<At>,
        outputs: &[Id],
        writes: &[&Id],
        what: &str,
    ) -> Result<Vec<Type>, String> {
        let region = &self
            .frame_of(at)
            .ok_or("原样指令所在的帧不在帧表里")?
            .region;
        let slots = self
            .slots(region)
            .ok_or_else(|| format!("模块里没有函数 {region}，无从查槽表"))?;
        let written: BTreeSet<&Id> = writes.iter().copied().collect();
        let listed: BTreeSet<&Id> = outputs.iter().collect();
        require(listed.len() == outputs.len() && listed == written, || {
            format!(
                "{what}应恰是 {:?} 在这条边上写的槽 {written:?}",
                name(&raw.op)
            )
        })?;
        let mut types = vec![];
        for slot in outputs {
            let ty = slots
                .get(slot)
                .ok_or_else(|| format!("区域 {region} 没有槽 {slot}"))?;
            types.extend(self.carry(ty)?);
        }
        Ok(types)
    }

    // —— 终结指令 ——

    fn end(&self, end: &Terminator) -> Check {
        let at = &end.at;
        let edges = match &end.term {
            Term::Br(condition, yes, no) => {
                let ty = self.ty(*condition)?;
                require(*ty == BOOL, || {
                    format!("条件 {condition} 应是布尔，类型是 {ty}")
                })?;
                vec![
                    Edge {
                        target: yes,
                        outputs: vec![],
                    },
                    Edge {
                        target: no,
                        outputs: vec![],
                    },
                ]
            }
            Term::Jump(target) => vec![Edge {
                target,
                outputs: vec![],
            }],
            Term::Ret(values) => {
                let result = self.value(&self.function.header.signature.result)?;
                self.group("返回值", values, &result, false)?;
                vec![]
            }
            Term::Yield { state, next } => {
                self.state(state, at, None, next)?;
                vec![Edge {
                    target: next,
                    outputs: vec![],
                }]
            }
            Term::Call {
                callee,
                args,
                state,
                next,
            } => {
                self.arguments("调用", args, callee)?;
                let outputs = self.value(&self.signature(callee)?.result)?;
                if let Some(state) = state {
                    self.state(state, at, Some(&outputs), next)?;
                }
                vec![Edge {
                    target: next,
                    outputs,
                }]
            }
            Term::Next {
                lower,
                window,
                state,
                next,
            } => {
                let frame = self.frame_of(at).ok_or("所在的帧不在帧表里")?;
                let expected = self
                    .module
                    .functions
                    .get(&frame.region)
                    .and_then(|function| function.header.lower.as_ref());
                require(expected == Some(lower), || {
                    format!("下层应是所在帧区域 {} 的下层 {expected:?}", frame.region)
                })?;
                self.arguments("进入下层", window, lower)?;
                let outputs = self.value(&self.signature(lower)?.result)?;
                if let Some(state) = state {
                    self.state(state, at, Some(&outputs), next)?;
                }
                vec![Edge {
                    target: next,
                    outputs,
                }]
            }
            Term::RawTerm {
                raw,
                normal,
                exhausted,
            } => {
                let usage = self.raw(raw, at, true)?;
                let spent = usage
                    .second
                    .as_ref()
                    .map_or(&[][..], |second| &second.writes);
                let first = self.outputs(raw, at, &normal.outputs, &usage.writes, "正常出口")?;
                let second = self.outputs(raw, at, &exhausted.outputs, spent, "耗尽出口")?;
                vec![
                    Edge {
                        target: &normal.target,
                        outputs: first,
                    },
                    Edge {
                        target: &exhausted.target,
                        outputs: second,
                    },
                ]
            }
        };
        for edge in edges {
            self.edge(&edge)?;
        }
        Ok(())
    }

    /// 出边：后继存在、不是入口，参数依次是输出与实参。
    fn edge(&self, edge: &Edge) -> Check {
        let block = edge.target.block;
        let index = *self
            .index
            .get(&block)
            .ok_or_else(|| format!("跳到不存在的块 {block}"))?;
        require(index != 0, || "入口块不能是跳转目标".into())?;
        let params = &self.function.blocks[index].params;
        let mut actual = edge.outputs.clone();
        for value in &edge.target.args {
            actual.push(self.ty(*value)?.clone());
        }
        let expected: Vec<Type> = params.iter().map(|(_, ty)| ty.clone()).collect();
        require(actual == expected, || {
            format!(
                "去 {block} 的值是 {}（出口输出在前），参数是 {}",
                list(&actual),
                list(&expected)
            )
        })
    }

    /// 帧状态：槽属于所在帧的区域，窗口完整，结果槽与调用结果相符，归属同帧，后继只收帧状态里的值。
    fn state(
        &self,
        state: &FrameState,
        at: &Option<At>,
        outputs: Option<&[Type]>,
        next: &Target,
    ) -> Check {
        let frame = self.frame_of(at).ok_or("挂起点所在的帧不在帧表里")?;
        let region = &frame.region;
        let slots = self
            .slots(region)
            .ok_or_else(|| format!("模块里没有函数 {region}，无从查槽表"))?;
        let signature = self.signature(region)?;
        let params: BTreeSet<&Id> = signature.params.iter().map(|(name, _)| name).collect();
        require(
            state.window.keys().collect::<BTreeSet<_>>() == params,
            || format!("参数窗口应是区域 {region} 的完整参数 {params:?}"),
        )?;
        for (slot, values) in state.slots.iter().chain(&state.window) {
            let ty = slots
                .get(slot)
                .ok_or_else(|| format!("帧状态的槽 {slot} 不在区域 {region} 的槽表里"))?;
            self.group(
                &format!("帧状态的槽 {slot} "),
                values,
                &self.carry(ty)?,
                true,
            )?;
        }
        match (outputs, &state.result) {
            (None, None) => {}
            (None, Some(slot)) => return Err(format!("挂起不是调用，不该有结果槽 {slot}")),
            (Some(_), None) => return Err("可能挂起的调用要写结果槽".into()),
            (Some(outputs), Some(slot)) => {
                let ty = slots
                    .get(slot)
                    .ok_or_else(|| format!("结果槽 {slot} 不在区域 {region} 的槽表里"))?;
                require(self.carry(ty)? == outputs, || {
                    format!("结果槽 {slot} 的类型与调用结果 {} 不符", list(outputs))
                })?;
            }
        }
        require(state.owner == frame.owner, || {
            format!("帧状态的归属应同所在帧：{:?}", frame.owner)
        })?;
        let carried: BTreeSet<ValueId> = state_uses(state).collect();
        for value in &next.args {
            require(carried.contains(value), || {
                format!("挂起后继的实参 {value} 不在帧状态里")
            })?;
        }
        Ok(())
    }
}

fn list(types: &[Type]) -> String {
    let items: Vec<String> = types.iter().map(Type::to_string).collect();
    format!("({})", items.join(", "))
}

fn name(op: &ExecOp) -> String {
    match serde_json::to_value(op).unwrap() {
        Value::Object(map) => map.keys().next().unwrap().clone(),
        Value::String(name) => name,
        _ => unreachable!(),
    }
}
