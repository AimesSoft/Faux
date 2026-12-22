//! 余额局部化：观察者之间用 SSA 值携带两本账，观察者前写回、后重读。

use crate::{
    effects::{effect, term_effect},
    ir::{
        Access, Block, BlockId, Function, Inst, Module, Op, Scalar, Target, Term, Terminator, Type,
        ValueId,
    },
    verify::{Error, Spot},
};
use faux_exec::{
    abi::{Id, Layout, Names, Ty},
    ir::Header,
    number::{Number, Overflow},
};
use std::collections::BTreeMap;

pub(crate) fn ledger_type() -> Type {
    Type::Word(Scalar::Number(Number::integer(64, false, Overflow::Check)))
}

fn is_ledger(ty: &Type) -> bool {
    ty == &ledger_type()
}

#[derive(Clone, Copy)]
pub(crate) struct Balance {
    budget: ValueId,
    fuel: ValueId,
}

pub(crate) struct Ids {
    value: u32,
    block: u32,
}

impl Ids {
    pub(crate) fn new(function: &Function) -> Self {
        let value = function
            .blocks
            .iter()
            .flat_map(|block| {
                block.params.iter().map(|(value, _)| value.0).chain(
                    block
                        .body
                        .iter()
                        .flat_map(|inst| inst.results.iter().map(|(value, _)| value.0)),
                )
            })
            .max()
            .map_or(0, |value| value + 1);
        let block = function
            .blocks
            .iter()
            .map(|block| block.id.0)
            .max()
            .map_or(0, |block| block + 1);
        Self { value, block }
    }

    pub(crate) fn value(&mut self) -> ValueId {
        let value = ValueId(self.value);
        self.value += 1;
        value
    }

    pub(crate) fn block(&mut self) -> BlockId {
        let block = BlockId(self.block);
        self.block += 1;
        block
    }
}

fn read_ledger(ids: &mut Ids) -> (Inst, Balance) {
    let balance = Balance {
        budget: ids.value(),
        fuel: ids.value(),
    };
    (
        Inst {
            results: vec![
                (balance.budget, ledger_type()),
                (balance.fuel, ledger_type()),
            ],
            op: Op::ReadLedger,
            at: None,
        },
        balance,
    )
}

fn write_ledger(balance: Balance) -> Inst {
    Inst {
        results: vec![],
        op: Op::WriteLedger(balance.budget, balance.fuel),
        at: None,
    }
}

fn flat_types(layouts: &Names<Layout>, layout: &Id, open: &mut Vec<Id>) -> Option<Vec<Type>> {
    if open.iter().any(|item| item == layout) {
        return None;
    }
    open.push(layout.clone());
    let shape = layouts.get(layout)?;
    let leaves = match shape {
        Layout::I32 | Layout::I64 | Layout::Number(_) => {
            Some(vec![Type::Word(Scalar::Number(Number::of(shape)?))])
        }
        Layout::Bool => Some(vec![Type::Word(Scalar::Bool)]),
        Layout::Entity => Some(vec![Type::Word(Scalar::Entity)]),
        Layout::Text => Some(vec![Type::Word(Scalar::Text)]),
        Layout::Snapshot => Some(vec![Type::Word(Scalar::Snapshot)]),
        Layout::RegistryId(_) => Some(vec![Type::Word(Scalar::Registry(layout.clone()))]),
        Layout::Record(fields) => {
            let mut leaves = vec![];
            for field in fields.values() {
                leaves.extend(flat_types(layouts, field, open)?);
            }
            Some(leaves)
        }
        Layout::Sum(arms) => {
            let mut width = 0;
            for arm in arms.values() {
                width = width.max(flat_types(layouts, arm, open)?.len());
            }
            let mut leaves = vec![Type::Word(Scalar::Tag(layout.clone()))];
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

fn value_types(layouts: &Names<Layout>, layout: &Id) -> Vec<Type> {
    flat_types(layouts, layout, &mut vec![])
        .unwrap_or_else(|| vec![Type::Opaque(Ty::Value(layout.clone()))])
}

pub(crate) fn types(function: &Function) -> BTreeMap<ValueId, Type> {
    let mut types = BTreeMap::new();
    for block in &function.blocks {
        for (value, ty) in &block.params {
            types.insert(*value, ty.clone());
        }
        for inst in &block.body {
            for (value, ty) in &inst.results {
                types.insert(*value, ty.clone());
            }
        }
    }
    types
}

struct Bridge {
    block: BlockId,
    target: Target,
    params: Vec<(ValueId, Type)>,
}

fn redirect(
    ids: &mut Ids,
    types: &BTreeMap<ValueId, Type>,
    target: &mut Target,
    outputs: Vec<Type>,
    bridges: &mut Vec<Bridge>,
) {
    let original = target.clone();
    let mut params = outputs;
    for value in &original.args {
        params.push(types[value].clone());
    }
    let block = ids.block();
    target.block = block;
    bridges.push(Bridge {
        block,
        target: original,
        params: params.into_iter().map(|ty| (ids.value(), ty)).collect(),
    });
}

fn raw_exit_types(
    headers: &BTreeMap<Id, Header>,
    layouts: &Names<Layout>,
    region: &Id,
    outputs: &[Id],
) -> Vec<Type> {
    let header = &headers[region];
    outputs
        .iter()
        .flat_map(|slot| {
            let ty = header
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
                .unwrap_or_else(|| panic!("区域 {region} 没有槽 {slot}"));
            match ty {
                Ty::Value(layout) => value_types(layouts, layout),
                Ty::Inout(layout) => vec![Type::Place(Access::Inout, layout.clone())],
                Ty::ReadOnly(layout) => vec![Type::Place(Access::ReadOnly, layout.clone())],
                other => vec![Type::Opaque(other.clone())],
            }
        })
        .collect()
}

fn redirect_observer_targets(
    ids: &mut Ids,
    headers: &BTreeMap<Id, Header>,
    layouts: &Names<Layout>,
    region: Option<&Id>,
    end: &mut Terminator,
    types: &BTreeMap<ValueId, Type>,
    bridges: &mut Vec<Bridge>,
) {
    match &mut end.term {
        Term::Ret(..) => {}
        Term::Yield { next, .. } => redirect(ids, types, next, vec![], bridges),
        Term::Call { callee, next, .. } => {
            let result = &headers[callee].signature.result;
            let outputs = value_types(layouts, result);
            redirect(ids, types, next, outputs, bridges);
        }
        Term::Next { lower, next, .. } => {
            let result = &headers[lower].signature.result;
            let outputs = value_types(layouts, result);
            redirect(ids, types, next, outputs, bridges);
        }
        Term::RawTerm {
            raw: _,
            normal,
            exhausted,
        } => {
            let region = region.expect("原样终结指令缺位点");
            let first = raw_exit_types(headers, layouts, region, &normal.outputs);
            let second = raw_exit_types(headers, layouts, region, &exhausted.outputs);
            redirect(ids, types, &mut normal.target, first, bridges);
            redirect(ids, types, &mut exhausted.target, second, bridges);
        }
        Term::Br(..) | Term::Jump(..) => unreachable!("普通跳转不是账本观察者"),
    }
}

fn append_balance(target: &mut Target, balance: Balance) {
    target.args.push(balance.budget);
    target.args.push(balance.fuel);
}

fn append_to_targets(term: &mut Term, balance: Balance) {
    match term {
        Term::Br(_, yes, no) => {
            append_balance(yes, balance);
            append_balance(no, balance);
        }
        Term::Jump(target) => append_balance(target, balance),
        Term::RawTerm {
            normal, exhausted, ..
        } => {
            append_balance(&mut normal.target, balance);
            append_balance(&mut exhausted.target, balance);
        }
        Term::Ret(..) | Term::Yield { .. } | Term::Call { .. } | Term::Next { .. } => {
            unreachable!("观察者终结指令先写回账本")
        }
    }
}

pub(crate) fn is_localized(function: &Function) -> bool {
    function.blocks.iter().any(|block| {
        block.body.iter().any(|inst| {
            matches!(
                inst.op,
                Op::ReadLedger
                    | Op::WriteLedger(..)
                    | Op::ChargeLocal(..)
                    | Op::DebitLocal(..)
                    | Op::MeterGuardLocal(..)
            )
        })
    })
}

fn needs_localization(function: &Function) -> bool {
    !is_localized(function)
        && function.blocks.iter().any(|block| {
            block
                .body
                .iter()
                .any(|inst| matches!(inst.op, Op::Charge(..) | Op::MeterGuard(..)))
        })
}

fn localize_function(
    headers: &BTreeMap<Id, Header>,
    layouts: &Names<Layout>,
    function: &mut Function,
) {
    let types = types(function);
    let mut ids = Ids::new(function);
    let original_blocks = function.blocks.len();
    let mut balances = BTreeMap::new();
    for (index, block) in function.blocks.iter_mut().enumerate() {
        if index == 0 {
            continue;
        }
        let balance = Balance {
            budget: ids.value(),
            fuel: ids.value(),
        };
        block.params.push((balance.budget, ledger_type()));
        block.params.push((balance.fuel, ledger_type()));
        balances.insert(block.id, balance);
    }

    let (read, entry_balance) = read_ledger(&mut ids);
    function.blocks[0].body.insert(0, read);
    let mut bridges = vec![];

    for index in 0..original_blocks {
        let block = &mut function.blocks[index];
        let mut current = if index == 0 {
            entry_balance
        } else {
            balances[&block.id]
        };
        let mut body = Vec::new();
        for mut inst in std::mem::take(&mut block.body) {
            match &inst.op {
                Op::Charge(class) => {
                    let class = *class;
                    let budget = ids.value();
                    let fuel = ids.value();
                    inst.results = vec![(budget, ledger_type()), (fuel, ledger_type())];
                    inst.op = Op::ChargeLocal(class, current.budget, current.fuel);
                    current = Balance { budget, fuel };
                }
                Op::MeterGuard(limit, owned, inherited) => {
                    inst.op = Op::MeterGuardLocal(
                        *limit,
                        *owned,
                        *inherited,
                        current.budget,
                        current.fuel,
                    );
                }
                _ => {}
            }
            if effect(&inst.op).observes_ledger {
                body.push(write_ledger(current));
                body.push(inst);
                let (read, balance) = read_ledger(&mut ids);
                body.push(read);
                current = balance;
            } else {
                body.push(inst);
            }
        }
        block.body = body;
        if term_effect(&block.end.term).observes_ledger {
            block.body.push(write_ledger(current));
            let region = block
                .end
                .at
                .as_ref()
                .map(|at| function.frames[at.frame.0 as usize].region.clone());
            redirect_observer_targets(
                &mut ids,
                headers,
                layouts,
                region.as_ref(),
                &mut block.end,
                &types,
                &mut bridges,
            );
        } else {
            append_to_targets(&mut block.end.term, current);
        }
    }

    for bridge in bridges {
        let (read, balance) = read_ledger(&mut ids);
        let mut args: Vec<ValueId> = bridge.params.iter().map(|(value, _)| *value).collect();
        args.push(balance.budget);
        args.push(balance.fuel);
        function.blocks.push(Block {
            id: bridge.block,
            params: bridge.params,
            body: vec![read],
            end: Terminator {
                term: Term::Jump(Target {
                    block: bridge.target.block,
                    args,
                }),
                at: None,
            },
        });
    }
}

/// 把含计费的函数改成在观察者之间携带局部余额；返回改动的函数数。
pub fn localize(module: &mut Module) -> usize {
    let headers: BTreeMap<Id, Header> = module
        .functions
        .iter()
        .map(|(name, function)| (name.clone(), function.header.clone()))
        .collect();
    let layouts = &module.config.layouts;
    let mut changed = 0;
    for function in module.functions.values_mut() {
        if needs_localization(function) {
            localize_function(&headers, layouts, function);
            changed += 1;
        }
    }
    changed
}

fn read_balance(inst: &Inst) -> Option<Balance> {
    if !matches!(inst.op, Op::ReadLedger)
        || inst.results.len() != 2
        || !inst.results.iter().all(|(_, ty)| is_ledger(ty))
    {
        return None;
    }
    Some(Balance {
        budget: inst.results[0].0,
        fuel: inst.results[1].0,
    })
}

pub(crate) fn bridge_balance(block: &Block) -> Option<Balance> {
    if block.body.len() != 1 || !matches!(block.end.term, Term::Jump(..)) {
        return None;
    }
    read_balance(&block.body[0])
}

fn block_map(function: &Function) -> BTreeMap<BlockId, &Block> {
    function
        .blocks
        .iter()
        .map(|block| (block.id, block))
        .collect()
}

pub(crate) fn has_balance_params(block: &Block) -> bool {
    block.params.len() >= 2
        && is_ledger(&block.params[block.params.len() - 2].1)
        && is_ledger(&block.params[block.params.len() - 1].1)
}

fn target_blocks(term: &Term) -> Vec<&Target> {
    match term {
        Term::Br(_, yes, no) => vec![yes, no],
        Term::Jump(target) => vec![target],
        Term::Ret(..) => vec![],
        Term::Yield { next, .. } | Term::Call { next, .. } | Term::Next { next, .. } => vec![next],
        Term::RawTerm {
            normal, exhausted, ..
        } => vec![&normal.target, &exhausted.target],
    }
}

fn same_balance(inst: &Inst, balance: Balance) -> bool {
    matches!(inst.op, Op::WriteLedger(budget, fuel) if budget == balance.budget && fuel == balance.fuel)
}

pub(crate) fn verify_function(name: &Id, function: &Function) -> Vec<Error> {
    let blocks = block_map(function);
    let mut errors = vec![];
    let mut report = |spot: Spot, message: String| {
        errors.push(Error {
            function: name.clone(),
            spot,
            message,
        });
    };

    for (index, block) in function.blocks.iter().enumerate() {
        let bridge = index != 0 && bridge_balance(block).is_some();
        let mut current = if index == 0 {
            let Some(balance) = block.body.first().and_then(read_balance) else {
                report(
                    Spot::Inst(block.id, 0),
                    "局部余额形要在段首恰好读一次账本".into(),
                );
                continue;
            };
            balance
        } else if bridge {
            bridge_balance(block).unwrap()
        } else {
            if !has_balance_params(block) {
                report(
                    Spot::Block(block.id),
                    "非入口块要以两个余额块参数收尾".into(),
                );
                continue;
            }
            Balance {
                budget: block.params[block.params.len() - 2].0,
                fuel: block.params[block.params.len() - 1].0,
            }
        };

        if bridge {
            let Term::Jump(target) = &block.end.term else {
                unreachable!()
            };
            if target.args.len() < 2
                || target.args[target.args.len() - 2] != current.budget
                || target.args[target.args.len() - 1] != current.fuel
                || !blocks
                    .get(&target.block)
                    .is_some_and(|target| has_balance_params(target))
            {
                report(
                    Spot::End(block.id),
                    "观察者后的重读块要把新余额传给原后继".into(),
                );
            }
            continue;
        }

        let start = usize::from(index == 0);
        let mut at = start;
        while at < block.body.len() {
            let inst = &block.body[at];
            let spot = Spot::Inst(block.id, at);
            match &inst.op {
                Op::ReadLedger => report(spot, "账本只能在段首或观察者后重读".into()),
                Op::WriteLedger(budget, fuel) => {
                    if *budget != current.budget || *fuel != current.fuel {
                        report(spot.clone(), "写回的不是当前局部余额".into());
                    }
                    let before_op = block
                        .body
                        .get(at + 1)
                        .is_some_and(|next| effect(&next.op).observes_ledger);
                    let before_end =
                        at + 1 == block.body.len() && term_effect(&block.end.term).observes_ledger;
                    if !before_op && !before_end {
                        report(spot, "写回后必须紧接账本观察者".into());
                    }
                }
                Op::Charge(..) | Op::MeterGuard(..) => {
                    report(spot, "局部余额形里仍有直接访问账本的计费".into())
                }
                Op::ChargeLocal(_, budget, fuel) | Op::DebitLocal(_, budget, fuel, _) => {
                    if *budget != current.budget || *fuel != current.fuel {
                        report(spot.clone(), "局部计费用的不是当前余额".into());
                    }
                    if inst.results.len() != 2 || !inst.results.iter().all(|(_, ty)| is_ledger(ty))
                    {
                        report(spot, "局部计费要返回扣减后的预算和燃料".into());
                    } else {
                        current = Balance {
                            budget: inst.results[0].0,
                            fuel: inst.results[1].0,
                        };
                    }
                }
                Op::MeterGuardLocal(_, _, _, budget, fuel) => {
                    if *budget != current.budget || *fuel != current.fuel {
                        report(spot, "批量预检用的不是当前余额".into())
                    }
                }
                _ if effect(&inst.op).observes_ledger => {
                    if at == 0 || !same_balance(&block.body[at - 1], current) {
                        report(spot.clone(), "账本观察者前要恰好写回一次".into());
                    }
                    let Some(next) = block.body.get(at + 1).and_then(read_balance) else {
                        report(spot, "账本观察者后要重读一次".into());
                        at += 1;
                        continue;
                    };
                    current = next;
                    at += 1;
                }
                _ => {}
            }
            at += 1;
        }

        if term_effect(&block.end.term).observes_ledger {
            if !block
                .body
                .last()
                .is_some_and(|inst| same_balance(inst, current))
            {
                report(Spot::End(block.id), "观察者终结指令前要恰好写回一次".into());
            }
            for target in target_blocks(&block.end.term) {
                if !blocks
                    .get(&target.block)
                    .is_some_and(|target| bridge_balance(target).is_some())
                {
                    report(
                        Spot::End(block.id),
                        "观察者终结指令的后继要先重读账本".into(),
                    );
                }
            }
        } else {
            for target in target_blocks(&block.end.term) {
                if target.args.len() < 2
                    || target.args[target.args.len() - 2] != current.budget
                    || target.args[target.args.len() - 1] != current.fuel
                    || !blocks.get(&target.block).is_some_and(|target| {
                        has_balance_params(target) && bridge_balance(target).is_none()
                    })
                {
                    report(Spot::End(block.id), "普通边要原样传递当前余额".into());
                }
            }
        }
    }
    errors
}

/// 校验所有已局部化函数的余额读写、传递和观察者边界。
pub fn verify(module: &Module) -> Result<(), Vec<Error>> {
    let mut errors = vec![];
    for (name, function) in &module.functions {
        if is_localized(function) {
            errors.extend(verify_function(name, function));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}
