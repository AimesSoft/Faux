//! 交付实例通过当前计划提供观察数据。std.program 的请求与参考执行共用。
use super::{Error, Instance, Migration, Release, Value};
use faux_exec::{abi::Names, ir::Config};
pub(super) use faux_pipeline::program::{Inbox, Mail};
use faux_pipeline::{
    program::{self, LiveProgram},
    release::Change,
};
use serde_json::json;
use std::collections::BTreeMap;

impl LiveProgram for Instance {
    fn program(&self) -> Option<&Release> {
        Some(self.current_release())
    }
    fn inbox(&self) -> &Inbox {
        &self.mail
    }
    fn children_pending(&self) -> bool {
        self.tasks.busy()
    }
    fn generation(&self) -> u64 {
        self.generation
    }
    fn state_revision(&self) -> u64 {
        self.revision
    }
    fn config(&self) -> &Config {
        &self.loaded().program.config
    }
    fn roots(&self) -> (Names<Value>, BTreeMap<u64, Names<Value>>) {
        let snapshot = self.snapshot();
        (snapshot.resources, snapshot.entities)
    }
    fn execution(&self) -> (String, Value) {
        let plan = self.executable().report();
        (plan.execution_id.clone(), json!(plan.profile))
    }
    fn backend(&self, entry: &str) -> &'static str {
        let plan = self.executable().report();
        if plan.aot.contains(entry) {
            "aot"
        } else if plan.compiled.contains(entry) || plan.reused_jit.contains(entry) {
            "jit"
        } else if plan.bytecode.contains_key(entry) {
            "interpreter"
        } else {
            "unknown"
        }
    }
    fn publish(&mut self, _: &Change, next: Release, migration: Migration) -> Result<(), Error> {
        let plan = self.prepare(next, migration)?;
        self.adopt(plan)
    }
}

impl Instance {
    pub fn observe_field(&self, field: &str, limit: usize) -> Result<Value, String> {
        program::observe_field(self, field, limit)
    }

    pub fn inspect(&self, id: &str) -> Result<Value, String> {
        program::inspect(self, id)
    }
}
