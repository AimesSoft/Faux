//! 整值读收窄：把一条平铺记录整个读出来却只用到几个字段时，只读用到的那几个字段。
//!
//! `let p = host.p` 之后只看 `p.a` 就是这种写法。读不会失败也没有副作用，改成在原处投影出字段
//! 再读，得到的是同一时刻的同一个值。整条都用到的读不改；一个叶都没用到的读直接去掉。

use crate::ir::{Access, Function, Inst, Module, Op, Type, ValueId};
use crate::memory::flat_leaves;
use crate::verify::{op_uses, term_uses};
use faux_exec::abi::{Id, Layout, Names};
use std::collections::{BTreeMap, BTreeSet};

pub fn run(module: &mut Module) {
    for function in module.functions.values_mut() {
        if function.blocks.iter().flat_map(|block| &block.body).any(wide) {
            narrow(&module.config.layouts, function);
        }
    }
}

fn wide(inst: &Inst) -> bool {
    matches!(inst.op, Op::Load(_)) && inst.results.len() > 1
}

/// 记录里不再是记录的一个字段：从记录出发的各级字段（名字与布局）和它占的叶数。
struct Part {
    path: Vec<(Id, Id)>,
    width: usize,
}

fn parts(layouts: &Names<Layout>, layout: &Id, path: &mut Vec<(Id, Id)>, out: &mut Vec<Part>) {
    match &layouts[layout] {
        Layout::Record(fields) => {
            for (name, field) in fields {
                path.push((name.clone(), field.clone()));
                parts(layouts, field, path, out);
                path.pop();
            }
        }
        _ => {
            let width = flat_leaves(layouts, layout, &mut vec![]).expect("平铺记录的字段也平铺").len();
            out.push(Part { path: path.clone(), width });
        }
    }
}

fn narrow(layouts: &Names<Layout>, function: &mut Function) {
    let mut used = BTreeSet::new();
    let mut places: BTreeMap<ValueId, (Access, Id)> = BTreeMap::new();
    let mut next = 0;
    for block in &function.blocks {
        let defined = block.params.iter().chain(block.body.iter().flat_map(|inst| &inst.results));
        for (value, ty) in defined {
            next = next.max(value.0 + 1);
            if let Type::Place(access, layout) = ty {
                places.insert(*value, (*access, layout.clone()));
            }
        }
        used.extend(block.body.iter().flat_map(|inst| op_uses(&inst.op)));
        used.extend(term_uses(&block.end.term));
    }
    for block in &mut function.blocks {
        let mut body = Vec::with_capacity(block.body.len());
        for inst in std::mem::take(&mut block.body) {
            let Op::Load(place) = inst.op else {
                body.push(inst);
                continue;
            };
            let (access, layout) = &places[&place];
            let mut fields = vec![];
            if wide(&inst) && matches!(layouts[layout], Layout::Record(_)) {
                parts(layouts, layout, &mut vec![], &mut fields);
            }
            let mut rest = inst.results.as_slice();
            let mut kept = vec![];
            let total = fields.len();
            for part in fields {
                let (leaves, after) = rest.split_at(part.width);
                rest = after;
                if leaves.iter().any(|(value, _)| used.contains(value)) {
                    kept.push((part, leaves.to_vec()));
                }
            }
            if kept.len() == total {
                body.push(inst);
                continue;
            }
            for (part, leaves) in kept {
                let mut from = place;
                for (name, field) in part.path {
                    let value = ValueId(next);
                    next += 1;
                    body.push(Inst {
                        results: vec![(value, Type::Place(*access, field))],
                        op: Op::ProjField(from, name),
                        at: inst.at.clone(),
                    });
                    from = value;
                }
                body.push(Inst { results: leaves, op: Op::Load(from), at: inst.at.clone() });
            }
        }
        block.body = body;
    }
}
