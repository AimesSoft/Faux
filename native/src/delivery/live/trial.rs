//! 试验持有自己的世界和回调。提交时重新验证原计划，不从试验实例回写状态。
use super::{Error, Executable, ExternHandler, Instance, MixedSnapshot, Plan, Rc, Value};
use crate::jit::Machine;
use std::{
    rc::Weak,
    sync::{Arc, Mutex},
};

/// 调试器和分析器可以延迟版本回收。它们不会让新工作进入旧程序。
pub struct Pin {
    pub generation: u64,
    pub origin: String,
    executable: Rc<Executable>,
}

impl Pin {
    pub fn executable(&self) -> &Executable {
        &self.executable
    }
}

/// 仅持弱引用。一个版本退出以后，其仍然有效的机器码可能由其他版本共享。
pub struct Watch {
    program: Weak<Executable>,
    batches: Vec<Weak<Machine>>,
}

impl Watch {
    pub fn alive(&self) -> bool {
        self.program.strong_count() > 0
    }
    pub fn live_batches(&self) -> usize {
        self.batches.iter().filter(|b| b.strong_count() > 0).count()
    }
}

pub struct Trial {
    instance: Instance,
    publish: Plan,
    missing: Arc<Mutex<Option<String>>>,
}

impl Trial {
    pub fn snapshot(&self) -> MixedSnapshot {
        self.instance.snapshot()
    }
    pub fn work(&mut self, name: &str, args: &[Value]) -> Result<Option<Value>, Error> {
        let result = self.instance.work(name, args);
        self.checked(result)
    }
    pub fn drain_once(&mut self) -> Result<u64, Error> {
        let result = self.instance.drain_once().map_err(Error::Failed);
        self.checked(result)
    }
    fn checked<T>(&self, result: Result<T, Error>) -> Result<T, Error> {
        if let Some(name) = self.missing.lock().unwrap().as_ref() {
            return Err(Error::Unavailable(format!("分支缺少 {name} 的模拟或重放")));
        }
        result
    }
}

impl Instance {
    pub fn pin(&mut self, origin: impl Into<String>) -> Rc<Pin> {
        let pin = Rc::new(Pin {
            generation: self.generation,
            origin: origin.into(),
            executable: self.executable().clone(),
        });
        self.pins.retain(|p| p.strong_count() > 0);
        self.pins.push(Rc::downgrade(&pin));
        pin
    }
    pub fn pins(&self) -> Vec<(u64, String)> {
        self.pins
            .iter()
            .filter_map(Weak::upgrade)
            .map(|p| (p.generation, p.origin.clone()))
            .collect()
    }

    pub fn watch(&self) -> Watch {
        let mut batches = Vec::new();
        for generated in self.executable().generated.values() {
            let weak = Rc::downgrade(generated);
            if !batches.iter().any(|p| Weak::ptr_eq(p, &weak)) {
                batches.push(weak);
            }
        }
        Watch {
            program: Rc::downgrade(self.executable()),
            batches,
        }
    }

    pub fn trial(&self, plan: &Plan, mock: Option<ExternHandler>) -> Result<Trial, Error> {
        let bound = self.stage(plan)?;
        let mut instance = Self::shared(plan.candidate.clone())?;
        // 只复制已结算的变更结果。分支的领取、释放和新请求与线上互不影响。
        instance.mail.restore(self.mail.checkpoint()?)?;
        instance.tasks.restore(self.tasks.snapshot()?)?;
        instance.bound = bound;
        // 包括 std.io 的所有真实外调都须交给模拟器。
        instance.io = None;
        let missing = Arc::new(Mutex::new(None));
        let log = missing.clone();
        instance.set_extern_handler(Some(Arc::new(move |name, args| {
            mock.as_ref().and_then(|f| f(name, args)).or_else(|| {
                *log.lock().unwrap() = Some(name.to_owned());
                Some(Err(format!("缺少模拟 {name}")))
            })
        })));
        let publish = Plan {
            owner: plan.owner.clone(),
            generation: plan.generation,
            base: plan.base.clone(),
            migration: plan.migration.clone(),
            candidate: plan.candidate.clone(),
            observed: None,
            blockers: vec![],
        };
        Ok(Trial {
            instance,
            publish,
            missing,
        })
    }

    pub fn promote(&mut self, trial: &Trial) -> Result<(), Error> {
        if !Arc::ptr_eq(&self.owner, &trial.publish.owner) {
            return Err(Error::Invalid);
        }
        if trial.instance.generation() != 0 {
            return Err(Error::Stale);
        }
        trial.checked(Ok(()))?;
        self.adopt(&trial.publish)
    }
}
