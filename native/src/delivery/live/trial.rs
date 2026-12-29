//! 试验持有自己的世界和回调。提交时重新验证原计划，不从试验实例回写状态。
use super::{
    Error, Executable, ExternHandler, Instance, Migration, MixedSnapshot, Plan, Rc, Value,
};
use crate::jit::Machine;
use faux_pipeline::{
    evolution::{Closures, Replay},
    release::Release,
};
use faux_vm::extern_json::JsonExtern;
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
    batches: Vec<std::sync::Weak<Machine>>,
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
    owner: Arc<()>,
    base_generation: u64,
    base: String,
    base_project: Option<String>,
    migration: Migration,
    replay: Option<(u64, Replay)>,
    missing: Arc<Mutex<Option<String>>>,
}

impl Trial {
    /// 分支可以自行换版。调试查询按分支当前工作版本解析，不再使用发起时的计划。
    pub fn report(&self) -> &super::Report {
        self.instance.executable().report()
    }
    pub fn frames(&self, region: &str) -> Result<Value, String> {
        self.instance.executable().frames(region)
    }
    pub fn inspect(&self, id: &str) -> Result<Value, String> {
        self.instance.inspect(id)
    }
    pub fn current_release(&self) -> &Release {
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

    fn bind(&mut self, replay: Replay) {
        let loaded = self.instance.loaded();
        let codec = Arc::new(JsonExtern::new(
            &loaded.program,
            self.instance.runtime_ids(),
        ));
        let missing = self.missing.clone();
        let handler = codec.typed_handler_with_layout_error(
            replay.typed_handler_for(loaded, Some(self.current_release()), self.missing.clone()),
            move |reason| {
                *missing.lock().unwrap() = Some(format!("分支重放无法匹配外调布局：{reason}"))
            },
        );
        self.instance.set_typed_handler(Some(handler));
        self.replay = Some((self.generation(), replay));
    }

    fn ready(&mut self) -> Result<(), Error> {
        self.checked(Ok(()))?;
        if let Some((generation, replay)) = &self.replay
            && *generation != self.generation()
        {
            self.bind(replay.clone());
        }
        Ok(())
    }
    pub fn snapshot(&self) -> MixedSnapshot {
        self.instance.snapshot()
    }
    pub fn root_index(&self) -> Value {
        self.instance.root_index()
    }
    pub fn json_snapshot(&self) -> Result<Value, Error> {
        self.instance.json_snapshot()
    }
    pub fn work(&mut self, name: &str, args: &[Value]) -> Result<Option<Value>, Error> {
        self.ready()?;
        let result = self.instance.work(name, args);
        self.checked(result)
    }
    pub fn drain_once(&mut self) -> Result<u64, Error> {
        self.ready()?;
        let result = self.instance.advance();
        self.checked(result)
    }
    fn checked<T>(&self, result: Result<T, Error>) -> Result<T, Error> {
        if !self.instance.saves.is_empty() {
            return Err(Error::Unavailable("分支缺少 std.shell::write_save 的模拟或重放".into()));
        }
        if let Some(why) = self.missing.lock().unwrap().as_ref() {
            return Err(Error::Unavailable(why.clone()));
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
            let weak = Arc::downgrade(generated);
            if !batches.iter().any(|p| std::sync::Weak::ptr_eq(p, &weak)) {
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
                *log.lock().unwrap() = Some(format!("分支缺少 {name} 的模拟或重放"));
                Some(Err(format!("缺少模拟 {name}")))
            })
        })));
        // 候选程序只由分支实例持有。分支自行换版后，原计划永久失效，不能再钉住旧代码。
        Ok(Trial {
            instance,
            owner: plan.owner.clone(),
            base_generation: plan.generation,
            base: plan.base.clone(),
            base_project: plan.base_project.clone(),
            migration: plan.migration.clone(),
            replay: None,
            missing,
        })
    }

    pub fn trial_replay(&self, plan: &Plan, replay: &Replay) -> Result<Trial, Error> {
        let mut trial = self.trial(plan, None)?;
        trial.bind(replay.clone());
        Ok(trial)
    }

    pub fn promote(&mut self, trial: &Trial) -> Result<(), Error> {
        let plan = Plan {
            owner: trial.owner.clone(),
            generation: trial.base_generation,
            base: trial.base.clone(),
            base_project: trial.base_project.clone(),
            migration: trial.migration.clone(),
            candidate: trial.instance.executable().clone(),
            observed: None,
            blockers: vec![],
        };
        self.check_plan(&plan)?;
        if trial.instance.generation() != 0 {
            return Err(Error::Stale);
        }
        trial.checked(Ok(()))?;
        self.adopt(plan)
    }
}
