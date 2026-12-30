//! 计划只由对应的实例保管。排空期间释放 C 调用栈，让其他线程交还旧工作的续体。
use super::{
    Backend, Change, Command, Error, Migration, Release, Revision, Value, json, reference_id,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
    time::{Duration, Instant},
};

pub(super) enum Plan {
    Reference(Box<faux_pipeline::evolution::Plan<'static>>),
    #[cfg(feature = "native")]
    Native(Box<faux_native::delivery::Plan>),
}

impl Plan {
    pub fn prepare(
        instance: &Backend,
        base: &Release,
        change: &Change,
        migration: Migration,
    ) -> Result<Self, Error> {
        let next = base.derive(change).map_err(Error::Conflict)?;
        let plan = match instance {
            Backend::Reference(i, _) => {
                let revision = Revision::from_release(&next)?;
                let plan = i.prepare_change(base, change, &revision, migration)?;
                Plan::Reference(Box::new(plan.into_owned()))
            }
            #[cfg(feature = "native")]
            Backend::Native(i, _) => Plan::Native(Box::new(i.prepare(next, migration)?)),
        };
        Ok(plan)
    }

    pub fn prepare_project(
        instance: &Backend,
        base: &Release,
        next: Release,
        migration: Migration,
    ) -> Result<Self, Error> {
        // 已附带源码时必须由当前工程派生。首次明确附加工程时没有基础 S。
        if next.project_revision().is_none() {
            return Err(Error::Conflict("候选没有附带源码工程".into()));
        }
        if base.project_revision().is_none() {
            return Self::prepare_release(instance, next, migration);
        }
        let plan = match instance {
            Backend::Reference(i, _) => {
                Plan::Reference(Box::new(i.prepare_project(base, &next, migration)?))
            }
            #[cfg(feature = "native")]
            Backend::Native(i, _) => {
                Plan::Native(Box::new(i.prepare_project(base, &next, migration)?))
            }
        };
        Ok(plan)
    }

    pub fn prepare_release(
        instance: &Backend,
        next: Release,
        migration: Migration,
    ) -> Result<Self, Error> {
        let plan = match instance {
            Backend::Reference(i, _) => {
                Plan::Reference(Box::new(i.prepare_release(&next, migration)?))
            }
            #[cfg(feature = "native")]
            Backend::Native(i, _) => {
                Plan::Native(Box::new(i.prepare_release(next, migration)?))
            }
        };
        Ok(plan)
    }

    fn check(&self, instance: &Backend) -> Result<(), Error> {
        match (instance, self) {
            (Backend::Reference(i, _), Self::Reference(p)) => i.check_plan(p),
            #[cfg(feature = "native")]
            (Backend::Native(i, _), Self::Native(p)) => i.check_plan(p),
            #[cfg(feature = "native")]
            _ => Err(Error::Invalid),
        }
    }

    fn publish(&self, instance: &mut Backend, deadline: Option<Instant>) -> Result<bool, Error> {
        match (instance, self) {
            (Backend::Reference(i, _), Self::Reference(p)) => match deadline {
                None => i.adopt(p).map(|()| true),
                Some(end) => i.poll_drain(p, end),
            },
            #[cfg(feature = "native")]
            (Backend::Native(i, _), Self::Native(p)) => match deadline {
                None => i.adopt(p.as_ref()).map(|()| true),
                Some(end) => i.poll_drain(p, end),
            },
            #[cfg(feature = "native")]
            _ => Err(Error::Invalid),
        }
    }
}

// 进程中仅保留活计划的编号，用于区分属于别的实例 (Invalid) 和已经失效 (Stale)。
// 不从这里访问计划本身，计划及其执行器只在所属实例的线程上使用。
static LIVE: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());

struct Held {
    id: u64,
    plan: Plan,
}

impl Drop for Held {
    fn drop(&mut self) {
        LIVE.lock().unwrap().remove(&self.id);
    }
}

#[derive(Default)]
pub(super) struct Plans {
    ready: BTreeMap<u64, Held>,
    draining: Option<(u64, Instant)>,
}

impl super::Host {
    /// 排空只阻塞仍可采用的候选。失效的计划、分支和变更保持原有错误类别。
    pub(super) fn admit(&mut self, command: &Command) -> Result<(), Error> {
        match command {
            Command::PrepareProject {
                generation,
                version,
                project_revision,
                ..
            }
            | Command::PrepareRelease {
                generation,
                version,
                project_revision,
                ..
            } if *generation != self.instance.generation()
                || version != self.release.version()
                || project_revision.as_deref() != self.release.project_revision() =>
            {
                return Err(Error::Stale);
            }
            Command::Prepare {
                generation, change, ..
            }
            | Command::Trial {
                generation, change, ..
            }
            | Command::Migrate {
                generation, change, ..
            } if *generation != self.instance.generation()
                || change.base() != self.release.version()
                || change.project_revision() != self.release.project_revision() =>
            {
                return Err(Error::Stale);
            }
            Command::Promote { id } => self
                .trials
                .get(id)
                .ok_or(Error::Stale)?
                .check_generation(self.instance.generation())?,
            // adopt 接收的是定义变更，基础版本不符仍是派生冲突。
            Command::Adopt(change) if change.base() != self.release.version() => {
                return Err(Error::Conflict("变更预期的基础版本不符".into()));
            }
            Command::Adopt(change)
                if change.project_revision() != self.release.project_revision() =>
            {
                return Err(Error::Conflict("变更预期的工程修订不符".into()));
            }
            _ => {}
        }
        self.plans.admit(command)
    }
}

impl Plans {
    pub fn ids(&self) -> Vec<u64> {
        self.ready.keys().copied().collect()
    }

    pub fn draining(&self) -> Option<u64> {
        self.draining.map(|(id, _)| id)
    }

    // 已接纳的工作可以在两次 drain_plan 之间恢复。与 poll_drain 内恢复一样，
    // 旧工作失败就恢复接单，保留仍有效的计划，允许修正数据后重新排空。
    pub fn resumed<T>(&mut self, result: Result<T, Error>) -> Result<T, Error> {
        result.inspect_err(|_| self.draining = None)
    }

    pub fn release(&mut self, id: u64) -> bool {
        if self.draining() == Some(id) {
            self.draining = None;
        }
        self.ready.remove(&id).is_some()
    }

    pub fn refresh(&mut self, instance: &Backend) {
        self.ready.retain(|_, p| p.plan.check(instance).is_ok());
        if let Some((id, _)) = self.draining
            && !self.ready.contains_key(&id)
        {
            self.draining = None;
        }
    }

    fn admit(&mut self, command: &Command) -> Result<(), Error> {
        if let Command::AdoptPlan { id }
        | Command::DrainPlan { id, .. }
        | Command::TrialPlan { id, .. }
        | Command::Preview { id }
        | Command::Plan { id } = command
            && !self.ready.contains_key(id)
        {
            return Err(if LIVE.lock().unwrap().contains(id) {
                Error::Invalid
            } else {
                Error::Stale
            });
        }
        let Some((id, end)) = self.draining else {
            return Ok(());
        };
        if end <= Instant::now() {
            // 对原计划的轮询仍交给 poll_drain。它按原期限检查当前引用和事件路径，
            // 在超时的情况下不会继续执行旧工作或迁移。
            if !matches!(command,Command::DrainPlan{id: token,..} if *token == id) {
                self.draining = None;
            }
            return Ok(());
        }
        // 只暂停线上根工作和竞争发布。完成、取消、轮询、释放与分支工作仍可进入。
        if matches!(
            command,
            Command::Invoke { .. }
                | Command::Work { .. }
                | Command::Deliver { .. }
                | Command::Begin { .. }
                | Command::Submit { .. }
                | Command::Adopt(_)
                | Command::Migrate { .. }
                | Command::AdoptPlan { .. }
                | Command::Promote { .. }
        ) {
            return Err(Error::Blocked(vec![format!("计划 {id} 正在排空旧工作")]));
        }
        Ok(())
    }

    pub fn get(&self, id: u64) -> Result<&Plan, Error> {
        self.ready.get(&id).map(|held| &held.plan).ok_or(Error::Stale)
    }

    pub fn hold(&mut self, plan: Plan) -> Result<Value, Error> {
        let id = reference_id()?;
        LIVE.lock().unwrap().insert(id);
        self.ready.insert(id, Held { id, plan });
        Ok(json!(id))
    }

    pub fn report(&self, id: u64) -> Result<Value, Error> {
        let (blockers, report) = match &self.ready[&id].plan {
            Plan::Reference(plan) => (plan.blockers(), plan.report()),
            #[cfg(feature = "native")]
            Plan::Native(plan) => (plan.blockers(), json!(plan.report())),
        };
        Ok(json!({"blockers":blockers,"report":report}))
    }

    pub fn preview(&mut self, instance: &Backend, id: u64) -> Result<Value, Error> {
        match (
            instance,
            &mut self.ready.get_mut(&id).ok_or(Error::Stale)?.plan,
        ) {
            (Backend::Reference(i, _), Plan::Reference(plan)) => i.json_preview(plan),
            #[cfg(feature = "native")]
            (Backend::Native(i, _), Plan::Native(plan)) => i.json_preview(plan),
            #[cfg(feature = "native")]
            _ => Err(Error::Invalid),
        }
    }

    pub fn adopt(&self, instance: &mut Backend, id: u64) -> Result<Value, Error> {
        self.ready[&id].plan.publish(instance, None)?;
        Ok(Value::Null)
    }

    pub fn drain(
        &mut self,
        instance: &mut Backend,
        id: u64,
        timeout_ms: Option<u64>,
    ) -> Result<Value, Error> {
        let plan = &self.ready[&id].plan;
        let end = match (self.draining, timeout_ms) {
            (None, Some(ms)) => Instant::now()
                .checked_add(Duration::from_millis(ms))
                .ok_or_else(|| Error::Failed("排空期限超出范围".into()))?,
            (None, None) => return Err(Error::Stale),
            (Some((active, _)), _) if active != id => {
                return Err(Error::Blocked(vec![format!(
                    "计划 {active} 正在排空旧工作"
                )]));
            }
            (Some((_, end)), None) => end,
            (Some((_, end)), Some(_)) if end <= Instant::now() => end,
            (Some(_), Some(_)) => return Err(Error::Failed("排空期间不能重设期限".into())),
        };
        // 即使本步恢复时故障、取消或程序自行换版，也要重新开放接纳。
        self.draining = None;
        if !plan.publish(instance, Some(end))? {
            plan.check(instance)?;
            if Instant::now() >= end {
                let mut reasons = vec!["排空超时".to_owned()];
                reasons.extend(instance.blockers());
                return Err(Error::Blocked(reasons));
            }
            self.draining = Some((id, end));
        }
        Ok(Value::Null)
    }
}
