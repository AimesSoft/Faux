//! 调试引用与隔离分支。试验只拿到托管根和独立的宿主模拟。
use super::{Error, Instance, Plan, Revision};
use faux_exec::reference::ExternHandler;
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

pub struct Trial<'r> {
    instance: Instance<'static>,
    publish: Plan<'r>,
    unhandled: Arc<Mutex<Option<String>>>,
}

impl Trial<'_> {
    pub fn value(&self, name: &str) -> Option<Value> {
        self.instance.value(name)
    }

    pub fn invoke(&mut self, entry: &str, args: &[Value]) -> Result<Value, Error> {
        let result = self.instance.invoke(entry, args);
        self.check(result)
    }

    pub fn drain_once(&mut self) -> Result<(), Error> {
        let result = self.instance.drain_once();
        self.check(result)
    }

    fn check<T>(&self, result: Result<T, Error>) -> Result<T, Error> {
        if let Some(name) = self.unhandled.lock().unwrap().as_ref() {
            return Err(Error::Unavailable(format!(
                "分支缺少外部操作 {name} 的模拟或重放"
            )));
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
    pub fn trial<'r>(
        &self,
        plan: &Plan<'r>,
        mock: Option<ExternHandler>,
    ) -> Result<Trial<'r>, Error> {
        let state = self.candidate(plan)?;
        let mut instance = Instance::new(plan.next)?;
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
                    *missing.lock().unwrap() = Some(entry.to_owned());
                    Some(Err(format!("未模拟 {entry}")))
                })
        })));
        Ok(Trial {
            instance,
            publish: self.plan(plan.next, plan.migration.clone()),
            unhandled,
        })
    }

    /// 即使试验时曾预演迁移，这里也会基于线上最新数据重新迁移。
    pub fn promote(&mut self, trial: &Trial<'_>) -> Result<(), Error> {
        self.check_plan(&trial.publish)?;
        if trial.instance.generation() != 0 {
            return Err(Error::Stale);
        }
        trial.check(Ok(()))?;
        self.adopt(&trial.publish)
    }
}
