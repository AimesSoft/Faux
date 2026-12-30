//! 装载时管线：会话的执行形先照常降级，再由中端优化后逐个函数换成优化代码。
//!
//! 管线确定：同一份执行形、同一组遍得到逐字节相同的字节码。预算按确定的工作量计（优化形
//! 指令数），超出预算或遇到尚未支持的构造的函数保留执行形降级的版本，并在报告里写明原因。

use crate::code::{Code, compile, prepare_entries};
use faux_exec::{abi::Names, ir::Program, resume::digest};
use faux_mid::ir::Module;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::Path};

/// 装载时开启的遍。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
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
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// 换成优化代码的函数。
    pub optimized: Vec<String>,
    /// 只记录最终采用的字节码所展开的调用栈。没有展开的入口只有自身。
    #[serde(default, skip_serializing_if = "Names::is_empty")]
    pub frames: Names<Vec<faux_mid::ir::InlineFrame>>,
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
    compile_beside(program, passes, budget, &BTreeSet::new())
}

/// 编译会话并在装载时优化，`native` 里的区域由原生版执行：它们只保留原生入口描述。
pub fn compile_beside(program: &Program, passes: Passes, budget: Budget, native: &BTreeSet<String>) -> Result<(Code, Report), String> {
    optimize(program, prepare_entries(program, native)?, passes, budget, native)
}

/// 缓存键：会话身份（规范执行形全文的摘要）、中端版本、字节码编码版本、portable 特性开关，加上遍和预算。
pub fn cache_key(program: &Program, version: u32, passes: Passes, budget: Budget) -> String {
    cache_key_beside(program, version, passes, budget, &BTreeSet::new())
}

fn cache_key_beside(program: &Program, version: u32, passes: Passes, budget: Budget, native: &BTreeSet<String>) -> String {
    let key = serde_json::to_vec(&(
        digest(program.to_string().as_bytes()),
        faux_mid::MID_VERSION,
        version,
        cfg!(feature = "portable"),
        passes,
        budget,
        native,
    ))
    .unwrap();
    digest(&key)
}

/// 带缓存的装载时优化。缓存文件是"内容摘要、报告、字节码"三行；读出的内容当不可信输入：
/// 先核摘要，再按本会话重新降级的执行形逐项核对契约并做流检查，任何一步不过就重算并覆盖。
/// 第三个返回值说明是否用了缓存。
pub fn compile_cached(program: &Program, passes: Passes, budget: Budget, dir: &Path) -> Result<(Code, Report, bool), String> {
    compile_cached_beside(program, passes, budget, &BTreeSet::new(), dir)
}

/// 同 [`compile_beside`]，带缓存。
pub fn compile_cached_beside(program: &Program, passes: Passes, budget: Budget, native: &BTreeSet<String>, dir: &Path)
    -> Result<(Code, Report, bool), String>
{
    let canonical = prepare_entries(program, native)?;
    if canonical.bytecode_entries().next().is_none() {
        return Ok((canonical, Report::default(), false));
    }
    let path = dir.join(format!("{}.vmc", cache_key_beside(program, canonical.version, passes, budget, native)));
    if let Ok(bytes) = std::fs::read(&path)
        && let Ok((code, report)) = read_cache(canonical, &bytes)
    {
        return Ok((code, report, true));
    }
    let (code, report) = optimize(program, prepare_entries(program, native)?, passes, budget, native)?;
    let body = [serde_json::to_vec(&report).unwrap(), b"\n".to_vec(), code.bytes()].concat();
    let file = [digest(&body).into_bytes(), b"\n".to_vec(), body].concat();
    std::fs::create_dir_all(dir).map_err(|error| format!("无法创建缓存目录：{error}"))?;
    let pending = path.with_extension("tmp");
    std::fs::write(&pending, file)
        .and_then(|()| std::fs::rename(&pending, &path))
        .map_err(|error| format!("无法写入字节码缓存：{error}"))?;
    Ok((code, report, false))
}

/// 核对一份优化字节码：按本会话重新降级执行形，逐项核对契约并做流检查。
pub fn verify_optimized(program: &Program, bytes: &[u8]) -> Result<Code, String> {
    compile(program)?.adopt(bytes)
}

fn read_cache(canonical: Code, bytes: &[u8]) -> Result<(Code, Report), String> {
    let split = |bytes: &[u8]| -> Result<(Vec<u8>, Vec<u8>), String> {
        let at = bytes.iter().position(|byte| *byte == b'\n').ok_or("缓存格式不符")?;
        Ok((bytes[..at].to_vec(), bytes[at + 1..].to_vec()))
    };
    let (hash, body) = split(bytes)?;
    if hash != digest(&body).into_bytes() {
        return Err("缓存内容摘要不符".into());
    }
    let (report, code) = split(&body)?;
    let report: Report = serde_json::from_slice(&report).map_err(|_| "缓存报告损坏")?;
    Ok((canonical.adopt(&code)?, report))
}

fn optimize(program: &Program, mut code: Code, passes: Passes, budget: Budget, native: &BTreeSet<String>)
    -> Result<(Code, Report), String>
{
    let mut report = Report::default();
    if code.bytecode_entries().next().is_none() {
        return Ok((code, report));
    }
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
        module = faux_mid::inline::step_beside(&module, faux_mid::inline::Options::interpreter(), native)?.module;
    }
    if passes.promote {
        module = faux_mid::promote::step_with(&module, faux_mid::promote::Suspended::Released)?.module;
    }
    if passes.fold {
        module = faux_mid::fold::step(&module, &Default::default(), faux_mid::fold::Options::closed())?;
    }
    if passes.memory {
        faux_mid::narrow::run(&mut module);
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
        if native.contains(name) {
            continue;
        }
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
                let frames = &module.functions[name].frames;
                if frames.len() > 1 {
                    report.frames.insert(name.clone(), frames.clone());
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
