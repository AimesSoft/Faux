#![forbid(unsafe_code)]
//! 优化形：规范执行形之上的 SSA 表示，原生后端和解释器共用。
//!
//! 规范执行形（`faux_exec::ir::Program`）不动，优化形从它构建，各遍只在优化形上做。
//! 本 crate 只依赖 `faux_exec`，并尽量沿用它的类型：位点是 `faux_exec::ir::Site`，
//! 常量是 `serde_json::Value`，布局、槽类型、会话头都按名字指向执行形的定义。

/// 中端的版本：优化形或各遍的语义变了就改它；进装载时优化的缓存键，不进恢复格式。
pub const MID_VERSION: &str = "faux-mid.2";

pub mod build;
pub mod checks;
pub mod effects;
pub mod eval;
pub mod facts;
pub mod fold;
pub mod inline;
pub mod ir;
pub mod kill;
pub mod memory;
pub mod meter;
pub mod narrow;
mod parallel;
pub mod promote;
pub mod sweep;
mod text;
pub mod transform_log;
pub mod usage;
pub mod verify;
pub mod version;
