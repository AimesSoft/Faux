//! 常量与事实折叠：常量操作、注册表行、分支折叠、跳转穿线。
//!
//! 纯指令的操作数全是常量时换成常量；浮点只调 `faux_exec::number` 里和求值器相同的函数，
//! 不做任何代数化简。条件为常量的分支改成跳转，经过只做分支的空块的入边直接连到目标。
//! 来自常量或注册表事实的字面量在开口版里不折叠，注册表行也不展开：开口版里这些内容可被
//! 补丁改掉，折进去就失了效。
//!
//! 本遍不写变换日志：日志只覆盖外提、读合并、存读转发和内联。折叠不移动、不合并可失败指令，
//! 恒真的检查原位改成带值域凭据的断言，由校验器在结果上复核。

use crate::{
    facts::Record,
    inline::targets_mut,
    ir::*,
    memory::{rewrite_op, rewrite_term},
    verify::{op_uses, term_uses},
};
use faux_exec::{
    abi::{Layout, Names, Ty},
    ir::Op as ExecOp,
    model::Fault,
    number::{Number, NumericOp, Overflow},
};
use serde_json::{Value, json};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// 开口版：来自事实的字面量和表内容不折叠。
    pub open: bool,
}

impl Options {
    /// 全速版与冻结后的版本：常量与表内容都可以折叠。
    pub fn closed() -> Self {
        Self { open: false }
    }

    pub fn open() -> Self {
        Self { open: true }
    }
}

/// 对整个模块折叠。`records` 给出各函数里来自事实的位点，开口版据此认出不能折叠的字面量。
pub fn run(module: &Module, records: &Names<Record>, options: Options) -> Result<Module, String> {
    crate::verify::verify(module).map_err(|errors| format!("{errors:#?}"))?;
    let output = apply(module, records, options);
    crate::verify::verify(&output).map_err(|errors| format!("折叠后未通过校验：{errors:#?}"))?;
    Ok(output)
}

/// 管线里的一步：输出只查结构，事实留给管线末尾的整体校验重新证明。
pub fn step(module: &Module, records: &Names<Record>, options: Options) -> Result<Module, String> {
    let output = apply(module, records, options);
    crate::verify::verify_structure(&output)
        .map_err(|errors| format!("折叠后结构不成立：{errors:#?}"))?;
    Ok(output)
}

fn apply(module: &Module, records: &Names<Record>, options: Options) -> Module {
    let mut output = module.clone();
    for (name, function) in &mut output.functions {
        let backed: BTreeSet<String> = records
            .get(name)
            .map(|record| {
                record
                    .sites()
                    .iter()
                    .map(|(site, _)| site.clone())
                    .collect()
            })
            .unwrap_or_default();
        fold_function(module, function, &backed, options);
    }
    output
}

/// 折叠一遍还会改写的指令条数（含检查改断言）；折叠完成后应为零。
pub fn residual(module: &Module, records: &Names<Record>, options: Options) -> usize {
    module
        .functions
        .iter()
        .map(|(name, function)| {
            let backed: BTreeSet<String> = records
                .get(name)
                .map(|record| {
                    record
                        .sites()
                        .iter()
                        .map(|(site, _)| site.clone())
                        .collect()
                })
                .unwrap_or_default();
            fold_instructions(module, &mut function.clone(), &backed, options)
        })
        .sum()
}

/// 一条指令在折叠后能否被换成常量：折叠遍处理的纯指令。测试据此数剩余的可折叠指令。
///
/// `PackOptional` 与 `Payload` 不在其中：裸字里的文本是会话文本表的句柄，折叠要用到会话
/// 状态；构形也从不产出裸字常量（和型常量走原样指令），`Payload` 的操作数不会是常量。
pub fn foldable(op: &Op) -> bool {
    use Op::*;
    matches!(
        op,
        Icmp(..)
            | Arith(..)
            | OvArith(..)
            | FitI32(_)
            | NarrowI32(_)
            | IndexInBounds(..)
            | Select(..)
            | IsCase(..)
            | Min(..)
            | Max(..)
            | Clamp(..)
            | Floor(_)
            | SinTurns(_)
            | EqBits(..)
            | Fcmp(..)
            | TotalCmp(..)
            | Farith(..)
            | Fconvert(_)
    )
}

fn fold_function(
    module: &Module,
    function: &mut Function,
    backed: &BTreeSet<String>,
    options: Options,
) {
    loop {
        let mut changed = false;
        changed |= fold_instructions(module, function, backed, options) > 0;
        changed |= fold_branches(function, backed, options);
        changed |= thread_jumps(function, backed, options);
        changed |= prune(function);
        changed |= simplify_parameters(function, backed, options);
        if !changed {
            return;
        }
    }
}

fn is_backed(inst: &Inst, backed: &BTreeSet<String>) -> bool {
    inst.at
        .as_ref()
        .is_some_and(|at| backed.contains(&at.site.to_string()))
}

/// 值号到常量；开口版里来自事实的字面量不算。
fn constants(
    function: &Function,
    backed: &BTreeSet<String>,
    options: Options,
) -> BTreeMap<ValueId, Value> {
    let mut found = BTreeMap::new();
    for block in &function.blocks {
        for inst in &block.body {
            if let Op::Const(value) = &inst.op
                && !(options.open && is_backed(inst, backed))
            {
                found.insert(inst.results[0].0, value.clone());
            }
        }
    }
    found
}

fn types(function: &Function) -> BTreeMap<ValueId, Type> {
    let mut found = BTreeMap::new();
    for block in &function.blocks {
        found.extend(block.params.iter().cloned());
        for inst in &block.body {
            found.extend(inst.results.iter().cloned());
        }
    }
    found
}

fn number(ty: &Type) -> Option<Number> {
    match ty {
        Type::Word(Scalar::Number(number)) => Some(*number),
        _ => None,
    }
}

fn integer(value: &Value) -> Option<i128> {
    value
        .as_i64()
        .map(i128::from)
        .or_else(|| value.as_u64().map(i128::from))
}

fn numeric(op: ArithOp) -> NumericOp {
    match op {
        ArithOp::Add => NumericOp::Add,
        ArithOp::Sub => NumericOp::Sub,
        ArithOp::Mul => NumericOp::Mul,
        ArithOp::Div => NumericOp::Div,
        ArithOp::Rem => NumericOp::Rem,
        ArithOp::Shl => NumericOp::Shl,
        ArithOp::Shr => NumericOp::Shr,
    }
}

fn comparison(cmp: Cmp) -> NumericOp {
    match cmp {
        Cmp::Eq => NumericOp::Eq,
        Cmp::Ne => NumericOp::Ne,
        Cmp::Lt => NumericOp::Lt,
        Cmp::Le => NumericOp::Le,
        Cmp::Gt => NumericOp::Gt,
        Cmp::Ge => NumericOp::Ge,
    }
}

fn holds(cmp: Cmp, order: Ordering) -> bool {
    match cmp {
        Cmp::Eq => order.is_eq(),
        Cmp::Ne => order.is_ne(),
        Cmp::Lt => order.is_lt(),
        Cmp::Le => order.is_le(),
        Cmp::Gt => order.is_gt(),
        Cmp::Ge => order.is_ge(),
    }
}

/// 全常量操作数的纯指令的结果。逐条对照求值器：求值器会陷入的输入（除数为零、MIN/-1、
/// 收窄越界）不折叠，原样留给前面的检查去失败。
fn evaluate(
    op: &Op,
    consts: &BTreeMap<ValueId, Value>,
    types: &BTreeMap<ValueId, Type>,
    results: &[(ValueId, Type)],
) -> Option<Vec<Value>> {
    use Op::*;
    let value = |id: &ValueId| consts.get(id);
    let kind = |id: &ValueId| types.get(id).and_then(number);
    let result = |index: usize| number(&results[index].1);
    Some(vec![match op {
        Icmp(cmp, a, b) => kind(a)?
            .binary(comparison(*cmp), value(a)?, value(b)?)
            .ok()?,
        Arith(op, policy, a, b) => {
            let Number::Integer { bits, signed, .. } = result(0)? else {
                return None;
            };
            let (left, right) = (value(a)?, value(b)?);
            if matches!(op, ArithOp::Div | ArithOp::Rem) {
                if integer(right)? == 0 {
                    return None;
                }
                if signed && integer(left)? == -(1i128 << (bits - 1)) && integer(right)? == -1 {
                    return None;
                }
            }
            let overflow = match policy {
                OnOverflow::Wrap => Overflow::Wrap,
                OnOverflow::Saturate => Overflow::Saturate,
            };
            Number::integer(bits, signed, overflow)
                .binary(numeric(*op), left, right)
                .ok()?
        }
        OvArith(op, a, b) => {
            let (left, right) = (value(a)?, value(b)?);
            if matches!(op, ArithOp::Div | ArithOp::Rem) && integer(right)? == 0 {
                return None;
            }
            match result(0)?.binary(numeric(*op), left, right) {
                Ok(done) => return Some(vec![done, json!(true)]),
                // 溢出时第一个结果没有意义，任何后续的使用都被前面的检查挡住。
                Err(Fault::Overflow) => return Some(vec![json!(0), json!(false)]),
                Err(_) => return None,
            }
        }
        FitI32(a) => json!(i32::try_from(integer(value(a)?)?).is_ok()),
        NarrowI32(a) => json!(i32::try_from(integer(value(a)?)?).ok()?),
        IndexInBounds(index, len, inclusive) => {
            let (index, len) = (integer(value(index)?)?, integer(value(len)?)?);
            json!(index >= 0 && (index < len || *inclusive && index == len))
        }
        IsCase(tag, arm) => json!(value(tag)? == &json!(arm)),
        Min(a, b) | Max(a, b) => {
            let (left, right) = (value(a)?, value(b)?);
            let greater = kind(a)?.order(left, right).is_gt();
            let pick = matches!(op, Max(..)) == greater;
            (if pick { left } else { right }).clone()
        }
        Clamp(x, low, high) => {
            let number = kind(x)?;
            let (x, low, high) = (value(x)?, value(low)?, value(high)?);
            let lower = if number.order(x, low).is_gt() { x } else { low };
            (if number.order(lower, high).is_gt() {
                high
            } else {
                lower
            })
            .clone()
        }
        Floor(a) => json!(value(a)?.as_i64()? & !0xffff_ffff),
        SinTurns(a) => json!(Number::sin_turns(value(a)?.as_i64()?)),
        EqBits(a, b) => json!(value(a)? == value(b)?),
        Fcmp(cmp, a, b) => kind(a)?
            .binary(comparison(*cmp), value(a)?, value(b)?)
            .ok()?,
        TotalCmp(cmp, a, b) => {
            let order = kind(a)?.order(value(a)?, value(b)?);
            json!(holds(*cmp, order))
        }
        Farith(op, a, b) => {
            let op = match op {
                FloatOp::Add => NumericOp::Add,
                FloatOp::Sub => NumericOp::Sub,
                FloatOp::Mul => NumericOp::Mul,
                FloatOp::Div => NumericOp::Div,
                FloatOp::Rem => NumericOp::Rem,
            };
            result(0)?.binary(op, value(a)?, value(b)?).ok()?
        }
        Fconvert(a) => kind(a)?.convert(value(a)?, result(0)?).ok()?,
        _ => return None,
    }])
}

/// 平铺记录的常量按叶展开，叶的顺序同平铺布局；含和型等不能按字展开的返回 `None`。
fn flatten(
    layouts: &Names<Layout>,
    layout: &str,
    value: &Value,
    out: &mut Vec<Value>,
) -> Option<()> {
    match layouts.get(layout)? {
        Layout::Record(fields) => {
            for (field, ty) in fields {
                flatten(layouts, ty, value.get(field)?, out)?;
            }
            Some(())
        }
        Layout::Sum(_)
        | Layout::Array(_)
        | Layout::Map(_)
        | Layout::FixedArray(..)
        | Layout::RegistryMap(..)
        | Layout::SaveTicket => None,
        _ => {
            out.push(value.clone());
            Some(())
        }
    }
}

fn constant(result: (ValueId, Type), value: Value) -> Inst {
    Inst {
        results: vec![result],
        op: Op::Const(value),
        at: None,
    }
}

fn fold_instructions(
    module: &Module,
    function: &mut Function,
    backed: &BTreeSet<String>,
    options: Options,
) -> usize {
    let mut consts = constants(function, backed, options);
    let types = types(function);
    let mut changed = 0;
    // 检查的条件折出常量假时不折：后面的纯除、余、收窄要凭这次检查的条件结构证明除数非零、
    // 范围合法，换成常量假后校验器认不出证明。这条路径到检查必然失败，后面的指令不会执行，
    // 不折只是留下死计算，不改变可观察行为。
    let checked: BTreeSet<ValueId> = function
        .blocks
        .iter()
        .flat_map(|block| &block.body)
        .filter_map(|inst| match inst.op {
            Op::Check(_, test) => Some(test),
            _ => None,
        })
        .collect();
    let mut substitute: BTreeMap<ValueId, ValueId> = BTreeMap::new();
    let frames = function.frames.clone();
    for block in &mut function.blocks {
        let mut body = Vec::with_capacity(block.body.len());
        for inst in std::mem::take(&mut block.body) {
            match &inst.op {
                Op::Check(kind, test) if consts.get(test) == Some(&json!(true)) => {
                    // 条件恒真：检查原位留下断言，位点与顺序不变。
                    body.push(Inst {
                        op: Op::Assume(*kind, *test, Evidence::Range),
                        ..inst
                    });
                    changed += 1;
                    continue;
                }
                Op::Select(test, yes, no) => {
                    if let Some(Value::Bool(pick)) = consts.get(test) {
                        substitute.insert(inst.results[0].0, if *pick { *yes } else { *no });
                        changed += 1;
                        continue;
                    }
                }
                Op::RawOp { raw, .. } if !options.open => {
                    if let Some(rows) = registry_row(module, &frames, &inst, raw, &consts) {
                        for (result, value) in inst.results.iter().cloned().zip(rows) {
                            consts.insert(result.0, value.clone());
                            body.push(constant(result, value));
                        }
                        changed += 1;
                        continue;
                    }
                }
                op if foldable(op) => {
                    if let Some(values) = evaluate(op, &consts, &types, &inst.results)
                        && !inst
                            .results
                            .iter()
                            .zip(&values)
                            .any(|((result, _), value)| {
                                checked.contains(result) && value == &json!(false)
                            })
                    {
                        for (result, value) in inst.results.iter().cloned().zip(values) {
                            consts.insert(result.0, value.clone());
                            body.push(constant(result, value));
                        }
                        changed += 1;
                        continue;
                    }
                }
                _ => {}
            }
            body.push(inst);
        }
        block.body = body;
    }
    if !substitute.is_empty() {
        let resolve = |mut value: ValueId| {
            while let Some(next) = substitute.get(&value) {
                value = *next;
            }
            value
        };
        for block in &mut function.blocks {
            for inst in &mut block.body {
                rewrite_op(&mut inst.op, &resolve);
            }
            rewrite_term(&mut block.end.term, &resolve);
        }
    }
    changed
}

/// 键为常量的注册表查找换成表里那一行的各叶。
fn registry_row(
    module: &Module,
    frames: &[InlineFrame],
    inst: &Inst,
    raw: &Raw,
    consts: &BTreeMap<ValueId, Value>,
) -> Option<Vec<Value>> {
    let ExecOp::RegistryLookup(dst, key, rows) = &raw.op else {
        return None;
    };
    let [key] = raw.inputs.get(key)?.as_slice() else {
        return None;
    };
    let row = rows.get(consts.get(key)?.as_str()?)?;
    let region = &frames.get(inst.at.as_ref()?.frame.0 as usize)?.region;
    let Ty::Value(layout) = module.functions.get(region)?.header.slots.get(dst)? else {
        return None;
    };
    let mut leaves = vec![];
    flatten(&module.config.layouts, layout, row, &mut leaves)?;
    (leaves.len() == inst.results.len()).then_some(leaves)
}

fn fold_branches(function: &mut Function, backed: &BTreeSet<String>, options: Options) -> bool {
    let consts = constants(function, backed, options);
    let mut changed = false;
    for block in &mut function.blocks {
        if let Term::Br(test, yes, no) = &block.end.term
            && let Some(Value::Bool(pick)) = consts.get(test)
        {
            let target = if *pick { yes.clone() } else { no.clone() };
            block.end.term = Term::Jump(target);
            changed = true;
        }
    }
    changed
}

/// 只经 `Jump`、`Br` 到达的块；其余入边（调用后继、挂起后继、原样终结的出口）带着不是块参数的值。
fn plain_targets(function: &Function) -> BTreeSet<BlockId> {
    let mut special = BTreeSet::new();
    for block in &function.blocks {
        match &block.end.term {
            Term::Br(..) | Term::Jump(_) | Term::Ret(_) => {}
            Term::Yield { next, .. } | Term::Call { next, .. } | Term::Next { next, .. } => {
                special.insert(next.block);
            }
            Term::RawTerm {
                normal, exhausted, ..
            } => {
                special.insert(normal.target.block);
                special.insert(exhausted.target.block);
            }
        }
    }
    function
        .blocks
        .iter()
        .map(|block| block.id)
        .filter(|id| !special.contains(id))
        .collect()
}

fn use_counts(function: &Function) -> BTreeMap<ValueId, usize> {
    let mut counts = BTreeMap::new();
    for block in &function.blocks {
        for inst in &block.body {
            for value in op_uses(&inst.op) {
                *counts.entry(value).or_default() += 1;
            }
        }
        for value in term_uses(&block.end.term) {
            *counts.entry(value).or_default() += 1;
        }
    }
    counts
}

/// 空块以其参数为条件分支时，入边传来常量的话直接连到分支的目标。
fn thread_jumps(function: &mut Function, backed: &BTreeSet<String>, options: Options) -> bool {
    let consts = constants(function, backed, options);
    let plain = plain_targets(function);
    let counts = use_counts(function);
    let entry = function.blocks[0].id;
    let shapes: BTreeMap<BlockId, (Vec<ValueId>, ValueId, Target, Target)> = function
        .blocks
        .iter()
        .filter_map(|block| {
            let Term::Br(test, yes, no) = &block.end.term else {
                return None;
            };
            let params: Vec<ValueId> = block.params.iter().map(|(value, _)| *value).collect();
            let used_here: usize = term_uses(&block.end.term)
                .iter()
                .filter(|value| params.contains(value))
                .count();
            let used_total: usize = params
                .iter()
                .map(|value| counts.get(value).copied().unwrap_or(0))
                .sum();
            (block.body.is_empty()
                && block.id != entry
                && plain.contains(&block.id)
                && params.contains(test)
                && used_here == used_total)
                .then(|| (block.id, (params, *test, yes.clone(), no.clone())))
        })
        .collect();
    let mut changed = false;
    for block in &mut function.blocks {
        let from = block.id;
        if !matches!(block.end.term, Term::Br(..) | Term::Jump(_)) {
            continue;
        }
        for target in targets_mut(&mut block.end.term) {
            let Some((params, test, yes, no)) = shapes.get(&target.block) else {
                continue;
            };
            if target.block == from || target.args.len() != params.len() {
                continue;
            }
            let position = params.iter().position(|param| param == test).unwrap();
            let Some(Value::Bool(pick)) = consts.get(&target.args[position]) else {
                continue;
            };
            let chosen = if *pick { yes } else { no };
            if chosen.block == target.block {
                continue;
            }
            let args = chosen
                .args
                .iter()
                .map(|arg| match params.iter().position(|param| param == arg) {
                    Some(index) => target.args[index],
                    None => *arg,
                })
                .collect();
            *target = Target {
                block: chosen.block,
                args,
            };
            changed = true;
        }
    }
    changed
}

/// 删掉从入口走不到的块。
fn prune(function: &mut Function) -> bool {
    let index: BTreeMap<BlockId, usize> = function
        .blocks
        .iter()
        .enumerate()
        .map(|(position, block)| (block.id, position))
        .collect();
    let mut seen = vec![false; function.blocks.len()];
    let mut pending = vec![0];
    seen[0] = true;
    while let Some(block) = pending.pop() {
        for target in crate::inline::term_targets(&function.blocks[block].end.term) {
            let next = index[&target];
            if !seen[next] {
                seen[next] = true;
                pending.push(next);
            }
        }
    }
    if seen.iter().all(|reached| *reached) {
        return false;
    }
    let mut position = 0;
    function.blocks.retain(|_| {
        position += 1;
        seen[position - 1]
    });
    true
}

/// 块参数在所有入边上传的是同一个值（或常量相同）时去掉。
fn simplify_parameters(
    function: &mut Function,
    backed: &BTreeSet<String>,
    options: Options,
) -> bool {
    let consts = constants(function, backed, options);
    let types = types(function);
    let plain = plain_targets(function);
    let mut incoming: BTreeMap<BlockId, Vec<Vec<ValueId>>> = BTreeMap::new();
    for block in &mut function.blocks {
        for target in targets_mut(&mut block.end.term) {
            incoming
                .entry(target.block)
                .or_default()
                .push(target.args.clone());
        }
    }
    let mut substitute: BTreeMap<ValueId, ValueId> = BTreeMap::new();
    let mut constant_params: Vec<(BlockId, ValueId, Type, Value)> = vec![];
    let mut removed: BTreeMap<BlockId, BTreeSet<usize>> = BTreeMap::new();
    for block in function.blocks.iter().skip(1) {
        let Some(edges) = incoming.get(&block.id) else {
            continue;
        };
        if !plain.contains(&block.id) || edges.iter().any(|edge| edge.len() != block.params.len()) {
            continue;
        }
        for (index, (param, ty)) in block.params.iter().enumerate() {
            let values: BTreeSet<ValueId> = edges
                .iter()
                .map(|edge| edge[index])
                .filter(|value| value != param)
                .collect();
            if values.len() == 1 {
                let value = *values.iter().next().unwrap();
                // 只在值不依赖本块时替换：定义它的块支配所有入边，也就支配本块。
                substitute.insert(*param, value);
                removed.entry(block.id).or_default().insert(index);
                continue;
            }
            let literals: BTreeSet<String> = values
                .iter()
                .filter(|value| types.get(value) == Some(ty))
                .filter_map(|value| consts.get(value).map(Value::to_string))
                .collect();
            if !values.is_empty()
                && literals.len() == 1
                && values
                    .iter()
                    .all(|value| consts.contains_key(value) && types.get(value) == Some(ty))
            {
                let value = consts[values.iter().next().unwrap()].clone();
                constant_params.push((block.id, *param, ty.clone(), value));
                removed.entry(block.id).or_default().insert(index);
            }
        }
    }
    if removed.is_empty() {
        return false;
    }
    for block in &mut function.blocks {
        if let Some(indices) = removed.get(&block.id) {
            let mut position = 0;
            block.params.retain(|_| {
                position += 1;
                !indices.contains(&(position - 1))
            });
            for (id, param, ty, value) in constant_params.iter().rev() {
                if *id == block.id {
                    block
                        .body
                        .insert(0, constant((*param, ty.clone()), value.clone()));
                }
            }
        }
    }
    for block in &mut function.blocks {
        for target in targets_mut(&mut block.end.term) {
            if let Some(indices) = removed.get(&target.block) {
                let mut position = 0;
                target.args.retain(|_| {
                    position += 1;
                    !indices.contains(&(position - 1))
                });
            }
        }
    }
    let resolve = |mut value: ValueId| {
        while let Some(next) = substitute.get(&value) {
            value = *next;
        }
        value
    };
    for block in &mut function.blocks {
        for inst in &mut block.body {
            rewrite_op(&mut inst.op, &resolve);
        }
        rewrite_term(&mut block.end.term, &resolve);
    }
    true
}
