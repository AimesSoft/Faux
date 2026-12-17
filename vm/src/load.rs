//! 装载时管线：会话的执行形先照常降级，再由中端优化后逐个函数换成优化代码。
//!
//! 管线确定：同一份执行形、同一组遍得到逐字节相同的字节码。预算按确定的工作量计（优化形
//! 指令数），超出预算或遇到尚未支持的构造的函数保留执行形降级的版本，并在报告里写明原因。

use crate::code::{Code, compile};
use faux_exec::{abi::Names, ir::Program};
use faux_mid::ir::Module;
use serde::Serialize;

/// 装载时开启的遍。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Passes {
    pub inline: bool,
    pub promote: bool,
    pub fold: bool,
    pub checks: bool,
    pub memory: bool,
}

impl Passes {
    pub const ALL: Self = Self { inline: true, promote: true, fold: true, checks: true, memory: true };
    pub const NONE: Self = Self { inline: false, promote: false, fold: false, checks: false, memory: false };

    /// 按环境变量 `MID_PASSES` 取遍：`none` 不优化，`all` 或未设全开，否则是逗号分隔的遍名。
    pub fn from_env() -> Option<Self> {
        match std::env::var("MID_PASSES").as_deref() {
            Ok("none") => None,
            Ok("all") | Err(_) => Some(Self::ALL),
            Ok(list) => {
                let names: Vec<&str> = list.split(',').map(str::trim).collect();
                Some(Self {
                    inline: names.contains(&"inline"),
                    promote: names.contains(&"promote"),
                    fold: names.contains(&"fold"),
                    checks: names.contains(&"checks"),
                    memory: names.contains(&"memory"),
                })
            }
        }
    }
}

/// 确定的工作量预算。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    /// 单个函数优化前的优化形指令数上限；超出的函数不优化。
    pub function: usize,
    /// 整个会话优化形指令数上限；超出时整个会话不优化。
    pub session: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self { function: 20_000, session: 400_000 }
    }
}

/// 装载时管线的结果说明。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    /// 换成优化代码的函数。
    pub optimized: Vec<String>,
    /// 保留执行形降级的函数及原因。
    pub kept: Names<String>,
    /// 会话的优化形指令数（优化前）。
    pub work: usize,
}

fn size(module: &Module, name: &str) -> usize {
    module.functions[name].blocks.iter().map(|block| block.body.len() + 1).sum()
}

/// 编译会话并在装载时优化。
pub fn compile_optimized(program: &Program, passes: Passes, budget: Budget) -> Result<(Code, Report), String> {
    let mut code = compile(program)?;
    let mut report = Report::default();
    let built = faux_mid::build::module(program)?;
    report.work = program.regions.keys().map(|name| size(&built, name)).sum();
    if report.work > budget.session {
        for name in program.regions.keys() {
            report.kept.insert(name.clone(), "会话超出装载优化预算".into());
        }
        return Ok((code, report));
    }
    let large: Vec<String> = program
        .regions
        .keys()
        .filter(|name| size(&built, name) > budget.function)
        .cloned()
        .collect();
    let mut module = built;
    if passes.inline {
        module = faux_mid::inline::run(&module, faux_mid::inline::Options::load())?.module;
    }
    if passes.promote {
        module = faux_mid::promote::run(&module)?.module;
    }
    if passes.fold {
        module = faux_mid::fold::run(&module, &Default::default(), faux_mid::fold::Options::closed())?;
    }
    if passes.checks {
        faux_mid::checks::eliminate(&mut module);
    }
    if passes.memory {
        faux_mid::memory::eliminate(&mut module);
    }
    faux_mid::verify::verify(&module).map_err(|errors| format!("优化形校验失败：{errors:?}"))?;
    let entries: Names<usize> = program.regions.keys().cloned().zip(0..).collect();
    for (index, name) in program.regions.keys().enumerate() {
        if large.contains(name) {
            report.kept.insert(name.clone(), "函数超出装载优化预算".into());
            continue;
        }
        match crate::lower::function(program, &entries, &code.funcs[index], &module.functions[name]) {
            Ok(function) => {
                code.funcs[index] = function;
                #[cfg(feature = "portable")]
                if let Some(slot) = code.whole.get_mut(index) {
                    *slot = None;
                }
                report.optimized.push(name.clone());
            }
            Err(reason) => {
                report.kept.insert(name.clone(), reason);
            }
        }
    }
    code.link_direct_calls();
    #[cfg(feature = "count")]
    if let Ok(names) = std::env::var("FAUX_VM_DUMP") {
        for func in &code.funcs {
            if names.split(',').any(|name| func.name.contains(name)) {
                eprintln!("== {} ({} 寄存器)", func.name, func.types.len());
                for (pc, op) in func.ops.iter().enumerate() {
                    eprintln!("{pc:4} {:?} @{}", op, func.sites[pc]);
                }
            }
        }
    }
    Ok((code, report))
}
