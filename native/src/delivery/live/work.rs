//! 串行接纳与换版边界。工作可交给其他线程等待，实际执行留在原实例。
use super::{Activity, Error, Instance, Loaded, Plan, Value};
use faux_pipeline::evolution::{self, WorkHost, drain};
use std::{sync::Arc, time::Instant};

pub type Work = evolution::Work<Arc<Loaded>>;
pub type Continuation = evolution::Continuation<Arc<Loaded>>;

impl WorkHost<Arc<Loaded>> for Instance {
    fn resume_work(&mut self, work: Work, entry: &str, args: &[Value]) -> Result<Value, Error> {
        work.check(&self.owner, self.generation)?;
        if self.bound.suspending.contains(entry) {
            self.loaded()
                .check_synchronous(entry)
                .map_err(Error::Failed)?;
        }
        self.execute(entry, args, Some(work), false, None)?
            .ok_or_else(|| Error::Failed("同步工作挂起".into()))
    }
}

impl Instance {
    pub(super) fn admit(&mut self) -> Result<(), Error> {
        drain::Host::admit(self)
    }

    pub fn begin(&mut self, name: &str) -> Result<Work, Error> {
        self.admit()?;
        Ok(Work::bind(
            self.owner.clone(),
            self.generation,
            self.executable().loaded.clone(),
            self.activity.clone(),
            name,
        ))
    }

    /// 在同一旧工作中进行一次同步重入。持有者释放全部子任务及回调后才可换版。
    pub fn resume(&mut self, work: &Work, entry: &str, args: &[Value]) -> Result<Value, Error> {
        self.resume_work(work.clone(), entry, args)
    }

    /// 供串行宿主轮询。返回 false 时尚未采用，由宿主在轮询之间暂停接纳新工作，
    /// 仍可交付旧回调、解除借用或取消。所有轮询应传入同一个截止时间。
    pub fn poll_drain(&mut self, plan: &Plan, deadline: Instant) -> Result<bool, Error> {
        drain::poll(self, plan, deadline)
    }

    /// progress 投递已接纳的回调或处理取消。带截止时间的等待由宿主控制。
    pub fn drain_and_adopt(
        &mut self,
        plan: &Plan,
        deadline: Instant,
        progress: impl FnMut(&mut Self) -> Result<(), Error>,
    ) -> Result<(), Error> {
        drain::run(self, plan, deadline, progress)
    }
}

impl drain::Host<Plan> for Instance {
    fn activity(&self) -> &Arc<Activity> {
        &self.activity
    }

    fn validate(&self, plan: &Plan) -> Result<(), Error> {
        self.check_plan(plan)
    }

    fn pending(&self, plan: &Plan) -> (Vec<String>, bool) {
        let mut blockers = self.blockers();
        let events = plan.migration.event_blockers(
            self.loaded(),
            plan.candidate.loaded(),
            Some((self.current_release(), plan.candidate.release())),
            &self.bound.session.scheduler.session().committed_events(),
        );
        let runnable = !events.is_empty()
            || (!blockers.is_empty()
                && (self.tasks.busy() || !self.bound.session.scheduler.blockers().is_empty()));
        blockers.extend(events);
        (blockers, runnable)
    }

    fn step(&mut self) -> Result<(), Error> {
        self.advance().map(drop)
    }

    fn install(&mut self, plan: &Plan, cancelled: impl Fn() -> bool) -> Result<(), Error> {
        self.adopt_cancellable(plan, cancelled)
    }
}
