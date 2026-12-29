//! 参考执行仅在具有完整定义图时绑定 std.program。宿主传入的回调独立保存。
use super::{Error, Instance, Migration, Revision};
use crate::{
    program::{self, Inbox, LiveProgram},
    release::{Change, Release},
};
use faux_exec::external::{TypedHandler, by_name};
use faux_exec::{abi::Names, ir::Config, reference::ExternHandler};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

impl super::Plan<'_> {
    pub fn report(&self) -> Value {
        self.next.report()
    }
}

impl Revision {
    pub fn release(&self) -> Option<&Release> {
        self.release.as_deref()
    }

    pub fn frames(&self, region: &str) -> Result<Value, String> {
        let program = self.release().ok_or("没有完整发布物")?;
        program::reference_frames(program, self.loaded(), region)
    }

    pub fn report(&self) -> Value {
        let mut report = json!({"profile":"Reference", "execution_id":self.loaded().program.config.session,
            "version":self.release.as_deref().map(Release::version)});
        if let Some(release) = self.release() {
            release.stamp(&mut report);
        }
        report
    }
}

impl LiveProgram for Instance<'_> {
    fn program(&self) -> Option<&Release> {
        self.current_release()
    }
    fn inbox(&self) -> &Inbox {
        &self.mail
    }
    fn generation(&self) -> u64 {
        self.generation
    }
    fn state_revision(&self) -> u64 {
        self.state_revision
    }
    fn config(&self) -> &Config {
        &self.revision.loaded.program.config
    }
    fn roots(&self) -> (Names<Value>, BTreeMap<u64, Names<Value>>) {
        (
            self.session.world.resource_snapshot(),
            self.session.world.entity_snapshot(),
        )
    }
    fn execution(&self) -> (String, Value) {
        (self.config().session.clone(), json!("Reference"))
    }
    fn backend(&self, _: &str) -> &'static str {
        "reference"
    }
    fn publish(
        &mut self,
        change: &Change,
        next: Release,
        migration: Migration,
    ) -> Result<(), Error> {
        let old = self
            .current_release()
            .ok_or_else(|| Error::Unavailable("没有完整发布物".into()))?;
        let revision = Revision::from_release(&next)?;
        let plan = self.prepare_change(old, change, &revision, migration)?;
        self.adopt(&plan)
    }
}

impl Instance<'_> {
    pub fn root_index(&self) -> Value {
        let world = &self.session.world;
        let mut entities: BTreeMap<_, _> = world
            .entities()
            .iter()
            .map(|&birth| (birth, Names::new()))
            .collect();
        for (root, _) in world.roots() {
            if let super::Root::Component(birth, name, _) = root
                && let Some(components) = entities.get_mut(birth)
            {
                components.insert(name.clone(), self.config().components[name].clone());
            }
        }
        program::root_index(self, entities)
    }

    pub fn json_snapshot(&self) -> Result<Value, Error> {
        let (resources, entities) = self.roots();
        self.closures()
            .export_snapshot(self.revision.loaded(), resources, entities)
    }

    pub fn current_release(&self) -> Option<&Release> {
        self.revision.release()
    }

    pub fn observe_field(&self, field: &str, limit: usize) -> Result<Value, String> {
        program::observe_field(self, field, limit)
    }

    pub fn report(&self) -> Value {
        self.revision.report()
    }

    pub fn frames(&self, region: &str) -> Result<Value, String> {
        self.revision.frames(region)
    }

    pub fn inspect(&self, id: &str) -> Result<Value, String> {
        program::inspect(self, id)
    }

    pub(super) fn bind_host(&mut self) {
        let builtin = self.current_release().and_then(|program| {
            program::bind_reference(program, &self.mail, self.revision.loaded.clone())
        });
        let builtin = match (builtin, self.tasks.bind(self.revision.loaded.clone())) {
            (Some(program), Some(tasks)) => Some(Arc::new(move |name: &str, args: &[Value]| {
                tasks(name, args).or_else(|| program(name, args))
            }) as ExternHandler),
            (one, other) => one.or(other),
        };
        let callback: Option<TypedHandler<Value>> = match (builtin.map(by_name), self.handler.clone()) {
            (Some(builtin), Some(host)) => Some(Arc::new(move |name, args| {
                builtin(name, args).or_else(|| host(name, args))
            })),
            (one, other) => one.or(other),
        };
        self.session.set_typed_handler(callback);
    }
}
