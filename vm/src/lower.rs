//! 优化形降级成字节码。
//!
//! 输入是中端优化过的一个函数，输出是同名区域的 `Function`：入口参数的寄存器与执行形降级完全
//! 相同（调用者、原生桥和续体都按执行形签名传参），其余寄存器按 SSA 值分配，一个值一个寄存器；
//! 游标值沿块参数和原地推进连成一组，共用一个寄存器，所以推进游标从不复制。
//!
//! 指令选择：
//! - 纯运算、检查、计费、平铺值的读写换成 `Ins::Opt` 的字层面指令；
//! - 原样指令换回执行形指令：输入按槽类型拼成执行形的值，输出再拆回叶；包着的若是几种只在
//!   叶上做的运算（分支判断、比较、常量、记录与和型的构造、转换、数值内建），直接在叶上做；
//! - 未内联的调用和进入下层是 `Ins::Invoke`，门禁和计费已由前面的指令做过；
//! - 块参数在每条入边上做并行复制；断言不生成代码，只被断言用到的纯指令一并删去。
//!
//! 位点：可失败的指令带中端指令上的位点，原样指令带执行形操作的位点（相位照旧由执行循环加）；
//! 不失败的指令沿用前一条带位点指令的位点。
//!
//! 尚未支持的构造（挂起点、内联帧里的局部、计费局部化、可挂起函数里文本落在和型载荷里等）
//! 返回原因，调用者保留执行形降级的版本。

use crate::{
    code::{Function, Ins, Reg, Register, RegisterLayout, WordLayout, instruction, word_layout},
    opt::{Carried, Leaf, OptOp, Reinterpret, Resume, Shape, Step, Unary},
};
use faux_exec::{
    abi::{Id, Layout, Names, Ty},
    ir::{Builtin, Config, Op as ExecOp, Program, Site},
    model::Fault,
    number::{Number, Overflow},
};
use faux_mid::{
    ir::{
        self as mid, Access, ArithOp, BlockId, ChargeClass, Cmp, FrameId, FrameState, Inst, OnOverflow,
        Op, Raw, Scalar, Target, Term, Type, ValueId,
    },
    verify::{op_uses, term_uses},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

/// 跳转目标在降级时先写成标号，排完之后换成位置。
type Label = usize;

/// 执行形槽寄存器里的值怎样转到承载它的值上。
enum Transfer {
    Copy(Reg),
    Unpack(Vec<Reg>, Shape),
}

/// 降级一个函数。`entries` 是区域名到函数序号，`canonical` 是同一区域的执行形降级。
pub(crate) fn function(
    program: &Program,
    entries: &Names<usize>,
    canonical: &Function,
    source: &mid::Function,
) -> Result<Function, String> {
    let mut lower = Lower::new(program, entries, canonical, source)?;
    lower.run()?;
    Ok(lower.finish())
}

fn cursor(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Opaque(
            Ty::Cursor(_)
                | Ty::EntityCursor(_)
                | Ty::QueryCursor(..)
                | Ty::ArrayCursor(..)
                | Ty::FrozenCursor(_)
                | Ty::InputCursor(_)
        )
    )
}

fn cursor_ty(ty: &Ty) -> bool {
    matches!(
        ty,
        Ty::Cursor(_)
            | Ty::EntityCursor(_)
            | Ty::QueryCursor(..)
            | Ty::ArrayCursor(..)
            | Ty::FrozenCursor(_)
            | Ty::InputCursor(_)
    )
}

fn targets(term: &Term) -> Vec<&Target> {
    match term {
        Term::Br(_, yes, no) => vec![yes, no],
        Term::Jump(target)
        | Term::Yield { next: target, .. }
        | Term::Call { next: target, .. }
        | Term::Next { next: target, .. } => vec![target],
        Term::RawTerm {
            normal, exhausted, ..
        } => vec![&normal.target, &exhausted.target],
        Term::Ret(_) => vec![],
    }
}

/// 形状里没有文本。
fn textless(shape: &Shape) -> bool {
    match shape {
        Shape::Leaf(leaf) => *leaf != Leaf::Text,
        Shape::Record(fields) | Shape::Sum(fields, _) => fields.iter().all(|(_, shape)| textless(shape)),
    }
}

/// 不失败、无副作用、结果没人用时可以删去的指令。
fn removable(op: &Op) -> bool {
    use Op::*;
    match op {
        Const(_) | Icmp(..) | Arith(..) | OvArith(..) | FitI32(_) | NarrowI32(_)
        | IndexInBounds(..) | Select(..) | BorrowRead(_) | PackOptional(_) | IsCase(..)
        | Payload(..) | Min(..) | Max(..) | Clamp(..) | Floor(_) | SinTurns(_) | Disjoint(_)
        | EqBits(..) | Fcmp(..) | TotalCmp(..) | Farith(..) | Fconvert(_) | Valid(_) | Len(_)
        | Tag(_) | Installed(..) | Load(_) | ProjField(..) | ProjCase(..) | ProjIndex(..)
        | ProjKey(..) | Resource(_) | HasKey(..) | CanTakeLocal(_) => true,
        RawOp { raw, .. } => matches!(
            raw.op,
            ExecOp::IsCase(..)
                | ExecOp::Equal(..)
                | ExecOp::Const(..)
                | ExecOp::Int(..)
                | ExecOp::PackRecord(..)
                | ExecOp::PackSum(..)
                | ExecOp::Copy(..)
                | ExecOp::Less(..)
        ),
        _ => false,
    }
}

struct Lower<'a> {
    program: &'a Program,
    cfg: &'a Config,
    entries: &'a Names<usize>,
    canonical: &'a Function,
    source: &'a mid::Function,
    blocks: BTreeMap<BlockId, usize>,
    types: BTreeMap<ValueId, Type>,
    /// 值的定义；块参数没有。
    defs: BTreeMap<ValueId, (usize, usize)>,
    /// 生成代码会用到的值（断言不算）；没人用的可删指令不生成。
    needed: BTreeSet<ValueId>,
    /// 游标的合并：值 → 代表。
    parent: BTreeMap<ValueId, ValueId>,
    /// 只被紧跟的检查用到的有效性或可取走判断：值 → 位置。
    deferred: BTreeMap<ValueId, (bool, ValueId)>,
    regs: BTreeMap<ValueId, Reg>,
    names: Vec<String>,
    tys: Vec<Ty>,
    layout: Vec<Register>,
    words: usize,
    sides: usize,
    ops: Vec<Ins>,
    sites: Vec<Site>,
    labels: Vec<String>,
    label_pc: Vec<Option<usize>>,
    block_label: BTreeMap<BlockId, Label>,
    site: Site,
    resume: Vec<Resume>,
    /// 有局部的内联帧 → 放它激活号的寄存器。
    activations: BTreeMap<FrameId, Reg>,
    /// 没有挂起点的函数把常量和资源根提到入口执行一次（挂起点之后的值只能来自规范帧）。
    hoist: bool,
    prologue: Vec<(Ins, Site, String)>,
    prologue_at: usize,
    /// 只由常量指令写过一次的字寄存器及其值，装载时据此折叠。
    known: BTreeMap<Reg, u64>,
    /// 本块里已检查过（条件为真）的寄存器。
    checked: BTreeSet<Reg>,
    /// 本块里纯运算的结果：运算 → 寄存器。
    cse: BTreeMap<String, Reg>,
    /// 并进后面访问的检查链：本块里跳过的指令序号；访问指令序号 → 报故障的位点、是否先查 i32。
    skip: BTreeSet<usize>,
    access: BTreeMap<usize, (Site, bool)>,
    pending_access: Option<(Site, bool)>,
    /// 每个值被用到的次数（断言也算）。
    use_counts: BTreeMap<ValueId, usize>,
    /// 只有一个前驱、由它按分支编号转移过来的块：分支编号的值、是否相等、序号。
    tag_facts: BTreeMap<BlockId, (ValueId, bool, u64)>,
    tag_fact: Option<(ValueId, bool, u64)>,
}

impl<'a> Lower<'a> {
    fn new(
        program: &'a Program,
        entries: &'a Names<usize>,
        canonical: &'a Function,
        source: &'a mid::Function,
    ) -> Result<Self, String> {
        let mut lower = Self {
            program,
            cfg: &program.config,
            entries,
            canonical,
            source,
            blocks: source
                .blocks
                .iter()
                .enumerate()
                .map(|(index, block)| (block.id, index))
                .collect(),
            types: BTreeMap::new(),
            defs: BTreeMap::new(),
            needed: BTreeSet::new(),
            parent: BTreeMap::new(),
            deferred: BTreeMap::new(),
            regs: BTreeMap::new(),
            names: vec![],
            tys: vec![],
            layout: vec![],
            words: 0,
            sides: 0,
            ops: vec![],
            sites: vec![],
            labels: vec![],
            label_pc: vec![],
            block_label: BTreeMap::new(),
            site: canonical.sites[0].clone(),
            resume: vec![],
            activations: BTreeMap::new(),
            hoist: !source.blocks.iter().any(|block| {
                matches!(
                    block.end.term,
                    Term::Yield { .. } | Term::Call { state: Some(_), .. } | Term::Next { state: Some(_), .. }
                )
            }),
            prologue: vec![],
            prologue_at: 0,
            known: BTreeMap::new(),
            checked: BTreeSet::new(),
            cse: BTreeMap::new(),
            skip: BTreeSet::new(),
            access: BTreeMap::new(),
            pending_access: None,
            use_counts: BTreeMap::new(),
            tag_facts: BTreeMap::new(),
            tag_fact: None,
        };
        for block in &source.blocks {
            for inst in &block.body {
                for value in op_uses(&inst.op) {
                    *lower.use_counts.entry(value).or_default() += 1;
                }
            }
            for value in term_uses(&block.end.term) {
                *lower.use_counts.entry(value).or_default() += 1;
            }
        }
        for (index, block) in source.blocks.iter().enumerate() {
            for (value, ty) in &block.params {
                lower.types.insert(*value, ty.clone());
            }
            for (position, inst) in block.body.iter().enumerate() {
                for (value, ty) in &inst.results {
                    lower.types.insert(*value, ty.clone());
                    lower.defs.insert(*value, (index, position));
                }
            }
        }
        lower.check_supported()?;
        lower.coalesce()?;
        lower.liveness_of_code();
        Ok(lower)
    }

    // —— 支持范围 ——

    fn check_supported(&self) -> Result<(), String> {
        let f0 = &self.source.frames[0];
        for block in &self.source.blocks {
            for inst in &block.body {
                let frame = inst.at.as_ref().map_or(FrameId(0), |at| at.frame);
                match &inst.op {
                    Op::MeterGuard(..)
                    | Op::ReadLedger
                    | Op::WriteLedger(..)
                    | Op::ChargeLocal(..)
                    | Op::MeterGuardLocal(..)
                    | Op::DebitLocal(..) => return Err("计费局部化".into()),
                    Op::HostRequest(..) => return Err("未注册回调的外部调用".into()),
                    Op::Start { .. } if self.source.frames[frame.0 as usize].owner != f0.owner => {
                        return Err("内联帧的计量归属不同".into());
                    }
                    Op::Const(_) if matches!(inst.results[0].1, Type::Bits) => {
                        return Err("裸字常量".into());
                    }
                    Op::RawOp { .. } => {
                        if self.source.frames[frame.0 as usize].owner != f0.owner {
                            return Err("内联帧的计量归属不同".into());
                        }
                    }
                    _ => {}
                }
                for (_, ty) in &inst.results {
                    self.check_type(ty)?;
                }
            }
            for (_, ty) in &block.params {
                self.check_type(ty)?;
            }
            if let Term::RawTerm { .. } = &block.end.term {
                let frame = block.end.at.as_ref().map_or(FrameId(0), |at| at.frame);
                if self.source.frames[frame.0 as usize].owner != f0.owner {
                    return Err("内联帧的计量归属不同".into());
                }
            }
        }
        Ok(())
    }

    fn check_type(&self, ty: &Type) -> Result<(), String> {
        if let Type::Word(Scalar::Tag(layout)) = ty {
            self.shape(layout)?;
        }
        Ok(())
    }

    // —— 布局与形状 ——

    fn flat(&self, layout: &str) -> bool {
        match &self.cfg.layouts[layout] {
            layout @ (Layout::Record(_) | Layout::Sum(_)) => layout.member_types().into_iter().all(|ty| self.flat(ty)),
            Layout::Array(_)
            | Layout::Map(_)
            | Layout::FixedArray(..)
            | Layout::RegistryMap(..)
            | Layout::SaveTicket => false,
            _ => true,
        }
    }

    fn leaf(&self, layout: &str) -> Leaf {
        match &self.cfg.layouts[layout] {
            Layout::Bool => Leaf::Bool,
            Layout::Entity => Leaf::Entity,
            Layout::Snapshot => Leaf::Snapshot,
            Layout::Text => Leaf::Text,
            Layout::RegistryId(_) => Leaf::Registry,
            other => Leaf::Number(Number::of(other).unwrap()),
        }
    }

    /// 平铺布局的形状。和型载荷里的叶都放进一个字：文本放本帧文本表的编号。
    fn shape(&self, layout: &str) -> Result<Shape, String> {
        Ok(match &self.cfg.layouts[layout] {
            Layout::Record(fields) => Shape::Record(
                fields
                    .iter()
                    .map(|(field, ty)| Ok((field.clone(), self.shape(ty)?)))
                    .collect::<Result<_, String>>()?,
            ),
            Layout::Sum(arms) => {
                let arms: Vec<(String, Shape)> = arms
                    .iter()
                    .map(|(arm, ty)| Ok((arm.clone(), self.shape(ty)?)))
                    .collect::<Result<_, String>>()?;
                fn plain(shape: &Shape) -> bool {
                    match shape {
                        Shape::Leaf(Leaf::Text) => false,
                        Shape::Leaf(_) => true,
                        Shape::Record(fields) | Shape::Sum(fields, _) => {
                            fields.iter().all(|(_, shape)| plain(shape))
                        }
                    }
                }
                // 载荷里的文本是本帧文本表的编号，不能活过挂起点。
                if !self.hoist && !arms.iter().all(|(_, shape)| plain(shape)) {
                    return Err(format!("可挂起函数里和型 {layout} 的载荷含文本"));
                }
                let width = arms.iter().map(|(_, shape)| shape.width()).max().unwrap_or(0);
                Shape::Sum(arms, width)
            }
            Layout::Array(_)
            | Layout::Map(_)
            | Layout::FixedArray(..)
            | Layout::RegistryMap(..)
            | Layout::SaveTicket => return Err(format!("{layout} 不平铺")),
            _ => Shape::Leaf(self.leaf(layout)),
        })
    }

    /// 一个执行形槽在优化形里平铺时的形状；不平铺（位置、游标、含容器的值）时没有。
    fn carried(&self, ty: &Ty) -> Result<Option<Shape>, String> {
        match ty {
            Ty::Value(layout) if self.flat(layout) => Ok(Some(self.shape(layout)?)),
            _ => Ok(None),
        }
    }

    fn arms(&self, layout: &str) -> Vec<String> {
        let Layout::Sum(arms) = &self.cfg.layouts[layout] else {
            unreachable!("{layout} 不是和型")
        };
        arms.keys().cloned().collect()
    }

    fn arm_index(&self, layout: &str, arm: &str) -> u64 {
        self.arms(layout).iter().position(|name| name == arm).unwrap() as u64
    }

    fn slot_ty(&self, frame: FrameId, slot: &Id) -> Ty {
        let region = &self.source.frames[frame.0 as usize].region;
        let header = &self.program.regions[region].header;
        header
            .slots
            .get(slot)
            .or_else(|| {
                header
                    .signature
                    .params
                    .iter()
                    .find(|(name, _)| name == slot)
                    .map(|(_, ty)| ty)
            })
            .unwrap_or_else(|| panic!("{region} 没有槽 {slot}"))
            .clone()
    }

    fn key_for(&self, wanted: impl Fn(&str, &Layout) -> bool) -> Option<String> {
        self.cfg
            .layouts
            .iter()
            .find(|(key, layout)| wanted(key, layout))
            .map(|(key, _)| key.clone())
    }

    /// SSA 值的寄存器类型：执行形槽类型（字寄存器还带字的解释）。
    fn carrier(&self, ty: &Type) -> (Ty, Option<WordLayout>) {
        let value = |key: String| {
            let ty = Ty::Value(key);
            let word = word_layout(&ty, self.cfg);
            (ty, word)
        };
        let placeholder = |name: &str| (Ty::Value(name.into()), Some(WordLayout::Unsigned));
        match ty {
            Type::Word(Scalar::Text) => value(if self.cfg.layouts.get("text") == Some(&Layout::Text) {
                "text".into()
            } else {
                self.key_for(|_, layout| *layout == Layout::Text).expect("会话没有文本布局")
            }),
            Type::Word(Scalar::Number(number)) => {
                let exact = self.key_for(|key, layout| {
                    Number::of(layout) == Some(*number)
                        && (key == "i32" || !matches!(layout, Layout::I32))
                });
                match exact.or_else(|| self.key_for(|_, layout| Number::of(layout) == Some(*number))) {
                    Some(key) => value(key),
                    None => placeholder("$word"),
                }
            }
            Type::Word(Scalar::Bool) => value(
                if self.cfg.layouts.get("bool") == Some(&Layout::Bool) {
                    "bool".into()
                } else {
                    self.key_for(|_, layout| *layout == Layout::Bool).expect("会话没有布尔布局")
                },
            ),
            Type::Word(Scalar::Entity) => if self.cfg.layouts.get("entity") == Some(&Layout::Entity) {
                value("entity".into())
            } else {
                self.key_for(|_, layout| *layout == Layout::Entity).map_or_else(|| placeholder("$entity"), value)
            },
            Type::Word(Scalar::Snapshot) => self
                .key_for(|_, layout| *layout == Layout::Snapshot)
                .map_or_else(|| placeholder("$snapshot"), value),
            Type::Word(Scalar::Registry(_)) => placeholder("$entry"),
            Type::Word(Scalar::Tag(_)) => placeholder("$tag"),
            Type::Bits => placeholder("$bits"),
            Type::Place(Access::Inout, layout) => (Ty::Inout(layout.clone()), None),
            Type::Place(Access::ReadOnly, layout) => (Ty::ReadOnly(layout.clone()), None),
            Type::Opaque(ty) => (ty.clone(), word_layout(ty, self.cfg)),
        }
    }

    // —— 游标合并与死代码 ——

    fn find(&self, mut value: ValueId) -> ValueId {
        while let Some(next) = self.parent.get(&value) {
            value = *next;
        }
        value
    }

    fn union(&mut self, left: ValueId, right: ValueId) {
        let (left, right) = (self.find(left), self.find(right));
        if left != right {
            self.parent.insert(right.max(left), right.min(left));
        }
    }

    /// 游标沿块参数和原地推进合成一组共用寄存器；同组的值不能同时活着（按 SSA 的活跃区间判定）。
    fn coalesce(&mut self) -> Result<(), String> {
        let mut pairs = vec![];
        for block in &self.source.blocks {
            for target in targets(&block.end.term) {
                let params = &self.source.blocks[self.blocks[&target.block]].params;
                let skip = params.len() - target.args.len();
                for (arg, (param, ty)) in target.args.iter().zip(&params[skip..]) {
                    if cursor(ty) {
                        pairs.push((*arg, *param));
                    }
                }
            }
            for inst in &block.body {
                if let Op::RawOp { raw, outputs } = &inst.op {
                    let mut values = inst.results.iter().map(|(value, _)| *value);
                    for slot in outputs {
                        let ty = self.slot_ty(inst.at.as_ref().unwrap().frame, slot);
                        let count = self.carried(&ty)?.map_or(1, |shape| shape.width());
                        let produced: Vec<_> = values.by_ref().take(count).collect();
                        if cursor_ty(&ty) && let Some(input) = raw.inputs.get(slot) {
                            pairs.push((input[0], produced[0]));
                        }
                    }
                }
            }
            if let Term::RawTerm {
                raw,
                normal,
                exhausted,
            } = &block.end.term
            {
                let frame = block.end.at.as_ref().unwrap().frame;
                for exit in [normal, exhausted] {
                    let params = &self.source.blocks[self.blocks[&exit.target.block]].params;
                    let mut position = 0;
                    for slot in &exit.outputs {
                        let ty = self.slot_ty(frame, slot);
                        let count = self.carried(&ty)?.map_or(1, |shape| shape.width());
                        if cursor_ty(&ty) && let Some(input) = raw.inputs.get(slot) {
                            pairs.push((input[0], params[position].0));
                        }
                        position += count;
                    }
                }
            }
        }
        if pairs.is_empty() {
            return Ok(());
        }
        for (left, right) in &pairs {
            self.union(*left, *right);
        }
        let interference = self.cursor_interference();
        for (left, right) in interference {
            if self.find(left) == self.find(right) {
                return Err(format!("游标 {left} 与 {right} 同时活着"));
            }
        }
        Ok(())
    }

    /// 同时活着的游标值对。
    fn cursor_interference(&self) -> Vec<(ValueId, ValueId)> {
        let is_cursor = |value: &ValueId| self.types.get(value).is_some_and(cursor);
        let count = self.source.blocks.len();
        let mut live_in: Vec<BTreeSet<ValueId>> = vec![BTreeSet::new(); count];
        let successors: Vec<Vec<usize>> = self
            .source
            .blocks
            .iter()
            .map(|block| targets(&block.end.term).iter().map(|target| self.blocks[&target.block]).collect())
            .collect();
        let live_out = |live_in: &Vec<BTreeSet<ValueId>>, index: usize| -> BTreeSet<ValueId> {
            let mut out = BTreeSet::new();
            for &next in &successors[index] {
                out.extend(live_in[next].iter().copied());
            }
            out
        };
        let transfer = |index: usize, out: BTreeSet<ValueId>, pairs: Option<&mut Vec<(ValueId, ValueId)>>| -> BTreeSet<ValueId> {
            let block = &self.source.blocks[index];
            let mut live = out;
            let mut pairs = pairs;
            live.extend(term_uses(&block.end.term).into_iter().filter(is_cursor));
            for inst in block.body.iter().rev() {
                for (result, _) in &inst.results {
                    live.remove(result);
                    if is_cursor(result) && let Some(pairs) = pairs.as_deref_mut() {
                        pairs.extend(live.iter().map(|other| (*result, *other)));
                    }
                }
                live.extend(op_uses(&inst.op).into_iter().filter(is_cursor));
            }
            for (param, _) in &block.params {
                live.remove(param);
                if is_cursor(param) && let Some(pairs) = pairs.as_deref_mut() {
                    pairs.extend(live.iter().map(|other| (*param, *other)));
                }
            }
            live
        };
        loop {
            let mut changed = false;
            for index in (0..count).rev() {
                let input = transfer(index, live_out(&live_in, index), None);
                if input != live_in[index] {
                    live_in[index] = input;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let mut pairs = vec![];
        for index in 0..count {
            transfer(index, live_out(&live_in, index), Some(&mut pairs));
        }
        pairs
    }

    /// 生成代码需要哪些值：从有副作用的指令和终结指令出发，断言不算使用，可删指令只在结果被需要时生成。
    fn liveness_of_code(&mut self) {
        let mut needed = BTreeSet::new();
        let mut pending = vec![];
        for block in &self.source.blocks {
            pending.extend(direct_uses(&block.end.term));
            for inst in &block.body {
                if matches!(inst.op, Op::Assume(..)) || removable(&inst.op) {
                    continue;
                }
                pending.extend(op_uses(&inst.op));
            }
        }
        while let Some(value) = pending.pop() {
            if !needed.insert(value) {
                continue;
            }
            if let Some(&(block, position)) = self.defs.get(&value) {
                let inst = &self.source.blocks[block].body[position];
                if removable(&inst.op) {
                    pending.extend(op_uses(&inst.op));
                }
            }
        }
        // 块参数：被需要的参数，它在每条入边上的实参也被需要。
        loop {
            let before = needed.len();
            for block in &self.source.blocks {
                for target in targets(&block.end.term) {
                    let params = &self.source.blocks[self.blocks[&target.block]].params;
                    let skip = params.len() - target.args.len();
                    for (arg, (param, _)) in target.args.iter().zip(&params[skip..]) {
                        if needed.contains(param) && needed.insert(*arg) {
                            if let Some(&(block, position)) = self.defs.get(arg) {
                                let inst = &self.source.blocks[block].body[position];
                                let mut work = op_uses(&inst.op);
                                while let Some(value) = work.pop() {
                                    if needed.insert(value)
                                        && let Some(&(block, position)) = self.defs.get(&value)
                                    {
                                        let inst = &self.source.blocks[block].body[position];
                                        if removable(&inst.op) {
                                            work.extend(op_uses(&inst.op));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if needed.len() == before {
                break;
            }
        }
        self.needed = needed;
    }

    fn kept(&self, inst: &Inst) -> bool {
        !removable(&inst.op) || inst.results.iter().any(|(value, _)| self.needed.contains(value))
    }

    // —— 寄存器 ——

    fn push_reg(&mut self, name: String, ty: Ty, word: Option<WordLayout>) -> Reg {
        let reg = self.names.len();
        self.names.push(name);
        self.tys.push(ty);
        self.layout.push(match word {
            Some(word) => {
                self.words += 1;
                Register::Word(self.words - 1, word)
            }
            None => {
                self.sides += 1;
                Register::Side(self.sides - 1)
            }
        });
        reg
    }

    fn temp(&mut self, ty: &Type) -> Reg {
        let (slot, word) = self.carrier(ty);
        let name = format!("$t{}", self.names.len());
        self.push_reg(name, slot, word)
    }

    /// 放一个执行形槽值的新寄存器。
    fn slot_reg(&mut self, ty: &Ty) -> Reg {
        let word = word_layout(ty, self.cfg);
        let name = format!("$s{}", self.names.len());
        self.push_reg(name, ty.clone(), word)
    }

    fn reg(&mut self, value: ValueId) -> Reg {
        let value = self.find(value);
        if let Some(reg) = self.regs.get(&value) {
            return *reg;
        }
        let ty = self.types[&value].clone();
        let (slot, word) = self.carrier(&ty);
        let reg = self.push_reg(format!("{value}"), slot, word);
        self.regs.insert(value, reg);
        reg
    }

    fn regs(&mut self, values: &[ValueId]) -> Vec<Reg> {
        values.iter().map(|value| self.reg(*value)).collect()
    }

    fn is_word(&self, reg: Reg) -> bool {
        matches!(self.layout[reg], Register::Word(..))
    }

    /// 寄存器能否直接当作这个执行形槽类型的寄存器用：执行形指令和字节码校验都按寄存器的槽类型
    /// 解释它，所以类型必须相同。
    fn compatible(&self, reg: Reg, ty: &Ty) -> bool {
        self.tys[reg] == *ty && word_layout(ty, self.cfg).is_some() == self.is_word(reg)
    }

    /// 值本来的寄存器类别与这个现成寄存器一致，可以直接放在它里面。
    fn same_carrier(&self, value: ValueId, reg: Reg) -> bool {
        let (ty, word) = self.carrier(&self.types[&value]);
        match (self.layout[reg], word) {
            (Register::Word(_, have), Some(want)) => have == want,
            (Register::Side(_), None) => !matches!(&ty, Ty::Value(key) if key.starts_with('$')),
            _ => false,
        }
    }

    // —— 发射 ——

    fn emit(&mut self, ins: Ins) {
        let label = label_of(&ins);
        self.ops.push(ins);
        self.sites.push(self.site.clone());
        self.labels.push(label);
    }

    /// 常量和资源根：没有挂起点时放进入口序言。
    fn constant_ins(&mut self, ins: Ins) {
        if self.hoist {
            let label = label_of(&ins);
            self.prologue.push((ins, self.site.clone(), label));
        } else {
            self.emit(ins);
        }
    }

    fn opt(&mut self, op: OptOp) {
        if let Some(word) = self.fold(&op) {
            let dst = op.writes()[0];
            return self.opt(OptOp::Word(dst, word));
        }
        match op {
            OptOp::Word(dst, word) => {
                self.known.insert(dst, word);
                self.constant_ins(Ins::Opt(op));
            }
            OptOp::Entry(..) | OptOp::Value(..) => self.constant_ins(Ins::Opt(op)),
            op => self.emit(Ins::Opt(op)),
        }
    }

    /// 操作数全是已知常量的纯字运算在装载时算出；会失败的不折叠。
    fn fold(&self, op: &OptOp) -> Option<u64> {
        use crate::opt::eval::*;
        use OptOp as O;
        let known = |reg: &Reg| self.known.get(reg).copied();
        match op {
            O::Compare(_, cmp, signed, left, right) => {
                let (left, right) = (known(left)?, known(right)?);
                let order = if *signed { (left as i64).cmp(&(right as i64)) } else { left.cmp(&right) };
                Some(u64::from(holds(*cmp, order)))
            }
            O::Arith(_, op, number, left, right) | O::Checked(_, op, number, left, right) => {
                arith(*op, *number, known(left)?, known(right)?).ok()
            }
            O::Shift(_, None, op, number, signed, left, right) => {
                shift(*op, *number, *signed, known(left)?, known(right)?).ok()
            }
            O::Convert(_, from, to, src) => convert(*from, *to, known(src)?).ok(),
            O::Float(_, op, single, left, right) => {
                let (left, right) = (real(*single, known(left)?), real(*single, known(right)?));
                Some(float(*single, match op {
                    mid::FloatOp::Add => left + right,
                    mid::FloatOp::Sub => left - right,
                    mid::FloatOp::Mul => left * right,
                    mid::FloatOp::Div => left / right,
                    mid::FloatOp::Rem => left % right,
                }))
            }
            O::IsTag(_, tag, index) => Some(u64::from(known(tag)? == *index)),
            O::Bound(_, max, number, left, right) => {
                let (first, second) = (known(left)?, known(right)?);
                let greater = order(*number, first, second).is_gt();
                Some(if *max == greater { first } else { second })
            }
            O::Bits(_, builtin, left, right) => {
                Some(faux_exec::builtin::bitwise_words(*builtin, known(left)?, known(right)?))
            }
            O::Clamp(_, number, value, low, high) => {
                let (first, second, high) = (known(value)?, known(low)?, known(high)?);
                let lower = if order(*number, first, second).is_gt() { first } else { second };
                Some(if order(*number, lower, high).is_gt() { high } else { lower })
            }
            O::Select(_, test, yes, no) => {
                if known(test)? != 0 { known(yes) } else { known(no) }
            }
            _ => None,
        }
    }

    fn at(&mut self, at: &Option<mid::At>) {
        if let Some(at) = at {
            self.site = at.site.clone();
        }
    }

    fn label(&mut self) -> Label {
        self.label_pc.push(None);
        self.label_pc.len() - 1
    }

    fn place(&mut self, label: Label) {
        self.label_pc[label] = Some(self.ops.len());
    }

    fn block_label(&mut self, block: BlockId) -> Label {
        if let Some(label) = self.block_label.get(&block) {
            return *label;
        }
        let label = self.label();
        self.block_label.insert(block, label);
        label
    }

    fn copy(&mut self, dst: Reg, src: Reg) {
        if dst == src {
            return;
        }
        match (self.is_word(dst), self.is_word(src)) {
            (true, true) => self.opt(OptOp::Move(dst, src)),
            (false, false) => self.opt(OptOp::Clone(dst, src)),
            _ => panic!("寄存器类别不符：{} ← {}", self.names[dst], self.names[src]),
        }
    }

    /// 并行复制。
    fn moves(&mut self, pairs: Vec<(Reg, Reg)>) {
        let mut pending: Vec<(Reg, Reg)> = pairs.into_iter().filter(|(dst, src)| dst != src).collect();
        while !pending.is_empty() {
            if let Some(index) = pending
                .iter()
                .position(|(dst, _)| !pending.iter().any(|(_, src)| src == dst))
            {
                let (dst, src) = pending.remove(index);
                self.copy(dst, src);
                continue;
            }
            let (_, src) = pending[0];
            let (ty, word) = (self.tys[src].clone(), match self.layout[src] {
                Register::Word(_, word) => Some(word),
                Register::Side(_) => None,
            });
            let name = format!("$m{}", self.names.len());
            let temp = self.push_reg(name, ty, word);
            self.copy(temp, src);
            for (_, source) in &mut pending {
                if *source == src {
                    *source = temp;
                }
            }
        }
    }

    // —— 槽与叶的换算 ——

    /// 承载一个执行形槽的寄存器：平铺值拼成执行形的值。
    fn canonical(&mut self, values: &[ValueId], ty: &Ty) -> Result<Reg, String> {
        match self.carried(ty)? {
            Some(shape) => {
                if let ([value], Shape::Leaf(_)) = (values, &shape) {
                    let reg = self.reg(*value);
                    if self.compatible(reg, ty) {
                        return Ok(reg);
                    }
                }
                let srcs = self.regs(values);
                let dst = self.slot_reg(ty);
                if let (Shape::Leaf(Leaf::Registry), [src]) = (&shape, srcs.as_slice()) {
                    self.opt(OptOp::EntryName(dst, *src));
                } else {
                    self.opt(OptOp::Pack(dst, Rc::new(shape), srcs));
                }
                Ok(dst)
            }
            None => {
                let [value] = values else {
                    return Err(format!("{ty:?} 应由一个值承载"));
                };
                let reg = self.reg(*value);
                if self.compatible(reg, ty) || cursor_ty(ty) {
                    return Ok(reg);
                }
                // 位置的权限不同（可写当只读用）等：复制到按槽类型声明的寄存器。
                let dst = self.slot_reg(ty);
                self.copy(dst, reg);
                Ok(dst)
            }
        }
    }

    /// 执行形指令写一个槽：返回它写的寄存器，以及之后要拆回叶的（叶寄存器、形状）。
    fn output(&mut self, values: &[ValueId], ty: &Ty) -> Result<(Reg, Option<(Vec<Reg>, Shape)>), String> {
        match self.carried(ty)? {
            Some(shape) => {
                if let ([value], Shape::Leaf(_)) = (values, &shape) {
                    let reg = self.reg(*value);
                    if self.compatible(reg, ty) {
                        return Ok((reg, None));
                    }
                }
                let dsts = self.regs(values);
                Ok((self.slot_reg(ty), Some((dsts, shape))))
            }
            None => {
                let [value] = values else {
                    return Err(format!("{ty:?} 应由一个值承载"));
                };
                let reg = self.reg(*value);
                if self.compatible(reg, ty) || cursor_ty(ty) {
                    return Ok((reg, None));
                }
                Err(format!("{ty:?} 与承载它的值类型不同"))
            }
        }
    }

    fn unpack(&mut self, pending: Option<(Vec<Reg>, Shape)>, src: Reg) {
        if let Some((dsts, shape)) = pending {
            if !dsts.is_empty() {
                self.opt(OptOp::Unpack(dsts, Rc::new(shape), src));
            }
        }
    }

    /// 执行形值常量拆成叶并写进各叶寄存器。
    fn constant_leaves(&mut self, shape: &Shape, value: &Value, dsts: &mut impl Iterator<Item = Reg>) {
        match shape {
            Shape::Leaf(leaf) => {
                let dst = dsts.next().unwrap();
                self.constant_leaf(leaf, value, dst);
            }
            Shape::Record(fields) => {
                for (field, shape) in fields {
                    self.constant_leaves(shape, &value[field], dsts);
                }
            }
            Shape::Sum(arms, width) => {
                let (tag, payload) = value.as_object().unwrap().iter().next().unwrap();
                let index = arms.iter().position(|(arm, _)| arm == tag).unwrap();
                let dst = dsts.next().unwrap();
                self.opt(OptOp::Word(dst, index as u64));
                let shape = &arms[index].1;
                let mut payload_regs: Vec<Reg> = dsts.by_ref().take(*width).collect();
                let rest = payload_regs.split_off(shape.width());
                self.constant_payload(shape, payload, &mut payload_regs.into_iter());
                for dst in rest {
                    self.opt(OptOp::Word(dst, 0));
                }
            }
        }
    }

    /// 和型载荷里的常量：文本先放旁寄存器再登记成编号。
    fn constant_payload(&mut self, shape: &Shape, value: &Value, dsts: &mut impl Iterator<Item = Reg>) {
        match shape {
            Shape::Leaf(Leaf::Text) => {
                let text = self.temp(&Type::Word(Scalar::Text));
                self.opt(OptOp::Value(text, Rc::new(value.clone())));
                let dst = dsts.next().unwrap();
                self.opt(OptOp::TextWord(dst, text));
            }
            Shape::Record(fields) => {
                for (field, shape) in fields {
                    self.constant_payload(shape, &value[field], dsts);
                }
            }
            other => self.constant_leaves(other, value, dsts),
        }
    }

    fn constant_leaf(&mut self, leaf: &Leaf, value: &Value, dst: Reg) {
        let word = match leaf {
            Leaf::Number(Number::Integer { signed: true, .. } | Number::Fix) => {
                value.as_i64().unwrap() as u64
            }
            Leaf::Number(_) | Leaf::Entity | Leaf::Snapshot => value.as_u64().unwrap(),
            Leaf::Bool => u64::from(value.as_bool().unwrap()),
            Leaf::Tag(arms) => arms.iter().position(|arm| Some(arm.as_str()) == value.as_str()).unwrap() as u64,
            Leaf::Registry => {
                return self.opt(OptOp::Entry(dst, value.as_str().unwrap().into()));
            }
            Leaf::Text => return self.opt(OptOp::Value(dst, Rc::new(value.clone()))),
        };
        self.opt(OptOp::Word(dst, word));
    }

    // —— 主流程 ——

    /// 只有一条跳转、没有参数也没有指令的块直接接到它的目标。
    fn forward(&self, target: &Target) -> Target {
        let mut current = target.clone();
        let mut seen = BTreeSet::new();
        while current.args.is_empty() && seen.insert(current.block) {
            let block = &self.source.blocks[self.blocks[&current.block]];
            match &block.end.term {
                Term::Jump(next)
                    if block.params.is_empty()
                        && block.body.iter().all(|inst| !self.kept(inst) || matches!(inst.op, Op::Assume(..))) =>
                {
                    current = next.clone();
                }
                _ => break,
            }
        }
        current
    }

    fn order(&self) -> Vec<usize> {
        let mut order = vec![];
        let mut seen = BTreeSet::new();
        fn visit(lower: &Lower, block: usize, seen: &mut BTreeSet<usize>, order: &mut Vec<usize>) {
            if !seen.insert(block) {
                return;
            }
            let term = &lower.source.blocks[block].end.term;
            let mut next: Vec<_> = targets(term)
                .into_iter()
                .map(|target| lower.blocks[&lower.forward(target).block])
                .collect();
            next.reverse();
            for target in next {
                visit(lower, target, seen, order);
            }
            order.push(block);
        }
        visit(self, 0, &mut seen, &mut order);
        order.reverse();
        order
    }

    fn run(&mut self) -> Result<(), String> {
        // 入口：执行形参数原样放在前几个寄存器，平铺的再拆成叶。
        let params = &self.program.regions[&self.canonical.name].header.signature.params;
        for (index, _) in params.iter().enumerate() {
            let entry = self.canonical.registers.entries[index];
            self.names.push(self.canonical.names[index].clone());
            self.tys.push(self.canonical.types[index].clone());
            self.layout.push(match entry {
                Register::Word(_, word) => {
                    self.words += 1;
                    Register::Word(self.words - 1, word)
                }
                Register::Side(_) => {
                    self.sides += 1;
                    Register::Side(self.sides - 1)
                }
            });
        }
        // 有局部的内联帧各用一个寄存器放激活号；参数之后才分配，参数总在最前面。
        for block in &self.source.blocks {
            for inst in &block.body {
                if let (Op::Local(_) | Op::TakeLocal(_), Some(at)) = (&inst.op, &inst.at) {
                    let frame = self.activation_frame(at.frame);
                    if frame != FrameId(0) && !self.activations.contains_key(&frame) {
                        let reg = self.push_reg(format!("$f{}", frame.0), Ty::Value("$activation".into()), Some(WordLayout::Unsigned));
                        self.activations.insert(frame, reg);
                    }
                }
            }
        }
        let entry = &self.source.blocks[0];
        let mut values = entry.params.iter().map(|(value, _)| *value);
        let mut unpacks = vec![];
        for (index, (_, ty)) in params.iter().enumerate() {
            let shape = self.carried(ty)?;
            let count = shape.as_ref().map_or(1, Shape::width);
            let leaves: Vec<ValueId> = values.by_ref().take(count).collect();
            match shape {
                Some(Shape::Leaf(_)) if self.same_carrier(leaves[0], index) => {
                    self.regs.insert(self.find(leaves[0]), index);
                }
                Some(shape) => unpacks.push((leaves, shape, index)),
                None => {
                    self.regs.insert(self.find(leaves[0]), index);
                }
            }
        }
        for (leaves, shape, index) in unpacks {
            let dsts = self.regs(&leaves);
            if !dsts.is_empty() {
                self.opt(OptOp::Unpack(dsts, Rc::new(shape), index));
            }
        }
        self.prologue_at = self.ops.len();
        // 还没开始执行的帧（已启动未运行的任务）以执行形区域的第一步作恢复点。
        self.resume.push(Resume {
            pc: 0,
            point: self.canonical.sites[0].clone(),
            slots: vec![],
            window: vec![],
            result: None,
        });
        self.tag_facts = self.tag_facts_of();
        let order = self.order();
        for (position, &block) in order.iter().enumerate() {
            let id = self.source.blocks[block].id;
            let label = self.block_label(id);
            self.place(label);
            let next = order.get(position + 1).map(|&next| self.source.blocks[next].id);
            self.block(block, next)?;
        }
        Ok(())
    }

    /// 分支编号判断的转移给唯一前驱是它的后继带去的事实。
    fn tag_facts_of(&self) -> BTreeMap<BlockId, (ValueId, bool, u64)> {
        let mut incoming: BTreeMap<BlockId, usize> = BTreeMap::new();
        for block in &self.source.blocks {
            for target in targets(&block.end.term) {
                *incoming.entry(self.forward(target).block).or_default() += 1;
            }
        }
        let mut facts = BTreeMap::new();
        for block in &self.source.blocks {
            let Term::Br(condition, yes, no) = &block.end.term else { continue };
            let Some(&(at, position)) = self.defs.get(condition) else { continue };
            let (tag, index) = match &self.source.blocks[at].body[position].op {
                Op::IsCase(tag, arm) => {
                    let Type::Word(Scalar::Tag(layout)) = &self.types[tag] else { continue };
                    (*tag, self.arm_index(layout, arm))
                }
                _ => continue,
            };
            for (target, equal) in [(yes, true), (no, false)] {
                let block = self.forward(target).block;
                if incoming.get(&block) == Some(&1) {
                    facts.insert(block, (tag, equal, index));
                }
            }
        }
        facts
    }

    /// 分支编号判断的结果若由块入口的事实决定，返回它。
    fn known_tag(&self, tag: ValueId, index: u64) -> Option<bool> {
        let (known, equal, other) = self.tag_fact?;
        if self.find(known) != self.find(tag) {
            return None;
        }
        let Type::Word(Scalar::Tag(layout)) = &self.types[&tag] else { return None };
        match (equal, self.arms(layout).len()) {
            (true, _) => Some(index == other),
            (false, 2) => Some(index != other),
            (false, _) if index == other => Some(false),
            _ => None,
        }
    }

    /// 投影出的字段位置只被紧跟的一次标量读用到时，两条合成一次按字段读。返回被并掉的读的位置。
    fn field_load(&self, body: &[Inst], position: usize) -> Option<usize> {
        let Op::ProjField(_, _) = &body[position].op else { return None };
        let field = body[position].results[0].0;
        let next = (position + 1..body.len())
            .find(|&at| self.kept(&body[at]) && !self.skip.contains(&at) && !matches!(body[at].op, Op::Assume(..)))?;
        let Op::Load(place) = &body[next].op else { return None };
        if *place != field || body[next].results.len() != 1
            || matches!(body[next].results[0].1, Type::Word(Scalar::Text))
            || !matches!(body[next].results[0].1, Type::Word(_))
        {
            return None;
        }
        // 只有一个字的记录（如没有载荷的枚举）读出来也是一个字，但那个字在更里面一层，不能按字段直接取。
        let Type::Place(_, layout) = &self.types[&field] else { return None };
        if !matches!(self.shape(layout), Ok(Shape::Leaf(_))) { return None }
        // 别处（含后面的块）不能再用这个位置：总用到次数减去本块里被并掉或不生成的指令里的用到。
        let dropped = body
            .iter()
            .enumerate()
            .filter(|(at, inst)| *at != next && (!self.kept(inst) || self.skip.contains(at) || matches!(inst.op, Op::Assume(..))))
            .map(|(_, inst)| op_uses(&inst.op).iter().filter(|used| **used == field).count())
            .sum::<usize>();
        (self.uses_of(field) - dropped == 1).then_some(next)
    }

    fn block(&mut self, index: usize, next: Option<BlockId>) -> Result<(), String> {
        self.checked.clear();
        self.cse.clear();
        self.absorb(index);
        self.tag_fact = self.tag_facts.get(&self.source.blocks[index].id).copied();
        let block = &self.source.blocks[index];
        let body = &block.body;
        let mut fused = BTreeSet::new();
        for (position, inst) in body.iter().enumerate() {
            if !self.kept(inst) || self.skip.contains(&position) || fused.contains(&position) {
                continue;
            }
            self.at(&inst.at);
            self.pending_access = self.access.get(&position).cloned();
            if let Some(load) = self.field_load(body, position) {
                let Op::ProjField(place, field) = &inst.op else { unreachable!() };
                let place = self.reg(*place);
                self.access_site();
                let dst = self.reg(body[load].results[0].0);
                self.opt(OptOp::LoadField(dst, place, field.clone()));
                fused.insert(load);
                self.pending_access = None;
                continue;
            }
            self.inst(inst, &body[position + 1..])?;
            self.pending_access = None;
        }
        self.at(&block.end.at);
        self.term(&block.end.term, &block.end.at, next)
    }

    /// 访问指令自己会做的检查：紧挨在它前面、同一位点、条件只为这次检查而算的那些检查并进访问，
    /// 访问在该位点按同样的种类和先后报故障。往前找时只越过不失败也不改世界的指令。
    fn absorb(&mut self, index: usize) {
        #[derive(PartialEq)]
        enum Want<'v> {
            Valid(&'v ValueId),
            Fit(&'v ValueId),
            Bounds(&'v ValueId, &'v ValueId),
            Case(&'v ValueId, &'v Id),
            Installed(&'v ValueId, &'v Id),
        }
        self.skip.clear();
        self.access.clear();
        let body = &self.source.blocks[index].body;
        let def = |value: &ValueId| -> Option<usize> {
            self.defs.get(value).filter(|(block, _)| *block == index).map(|(_, position)| *position)
        };
        let passable = |op: &Op| {
            use Op::*;
            matches!(
                op,
                Assume(..) | Const(_) | Icmp(..) | Arith(..) | OvArith(..) | FitI32(_) | NarrowI32(_)
                    | IndexInBounds(..) | Select(..) | IsCase(..) | Payload(..) | Min(..) | Max(..)
                    | Clamp(..) | Floor(_) | SinTurns(_) | EqBits(..) | Fcmp(..) | TotalCmp(..)
                    | Farith(..) | Fconvert(_) | PackOptional(_) | BorrowRead(_) | Valid(_)
                    | Installed(..) | HasKey(..) | Resource(_)
            )
        };
        for (position, inst) in body.iter().enumerate() {
            if !self.kept(inst) {
                continue;
            }
            let wants: Vec<Want> = match &inst.op {
                Op::ProjField(place, _) | Op::Load(place) | Op::Store(place, _) | Op::Len(place)
                | Op::ProjKey(place, _) => vec![Want::Valid(place)],
                Op::ProjCase(place, arm) => vec![Want::Valid(place), Want::Case(place, arm)],
                Op::ProjIndex(place, index) => {
                    vec![Want::Valid(place), Want::Fit(index), Want::Bounds(index, place)]
                }
                Op::Component(entity, component) => vec![Want::Installed(entity, component)],
                _ => continue,
            };
            let mut site: Option<Site> = None;
            let mut chain = vec![];
            let mut fit = false;
            for back in (0..position).rev() {
                let other = &body[back];
                if self.skip.contains(&back) {
                    break;
                }
                if chain.contains(&back) || passable(&other.op) {
                    continue;
                }
                let Op::Check(kind, test) = &other.op else { break };
                let Some(at) = def(test) else { break };
                let single = |value: &ValueId| self.uses_of(*value) == 1;
                let mut helpers = vec![at];
                let found = match (&body[at].op, kind) {
                    (Op::Valid(place), Fault::InvalidLocation) => wants.contains(&Want::Valid(place)),
                    (Op::FitI32(index), Fault::OutOfBounds) => {
                        let ok = wants.contains(&Want::Fit(index));
                        fit |= ok;
                        ok
                    }
                    (Op::IndexInBounds(index, len, false), Fault::OutOfBounds) => match def(len) {
                        Some(len_at) => match &body[len_at].op {
                            Op::Len(place) if single(len) && wants.contains(&Want::Bounds(index, place)) => {
                                helpers.push(len_at);
                                true
                            }
                            _ => false,
                        },
                        None => false,
                    },
                    (Op::IsCase(tag, arm), Fault::InvalidLocation) => match def(tag) {
                        Some(tag_at) => match &body[tag_at].op {
                            Op::Tag(place) if single(tag) && wants.contains(&Want::Case(place, arm)) => {
                                helpers.push(tag_at);
                                true
                            }
                            _ => false,
                        },
                        None => false,
                    },
                    (Op::Installed(entity, component), Fault::InvalidLocation) => {
                        wants.contains(&Want::Installed(entity, component))
                    }
                    _ => false,
                };
                if !found || !single(test) {
                    break;
                }
                let check_site = other.at.as_ref().unwrap().site.clone();
                if site.as_ref().is_some_and(|known| *known != check_site) {
                    break;
                }
                site = Some(check_site);
                chain.push(back);
                chain.extend(helpers);
            }
            if let Some(site) = site {
                self.skip.extend(chain);
                self.access.insert(position, (site, fit));
            }
        }
    }

    /// 访问指令：有并进来的检查时用检查的位点。
    fn access_site(&mut self) -> bool {
        match self.pending_access.take() {
            Some((site, fit)) => {
                self.site = site;
                fit
            }
            None => false,
        }
    }

    /// 让一个值直接用已有的寄存器（纯粹的换名）。
    fn alias(&mut self, value: ValueId, src: Reg) {
        let value = self.find(value);
        if self.regs.contains_key(&value) {
            let dst = self.reg(value);
            return self.copy(dst, src);
        }
        let (_, word) = self.carrier(&self.types[&value]);
        if word.is_some() == self.is_word(src) {
            self.regs.insert(value, src);
        } else {
            let dst = self.reg(value);
            self.copy(dst, src);
        }
    }

    /// 本块里的公共子表达式：同样的纯运算只算一次。命中时结果直接用先前的寄存器。
    fn reuse(&mut self, key: String, value: ValueId) -> bool {
        if let Some(&reg) = self.cse.get(&key) {
            self.alias(value, reg);
            return true;
        }
        let reg = self.reg(value);
        self.cse.insert(key, reg);
        false
    }

    /// 进入一个块：一部分参数已由前面写好（`written` 个），其余取跳转里的实参。
    fn edge(&mut self, target: &Target, written: usize) -> Label {
        let target = self.forward(target);
        let params: Vec<ValueId> = self.source.blocks[self.blocks[&target.block]]
            .params
            .iter()
            .map(|(value, _)| *value)
            .collect();
        let mut pairs = vec![];
        for (param, arg) in params[written..].iter().zip(&target.args) {
            if self.needed.contains(param) || self.find(*param) == self.find(*arg) {
                let (dst, src) = (self.reg(*param), self.reg(*arg));
                pairs.push((dst, src));
            }
        }
        self.moves(pairs);
        self.block_label(target.block)
    }

    fn jump(&mut self, label: Label, next: Option<BlockId>) {
        if next.is_some_and(|block| self.block_label.get(&block) == Some(&label)) {
            return;
        }
        self.emit_jump(label);
    }

    /// 没有标号落在这里时，前一条指令可以和要发的转移合成一条。
    fn fusible(&self) -> bool {
        !self.label_pc.contains(&Some(self.ops.len()))
    }

    /// 跳转；前一条是计费（回边）时合成计费跳转。
    fn emit_jump(&mut self, label: Label) {
        if self.fusible()
            && let Some(Ins::Opt(OptOp::Charge(class))) = self.ops.last()
        {
            let class = *class;
            *self.ops.last_mut().unwrap() = Ins::Opt(OptOp::ChargeJump(class, label));
            *self.labels.last_mut().unwrap() = "Opt.ChargeJump".into();
            return;
        }
        self.emit(Ins::Jump(label));
    }

    fn needs_moves(&self, target: &Target) -> bool {
        let target = self.forward(target);
        let params = &self.source.blocks[self.blocks[&target.block]].params;
        params.iter().zip(&target.args).any(|((param, _), arg)| {
            (self.needed.contains(param) || self.find(*param) == self.find(*arg))
                && self.find(*param) != self.find(*arg)
        })
    }

    fn term(&mut self, term: &Term, at: &Option<mid::At>, next: Option<BlockId>) -> Result<(), String> {
        match term {
            Term::Jump(target) => {
                let label = self.edge(target, 0);
                self.jump(label, next);
            }
            Term::Br(condition, yes, no) => {
                let test = self.reg(*condition);
                let mut stubs = vec![];
                let mut branch = |lower: &mut Self, target: &Target| {
                    if lower.needs_moves(target) {
                        let stub = lower.label();
                        stubs.push((stub, target.clone()));
                        stub
                    } else {
                        let target = lower.forward(target);
                        lower.block_label(target.block)
                    }
                };
                let (yes, no) = (branch(self, yes), branch(self, no));
                // 条件只为这次转移而算、前一条就是算它的比较时，合成一条比较转移。
                let single = self.uses_of(*condition) == 1 && self.regs.values().filter(|reg| **reg == test).count() == 1;
                let fused = match self.ops.last() {
                    Some(Ins::Opt(OptOp::Compare(dst, cmp, signed, left, right))) if *dst == test && single && self.fusible() => {
                        Some(OptOp::CompareBranch(*cmp, *signed, *left, *right, yes, no))
                    }
                    Some(Ins::Opt(OptOp::IsTag(dst, tag, index))) if *dst == test && single && self.fusible() => {
                        Some(OptOp::TagBranch(*tag, *index, yes, no))
                    }
                    _ => None,
                };
                match fused {
                    Some(op) => {
                        *self.labels.last_mut().unwrap() = label_of(&Ins::Opt(op.clone()));
                        *self.ops.last_mut().unwrap() = Ins::Opt(op);
                    }
                    None => self.emit(Ins::Branch(test, yes, no)),
                }
                for (stub, target) in stubs {
                    self.place(stub);
                    let label = self.edge(&target, 0);
                    self.emit_jump(label);
                }
            }
            Term::Ret(values) => {
                let ty = Ty::Value(self.canonical.result.clone());
                let reg = self.canonical(values, &ty)?;
                self.emit(Ins::Return(reg));
            }
            Term::Call {
                callee,
                args,
                state,
                next: target,
            } => {
                let region = &self.program.regions[callee];
                let result = Ty::Value(region.header.signature.result.clone());
                self.invoke(callee, args, &region.header.signature.params, false, state, at, &result, target, next)?;
            }
            Term::Next {
                lower,
                window,
                state,
                next: target,
            } => {
                let region = &self.program.regions[lower];
                let result = Ty::Value(region.header.signature.result.clone());
                self.invoke(lower, window, &region.header.signature.params, true, state, at, &result, target, next)?;
            }
            Term::Yield { state, next: target } => {
                let resume = self.label();
                self.emit(Ins::Yield(resume));
                self.place(resume);
                self.resume_point(state, None)?;
                let label = self.edge(target, 0);
                self.jump(label, next);
            }
            Term::RawTerm {
                raw,
                normal,
                exhausted,
            } => self.raw_term(raw, at, normal, exhausted, next)?,
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn invoke(
        &mut self,
        callee: &Id,
        args: &Names<Vec<ValueId>>,
        params: &[(Id, Ty)],
        layer: bool,
        state: &Option<FrameState>,
        at: &Option<mid::At>,
        result: &Ty,
        target: &Target,
        next: Option<BlockId>,
    ) -> Result<(), String> {
        let mut regs = vec![];
        for (index, (param, ty)) in params.iter().enumerate() {
            let values = args.get(param).ok_or_else(|| format!("调用 {callee} 缺实参 {param}"))?;
            regs.push((index, self.canonical(values, ty)?));
        }
        let forwarded = self.forward(target);
        let params: Vec<ValueId> = self.source.blocks[self.blocks[&forwarded.block]]
            .params
            .iter()
            .map(|(value, _)| *value)
            .collect();
        let count = self.carried(result)?.map_or(1, |shape| shape.width());
        // 被调者可能挂起时，返回值写进只属于这次调用的寄存器，恢复后照样从它拆。
        let (dst, transfer) = if state.is_some() {
            let dst = self.slot_reg(result);
            (dst, Some(self.transfer(&params[..count], result)?))
        } else {
            let (dst, pending) = self.output(&params[..count], result)?;
            (dst, pending.map(|(dsts, shape)| Transfer::Unpack(dsts, shape)))
        };
        self.at(at);
        self.emit(Ins::Invoke {
            dst,
            target: self.entries[callee],
            layer,
            args: regs,
        });
        if let Some(state) = state {
            self.resume_point(state, Some(dst))?;
        }
        if let Some(transfer) = transfer {
            self.apply(dst, transfer);
        }
        let label = self.edge(&forwarded, count);
        self.jump(label, next);
        Ok(())
    }

    /// 在挂起后继处登记规范帧：活槽所在的寄存器。挂起点之后的代码只读这里的寄存器（中端保证）。
    /// 规范帧里的一个槽由哪些寄存器承载。
    fn carry(&mut self, name: &Id, ty: Ty, values: &[ValueId]) -> Result<Carried, String> {
        let shape = self.carried(&ty)?;
        let regs = self.regs(values);
        let shape = match shape {
            Some(Shape::Leaf(leaf)) if regs.len() == 1 && self.compatible(regs[0], &ty) && leaf != Leaf::Registry => None,
            other => other,
        };
        Ok(Carried {
            name: name.clone(),
            ty,
            shape,
            regs,
        })
    }

    /// 在挂起后继处登记规范帧：活槽、参数窗口和挂起调用的结果所在的寄存器。挂起点之后的代码
    /// 只读这些寄存器（中端校验器保证）。
    fn resume_point(&mut self, state: &FrameState, result: Option<Reg>) -> Result<(), String> {
        let frame = FrameId(0);
        let mut slots = vec![];
        for (name, values) in &state.slots {
            let ty = self.slot_ty(frame, name);
            slots.push(self.carry(name, ty, values)?);
        }
        let mut window = vec![];
        for (name, values) in &state.window {
            let ty = self.slot_ty(frame, name);
            window.push(self.carry(name, ty, values)?);
        }
        self.resume.push(Resume {
            pc: self.ops.len(),
            point: state.resume.clone(),
            slots,
            window,
            result: state.result.clone().zip(result),
        });
        Ok(())
    }

    // —— 普通指令 ——

    fn result(&mut self, inst: &Inst, index: usize) -> Reg {
        self.reg(inst.results[index].0)
    }

    fn number_of(&self, value: ValueId) -> Number {
        match &self.types[&value] {
            Type::Word(Scalar::Number(number)) => *number,
            other => panic!("{value} 不是数：{other:?}"),
        }
    }

    fn signed(&self, value: ValueId) -> bool {
        matches!(
            self.types[&value],
            Type::Word(Scalar::Number(Number::Integer { signed: true, .. } | Number::Fix))
        )
    }

    fn is_f32(&self, value: ValueId) -> bool {
        matches!(self.types[&value], Type::Word(Scalar::Number(Number::F32)))
    }

    fn inst(&mut self, inst: &Inst, rest: &[Inst]) -> Result<(), String> {
        use OptOp as O;
        let following = rest.first();
        let dst = |lower: &mut Self| lower.result(inst, 0);
        match &inst.op {
            Op::Const(value) => {
                let dst = dst(self);
                match &inst.results[0].1 {
                    Type::Word(scalar) => {
                        let leaf = match scalar {
                            Scalar::Number(number) => Leaf::Number(*number),
                            Scalar::Bool => Leaf::Bool,
                            Scalar::Entity => Leaf::Entity,
                            Scalar::Snapshot => Leaf::Snapshot,
                            Scalar::Registry(_) => Leaf::Registry,
                            Scalar::Text => Leaf::Text,
                            Scalar::Tag(layout) => Leaf::Tag(self.arms(layout)),
                        };
                        self.constant_leaf(&leaf, value, dst);
                    }
                    Type::Opaque(_) => self.opt(O::Value(dst, Rc::new(value.clone()))),
                    other => return Err(format!("常量类型 {other:?}")),
                }
            }
            Op::Literal(..) => unreachable!("解释器在装载后降级，字面量的值已知"),
            Op::Icmp(cmp, left, right) => {
                let signed = self.signed(*left);
                let (left, right) = (self.reg(*left), self.reg(*right));
                if self.reuse(format!("cmp {cmp:?} {signed} {left} {right}"), inst.results[0].0) {
                    return Ok(());
                }
                let dst = dst(self);
                if !self.is_word(left) {
                    return Err("比较旁寄存器".into());
                }
                self.opt(O::Compare(dst, *cmp, signed, left, right));
            }
            Op::Arith(op, mode, left, right) => {
                let number = match self.number_of(inst.results[0].0) {
                    Number::Integer { bits, signed, .. } => Number::Integer {
                        bits,
                        signed,
                        overflow: match mode {
                            OnOverflow::Wrap => Overflow::Wrap,
                            OnOverflow::Saturate => Overflow::Saturate,
                        },
                    },
                    other => other,
                };
                if matches!(op, ArithOp::Shl | ArithOp::Shr) {
                    let right_signed = self.signed(*right);
                    let (dst, left, right) = (dst(self), self.reg(*left), self.reg(*right));
                    self.opt(O::Shift(dst, None, *op, number, right_signed, left, right));
                    return Ok(());
                }
                let (dst, left, right) = (dst(self), self.reg(*left), self.reg(*right));
                self.opt(O::Arith(dst, *op, number, left, right));
            }
            Op::OvArith(op, left, right) => {
                let right_signed = self.signed(*right);
                let number = self.number_of(inst.results[0].0);
                let number = match number {
                    Number::Integer { bits, signed, .. } => Number::Integer {
                        bits,
                        signed,
                        overflow: Overflow::Check,
                    },
                    other => other,
                };
                let ok = inst.results[1].0;
                let fused = matches!(following, Some(Inst { op: Op::Check(Fault::Overflow, test), .. }) if *test == ok)
                    && self.uses_of(ok) == 1;
                let (left, right) = (self.reg(*left), self.reg(*right));
                let value = dst(self);
                let shift = matches!(op, ArithOp::Shl | ArithOp::Shr);
                if fused {
                    let site = following.unwrap().at.as_ref().unwrap().site.clone();
                    self.site = site;
                    if shift {
                        self.opt(O::Shift(value, None, *op, number, right_signed, left, right));
                    } else {
                        self.opt(O::Checked(value, *op, number, left, right));
                    }
                    self.deferred.insert(ok, (false, ok));
                } else {
                    let flag = self.reg(ok);
                    if shift {
                        self.opt(O::Shift(value, Some(flag), *op, number, right_signed, left, right));
                    } else {
                        self.opt(O::Overflowing(value, flag, *op, number, left, right));
                    }
                }
            }
            Op::FitI32(src) => {
                let number = self.number_of(*src);
                let src = self.reg(*src);
                if self.reuse(format!("fit {src}"), inst.results[0].0) {
                    return Ok(());
                }
                let dst = dst(self);
                self.opt(O::Unary(dst, Unary::FitI32, number, src));
            }
            Op::NarrowI32(src) => {
                let src = self.reg(*src);
                self.alias(inst.results[0].0, src);
            }
            Op::IndexInBounds(index, len, inclusive) => {
                let signed = self.signed(*index);
                let (dst, index, len) = (dst(self), self.reg(*index), self.reg(*len));
                self.opt(O::InBounds(dst, index, len, *inclusive, signed));
            }
            Op::Select(test, yes, no) => {
                let (dst, test, yes, no) = (dst(self), self.reg(*test), self.reg(*yes), self.reg(*no));
                if self.is_word(dst) {
                    self.opt(O::Select(dst, test, yes, no));
                } else {
                    self.opt(O::SelectSide(dst, test, yes, no));
                }
            }
            Op::BorrowRead(src) => {
                let src = self.reg(*src);
                self.alias(inst.results[0].0, src);
            }
            Op::PackOptional(values) => {
                let Type::Word(Scalar::Tag(layout)) = &inst.results[0].1 else {
                    return Err("可选结果不平铺".into());
                };
                let layout = layout.clone();
                let dsts: Vec<Reg> = (0..inst.results.len()).map(|index| self.result(inst, index)).collect();
                let tag = match values {
                    Some(_) => self.arm_index(&layout, "some"),
                    None => self.arm_index(&layout, "none"),
                };
                self.opt(O::Word(dsts[0], tag));
                let payload: Vec<Reg> = match values {
                    Some(values) => self.regs(values),
                    None => vec![],
                };
                for (index, dst) in dsts[1..].iter().enumerate() {
                    match payload.get(index) {
                        Some(src) if !self.is_word(*src) => self.opt(O::TextWord(*dst, *src)),
                        Some(src) => self.copy(*dst, *src),
                        None => self.opt(O::Word(*dst, 0)),
                    }
                }
            }
            Op::IsCase(tag, arm) => {
                let Type::Word(Scalar::Tag(layout)) = &self.types[tag] else {
                    unreachable!()
                };
                let index = self.arm_index(&layout.clone(), arm);
                if let Some(known) = self.known_tag(*tag, index) {
                    let dst = dst(self);
                    self.opt(O::Word(dst, u64::from(known)));
                    return Ok(());
                }
                let tag = self.reg(*tag);
                if self.reuse(format!("tag {tag} {index}"), inst.results[0].0) {
                    return Ok(());
                }
                let dst = dst(self);
                self.opt(O::IsTag(dst, tag, index));
            }
            Op::Payload(bits, _, _, _) => {
                let how = match &inst.results[0].1 {
                    Type::Word(Scalar::Number(Number::Integer {
                        bits, signed: true, ..
                    })) if *bits < 64 => Reinterpret::Signed(*bits),
                    Type::Word(Scalar::Text) => {
                        let (dst, bits) = (dst(self), self.reg(*bits));
                        self.opt(O::TextPayload(dst, bits));
                        return Ok(());
                    }
                    _ => Reinterpret::Plain,
                };
                let bits = self.reg(*bits);
                if how == Reinterpret::Plain {
                    self.alias(inst.results[0].0, bits);
                    return Ok(());
                }
                if self.reuse(format!("payload {bits} {how:?}"), inst.results[0].0) {
                    return Ok(());
                }
                let dst = dst(self);
                self.opt(O::Payload(dst, bits, how));
            }
            Op::Min(left, right) | Op::Max(left, right) => {
                let number = self.number_of(*left);
                let max = matches!(inst.op, Op::Max(..));
                let (dst, left, right) = (dst(self), self.reg(*left), self.reg(*right));
                self.opt(O::Bound(dst, max, number, left, right));
            }
            Op::Clamp(value, low, high) => {
                let number = self.number_of(*value);
                let (dst, value, low, high) = (dst(self), self.reg(*value), self.reg(*low), self.reg(*high));
                self.opt(O::Clamp(dst, number, value, low, high));
            }
            Op::Floor(src) => {
                let (dst, src) = (dst(self), self.reg(*src));
                self.opt(O::Unary(dst, Unary::Floor, Number::Fix, src));
            }
            Op::SinTurns(src) => {
                let (dst, src) = (dst(self), self.reg(*src));
                self.opt(O::Unary(dst, Unary::SinTurns, Number::Fix, src));
            }
            Op::Disjoint(places) => {
                let places = self.regs(places);
                let dst = dst(self);
                self.opt(O::Disjoint(dst, places));
            }
            Op::EqBits(left, right) => {
                let (dst, left, right) = (dst(self), self.reg(*left), self.reg(*right));
                self.opt(O::Compare(dst, Cmp::Eq, false, left, right));
            }
            Op::Fcmp(cmp, left, right) | Op::TotalCmp(cmp, left, right) => {
                let single = self.is_f32(*left);
                let (dst, l, r) = (dst(self), self.reg(*left), self.reg(*right));
                if matches!(inst.op, Op::Fcmp(..)) {
                    self.opt(O::FloatCompare(dst, *cmp, single, l, r));
                } else {
                    self.opt(O::TotalCompare(dst, *cmp, single, l, r));
                }
            }
            Op::Farith(op, left, right) => {
                let single = self.is_f32(inst.results[0].0);
                let (dst, left, right) = (dst(self), self.reg(*left), self.reg(*right));
                self.opt(O::Float(dst, *op, single, left, right));
            }
            Op::Fconvert(src) => {
                let (from, to) = (self.number_of(*src), self.number_of(inst.results[0].0));
                let (dst, src) = (dst(self), self.reg(*src));
                self.opt(O::Convert(dst, from, to, src));
            }
            Op::Check(kind, test) => {
                if let Some((take, place)) = self.deferred.remove(test) {
                    if *test == place && !take {
                        // 已并进带检查的算术。
                    } else if take {
                        // 可取走判断由紧跟的取走指令自己检查，位点相同。
                        let _ = place;
                    } else if *kind == Fault::InvalidLocation {
                        let place = self.reg(place);
                        self.opt(O::CheckPlace(place));
                    } else {
                        let place = self.reg(place);
                        let flag = self.temp(&Type::Word(Scalar::Bool));
                        self.opt(O::Valid(flag, place));
                        self.opt(O::Check(*kind, flag));
                    }
                } else {
                    let test = self.reg(*test);
                    if self.known.get(&test) != Some(&1) && self.checked.insert(test) {
                        self.opt(O::Check(*kind, test));
                    }
                }
            }
            Op::Assume(_, test, _) => {
                self.deferred.remove(test);
            }
            Op::Charge(class) => self.opt(O::Charge(*class)),
            Op::EnterInline(frame) => {
                if let Some(&reg) = self.activations.get(frame) {
                    self.opt(O::Activate(reg));
                }
            }
            Op::LeaveInline(frame) => {
                if let Some(&reg) = self.activations.get(frame) {
                    self.opt(O::Release(reg));
                }
            }
            Op::Alive(entity) => {
                let (dst, entity) = (dst(self), self.reg(*entity));
                self.opt(O::Alive(dst, entity));
            }
            Op::Spawn => {
                let dst = dst(self);
                self.opt(O::Spawn(dst));
            }
            Op::Start { target, args } => {
                let params = self.program.regions[target].header.signature.params.clone();
                let mut regs = vec![];
                for (index, (param, ty)) in params.iter().enumerate() {
                    regs.push((index, self.canonical(&args[param], ty)?));
                }
                self.opt(O::Start(self.entries[target], regs));
            }
            Op::Resource(id) => {
                let dst = dst(self);
                self.constant_ins(Ins::Resource(dst, id.clone()));
            }
            Op::Component(entity, component) => {
                let (dst, entity) = (dst(self), self.reg(*entity));
                self.access_site();
                self.opt(O::Component(dst, entity, component.clone()));
            }
            Op::Local(values) => {
                let Type::Place(access, layout) = &inst.results[0].1 else {
                    unreachable!()
                };
                let (access, layout) = (*access, layout.clone());
                let src = self.canonical(values, &Ty::Value(layout.clone()))?;
                let dst = dst(self);
                let frame = self.activation_frame(inst.at.as_ref().map_or(FrameId(0), |at| at.frame));
                match self.activations.get(&frame) {
                    Some(&activation) => {
                        self.opt(O::Local(dst, src, layout, activation, access == Access::ReadOnly));
                    }
                    None => self.emit(match access {
                        Access::Inout => Ins::Local(dst, src),
                        Access::ReadOnly => Ins::ReadOnlyLocal(dst, src),
                    }),
                }
            }
            Op::Valid(place) => {
                let value = inst.results[0].0;
                let next_is_check = matches!(following, Some(Inst { op: Op::Check(_, test) | Op::Assume(_, test, _), .. }) if *test == value);
                if next_is_check && self.uses_of(value) == 1 {
                    self.deferred.insert(value, (false, *place));
                } else {
                    let (dst, place) = (dst(self), self.reg(*place));
                    self.opt(O::Valid(dst, place));
                }
            }
            Op::CanTakeLocal(place) => {
                let value = inst.results[0].0;
                let fused = matches!(rest, [Inst { op: Op::Check(Fault::InvalidLocation, test), .. }, Inst { op: Op::TakeLocal(taken), .. }, ..]
                    if *test == value && taken == place);
                if !fused || self.uses_of(value) != 1 {
                    return Err("可取走判断不在检查里".into());
                }
                self.deferred.insert(value, (true, *place));
            }
            Op::TakeLocal(place) => {
                let Type::Place(_, layout) = &self.types[place] else {
                    unreachable!()
                };
                let ty = Ty::Value(layout.clone());
                let src = self.reg(*place);
                let values: Vec<ValueId> = inst.results.iter().map(|(value, _)| *value).collect();
                let (dst, pending) = self.output(&values, &ty)?;
                let frame = self.activation_frame(inst.at.as_ref().map_or(FrameId(0), |at| at.frame));
                match self.activations.get(&frame) {
                    Some(&activation) => {
                        let Ty::Value(layout) = &ty else { unreachable!() };
                        self.opt(O::TakeLocal(dst, src, layout.clone(), activation));
                    }
                    None => self.emit(Ins::TakeLocal(dst, src)),
                }
                self.unpack(pending, dst);
            }
            Op::Len(place) => {
                let (dst, place) = (dst(self), self.reg(*place));
                self.access_site();
                self.opt(O::Len(dst, place));
            }
            Op::Tag(place) => {
                let Type::Word(Scalar::Tag(layout)) = &inst.results[0].1 else {
                    unreachable!()
                };
                let layout = layout.clone();
                let (dst, place) = (dst(self), self.reg(*place));
                self.opt(O::Tag(dst, layout, place));
            }
            Op::Installed(entity, component) => {
                let (dst, entity) = (dst(self), self.reg(*entity));
                self.opt(O::Installed(dst, entity, component.clone()));
            }
            Op::HasKey(place, key) => {
                let step = self.key_step(*place, *key);
                let (dst, place) = (dst(self), self.reg(*place));
                self.opt(O::HasKey(dst, place, step));
            }
            Op::ArrayContains(place, values) => {
                let Type::Place(_, layout) = &self.types[place] else {
                    unreachable!()
                };
                let Layout::Array(item) = &self.cfg.layouts[layout] else {
                    unreachable!()
                };
                let item = self.canonical(values, &Ty::Value(item.clone()))?;
                let (dst, place) = (dst(self), self.reg(*place));
                self.emit(Ins::Builtin(dst, Builtin::ArrayContains, vec![place, item], false));
            }
            Op::Load(place) => {
                let Type::Place(_, layout) = &self.types[place] else {
                    unreachable!()
                };
                let layout = layout.clone();
                self.access_site();
                if !self.flat(&layout) {
                    let (dst, src) = (dst(self), self.reg(*place));
                    self.emit(Ins::Read(dst, src));
                    return Ok(());
                }
                let shape = self.shape(&layout)?;
                let src = self.reg(*place);
                let dsts: Vec<Reg> = (0..inst.results.len()).map(|index| self.result(inst, index)).collect();
                match (&shape, dsts.as_slice(), self.signed_pair(&layout)) {
                    (Shape::Leaf(leaf), [dst], _) if *leaf != Leaf::Text => self.opt(O::LoadWord(*dst, src)),
                    (_, [first, second], Some(fields)) => self.opt(O::LoadPair(*first, *second, src, fields)),
                    _ => self.opt(O::Load(dsts, shape, layout, src)),
                }
            }
            Op::ProjField(place, field) | Op::ProjCase(place, field) => {
                let step = if matches!(inst.op, Op::ProjField(..)) {
                    Step::Field(field.clone())
                } else {
                    Step::Case(field.clone())
                };
                let (dst, place) = (dst(self), self.reg(*place));
                self.access_site();
                self.opt(O::Project(dst, place, step));
            }
            Op::ProjIndex(place, index) => {
                let signed = self.signed(*index);
                let (dst, place, index) = (dst(self), self.reg(*place), self.reg(*index));
                let step = if self.access_site() { Step::CheckedIndex(index, signed) } else { Step::Index(index) };
                self.opt(O::Project(dst, place, step));
            }
            Op::ProjKey(place, key) => {
                let step = self.key_step(*place, *key);
                let (dst, place) = (dst(self), self.reg(*place));
                self.access_site();
                self.opt(O::Project(dst, place, step));
            }
            Op::Store(place, values) => {
                let Type::Place(_, layout) = &self.types[place] else {
                    unreachable!()
                };
                let layout = layout.clone();
                if !self.flat(&layout) {
                    let src = self.canonical(values, &Ty::Value(layout))?;
                    let place = self.reg(*place);
                    self.access_site();
                    self.emit(Ins::Write(place, src));
                    return Ok(());
                }
                let shape = self.shape(&layout)?;
                let place = self.reg(*place);
                let srcs = self.regs(values);
                self.access_site();
                match (&shape, srcs.as_slice(), self.signed_pair(&layout)) {
                    (Shape::Leaf(leaf), [src], _) if *leaf != Leaf::Text => self.opt(O::StoreWord(place, *src)),
                    (_, [first, second], Some(_)) => self.opt(O::StorePair(place, *first, *second, shape, layout)),
                    _ => self.opt(O::Store(place, shape, layout, srcs)),
                }
            }
            Op::Push(place, values) | Op::Insert(place, _, values) | Op::Put(place, _, values) => {
                let Type::Place(_, layout) = &self.types[place] else {
                    unreachable!()
                };
                let item = match &self.cfg.layouts[layout] {
                    Layout::Array(item) | Layout::Map(item) | Layout::RegistryMap(_, item) => item.clone(),
                    other => return Err(format!("{other:?} 不是容器")),
                };
                let item = self.canonical(values, &Ty::Value(item))?;
                let base = self.reg(*place);
                match &inst.op {
                    Op::Push(..) => {
                        let unit = self.unit()?;
                        self.emit(Ins::Builtin(unit, Builtin::ArrayPush, vec![base, item], false));
                    }
                    Op::Insert(_, index, _) => {
                        let index = self.canonical(&[*index], &Ty::Value("i32".into()))?;
                        self.emit(Ins::Insert(base, index, item));
                    }
                    Op::Put(_, key, _) => {
                        let key = self.map_key(*place, *key)?;
                        self.emit(Ins::Put(base, key, item));
                    }
                    _ => unreachable!(),
                }
            }
            Op::Pop(place) => {
                let Type::Place(_, layout) = &self.types[place] else {
                    unreachable!()
                };
                let _ = layout;
                return Err("弹出".into());
            }
            Op::Erase(place, index) => {
                let index = self.canonical(&[*index], &Ty::Value("i32".into()))?;
                let place = self.reg(*place);
                self.emit(Ins::Erase(place, index));
            }
            Op::Remove(place, key) => {
                if !inst.results.is_empty() {
                    return Err("带结果的删除".into());
                }
                let key = self.map_key(*place, *key)?;
                let place = self.reg(*place);
                self.emit(Ins::Remove(place, key));
            }
            Op::Sort(place) => {
                let place = self.reg(*place);
                self.emit(Ins::Sort(place));
            }
            Op::Clear(place) => {
                let place = self.reg(*place);
                self.emit(Ins::Clear(place));
            }
            Op::Destroy(entity) => {
                let entity = self.entity(*entity)?;
                self.emit(Ins::DestroyEntity(entity));
            }
            Op::Attach(entity, component, values) => {
                let layout = self.cfg.components[component].clone();
                let value = self.canonical(values, &Ty::Value(layout))?;
                match self.static_entity(*entity) {
                    // 会话没有实体布局时实体只能是装载时就有的：用按出生号的安装。
                    Some(born) => self.emit(Ins::Install(born, component.clone(), value)),
                    None => {
                        let entity = self.entity(*entity)?;
                        self.emit(Ins::Attach(entity, component.clone(), value));
                    }
                }
            }
            Op::Detach(entity, component) => match self.static_entity(*entity) {
                Some(born) => self.emit(Ins::Detach(born, component.clone())),
                None => {
                    let entity = self.entity(*entity)?;
                    self.emit(Ins::DetachEntity(entity, component.clone()));
                }
            },
            Op::Schedule { target, args, delay } => {
                let params = self.program.regions[target].header.signature.params.clone();
                let mut regs = vec![];
                for (index, (param, ty)) in params.iter().enumerate() {
                    regs.push((index, self.canonical(&args[param], ty)?));
                }
                let delay = self.canonical(&[*delay], &Ty::Value("i32".into()))?;
                self.emit(Ins::Queue(self.entries[target], regs, Some(delay)));
            }
            Op::Emit(layout, values) => {
                let value = self.canonical(values, &Ty::Value(layout.clone()))?;
                self.emit(Ins::Emit(layout.clone(), value));
            }
            Op::Print(text) => {
                let text = self.reg(*text);
                let unit = self.unit()?;
                self.emit(Ins::Builtin(unit, Builtin::Print, vec![text], false));
            }
            Op::FillCell(layer, index, color) => {
                let color_layout = self.color_layout()?;
                let Layout::Record(fields) = &self.cfg.layouts[&color_layout] else { unreachable!() };
                // 颜色的叶按布局的成员顺序，出箱里按字段名 "0"、"1"、"2" 排。
                let order: Vec<usize> = ["0", "1", "2"]
                    .iter()
                    .map(|name| fields.iter().position(|(field, _)| field == name).unwrap())
                    .collect();
                let index_layout = matches!(self.types[index], Type::Word(Scalar::Number(Number::Integer { bits: 32, signed: false, .. })));
                let layer_text = matches!(self.types[layer], Type::Word(Scalar::Text));
                if index_layout && layer_text && color.len() == 3 {
                    let leaves = self.regs(color);
                    let (layer, index) = (self.reg(*layer), self.reg(*index));
                    self.opt(O::FillCell(layer, index, [leaves[order[0]], leaves[order[1]], leaves[order[2]]]));
                } else {
                    let color = self.canonical(color, &Ty::Value(color_layout))?;
                    let (layer, index) = (self.reg(*layer), self.reg(*index));
                    let index = self.as_slot(index, "u32")?;
                    let unit = self.unit()?;
                    self.emit(Ins::Builtin(unit, Builtin::FillCell, vec![layer, index, color], false));
                }
            }
            Op::PanelText(panel, text) => {
                let (panel, text) = (self.reg(*panel), self.reg(*text));
                let unit = self.unit()?;
                self.emit(Ins::Builtin(unit, Builtin::PanelText, vec![panel, text], false));
            }
            Op::ExternCall(name, args, layout) => {
                let _ = (name, args, layout);
                return Err("外部调用".into());
            }
            Op::Snapshot => {
                let dst = dst(self);
                self.emit(Ins::Snapshot(dst));
            }
            Op::RawOp { raw, outputs } => self.raw_op(inst, raw, outputs)?,
            Op::MeterGuard(..)
            | Op::ReadLedger
            | Op::WriteLedger(..)
            | Op::ChargeLocal(..)
            | Op::DebitLocal(..)
            | Op::MeterGuardLocal(..)
            | Op::HostRequest(..) => unreachable!("支持范围已排除"),
        }
        Ok(())
    }

    /// 两个字段都是有符号字（i64、`fix`、带符号整数）的记录：两个字段名。
    fn signed_pair(&self, layout: &str) -> Option<[String; 2]> {
        let Layout::Record(fields) = &self.cfg.layouts[layout] else { return None };
        if fields.len() != 2
            || !fields.values().all(|ty| {
                matches!(
                    self.cfg.layouts[ty],
                    Layout::I32 | Layout::I64 | Layout::Number(Number::Fix | Number::Integer { signed: true, .. })
                )
            })
        {
            return None;
        }
        let mut names = fields.keys().cloned();
        Some([names.next().unwrap(), names.next().unwrap()])
    }

    fn uses_of(&self, value: ValueId) -> usize {
        self.use_counts.get(&value).copied().unwrap_or(0)
    }

    fn key_step(&mut self, place: ValueId, key: ValueId) -> Step {
        let Type::Place(_, layout) = &self.types[&place] else {
            unreachable!()
        };
        let registry = matches!(self.cfg.layouts[layout], Layout::RegistryMap(..));
        let key = self.reg(key);
        if registry { Step::Entry(key) } else { Step::Key(key) }
    }

    /// 执行形表操作的键寄存器：注册表键换成条目名。
    fn map_key(&mut self, place: ValueId, key: ValueId) -> Result<Reg, String> {
        let Type::Place(_, layout) = &self.types[&place] else {
            unreachable!()
        };
        let ty = match &self.cfg.layouts[layout] {
            Layout::RegistryMap(key, _) => Ty::Value(key.clone()),
            _ => Ty::Value("i32".into()),
        };
        self.canonical(&[key], &ty)
    }

    /// 局部归属的激活所在的帧：展开的下层不建新激活，沿调用者找到最近的非层帧。
    fn activation_frame(&self, mut frame: FrameId) -> FrameId {
        while self.source.frames[frame.0 as usize].layer {
            frame = self.source.frames[frame.0 as usize].caller.as_ref().unwrap().frame;
        }
        frame
    }

    /// 放实体的执行形寄存器。
    fn entity(&mut self, entity: ValueId) -> Result<Reg, String> {
        if self.cfg.layouts.get("entity") != Some(&Layout::Entity) {
            return Err("会话没有实体布局".into());
        }
        self.canonical(&[entity], &Ty::Value("entity".into()))
    }

    /// 会话没有实体布局时，实体值只能是装载时就有的实体的出生号常量。
    fn static_entity(&mut self, entity: ValueId) -> Option<u64> {
        if self.cfg.layouts.get("entity") == Some(&Layout::Entity) {
            return None;
        }
        let reg = self.reg(entity);
        self.known.get(&reg).copied()
    }

    fn unit(&mut self) -> Result<Reg, String> {
        if !matches!(self.cfg.layouts.get("unit"), Some(Layout::Record(fields)) if fields.is_empty()) {
            return Err("会话没有 unit 布局".into());
        }
        Ok(self.slot_reg(&Ty::Value("unit".into())))
    }

    fn color_layout(&self) -> Result<String, String> {
        self.key_for(|_, layout| {
            matches!(layout, Layout::Record(fields)
                if fields.len() == 3 && ["0", "1", "2"].iter().all(|key| fields.get(*key).is_some_and(|ty| ty == "f64")))
        })
        .ok_or_else(|| "会话没有颜色布局".into())
    }

    /// 把一个字寄存器换成给定执行形类型的寄存器（字的解释不同时复制一份）。
    fn as_slot(&mut self, reg: Reg, key: &str) -> Result<Reg, String> {
        let ty = Ty::Value(key.into());
        if !self.cfg.layouts.contains_key(key) {
            return Err(format!("会话没有布局 {key}"));
        }
        if self.compatible(reg, &ty) {
            return Ok(reg);
        }
        let dst = self.slot_reg(&ty);
        self.copy(dst, reg);
        Ok(dst)
    }

    // —— 原样指令 ——

    fn raw_op(&mut self, inst: &Inst, raw: &Raw, outputs: &[Id]) -> Result<(), String> {
        let at = inst.at.as_ref().unwrap();
        let frame = at.frame;
        let results: Vec<ValueId> = inst.results.iter().map(|(value, _)| *value).collect();
        let mut produced: BTreeMap<&Id, Vec<ValueId>> = BTreeMap::new();
        {
            let mut rest = results.iter().copied();
            for slot in outputs {
                let ty = self.slot_ty(frame, slot);
                let count = self.carried(&ty)?.map_or(1, |shape| shape.width());
                produced.insert(slot, rest.by_ref().take(count).collect());
            }
        }
        let input = |slot: &Id| raw.inputs.get(slot).cloned().unwrap_or_default();
        // 只在叶上做的运算。
        match &raw.op {
            ExecOp::IsCase(dst, src, arm) => {
                let ty = self.slot_ty(frame, src);
                if let Some(Shape::Sum(arms, _)) = self.carried(&ty)? {
                    let index = arms.iter().position(|(name, _)| name == arm).unwrap() as u64;
                    if let Some(known) = self.known_tag(input(src)[0], index) {
                        let dst = self.reg(produced[dst][0]);
                        self.opt(OptOp::Word(dst, u64::from(known)));
                        return Ok(());
                    }
                    let tag = self.reg(input(src)[0]);
                    if self.reuse(format!("tag {tag} {index}"), produced[dst][0]) {
                        return Ok(());
                    }
                    let dst = self.reg(produced[dst][0]);
                    self.opt(OptOp::IsTag(dst, tag, index));
                    return Ok(());
                }
            }
            ExecOp::Equal(dst, left, right, negate) => {
                let ty = self.slot_ty(frame, left);
                if let Some(shape) = self.carried(&ty)? {
                    let (left, right) = (input(left), input(right));
                    let dst = self.reg(produced[dst][0]);
                    if let Some(()) = self.equal(dst, &shape, &left, &right, *negate)? {
                        return Ok(());
                    }
                }
            }
            ExecOp::Const(dst, _) | ExecOp::Int(dst, _) if self.carried(&self.slot_ty(frame, dst))?.is_some() => {
                let value = match &raw.op {
                    ExecOp::Int(_, number) => Value::from(*number),
                    _ => value_of(&raw.op),
                };
                let shape = self.carried(&self.slot_ty(frame, dst))?.unwrap();
                let dsts = self.regs(&produced[dst]);
                self.constant_leaves(&shape, &value, &mut dsts.into_iter());
                return Ok(());
            }
            ExecOp::PackRecord(dst, fields) if self.carried(&self.slot_ty(frame, dst))?.is_some() => {
                // 构造的实参按字段名给出，叶按布局的成员顺序排。
                let Ty::Value(layout) = self.slot_ty(frame, dst) else { unreachable!() };
                let Layout::Record(order) = &self.cfg.layouts[&layout] else { unreachable!() };
                let mut leaves = vec![];
                for (field, _) in order.iter() {
                    leaves.extend(input(&fields[field]));
                }
                let outputs = produced[dst].clone();
                for (output, leaf) in outputs.iter().zip(&leaves) {
                    let src = self.reg(*leaf);
                    self.alias(*output, src);
                }
                return Ok(());
            }
            ExecOp::PackSum(dst, arm, src) if self.carried(&self.slot_ty(frame, dst))?.is_some() => {
                let ty = self.slot_ty(frame, dst);
                let Ty::Value(layout) = &ty else { unreachable!() };
                let index = self.arm_index(&layout.clone(), arm);
                let outputs = produced[dst].clone();
                let leaves = self.regs(&input(src));
                let tag = self.reg(outputs[0]);
                self.opt(OptOp::Word(tag, index));
                for (index, output) in outputs[1..].iter().enumerate() {
                    match leaves.get(index) {
                        Some(src) if !self.is_word(*src) => {
                            let dst = self.reg(*output);
                            self.opt(OptOp::TextWord(dst, *src));
                        }
                        Some(src) => self.alias(*output, *src),
                        None => {
                            let dst = self.reg(*output);
                            self.opt(OptOp::Word(dst, 0));
                        }
                    }
                }
                return Ok(());
            }
            ExecOp::Copy(dst, src) => {
                let outputs = produced[dst].clone();
                let inputs = self.regs(&input(src));
                for (output, src) in outputs.into_iter().zip(inputs) {
                    self.alias(output, src);
                }
                return Ok(());
            }
            ExecOp::Convert(dst, src) => {
                let from = Number::of(&self.cfg.layouts[ty_layout(&self.slot_ty(frame, src))]).unwrap();
                let to = Number::of(&self.cfg.layouts[ty_layout(&self.slot_ty(frame, dst))]).unwrap();
                let (dst, src) = (self.reg(produced[dst][0]), self.reg(input(src)[0]));
                self.opt(OptOp::Convert(dst, from, to, src));
                return Ok(());
            }
            ExecOp::Builtin(_, Builtin::FillCell, args, charged)
                if matches!(self.slot_ty(frame, &args[1]), Ty::Value(ref key) if matches!(self.cfg.layouts.get(key),
                    Some(Layout::Number(Number::Integer { bits: 32, signed: false, .. }))))
                    && input(&args[0]).len() == 1
                    && input(&args[2]).len() == 3 =>
            {
                let base = at.site.clone();
                if *charged {
                    self.site = Site { node: base.node.clone(), ordinal: base.ordinal + 1 };
                    let class = if self.source.frames[frame.0 as usize].owner.is_some() {
                        ChargeClass::Owned
                    } else {
                        ChargeClass::Inherited
                    };
                    self.opt(OptOp::Charge(class));
                    self.site = Site { node: base.node.clone(), ordinal: base.ordinal + 2 };
                }
                let Ty::Value(color_layout) = self.slot_ty(frame, &args[2]) else { unreachable!() };
                let Layout::Record(fields) = &self.cfg.layouts[&color_layout] else { unreachable!() };
                let order: Vec<usize> = ["0", "1", "2"]
                    .iter()
                    .map(|name| fields.iter().position(|(field, _)| field == name).unwrap())
                    .collect();
                let leaves = self.regs(&input(&args[2]));
                let layer = self.canonical(&input(&args[0]), &self.slot_ty(frame, &args[0]))?;
                let index = self.reg(input(&args[1])[0]);
                self.opt(OptOp::FillCell(layer, index, [leaves[order[0]], leaves[order[1]], leaves[order[2]]]));
                // 结果是 unit：没有叶要写。
                return Ok(());
            }
            ExecOp::Builtin(dst, builtin, args, charged)
                if matches!(
                    builtin,
                    Builtin::Abs
                        | Builtin::Floor
                        | Builtin::Min
                        | Builtin::Max
                        | Builtin::Clamp
                        | Builtin::SinTurns
                        | Builtin::CosTurns
                        | Builtin::ColorRgb
                        | Builtin::ColorMix
                        | Builtin::BitAnd
                        | Builtin::BitOr
                        | Builtin::BitXor
                        | Builtin::FixBits
                        | Builtin::FixFromBits
                ) =>
            {
                let base = at.site.clone();
                let micro = |ordinal: u32| Site {
                    node: base.node.clone(),
                    ordinal: base.ordinal + ordinal,
                };
                if *charged {
                    self.site = micro(1);
                    let class = if self.source.frames[frame.0 as usize].owner.is_some() {
                        ChargeClass::Owned
                    } else {
                        ChargeClass::Inherited
                    };
                    self.opt(OptOp::Charge(class));
                    self.site = micro(2);
                }
                let arg_values: Vec<Vec<ValueId>> = args.iter().map(input).collect();
                let outputs = produced[dst].clone();
                self.builtin(*builtin, frame, args, &arg_values, &outputs)?;
                return Ok(());
            }
            ExecOp::AdvanceEntity(dst, cursor) => {
                let cursor_reg = self.reg(input(cursor)[0]);
                let outputs = produced[dst].clone();
                let ty = self.slot_ty(frame, dst);
                if let (Some(Shape::Sum(arms, 1)), [tag, entity]) = (self.carried(&ty)?, outputs.as_slice())
                    && arms.len() == 2
                    && arms[0].0 == "none"
                    && arms[1].0 == "some"
                {
                    let (tag, entity) = (self.reg(*tag), self.reg(*entity));
                    self.opt(OptOp::NextEntity(tag, entity, cursor_reg, [0, 1]));
                    return Ok(());
                }
            }
            _ => {}
        }
        self.generic(raw, frame, &produced)?;
        Ok(())
    }

    /// 叶上的相等。文本不在字里，含文本的交给执行形指令。
    fn equal(&mut self, dst: Reg, shape: &Shape, left: &[ValueId], right: &[ValueId], negate: bool) -> Result<Option<()>, String> {
        match shape {
            Shape::Leaf(Leaf::Text) => Ok(None),
            Shape::Leaf(_) => {
                let (left, right) = (self.reg(left[0]), self.reg(right[0]));
                self.opt(OptOp::Compare(dst, if negate { Cmp::Ne } else { Cmp::Eq }, false, left, right));
                Ok(Some(()))
            }
            Shape::Sum(arms, _) if arms.iter().all(|(_, shape)| shape.width() == 0) => {
                let (left, right) = (self.reg(left[0]), self.reg(right[0]));
                self.opt(OptOp::Compare(dst, if negate { Cmp::Ne } else { Cmp::Eq }, false, left, right));
                Ok(Some(()))
            }
            // 和型没用到的载荷字恒为 0，所以逐字相等就是值相等。
            shape if textless(shape) => {
                if shape.width() == 0 {
                    self.opt(OptOp::Word(dst, u64::from(!negate)));
                    return Ok(Some(()));
                }
                let lefts = self.regs(left);
                let rights = self.regs(right);
                // 每个寄存器只写一次：逐字段比较，前面都相等时才取下一个字段的结果。
                let mut all = self.temp(&Type::Word(Scalar::Bool));
                self.opt(OptOp::Compare(all, Cmp::Eq, false, lefts[0], rights[0]));
                for index in 1..lefts.len() {
                    let flag = self.temp(&Type::Word(Scalar::Bool));
                    self.opt(OptOp::Compare(flag, Cmp::Eq, false, lefts[index], rights[index]));
                    let next = self.temp(&Type::Word(Scalar::Bool));
                    self.opt(OptOp::Select(next, all, flag, all));
                    all = next;
                }
                let zero = self.temp(&Type::Word(Scalar::Bool));
                self.opt(OptOp::Word(zero, 0));
                self.opt(OptOp::Compare(dst, if negate { Cmp::Eq } else { Cmp::Ne }, false, all, zero));
                Ok(Some(()))
            }
            _ => Ok(None),
        }
    }

    fn builtin(
        &mut self,
        builtin: Builtin,
        frame: FrameId,
        slots: &[Id],
        args: &[Vec<ValueId>],
        outputs: &[ValueId],
    ) -> Result<(), String> {
        let number = |lower: &Self, slot: &Id| {
            Number::of(&lower.cfg.layouts[ty_layout(&lower.slot_ty(frame, slot))]).unwrap()
        };
        let dst = self.reg(outputs[0]);
        match builtin {
            Builtin::Abs | Builtin::Floor | Builtin::SinTurns | Builtin::CosTurns => {
                let number = number(self, &slots[0]);
                let src = self.reg(args[0][0]);
                let unary = match builtin {
                    Builtin::Abs => Unary::Abs,
                    Builtin::Floor => Unary::Floor,
                    Builtin::SinTurns => Unary::SinTurns,
                    _ => Unary::CosTurns,
                };
                self.opt(OptOp::Unary(dst, unary, number, src));
            }
            Builtin::Min | Builtin::Max => {
                let number = number(self, &slots[0]);
                let (left, right) = (self.reg(args[0][0]), self.reg(args[1][0]));
                self.opt(OptOp::Bound(dst, builtin == Builtin::Max, number, left, right));
            }
            Builtin::Clamp => {
                let number = number(self, &slots[0]);
                let (value, low, high) = (self.reg(args[0][0]), self.reg(args[1][0]), self.reg(args[2][0]));
                self.opt(OptOp::Clamp(dst, number, value, low, high));
            }
            Builtin::BitAnd | Builtin::BitOr | Builtin::BitXor => {
                let (left, right) = (self.reg(args[0][0]), self.reg(args[1][0]));
                self.opt(OptOp::Bits(dst, builtin, left, right));
            }
            Builtin::FixBits | Builtin::FixFromBits => {
                let src = self.reg(args[0][0]);
                self.opt(OptOp::Move(dst, src));
            }
            Builtin::ColorRgb => {
                for (channel, output) in outputs.iter().enumerate() {
                    let (dst, src) = (self.reg(*output), self.reg(args[channel][0]));
                    self.opt(OptOp::Convert(dst, Number::F32, Number::F64, src));
                }
            }
            Builtin::ColorMix => {
                let ratio = self.reg(args[2][0]);
                let wide = self.temp(&Type::Word(Scalar::Number(Number::F64)));
                self.opt(OptOp::Convert(wide, Number::F32, Number::F64, ratio));
                for (channel, output) in outputs.iter().enumerate() {
                    let (start, end) = (self.reg(args[0][channel]), self.reg(args[1][channel]));
                    let dst = self.reg(*output);
                    let span = self.temp(&Type::Word(Scalar::Number(Number::F64)));
                    self.opt(OptOp::Float(span, mid::FloatOp::Sub, false, end, start));
                    let scaled = self.temp(&Type::Word(Scalar::Number(Number::F64)));
                    self.opt(OptOp::Float(scaled, mid::FloatOp::Mul, false, span, wide));
                    self.opt(OptOp::Float(dst, mid::FloatOp::Add, false, start, scaled));
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    /// 一般的原样指令：输入拼成执行形的值，交给执行形指令，输出再拆回叶。
    fn generic(
        &mut self,
        raw: &Raw,
        frame: FrameId,
        produced: &BTreeMap<&Id, Vec<ValueId>>,
    ) -> Result<(), String> {
        let mut map: BTreeMap<Id, Reg> = BTreeMap::new();
        for (slot, values) in &raw.inputs {
            let ty = self.slot_ty(frame, slot);
            let reg = self.canonical(values, &ty)?;
            map.insert(slot.clone(), reg);
        }
        let mut transfers = vec![];
        for (slot, values) in produced {
            let ty = self.slot_ty(frame, slot);
            match map.get(*slot).copied() {
                Some(input) if cursor_ty(&ty) => {
                    let _ = input;
                }
                Some(input) => {
                    // 读写同一个槽：先复制一份让指令在副本上原地写，再转到结果。
                    let fresh = self.slot_reg(&ty);
                    self.copy(fresh, input);
                    map.insert((*slot).clone(), fresh);
                    transfers.push((fresh, self.transfer(values, &ty)?));
                }
                None => {
                    let (reg, pending) = self.output(values, &ty)?;
                    map.insert((*slot).clone(), reg);
                    if let Some((dsts, shape)) = pending {
                        transfers.push((reg, Transfer::Unpack(dsts, shape)));
                    }
                }
            }
        }
        let header_lower = self.program.regions[&self.source.frames[frame.0 as usize].region]
            .header
            .lower
            .clone();
        for slot in faux_mid::usage::usage(&raw.op).writes {
            if !map.contains_key(slot) {
                let ty = self.slot_ty(frame, slot);
                let reg = self.slot_reg(&ty);
                map.insert(slot.clone(), reg);
            }
        }
        let ins = instruction(
            self.program,
            self.entries,
            header_lower.as_ref(),
            &raw.op,
            0,
            &|slot| map[slot],
            &|_| unreachable!("原样指令没有第二个出口"),
        );
        self.emit(ins);
        for (src, transfer) in transfers {
            self.apply(src, transfer);
        }
        Ok(())
    }

    /// 执行形槽寄存器里的值怎样转到承载它的值上。
    fn transfer(&mut self, values: &[ValueId], ty: &Ty) -> Result<Transfer, String> {
        Ok(match self.carried(ty)? {
            Some(Shape::Leaf(_)) if values.len() == 1 && {
                let reg = self.reg(values[0]);
                self.compatible(reg, ty)
            } =>
            {
                Transfer::Copy(self.reg(values[0]))
            }
            Some(shape) => Transfer::Unpack(self.regs(values), shape),
            None => Transfer::Copy(self.reg(values[0])),
        })
    }

    fn apply(&mut self, src: Reg, transfer: Transfer) {
        match transfer {
            Transfer::Copy(dst) => self.copy(dst, src),
            Transfer::Unpack(dsts, shape) => {
                if !dsts.is_empty() {
                    self.opt(OptOp::Unpack(dsts, Rc::new(shape), src));
                }
            }
        }
    }

    fn raw_term(
        &mut self,
        raw: &Raw,
        at: &Option<mid::At>,
        normal: &mid::Exit,
        exhausted: &mid::Exit,
        next: Option<BlockId>,
    ) -> Result<(), String> {
        let frame = at.as_ref().unwrap().frame;
        let params = |lower: &Self, exit: &mid::Exit| -> Vec<ValueId> {
            let target = &exit.target;
            lower.source.blocks[lower.blocks[&target.block]]
                .params
                .iter()
                .map(|(value, _)| *value)
                .collect()
        };
        let split = |lower: &Self, exit: &mid::Exit| -> Result<(BTreeMap<Id, Vec<ValueId>>, usize), String> {
            let params = params(lower, exit);
            let mut out = BTreeMap::new();
            let mut position = 0;
            for slot in &exit.outputs {
                let ty = lower.slot_ty(frame, slot);
                let count = lower.carried(&ty)?.map_or(1, |shape| shape.width());
                out.insert(slot.clone(), params[position..position + count].to_vec());
                position += count;
            }
            Ok((out, position))
        };
        let (normal_out, normal_count) = split(self, normal)?;
        let (exhausted_out, exhausted_count) = split(self, exhausted)?;
        // 执行形指令写的槽：两个出口里出现过的都写进一个寄存器，游标就是输入那个寄存器。
        let mut slots: BTreeMap<Id, Ty> = BTreeMap::new();
        for slot in normal.outputs.iter().chain(&exhausted.outputs) {
            slots.insert(slot.clone(), self.slot_ty(frame, slot));
        }
        let mut map: BTreeMap<Id, Reg> = BTreeMap::new();
        for (slot, values) in &raw.inputs {
            let ty = self.slot_ty(frame, slot);
            let reg = self.canonical(values, &ty)?;
            map.insert(slot.clone(), reg);
        }
        for (slot, ty) in &slots {
            if cursor_ty(ty) && map.contains_key(slot) {
                continue;
            }
            let reg = self.slot_reg(ty);
            map.insert(slot.clone(), reg);
        }
        let header_lower = self.program.regions[&self.source.frames[frame.0 as usize].region]
            .header
            .lower
            .clone();
        let stub = self.label();
        let ins = instruction(
            self.program,
            self.entries,
            header_lower.as_ref(),
            &raw.op,
            0,
            &|slot| map[slot],
            &|_| stub,
        );
        self.emit(ins);
        for (exit, outputs, count, is_normal) in [
            (normal, &normal_out, normal_count, true),
            (exhausted, &exhausted_out, exhausted_count, false),
        ] {
            if !is_normal {
                self.place(stub);
            }
            for (slot, values) in outputs {
                let ty = &slots[slot];
                let src = map[slot];
                if cursor_ty(ty) && raw.inputs.contains_key(slot) {
                    continue;
                }
                let transfer = self.transfer(values, ty)?;
                self.apply(src, transfer);
            }
            let label = self.edge(&exit.target, count);
            if is_normal {
                self.emit_jump(label);
            } else {
                self.jump(label, next);
            }
        }
        Ok(())
    }

    fn finish(mut self) -> Function {
        let at = self.prologue_at;
        let added = self.prologue.len();
        let (ins, sites, labels): (Vec<_>, Vec<_>, Vec<_>) = self.prologue.drain(..).fold(
            (vec![], vec![], vec![]),
            |(mut ins, mut sites, mut labels), (op, site, label)| {
                ins.push(op);
                sites.push(site);
                labels.push(label);
                (ins, sites, labels)
            },
        );
        self.ops.splice(at..at, ins);
        self.sites.splice(at..at, sites);
        self.labels.splice(at..at, labels);
        for pc in self.label_pc.iter_mut().flatten() {
            if *pc >= at {
                *pc += added;
            }
        }
        for resume in &mut self.resume {
            if resume.pc >= at && resume.pc != 0 {
                resume.pc += added;
            }
        }
        let count = self.ops.len();
        let label_pc = self.label_pc;
        let mut ops = self.ops;
        for op in &mut ops {
            for target in targets_mut(op) {
                *target = label_pc[*target].expect("标号没有落位");
            }
        }
        let suspendable = self.resume.len() > 1 || self.canonical.suspendable;
        Function {
            result: self.canonical.result.clone(),
            lower: self.canonical.lower,
            name: self.canonical.name.clone(),
            owner: self.canonical.owner.clone(),
            params: self.canonical.params,
            names: self.names,
            types: self.tys,
            registers: Rc::new(RegisterLayout {
                entries: self.layout,
                words: self.words,
                sides: self.sides,
            }),
            sites: self.sites,
            labels: self.labels,
            ops,
            direct: vec![None; count],
            resume_slots: vec![vec![]; count],
            resume_points: vec![false; count],
            suspendable,
            optimized: true,
            resume: self.resume,
        }
    }
}

/// 终结指令自己用到的值，不含传给后继块参数的实参。
fn direct_uses(term: &Term) -> Vec<ValueId> {
    match term {
        Term::Br(test, ..) => vec![*test],
        Term::Jump(_) => vec![],
        Term::Ret(values) => values.clone(),
        Term::Yield { state, .. } => faux_mid::verify::state_uses(state).collect(),
        Term::Call { args, state, .. } => args
            .values()
            .flatten()
            .copied()
            .chain(state.iter().flat_map(faux_mid::verify::state_uses))
            .collect(),
        Term::Next { window, state, .. } => window
            .values()
            .flatten()
            .copied()
            .chain(state.iter().flat_map(faux_mid::verify::state_uses))
            .collect(),
        Term::RawTerm { raw, .. } => raw.inputs.values().flatten().copied().collect(),
    }
}

fn ty_layout(ty: &Ty) -> &str {
    match ty {
        Ty::Value(layout) => layout,
        other => panic!("{other:?} 不是值槽"),
    }
}

fn value_of(op: &ExecOp) -> Value {
    match op {
        ExecOp::Const(_, value) => value.clone(),
        _ => unreachable!(),
    }
}

fn label_of(ins: &Ins) -> String {
    match ins {
        Ins::Opt(op) => match serde_json::to_value(op).unwrap() {
            Value::Object(map) => format!("Opt.{}", map.into_iter().next().unwrap().0),
            Value::String(name) => format!("Opt.{name}"),
            _ => unreachable!(),
        },
        other => match serde_json::to_value(other).unwrap() {
            Value::Object(map) => map.into_iter().next().unwrap().0,
            Value::String(name) => name,
            _ => unreachable!(),
        },
    }
}

/// 指令里的跳转目标。
pub(crate) fn targets_mut(op: &mut Ins) -> Vec<&mut usize> {
    use Ins::*;
    match op {
        Branch(_, yes, no) => vec![yes, no],
        Row(_, _, target)
        | ProbePlace(_, _, _, target)
        | EntityComponent(_, _, _, _, Some(target))
        | AdvanceQuery(_, _, target)
        | AdvanceFrozen(_, _, target)
        | AdvanceInput(_, _, target)
        | AdvanceArray(_, _, target)
        | Back(target)
        | Jump(target)
        | Yield(target) => vec![target],
        Opt(op) => op.targets_mut(),
        _ => vec![],
    }
}
