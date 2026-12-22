//! 结构性恒真与重复检查的消除。

use crate::ir::{Module, Op};
use faux_exec::abi::Id;
use std::collections::BTreeSet;

/// 把能由结构性恒真或同条件检查支配证明的检查原位改成断言。
///
/// 凭据由校验器在同一份事实传播上给出；删除检查时原位留 `Assume`，位点不改，
/// 可失败指令的顺序不变。
pub fn eliminate(module: &mut Module) {
    let names = module.functions.keys().cloned().collect();
    eliminate_in(module, &names);
}

/// 只在这些函数里消除检查。
pub fn eliminate_in(module: &mut Module, names: &BTreeSet<Id>) {
    let evidence = crate::verify::check_evidence(module, names);
    for (name, function) in &mut module.functions {
        for block in &mut function.blocks {
            for (index, inst) in block.body.iter_mut().enumerate() {
                let Some(proof) = evidence.get(&(name.clone(), block.id, index)) else {
                    continue;
                };
                if let Op::Check(kind, test) = &inst.op {
                    inst.op = Op::Assume(*kind, *test, proof.clone());
                }
            }
        }
    }
}
