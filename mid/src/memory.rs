//! 读合并与存读转发。
//!
//! 值缓存只在一个基本块内传播。位置按 SSA 根和投影路径识别；整值写对平铺记录按叶更新
//! 祖先和后代的缓存，其他杀死操作使缓存失效。变换日志保留被删读和替代值的对应关系。

use crate::effects::{Kills, effect};
use crate::ir::{Block, BlockId, Function, Inst, Module, Op, Term, Type, ValueId};
use crate::kill::{Position, Step};
use crate::transform_log::{Change, Checker, Entry, InstRef, Kind, Log};
use faux_exec::abi::{Id, Layout, Names};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

/// 合并重复读，并把存后读替换成已写入的值。返回本次变换的日志。
pub fn eliminate(module: &mut Module) -> Log {
    let mut removals = BTreeMap::new();
    for (name, function) in &module.functions {
        let definitions = Definitions::new(function);
        let mut changes = vec![];
        for block in &function.blocks {
            changes.extend(plan_block(
                &module.config.layouts,
                function,
                &definitions,
                block,
            ));
        }
        if !changes.is_empty() {
            removals.insert(name.clone(), changes);
        }
    }

    let mut entries = vec![];
    for (name, changes) in removals {
        let mut replacements = BTreeMap::new();
        for change in &changes {
            for (result, replacement) in change.results.iter().zip(&change.replacement) {
                replacements.insert(*result, *replacement);
            }
        }
        let resolve = |mut value| {
            while let Some(&next) = replacements.get(&value) {
                value = next;
            }
            value
        };
        let function = module.functions.get_mut(&name).unwrap();
        for block in &mut function.blocks {
            for inst in &mut block.body {
                rewrite_op(&mut inst.op, &resolve);
            }
            rewrite_term(&mut block.end.term, &resolve);
        }
        for change in changes {
            let replacement = change.replacement.into_iter().map(resolve).collect();
            let change = match change.source {
                Source::Load(kept) => Change::ReadMerge {
                    kept,
                    removed: change.at,
                    replacement,
                },
                Source::Store(store) => Change::StoreForward {
                    store,
                    removed: change.at,
                    replacement,
                },
            };
            entries.push(Entry {
                function: name.clone(),
                change,
            });
        }
        for block in &mut function.blocks {
            let removed: BTreeSet<usize> = changes_for_block(&entries, &name, block.id);
            let mut index = 0;
            block.body.retain(|_| {
                let keep = !removed.contains(&index);
                index += 1;
                keep
            });
        }
    }
    Log { entries }
}

/// 登记读合并和存读转发的日志规则。
pub fn register_rules(checker: &mut Checker) {
    checker.register(Kind::ReadMerge, check_read_merge);
    checker.register(Kind::StoreForward, check_store_forward);
}

fn changes_for_block(entries: &[Entry], name: &Id, block: BlockId) -> BTreeSet<usize> {
    entries
        .iter()
        .filter(|entry| &entry.function == name)
        .filter_map(|entry| match entry.change {
            Change::ReadMerge { removed, .. } | Change::StoreForward { removed, .. } => {
                (removed.block == block).then_some(removed.index)
            }
            _ => None,
        })
        .collect()
}

#[derive(Clone, Copy)]
enum Source {
    Load(InstRef),
    Store(InstRef),
}

struct Removal {
    at: InstRef,
    source: Source,
    results: Vec<ValueId>,
    replacement: Vec<ValueId>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Operand {
    Value(ValueId),
    Literal(String),
}

type Address = Position<ValueId, Operand>;
type Place = Position<ValueId, ValueId>;

struct Cached {
    layout: Id,
    types: Vec<Type>,
    values: Vec<ValueId>,
    source: Source,
}

struct Definitions {
    types: BTreeMap<ValueId, Type>,
    locations: BTreeMap<ValueId, (BlockId, usize)>,
}

impl Definitions {
    fn new(function: &Function) -> Self {
        let mut types = BTreeMap::new();
        let mut locations = BTreeMap::new();
        for block in &function.blocks {
            for (value, ty) in &block.params {
                types.insert(*value, ty.clone());
            }
            for (index, inst) in block.body.iter().enumerate() {
                for (value, ty) in &inst.results {
                    types.insert(*value, ty.clone());
                    locations.insert(*value, (block.id, index));
                }
            }
        }
        Self { types, locations }
    }

    fn inst<'a>(&self, function: &'a Function, value: ValueId) -> Option<&'a Inst> {
        let (block_id, index) = self.locations.get(&value)?;
        function
            .blocks
            .iter()
            .find(|block| block.id == *block_id)?
            .body
            .get(*index)
    }
}

fn plan_block(
    layouts: &Names<Layout>,
    function: &Function,
    definitions: &Definitions,
    block: &Block,
) -> Vec<Removal> {
    let mut cache = BTreeMap::new();
    let mut removals = vec![];
    for (index, inst) in block.body.iter().enumerate() {
        let at = InstRef {
            block: block.id,
            index,
        };
        match &inst.op {
            Op::Load(place) => {
                let position = position(function, definitions, *place);
                let address = address(&position, function, definitions);
                let layout = layout_at(layouts, definitions, &position);
                let types: Vec<Type> = inst.results.iter().map(|(_, ty)| ty.clone()).collect();
                if let Some((values, source)) = lookup(layouts, &cache, &address, &types) {
                    removals.push(Removal {
                        at,
                        source,
                        results: inst.results.iter().map(|(value, _)| *value).collect(),
                        replacement: values.clone(),
                    });
                    cache.insert(
                        address,
                        Cached {
                            layout,
                            types,
                            values,
                            source,
                        },
                    );
                } else {
                    cache.insert(
                        address,
                        Cached {
                            layout,
                            types,
                            values: inst.results.iter().map(|(value, _)| *value).collect(),
                            source: Source::Load(at),
                        },
                    );
                }
            }
            Op::Store(place, values) => {
                let position = position(function, definitions, *place);
                let address = address(&position, function, definitions);
                let layout = layout_at(layouts, definitions, &position);
                let types = values
                    .iter()
                    .map(|value| definitions.types[value].clone())
                    .collect();
                let mut next = BTreeMap::new();
                for (old_address, mut cached) in cache {
                    match relation_for(&old_address, &address, function, definitions) {
                        Relation::Equal => {}
                        Relation::Ancestor => {
                            if matches!(cached.source, Source::Store(_)) {
                                continue;
                            }
                            let Some(range) =
                                field_slice(layouts, &old_address, &address, &cached.layout)
                            else {
                                continue;
                            };
                            if !copy_slice(&mut cached, range, values) {
                                continue;
                            }
                            cached.source = Source::Store(at);
                            next.insert(old_address, cached);
                        }
                        Relation::Descendant => {
                            let Some(range) = field_slice(layouts, &address, &old_address, &layout)
                            else {
                                continue;
                            };
                            // 写了整个记录：缓存的是其中一个字段，换成写进去的那一段。
                            let Some(part) = values.get(range).filter(|part| part.len() == cached.values.len()) else {
                                continue;
                            };
                            cached.values = part.to_vec();
                            cached.source = Source::Store(at);
                            next.insert(old_address, cached);
                        }
                        Relation::Disjoint => {
                            next.insert(old_address, cached);
                        }
                        Relation::Maybe => {}
                    }
                }
                next.insert(
                    address,
                    Cached {
                        layout,
                        types,
                        values: values.clone(),
                        source: Source::Store(at),
                    },
                );
                cache = next;
            }
            op => {
                let kills = effect(op).kills;
                if !matches!(kills, Kills::None | Kills::Spawn) {
                    cache.clear();
                }
            }
        }
    }
    removals
}

fn lookup(
    layouts: &Names<Layout>,
    cache: &BTreeMap<Address, Cached>,
    address: &Address,
    types: &[Type],
) -> Option<(Vec<ValueId>, Source)> {
    if let Some(cached) = cache.get(address)
        && cached.types == types
    {
        return Some((cached.values.clone(), cached.source));
    }
    let mut best: Option<(usize, Vec<ValueId>, Source)> = None;
    for (parent, cached) in cache {
        if parent.root != address.root
            || relation_paths(&parent.path, &address.path) != Relation::Ancestor
        {
            continue;
        }
        let Some(range) = field_slice(layouts, parent, address, &cached.layout) else {
            continue;
        };
        if cached.types.get(range.clone()) != Some(types) {
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|(depth, _, _)| parent.path.len() > *depth)
        {
            best = Some((
                parent.path.len(),
                cached.values[range].to_vec(),
                cached.source,
            ));
        }
    }
    best.map(|(_, values, source)| (values, source))
}

fn copy_slice(cached: &mut Cached, range: Range<usize>, values: &[ValueId]) -> bool {
    if cached.values.get(range.clone()) != Some(values) {
        let Some(target) = cached.values.get_mut(range) else {
            return false;
        };
        target.copy_from_slice(values);
    }
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Relation {
    Equal,
    Ancestor,
    Descendant,
    Disjoint,
    Maybe,
}

fn relation_for(
    a: &Address,
    b: &Address,
    function: &Function,
    definitions: &Definitions,
) -> Relation {
    if a.root != b.root {
        return if roots_may_alias(a.root, b.root, function, definitions) {
            Relation::Maybe
        } else {
            Relation::Disjoint
        };
    }
    relation_paths(&a.path, &b.path)
}

fn relation_paths(a: &[Step<Operand>], b: &[Step<Operand>]) -> Relation {
    for (left, right) in a.iter().zip(b) {
        let same = match (left, right) {
            (Step::Field(a), Step::Field(b)) | (Step::Case(a), Step::Case(b)) => {
                if a != b {
                    return Relation::Disjoint;
                }
                true
            }
            (Step::Index(a), Step::Index(b)) | (Step::Key(a), Step::Key(b)) => a == b,
            _ => return Relation::Disjoint,
        };
        if !same {
            return match (left, right) {
                (Step::Index(Operand::Literal(_)), Step::Index(Operand::Literal(_)))
                | (Step::Key(Operand::Literal(_)), Step::Key(Operand::Literal(_))) => {
                    Relation::Disjoint
                }
                _ => Relation::Maybe,
            };
        }
    }
    match a.len().cmp(&b.len()) {
        std::cmp::Ordering::Equal => Relation::Equal,
        std::cmp::Ordering::Less => Relation::Ancestor,
        std::cmp::Ordering::Greater => Relation::Descendant,
    }
}

fn roots_may_alias(a: ValueId, b: ValueId, function: &Function, definitions: &Definitions) -> bool {
    if a == b {
        return true;
    }
    fn kind<'a>(value: ValueId, function: &'a Function, definitions: &Definitions) -> Root<'a> {
        match definitions.inst(function, value).map(|inst| &inst.op) {
            Some(Op::Resource(name)) => Root::Resource(name),
            Some(Op::Component(_, name)) => Root::Component(name),
            Some(Op::Local(_)) => Root::Local,
            _ => Root::Unknown,
        }
    }
    match (
        kind(a, function, definitions),
        kind(b, function, definitions),
    ) {
        (Root::Resource(a), Root::Resource(b)) => a == b,
        (Root::Component(a), Root::Component(b)) => a == b,
        (Root::Local, Root::Local) => false,
        (Root::Resource(_), Root::Local | Root::Component(_))
        | (Root::Local | Root::Component(_), Root::Resource(_))
        | (Root::Local, Root::Component(_))
        | (Root::Component(_), Root::Local) => false,
        (Root::Unknown, _) | (_, Root::Unknown) => true,
    }
}

enum Root<'a> {
    Resource(&'a Id),
    Component(&'a Id),
    Local,
    Unknown,
}

fn position(function: &Function, definitions: &Definitions, mut value: ValueId) -> Place {
    let mut path = vec![];
    while let Some(inst) = definitions.inst(function, value) {
        let (base, step) = match &inst.op {
            Op::BorrowRead(place) => {
                value = *place;
                continue;
            }
            Op::ProjField(place, field) => (*place, Step::Field(field.clone())),
            Op::ProjCase(place, arm) => (*place, Step::Case(arm.clone())),
            Op::ProjIndex(place, index) => (*place, Step::Index(*index)),
            Op::ProjKey(place, key) => (*place, Step::Key(*key)),
            _ => break,
        };
        path.push(step);
        value = base;
    }
    path.reverse();
    Place { root: value, path }
}

fn address(position: &Place, function: &Function, definitions: &Definitions) -> Address {
    let path = position
        .path
        .iter()
        .map(|step| match step {
            Step::Field(field) => Step::Field(field.clone()),
            Step::Case(arm) => Step::Case(arm.clone()),
            Step::Index(index) => Step::Index(operand(*index, function, definitions)),
            Step::Key(key) => Step::Key(operand(*key, function, definitions)),
        })
        .collect();
    Address {
        root: position.root,
        path,
    }
}

fn operand(value: ValueId, function: &Function, definitions: &Definitions) -> Operand {
    match definitions.inst(function, value).map(|inst| &inst.op) {
        Some(Op::Const(literal)) => Operand::Literal(literal.to_string()),
        _ => Operand::Value(value),
    }
}

fn layout_at(layouts: &Names<Layout>, definitions: &Definitions, position: &Place) -> Id {
    let Type::Place(_, root_layout) = &definitions.types[&position.root] else {
        unreachable!("位置的根不是位置")
    };
    let mut layout = root_layout.clone();
    for step in &position.path {
        layout = match (step, &layouts[&layout]) {
            (Step::Field(field), Layout::Record(fields)) => fields[field].clone(),
            (Step::Case(arm), Layout::Sum(arms)) => arms[arm].clone(),
            (Step::Index(_), Layout::Array(item) | Layout::FixedArray(item, _)) => item.clone(),
            (Step::Key(_), Layout::Map(item) | Layout::RegistryMap(_, item)) => item.clone(),
            _ => unreachable!("投影与布局不符"),
        };
    }
    layout.clone()
}

fn field_slice(
    layouts: &Names<Layout>,
    parent: &Address,
    child: &Address,
    parent_layout: &Id,
) -> Option<Range<usize>> {
    if parent.root != child.root || parent.path.len() >= child.path.len() {
        return None;
    }
    let mut layout = parent_layout.clone();
    let mut offset = 0;
    for (parent_step, child_step) in parent.path.iter().zip(&child.path) {
        if parent_step != child_step {
            return None;
        }
    }
    for step in &child.path[parent.path.len()..] {
        let Step::Field(field) = step else {
            return None;
        };
        let Layout::Record(fields) = &layouts[&layout] else {
            return None;
        };
        let mut found = None;
        for (name, ty) in fields {
            if name == field {
                found = Some(ty.clone());
                break;
            }
            offset += flat_leaves(layouts, ty, &mut vec![])?.len();
        }
        layout = found?;
    }
    let length = flat_leaves(layouts, &layout, &mut vec![])?.len();
    Some(offset..offset + length)
}

pub(crate) fn flat_leaves(
    layouts: &Names<Layout>,
    layout: &Id,
    open: &mut Vec<Id>,
) -> Option<Vec<Type>> {
    if open.contains(layout) {
        return None;
    }
    open.push(layout.clone());
    let leaves = match &layouts[layout] {
        Layout::Record(fields) => Some(
            fields
                .values()
                .map(|ty| flat_leaves(layouts, ty, open))
                .collect::<Option<Vec<_>>>()?
                .into_iter()
                .flatten()
                .collect(),
        ),
        Layout::Sum(arms) => {
            let width = arms
                .values()
                .map(|ty| flat_leaves(layouts, ty, open).map(|leaves| leaves.len()))
                .collect::<Option<Vec<_>>>()?
                .into_iter()
                .max()?;
            let mut leaves = vec![Type::Word(crate::ir::Scalar::Tag(layout.clone()))];
            leaves.resize(1 + width, Type::Bits);
            Some(leaves)
        }
        Layout::Array(_)
        | Layout::FixedArray(..)
        | Layout::Map(_)
        | Layout::RegistryMap(..)
        | Layout::SaveTicket => None,
        other => Some(vec![match other {
            Layout::I32 | Layout::I64 | Layout::Number(_) => Type::Word(crate::ir::Scalar::Number(
                faux_exec::number::Number::of(other).unwrap(),
            )),
            Layout::Bool => Type::Word(crate::ir::Scalar::Bool),
            Layout::Entity => Type::Word(crate::ir::Scalar::Entity),
            Layout::Text => Type::Word(crate::ir::Scalar::Text),
            Layout::Snapshot => Type::Word(crate::ir::Scalar::Snapshot),
            Layout::RegistryId(_) => Type::Word(crate::ir::Scalar::Registry(layout.clone())),
            _ => unreachable!(),
        }]),
    };
    open.pop();
    leaves
}

pub(crate) fn rewrite_op(op: &mut Op, resolve: &impl Fn(ValueId) -> ValueId) {
    use Op::*;
    match op {
        Const(_) | Literal(..) | Charge(_) | ReadLedger | Resource(_) | Spawn | Snapshot | EnterInline(_)
        | LeaveInline(_) => {}
        Icmp(_, a, b)
        | OvArith(_, a, b)
        | Arith(_, _, a, b)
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
        | Remove(a, b)
        | Erase(a, b)
        | PanelText(a, b) => {
            *a = resolve(*a);
            *b = resolve(*b);
        }
        Fconvert(a)
        | FitI32(a)
        | NarrowI32(a)
        | BorrowRead(a)
        | Floor(a)
        | SinTurns(a)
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
        | Detach(a, _) => *a = resolve(*a),
        Select(a, b, c) | Clamp(a, b, c) | MeterGuard(a, b, c) => {
            *a = resolve(*a);
            *b = resolve(*b);
            *c = resolve(*c);
        }
        WriteLedger(a, b) | ChargeLocal(_, a, b) => {
            *a = resolve(*a);
            *b = resolve(*b);
        }
        MeterGuardLocal(a, b, c, d, e) => {
            *a = resolve(*a);
            *b = resolve(*b);
            *c = resolve(*c);
            *d = resolve(*d);
            *e = resolve(*e);
        }
        DebitLocal(_, a, b, c) => {
            *a = resolve(*a);
            *b = resolve(*b);
            *c = resolve(*c);
        }
        Disjoint(values) | Local(values) | Emit(_, values) => rewrite_values(values, resolve),
        PackOptional(values) => {
            for value in values.iter_mut().flatten() {
                *value = resolve(*value);
            }
        }
        Assume(_, test, evidence) => {
            *test = resolve(*test);
            if let crate::ir::Evidence::Guard(guard) = evidence {
                *guard = resolve(*guard);
            }
        }
        Store(a, values) | Push(a, values) | ArrayContains(a, values) | Attach(a, _, values) => {
            *a = resolve(*a);
            rewrite_values(values, resolve);
        }
        Insert(a, b, values) | Put(a, b, values) | FillCell(a, b, values) => {
            *a = resolve(*a);
            *b = resolve(*b);
            rewrite_values(values, resolve);
        }
        Schedule { args, delay, .. } => {
            for value in args.values_mut().flatten() {
                *value = resolve(*value);
            }
            *delay = resolve(*delay);
        }
        Start { args, .. } => {
            for value in args.values_mut().flatten() {
                *value = resolve(*value);
            }
        }
        HostRequest(_, args) | ExternCall(_, args, _) => {
            for values in args {
                rewrite_values(values, resolve);
            }
        }
        RawOp { raw, .. } => {
            for value in raw.inputs.values_mut().flatten() {
                *value = resolve(*value);
            }
        }
    }
}

fn rewrite_values(values: &mut [ValueId], resolve: &impl Fn(ValueId) -> ValueId) {
    for value in values {
        *value = resolve(*value);
    }
}

fn rewrite_state(state: &mut crate::ir::FrameState, resolve: &impl Fn(ValueId) -> ValueId) {
    for values in state.slots.values_mut().chain(state.window.values_mut()) {
        rewrite_values(values, resolve);
    }
}

fn rewrite_target(target: &mut crate::ir::Target, resolve: &impl Fn(ValueId) -> ValueId) {
    rewrite_values(&mut target.args, resolve);
}

pub(crate) fn rewrite_term(term: &mut Term, resolve: &impl Fn(ValueId) -> ValueId) {
    match term {
        Term::Br(test, yes, no) => {
            *test = resolve(*test);
            rewrite_target(yes, resolve);
            rewrite_target(no, resolve);
        }
        Term::Jump(target) => rewrite_target(target, resolve),
        Term::Ret(values) => rewrite_values(values, resolve),
        Term::Yield { state, next, .. } => {
            rewrite_state(state, resolve);
            rewrite_target(next, resolve);
        }
        Term::Call {
            args, state, next, ..
        } => {
            for value in args.values_mut().flatten() {
                *value = resolve(*value);
            }
            if let Some(state) = state {
                rewrite_state(state, resolve);
            }
            rewrite_target(next, resolve);
        }
        Term::Next {
            window,
            state,
            next,
            ..
        } => {
            for value in window.values_mut().flatten() {
                *value = resolve(*value);
            }
            if let Some(state) = state {
                rewrite_state(state, resolve);
            }
            rewrite_target(next, resolve);
        }
        Term::RawTerm {
            raw,
            normal,
            exhausted,
            ..
        } => {
            for value in raw.inputs.values_mut().flatten() {
                *value = resolve(*value);
            }
            rewrite_target(&mut normal.target, resolve);
            rewrite_target(&mut exhausted.target, resolve);
        }
    }
}

fn check_read_merge(before: &Module, after: &Module, entry: &Entry) -> Result<(), String> {
    let Change::ReadMerge {
        kept,
        removed,
        replacement,
    } = &entry.change
    else {
        return Err("变换种类不是读合并".into());
    };
    let before_fn = &before.functions[&entry.function];
    let after_fn = &after.functions[&entry.function];
    let kept_inst = kept.resolve(before_fn).ok_or("缺少保留的读")?;
    let removed_inst = removed.resolve(before_fn).ok_or("缺少被删的读")?;
    let Op::Load(kept_place) = kept_inst.op else {
        return Err("保留指令不是 Load".into());
    };
    let Op::Load(removed_place) = removed_inst.op else {
        return Err("被删指令不是 Load".into());
    };
    if kept.block != removed.block || kept.index >= removed.index {
        return Err("读合并必须位于同一块且保留读在前".into());
    }
    let definitions = Definitions::new(before_fn);
    let kept_position = position(before_fn, &definitions, kept_place);
    let removed_position = position(before_fn, &definitions, removed_place);
    let kept_address = address(&kept_position, before_fn, &definitions);
    let removed_address = address(&removed_position, before_fn, &definitions);
    let expected: Vec<ValueId> =
        match relation_for(&kept_address, &removed_address, before_fn, &definitions) {
            Relation::Equal => kept_inst.results.iter().map(|(value, _)| *value).collect(),
            Relation::Ancestor => {
                let layout = layout_at(&before.config.layouts, &definitions, &kept_position);
                let range = field_slice(
                    &before.config.layouts,
                    &kept_address,
                    &removed_address,
                    &layout,
                )
                .ok_or("保留读不能提供被删读的全部叶")?;
                kept_inst.results[range]
                    .iter()
                    .map(|(value, _)| *value)
                    .collect()
            }
            _ => return Err("两个读的位置不兼容".into()),
        };
    if &expected != replacement {
        return Err("读合并的替换值与保留读不符".into());
    }
    let block = before_fn
        .blocks
        .iter()
        .find(|block| block.id == kept.block)
        .unwrap();
    if !clear_between(
        before_fn,
        &definitions,
        block,
        kept.index + 1,
        removed.index,
        &[&kept_address, &removed_address],
    ) {
        return Err("两次读之间出现杀死位置值的写".into());
    }
    check_after(
        after,
        before_fn,
        after_fn,
        kept_inst,
        removed_inst,
        replacement,
    )
}

fn check_store_forward(before: &Module, after: &Module, entry: &Entry) -> Result<(), String> {
    let Change::StoreForward {
        store,
        removed,
        replacement,
    } = &entry.change
    else {
        return Err("变换种类不是存读转发".into());
    };
    let before_fn = &before.functions[&entry.function];
    let after_fn = &after.functions[&entry.function];
    let store_inst = store.resolve(before_fn).ok_or("缺少写入")?;
    let removed_inst = removed.resolve(before_fn).ok_or("缺少被删的读")?;
    let Op::Store(store_place, stored) = &store_inst.op else {
        return Err("源指令不是 Store".into());
    };
    let Op::Load(removed_place) = removed_inst.op else {
        return Err("被删指令不是 Load".into());
    };
    if store.block != removed.block || store.index >= removed.index {
        return Err("存读转发必须位于同一块且写入在前".into());
    }
    let definitions = Definitions::new(before_fn);
    let store_position = position(before_fn, &definitions, *store_place);
    let removed_position = position(before_fn, &definitions, removed_place);
    let store_address = address(&store_position, before_fn, &definitions);
    let removed_address = address(&removed_position, before_fn, &definitions);
    let block = before_fn
        .blocks
        .iter()
        .find(|block| block.id == store.block)
        .unwrap();
    let relation = relation_for(&store_address, &removed_address, before_fn, &definitions);
    let expected = match relation {
        Relation::Equal => stored.clone(),
        Relation::Ancestor => {
            let layout = layout_at(&before.config.layouts, &definitions, &store_position);
            let range = field_slice(
                &before.config.layouts,
                &store_address,
                &removed_address,
                &layout,
            )
            .ok_or("写入不能提供被删读的全部叶")?;
            stored.get(range).ok_or("写入的叶数不足")?.to_vec()
        }
        Relation::Descendant => {
            let removed_layout = layout_at(&before.config.layouts, &definitions, &removed_position);
            let range = field_slice(
                &before.config.layouts,
                &removed_address,
                &store_address,
                &removed_layout,
            )
            .ok_or("被删读不是可平铺的祖先位置")?;
            let mut found = None;
            for (index, inst) in block.body[..store.index].iter().enumerate() {
                let Op::Load(place) = inst.op else {
                    continue;
                };
                let base_position = position(before_fn, &definitions, place);
                let base_address = address(&base_position, before_fn, &definitions);
                let base: Vec<ValueId> =
                    match relation_for(&base_address, &removed_address, before_fn, &definitions) {
                        Relation::Equal => inst.results.iter().map(|(value, _)| *value).collect(),
                        Relation::Ancestor => {
                            let layout =
                                layout_at(&before.config.layouts, &definitions, &base_position);
                            let Some(slice) = field_slice(
                                &before.config.layouts,
                                &base_address,
                                &removed_address,
                                &layout,
                            ) else {
                                continue;
                            };
                            inst.results[slice]
                                .iter()
                                .map(|(value, _)| *value)
                                .collect()
                        }
                        _ => continue,
                    };
                if !clear_between(
                    before_fn,
                    &definitions,
                    block,
                    index + 1,
                    store.index,
                    &[&base_address, &removed_address],
                ) {
                    continue;
                }
                let mut candidate = base;
                if candidate.len() != removed_inst.results.len()
                    || range.end > candidate.len()
                    || stored.len() != range.len()
                {
                    continue;
                }
                candidate[range.clone()].copy_from_slice(stored);
                if candidate == *replacement {
                    found = Some(());
                    break;
                }
            }
            if found.is_none() {
                return Err("找不到可补上被写叶的先前整值读".into());
            }
            replacement.clone()
        }
        _ => return Err("写入与被删读的位置不兼容".into()),
    };
    if !clear_between(
        before_fn,
        &definitions,
        block,
        store.index + 1,
        removed.index,
        &[&store_address, &removed_address],
    ) {
        return Err("写入与被删读之间出现另一次重叠写".into());
    }
    if &expected != replacement {
        return Err("存读转发的替换值与写入不符".into());
    }
    check_after(
        after,
        before_fn,
        after_fn,
        store_inst,
        removed_inst,
        replacement,
    )
}

fn clear_between(
    function: &Function,
    definitions: &Definitions,
    block: &Block,
    start: usize,
    end: usize,
    protected: &[&Address],
) -> bool {
    block.body[start..end].iter().all(|inst| {
        let kills = effect(&inst.op).kills;
        if matches!(kills, Kills::None | Kills::Spawn) {
            return true;
        }
        let Op::Store(place, _) = &inst.op else {
            return false;
        };
        let position = position(function, definitions, *place);
        let address = address(&position, function, definitions);
        protected.iter().all(|protected| {
            relation_for(&address, protected, function, definitions) == Relation::Disjoint
        })
    })
}

fn check_rewritten_uses(
    before: &Function,
    after: &Function,
    replacements: &BTreeMap<ValueId, ValueId>,
) -> Result<(), String> {
    if before.blocks.len() != after.blocks.len() {
        return Err("变换前后块数不同".into());
    }
    for (before_block, after_block) in before.blocks.iter().zip(&after.blocks) {
        if before_block.id != after_block.id {
            return Err("变换前后块号或顺序不同".into());
        }
        let mut after_index = 0;
        for before_inst in &before_block.body {
            if after_index < after_block.body.len()
                && same_inst_shape(before_inst, &after_block.body[after_index])
            {
                check_value_rewrites(
                    &op_values(&before_inst.op),
                    &op_values(&after_block.body[after_index].op),
                    replacements,
                )?;
                after_index += 1;
            }
        }
        if after_index != after_block.body.len() {
            return Err("变换后出现无法对应到原指令的指令".into());
        }
        if before_block.end.at != after_block.end.at
            || normalized_term(&before_block.end.term) != normalized_term(&after_block.end.term)
        {
            return Err("变换前后终结指令的形状或位点不同".into());
        }
        check_value_rewrites(
            &term_values(&before_block.end.term),
            &term_values(&after_block.end.term),
            replacements,
        )?;
    }
    Ok(())
}

fn same_inst_shape(before: &Inst, after: &Inst) -> bool {
    before.results == after.results
        && before.at == after.at
        && normalized_op(&before.op) == normalized_op(&after.op)
}

fn normalized_op(op: &Op) -> Op {
    let mut op = op.clone();
    rewrite_op(&mut op, &|_| ValueId(u32::MAX));
    op
}

fn normalized_term(term: &Term) -> Term {
    let mut term = term.clone();
    rewrite_term(&mut term, &|_| ValueId(u32::MAX));
    term
}

fn op_values(op: &Op) -> Vec<ValueId> {
    let mut op = op.clone();
    let values = RefCell::new(vec![]);
    rewrite_op(&mut op, &|value| {
        values.borrow_mut().push(value);
        value
    });
    values.into_inner()
}

fn term_values(term: &Term) -> Vec<ValueId> {
    let mut term = term.clone();
    let values = RefCell::new(vec![]);
    rewrite_term(&mut term, &|value| {
        values.borrow_mut().push(value);
        value
    });
    values.into_inner()
}

fn check_value_rewrites(
    before: &[ValueId],
    after: &[ValueId],
    replacements: &BTreeMap<ValueId, ValueId>,
) -> Result<(), String> {
    for (before, after) in before.iter().zip(after) {
        if let Some(replacement) = replacements.get(before)
            && after != replacement
        {
            return Err(format!("被删读结果 {before} 的使用未替换为 {replacement}"));
        }
    }
    Ok(())
}

fn check_after(
    after: &Module,
    before: &Function,
    function: &Function,
    source: &Inst,
    removed: &Inst,
    replacement: &[ValueId],
) -> Result<(), String> {
    crate::verify::verify_structure(after)
        .map_err(|errors| format!("变换后结构错误：{errors:?}"))?;
    let replacements = removed
        .results
        .iter()
        .map(|(value, _)| *value)
        .zip(replacement.iter().copied())
        .collect();
    check_rewritten_uses(before, function, &replacements)?;
    let preserved = function
        .blocks
        .iter()
        .flat_map(|block| &block.body)
        .any(|inst| {
            if let Op::Store(..) = source.op {
                let Op::Store(before_place, before_values) = &source.op else {
                    unreachable!()
                };
                let Op::Store(after_place, after_values) = &inst.op else {
                    return false;
                };
                after_place == before_place
                    && inst.at == source.at
                    && before_values.len() == after_values.len()
                    && before_values
                        .iter()
                        .zip(after_values)
                        .all(|(before, after)| {
                            if defines(function, *before) {
                                before == after
                            } else {
                                defines(function, *after)
                            }
                        })
            } else {
                inst == source
            }
        });
    if !preserved {
        return Err("变换后缺少源指令".into());
    }
    for (value, _) in &removed.results {
        if function
            .blocks
            .iter()
            .flat_map(|block| {
                block
                    .params
                    .iter()
                    .chain(block.body.iter().flat_map(|inst| &inst.results))
            })
            .any(|(defined, _)| defined == value)
        {
            return Err(format!("被删指令的结果 {value} 仍在变换后定义"));
        }
    }
    if removed.results.is_empty() {
        let before_count = before
            .blocks
            .iter()
            .flat_map(|block| &block.body)
            .filter(|inst| *inst == removed)
            .count();
        let after_count = function
            .blocks
            .iter()
            .flat_map(|block| &block.body)
            .filter(|inst| *inst == removed)
            .count();
        if after_count >= before_count {
            return Err("变换后仍保留被删的无结果读".into());
        }
    }
    Ok(())
}

fn defines(function: &Function, value: ValueId) -> bool {
    function.blocks.iter().any(|block| {
        block
            .params
            .iter()
            .chain(block.body.iter().flat_map(|inst| &inst.results))
            .any(|(defined, _)| *defined == value)
    })
}
