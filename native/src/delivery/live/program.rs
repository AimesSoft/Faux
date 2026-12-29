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
        self.executable().report().backend(entry)
    }
    fn publish(&mut self, _: &Change, next: Release, migration: Migration) -> Result<(), Error> {
        let base = self.current_release();
        let plan = if base.project_revision().is_some() {
            self.prepare_project(base, &next, migration)?
        } else {
            self.prepare(next, migration)?
        };
        self.adopt(plan)
    }
}

impl Instance {
    pub fn root_index(&self) -> Value {
        program::root_index(
            self,
            self.bound.session.scheduler.session().entity_layouts(),
        )
    }

    pub fn json_snapshot(&self) -> Result<Value, Error> {
        let (resources, entities) = self.roots();
        self.closures()
            .export_snapshot(self.loaded(), resources, entities)
    }

    pub fn observe_field(&self, field: &str, limit: usize) -> Result<Value, String> {
        program::observe_field(self, field, limit)
    }

    pub fn inspect(&self, id: &str) -> Result<Value, String> {
        program::inspect(self, id).map(|info| {
            self.executable()
                .report()
                .annotate_layouts(self.loaded(), info)
        })
    }
}

impl super::Executable {
    /// 已保留版本的静态定义和实际选版，不混入其他代次的现场采样。
    pub fn inspect(&self, id: &str) -> Result<Value, String> {
        let info = self.release().inspect(id)?;
        Ok(self.report().annotate_layouts(self.loaded(), info))
    }
}

impl super::Report {
    pub(in crate::delivery) fn backend(&self, entry: &str) -> &'static str {
        let plan = self;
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

    pub(in crate::delivery) fn implementation_version(&self, region: &str) -> Option<&str> {
        if self.aot.contains(region) {
            Some(&self.baseline)
        } else if self.compiled.contains(region) || self.bytecode.contains_key(region) {
            Some(&self.version)
        } else {
            self.reused_from.get(region).map(String::as_str)
        }
    }

    pub(in crate::delivery) fn frames(
        &self,
        base: &Release,
        program: &Release,
        loaded: &faux_pipeline::Loaded,
        region: &str,
    ) -> Result<Value, String> {
        let mut result = program.selected_frames(
            loaded,
            region,
            self.backend(region),
            &self.execution_id,
            self.frames.get(region).map(Vec::as_slice),
        )?;
        // 形成机器码或解释指令的版本与执行语义版本分列。当前绑定仍由本次计划决定。
        if let Some(version) = self.implementation_version(region) {
            result["implementationVersion"] = json!(version);
        }
        let rejected = self
            .rejected
            .iter()
            .filter(|r| r.entry.region == region)
            .collect::<Vec<_>>();
        if !rejected.is_empty() {
            let diff = base.revision_locations(program)?;
            let mut paths = Names::new();
            for r in &rejected {
                if let Some(source) = &r.revision_source {
                    paths
                        .entry(source.clone())
                        .or_insert_with(|| diff.traces(region, source));
                }
            }
            result["invalidation"] = json!({
                "baseline":self.baseline,
                "candidates":rejected,
                "paths":paths,
                "revisions":diff.revisions.iter().filter(|(name,_)|
                    paths.values().flatten().any(|trace| trace["revision"].as_str() == Some(name.as_str()))
                ).collect::<BTreeMap<_,_>>()
            });
        }
        Ok(result)
    }
}
