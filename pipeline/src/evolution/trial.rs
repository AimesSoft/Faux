//! 调试引用与隔离分支。试验只拿到托管根和独立的宿主模拟。
mod replay;
use super::{Closures, Error, Instance, Loaded, Migration, Plan, Release, Revision};
use faux_exec::reference::ExternHandler;
pub use replay::{Replay, ReplayLayouts};
use serde_json::Value;
use std::sync::{Arc, Mutex, Weak};

/// 只观察版本是否还能被活引用访问，不保存历史。
pub struct Watch {
    definition: Weak<super::Definition>,
    loaded: Weak<super::Loaded>,
}

impl Watch {
    pub fn alive(&self) -> bool {
        self.definition.strong_count() > 0 || self.loaded.strong_count() > 0
    }
}

impl Revision {
    pub fn watch(&self) -> Watch {
        Watch {
            definition: Arc::downgrade(&self.definition),
            loaded: Arc::downgrade(&self.loaded),
        }
    }
}

/// 调试器持有旧程序不阻止新工作切换，只延迟该版本的回收。
pub struct Pin {
    pub generation: u64,
    pub origin: String,
    pub revision: Revision,
}

pub struct Trial {
    instance: Instance<'static>,
    owner: Arc<()>,
    base_generation: u64,
    base: Option<(String, Option<String>)>,
    migration: Migration,
    replay: Option<(u64, Replay)>,
    unhandled: Arc<Mutex<Option<String>>>,
}

impl Trial {
    pub fn report(&self) -> Value {
        self.instance.report()
    }
    pub fn inspect(&self, id: &str) -> Result<Value, String> {
        self.instance.inspect(id)
    }
    pub fn frames(&self, region: &str) -> Result<Value, String> {
        self.instance.frames(region)
    }
    pub fn current_release(&self) -> Option<&Release> {
        self.instance.current_release()
    }
    pub fn generation(&self) -> u64 {
        self.instance.generation()
    }
    pub fn blockers(&self) -> Vec<String> {
        self.instance.blockers()
    }
    pub fn stored_blockers(&self, migration: &Migration) -> Vec<String> {
        self.instance.stored_blockers(migration)
    }
    pub fn closures(&self) -> &Closures {
        self.instance.closures()
    }
    pub fn take_output(&mut self) -> Vec<String> {
        self.instance.take_output()
    }
    pub fn root_index(&self) -> Value {
        self.instance.root_index()
    }
    pub fn json_snapshot(&self) -> Result<Value, Error> {
        self.instance.json_snapshot()
    }

    fn bind(&mut self, replay: Replay) {
        let callback = replay.typed_handler_for(
            self.instance.revision.loaded(),
            self.instance.current_release(),
            self.unhandled.clone(),
        );
        self.instance.set_typed_handler(Some(callback));
        self.replay = Some((self.generation(), replay));
    }

    fn ready(&mut self) -> Result<(), Error> {
        self.check(Ok(()))?;
        if let Some((generation, replay)) = &self.replay
            && *generation != self.generation()
        {
            self.bind(replay.clone());
        }
        Ok(())
    }

    pub fn work(&mut self, entry: &str, args: &[Value]) -> Result<Option<Value>, Error> {
        self.ready()?;
        let result = self.instance.work(entry, args);
        self.check(result)
    }

    pub fn value(&self, name: &str) -> Option<Value> {
        self.instance.value(name)
    }

    pub fn invoke(&mut self, entry: &str, args: &[Value]) -> Result<Value, Error> {
        self.ready()?;
        let result = self.instance.invoke(entry, args);
        self.check(result)
    }

    pub fn drain_once(&mut self) -> Result<(), Error> {
        self.ready()?;
        let result = self.instance.drain_once();
        self.check(result)
    }

    fn check<T>(&self, result: Result<T, Error>) -> Result<T, Error> {
        if !self.instance.saves.is_empty() {
            return Err(Error::Unavailable("分支缺少 std.shell::write_save 的模拟或重放".into()));
        }
        if let Some(why) = self.unhandled.lock().unwrap().as_ref() {
            return Err(Error::Unavailable(why.clone()));
        }
        result
    }
}

impl Instance<'_> {
    pub fn pin(&mut self, origin: impl Into<String>) -> Arc<Pin> {
        let pin = Arc::new(Pin {
            generation: self.generation,
            origin: origin.into(),
            revision: self.revision.clone(),
        });
        self.pins.retain(|item| item.strong_count() != 0);
        self.pins.push(Arc::downgrade(&pin));
        pin
    }

    pub fn pins(&self) -> Vec<(u64, String)> {
        self.pins
            .iter()
            .filter_map(Weak::upgrade)
            .map(|p| (p.generation, p.origin.clone()))
            .collect()
    }

    /// 在当前采用条件下建立一个独立试验。函数表、输出和排队动作不从宿主复制。
    pub fn trial(&self, plan: &Plan<'_>, mock: Option<ExternHandler>) -> Result<Trial, Error> {
        let state = self.candidate(plan)?;
        let mut instance = Instance::new(&plan.next)?;
        // 业务根可能持有旧票据。分支保留其结果和序号，之后独立结算和释放。
        instance.mail.restore(self.mail.checkpoint()?)?;
        instance.tasks.restore(self.tasks.snapshot()?)?;
        instance
            .session
            .publish_migrated_with_events(plan.next.loaded.clone(), state.world, state.events)
            .map_err(Error::Failed)?;
        instance.session.frame = self.session.frame;
        let unhandled = Arc::new(Mutex::new(None));
        let missing = unhandled.clone();
        instance.set_extern_handler(Some(Arc::new(move |entry, args| {
            mock.as_ref()
                .and_then(|invoke| invoke(entry, args))
                .or_else(|| {
                    *missing.lock().unwrap() =
                        Some(format!("分支缺少外部操作 {entry} 的模拟或重放"));
                    Some(Err(format!("未模拟 {entry}")))
                })
        })));
        Ok(Trial {
            instance,
            owner: self.owner.clone(),
            base_generation: self.generation,
            base: plan.base.clone(),
            migration: plan.migration.clone(),
            replay: None,
            unhandled,
        })
    }

    pub fn trial_replay(&self, plan: &Plan<'_>, replay: &Replay) -> Result<Trial, Error> {
        let mut trial = self.trial(plan, None)?;
        trial.bind(replay.clone());
        Ok(trial)
    }

    /// 即使试验时曾预演迁移，这里也会基于线上最新数据重新迁移。
    pub fn promote(&mut self, trial: &Trial) -> Result<(), Error> {
        if !Arc::ptr_eq(&self.owner, &trial.owner) {
            return Err(Error::Invalid);
        }
        if self.generation != trial.base_generation
            || self.revision.publication() != trial.base
            || trial.generation() != 0
        {
            return Err(Error::Stale);
        }
        trial.check(Ok(()))?;
        self.adopt(&self.plan(trial.instance.revision(), trial.migration.clone()))
    }
}
