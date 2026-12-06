//! 变换日志及其检查器。日志是按变换顺序排列的 JSON 数组，`[]` 表示空日志。
//!
//! 每项指明函数名和变换种类，块号、值号和内联帧号沿用优化形的写法。整份日志的引用按同一对
//! 变换前后的模块解释。可用同一个检查器分别检查各遍或单次变换的日志和对应快照。

use crate::ir::{Block, BlockId, FrameId, Function, Inst, Module, Term, ValueId};
use faux_exec::abi::Id;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt, str::FromStr};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Log {
    pub entries: Vec<Entry>,
}

impl fmt::Display for Log {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&serde_json::to_string(self).map_err(|_| fmt::Error)?)
    }
}

impl FromStr for Log {
    type Err = serde_json::Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        serde_json::from_str(text)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub function: Id,
    pub change: Change,
}

/// 函数内普通指令的位置。`index` 是在块体中从零起算的下标。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstRef {
    pub block: BlockId,
    pub index: usize,
}

impl InstRef {
    pub fn resolve(self, function: &Function) -> Option<&Inst> {
        find_block(function, self.block)?.body.get(self.index)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Change {
    /// 原位置在变换前，目标位置在变换后。
    Hoist { from: InstRef, to: InstRef },
    /// 两个读均指向变换前的指令，替换值是变换后的 SSA 值，按原结果顺序排列。
    ReadMerge {
        kept: InstRef,
        removed: InstRef,
        replacement: Vec<ValueId>,
    },
    /// 写与读均指向变换前的指令，替换值是变换后的 SSA 值，按原结果顺序排列。
    StoreForward {
        store: InstRef,
        removed: InstRef,
        replacement: Vec<ValueId>,
    },
    /// 被展开的调用或进入下层是变换前的块终结指令，帧号指向变换后的内联帧表。
    Inline { call: BlockId, frame: FrameId },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Hoist,
    ReadMerge,
    StoreForward,
    Inline,
}

impl Change {
    pub fn kind(&self) -> Kind {
        match self {
            Self::Hoist { .. } => Kind::Hoist,
            Self::ReadMerge { .. } => Kind::ReadMerge,
            Self::StoreForward { .. } => Kind::StoreForward,
            Self::Inline { .. } => Kind::Inline,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    EmptyLogWithChanges,
    Entry {
        /// 条目在日志里的下标，从零起算。
        index: usize,
        function: Id,
        message: String,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyLogWithChanges => out.write_str("日志为空，但变换前后的模块不同"),
            Self::Entry {
                index,
                function,
                message,
            } => write!(out, "日志项 {index}（函数 {function}）：{message}"),
        }
    }
}

impl std::error::Error for Error {}

/// 规则用变换前后的模块复核一个条目的合法性。
pub type Rule = fn(before: &Module, after: &Module, entry: &Entry) -> Result<(), String>;

/// 从日志和模块快照检查变换。各遍添加自己对应的规则，由检查器按变换种类调用。
#[derive(Clone, Debug, Default)]
pub struct Checker {
    rules: BTreeMap<Kind, Rule>,
}

impl Checker {
    pub fn register(&mut self, kind: Kind, rule: Rule) -> Option<Rule> {
        self.rules.insert(kind, rule)
    }

    /// 空日志要求模块相等。其余日志逐项检查引用和规则，遇到第一处错误时返回。
    pub fn check(&self, before: &Module, after: &Module, log: &Log) -> Result<(), Error> {
        if log.entries.is_empty() && before != after {
            return Err(Error::EmptyLogWithChanges);
        }
        for (index, entry) in log.entries.iter().enumerate() {
            let error = |message| Error::Entry {
                index,
                function: entry.function.clone(),
                message,
            };
            entry.check_refs(before, after).map_err(error)?;
            let kind = entry.change.kind();
            let rule = self
                .rules
                .get(&kind)
                .ok_or_else(|| error(format!("缺少 {kind:?} 的检查规则")))?;
            rule(before, after, entry).map_err(error)?;
        }
        Ok(())
    }
}

impl Entry {
    fn check_refs(&self, before: &Module, after: &Module) -> Result<(), String> {
        let before = before
            .functions
            .get(&self.function)
            .ok_or("变换前缺少函数")?;
        let after = after
            .functions
            .get(&self.function)
            .ok_or("变换后缺少函数")?;
        match &self.change {
            Change::Hoist { from, to } => {
                check_inst(*from, before, "变换前")?;
                check_inst(*to, after, "变换后")?;
            }
            Change::ReadMerge {
                kept: source,
                removed,
                replacement,
            }
            | Change::StoreForward {
                store: source,
                removed,
                replacement,
            } => {
                let removed_inst = check_inst(*removed, before, "变换前")?;
                check_inst(*source, before, "变换前")?;
                if source == removed {
                    return Err(match &self.change {
                        Change::ReadMerge { .. } => "保留指令与被删指令不能相同",
                        _ => "写指令与被删读指令不能相同",
                    }
                    .into());
                }
                if replacement.len() != removed_inst.results.len() {
                    return Err(format!(
                        "替换值数量 {} 与被删指令结果数 {} 不符",
                        replacement.len(),
                        removed_inst.results.len()
                    ));
                }
                check_values(after, replacement)?;
            }
            Change::Inline { call, frame } => {
                let block =
                    find_block(before, *call).ok_or_else(|| format!("变换前缺少块 {call}"))?;
                let (target, is_layer) = match &block.end.term {
                    Term::Call { callee, .. } => (callee, false),
                    Term::Next { lower, .. } => (lower, true),
                    _ => return Err(format!("变换前块 {call} 的终结指令应为 Call 或 Next")),
                };
                let frame_info = after
                    .frames
                    .get(frame.0 as usize)
                    .ok_or_else(|| format!("变换后缺少帧 {frame}"))?;
                let caller = frame_info
                    .caller
                    .as_ref()
                    .ok_or_else(|| format!("变换后的帧 {frame} 缺少调用者"))?;
                if (caller.frame.0 as usize) >= frame.0 as usize {
                    return Err(format!(
                        "变换后的帧 {frame} 的调用者 {} 必须排在前面",
                        caller.frame
                    ));
                }
                if frame_info.region != *target {
                    return Err(format!(
                        "变换后的帧 {frame} 的区域应为 {target}，实际是 {}",
                        frame_info.region
                    ));
                }
                if frame_info.layer != is_layer {
                    return Err(format!(
                        "变换后的帧 {frame} 的层标记应为 {is_layer}，实际是 {}",
                        frame_info.layer
                    ));
                }
            }
        }
        Ok(())
    }
}

fn check_values(function: &Function, values: &[ValueId]) -> Result<(), String> {
    if values.is_empty() {
        return Ok(());
    }
    let mut found = vec![false; values.len()];
    let mut remaining = values.len();
    'search: for block in &function.blocks {
        let definitions = block
            .params
            .iter()
            .chain(block.body.iter().flat_map(|inst| &inst.results));
        for (id, _) in definitions {
            for (slot, value) in found.iter_mut().zip(values) {
                if !*slot && id == value {
                    *slot = true;
                    remaining -= 1;
                }
            }
            if remaining == 0 {
                break 'search;
            }
        }
    }
    if let Some(pos) = found.iter().position(|&ok| !ok) {
        return Err(format!("变换后缺少替换值 {}", values[pos]));
    }
    Ok(())
}

fn check_inst<'a>(at: InstRef, function: &'a Function, phase: &str) -> Result<&'a Inst, String> {
    at.resolve(function)
        .ok_or_else(|| format!("{phase}缺少块 {} 的第 {} 条指令", at.block, at.index))
}

fn find_block(function: &Function, id: BlockId) -> Option<&Block> {
    function.blocks.iter().find(|block| block.id == id)
}
