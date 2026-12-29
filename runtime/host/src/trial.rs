//! 分支拥有独立的工作队列和外调记录，不能取得在线实例的处理器。
use super::{Backend, Error, Migration, Release, Replay, Value, json, plans::Plan};
use faux_pipeline::evolution::{Closures, Trial};

pub(super) struct Branch {
    engine: Engine,
    replay: Replay,
    base_generation: u64,
    base_version: String,
    candidate_version: String,
    base_project: Option<String>,
    candidate_project: Option<String>,
}

enum Engine {
    Reference(Box<Trial>),
    #[cfg(feature = "native")]
    Native(Box<faux_native::delivery::Trial>),
}

impl Branch {
    pub fn new(
        backend: &Backend,
        old: &Release,
        plan: &Plan,
        replay: Replay,
    ) -> Result<Self, Error> {
        let engine = match (backend, plan) {
            (Backend::Reference(i, _), Plan::Reference(plan)) => {
                Engine::Reference(Box::new(i.trial_replay(plan, &replay)?))
            }
            #[cfg(feature = "native")]
            (Backend::Native(i, _), Plan::Native(plan)) => {
                Engine::Native(Box::new(i.trial_replay(plan, &replay)?))
            }
            #[cfg(feature = "native")]
            _ => return Err(Error::Invalid),
        };
        let next = match &engine {
            Engine::Reference(t) => t.current_release().expect("宿主试验持有发布物"),
            #[cfg(feature = "native")]
            Engine::Native(t) => t.current_release(),
        };
        let candidate_version = next.version().to_owned();
        let candidate_project = next.project_revision().map(str::to_owned);
        Ok(Self {
            engine,
            replay,
            base_generation: backend.generation(),
            base_version: old.version().to_owned(),
            candidate_version,
            base_project: old.project_revision().map(str::to_owned),
            candidate_project,
        })
    }

    pub fn closures(&self) -> &Closures {
        match &self.engine {
            Engine::Reference(t) => t.closures(),
            #[cfg(feature = "native")]
            Engine::Native(t) => t.closures(),
        }
    }

    pub fn report(&self) -> Value {
        match &self.engine {
            Engine::Reference(t) => t.report(),
            #[cfg(feature = "native")]
            Engine::Native(t) => json!(t.report()),
        }
    }

    pub fn inspect(&self, name: &str) -> Result<Value, Error> {
        match &self.engine {
            Engine::Reference(t) => t.inspect(name),
            #[cfg(feature = "native")]
            Engine::Native(t) => t.inspect(name),
        }
        .map_err(Error::Failed)
    }

    pub fn frames(&self, region: &str) -> Result<Value, Error> {
        match &self.engine {
            Engine::Reference(t) => t.frames(region),
            #[cfg(feature = "native")]
            Engine::Native(t) => t.frames(region),
        }
        .map_err(Error::Failed)
    }

    pub fn status(&self) -> Value {
        let migration = Migration::default();
        let (program, generation, blockers, stored) = match &self.engine {
            Engine::Reference(t) => (
                t.current_release().expect("宿主试验持有发布物"),
                t.generation(),
                t.blockers(),
                t.stored_blockers(&migration),
            ),
            #[cfg(feature = "native")]
            Engine::Native(t) => (
                t.current_release(),
                t.generation(),
                t.blockers(),
                t.stored_blockers(&migration),
            ),
        };
        let mut info = json!({"version":program.version(),"generation":generation,"blockers":blockers,
                "stored_blockers":stored, "base_generation":self.base_generation,
                "base_version":self.base_version, "candidate_version": self.candidate_version,
                "closures":self.closures().ids(),"remaining":self.replay.remaining()});
        if let Some(revision) = &self.base_project {
            info["baseProjectRevision"] = json!(revision);
        }
        if let Some(revision) = &self.candidate_project {
            info["candidateProjectRevision"] = json!(revision);
        }
        super::with_revision(program, info)
    }

    pub fn work(&mut self, entry: &str, args: &[Value]) -> Result<Value, Error> {
        let value = match &mut self.engine {
            Engine::Reference(t) => t.work(entry, args)?,
            #[cfg(feature = "native")]
            Engine::Native(t) => t.work(entry, args)?,
        };
        let mut result = super::work_result(value);
        result["output"] = self.take_output();
        Ok(result)
    }

    pub fn drain(&mut self) -> Result<Value, Error> {
        match &mut self.engine {
            Engine::Reference(t) => t.drain_once()?,
            #[cfg(feature = "native")]
            Engine::Native(t) => {
                t.drain_once()?;
            }
        }
        let mut result = self.status();
        result["output"] = self.take_output();
        Ok(result)
    }

    fn take_output(&mut self) -> Value {
        let output = match &mut self.engine {
            Engine::Reference(t) => t.take_output(),
            #[cfg(feature = "native")]
            Engine::Native(t) => t.take_output(),
        };
        json!(output)
    }

    pub fn root_index(&self) -> Value {
        match &self.engine {
            Engine::Reference(t) => t.root_index(),
            #[cfg(feature = "native")]
            Engine::Native(t) => t.root_index(),
        }
    }

    pub fn snapshot(&self) -> Result<Value, Error> {
        match &self.engine {
            Engine::Reference(t) => t.json_snapshot(),
            #[cfg(feature = "native")]
            Engine::Native(t) => t.json_snapshot(),
        }
    }

    pub fn check_generation(&self, live: u64) -> Result<(), Error> {
        let generation = match &self.engine {
            Engine::Reference(t) => t.generation(),
            #[cfg(feature = "native")]
            Engine::Native(t) => t.generation(),
        };
        if live != self.base_generation || generation != 0 {
            return Err(Error::Stale);
        }
        Ok(())
    }

    pub fn promote(&self, backend: &mut Backend) -> Result<Value, Error> {
        match (&self.engine, backend) {
            (Engine::Reference(t), Backend::Reference(i, _)) => i.promote(t)?,
            #[cfg(feature = "native")]
            (Engine::Native(t), Backend::Native(i, _)) => i.promote(t)?,
            #[cfg(feature = "native")]
            _ => return Err(Error::Invalid),
        }
        Ok(Value::Null)
    }
}
