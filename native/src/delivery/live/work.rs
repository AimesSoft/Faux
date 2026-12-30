//! 串行接纳与换版边界。工作可交给其他线程等待，实际执行留在原实例。
use super::{Error, Instance, Loaded, Plan, Value};
use faux_pipeline::evolution::{self, WorkHost};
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
    // 最后一份宿主工作可能在另一线程释放。接纳下一项工作前先结算它的请求。
    pub(super) fn admit(&mut self) -> Result<(), Error> {
        self.accepting()?;
        faux_pipeline::program::finish_deferred(self);
        Ok(())
    }

    pub(super) fn accepting(&self) -> Result<(), Error> {
        if self.draining {
            return Err(Error::Blocked(vec!["实例正在排空旧工作".into()]));
        }
        Ok(())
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

    fn drain_blockers(&self, plan: &Plan) -> (Vec<String>, bool) {
        let mut blockers = self.blockers();
        let events = plan.migration.event_blockers(
            self.loaded(),
            plan.candidate.loaded(),
            Some((self.current_release(), plan.candidate.release())),
            &self.bound.session.scheduler.session().committed_events(),
        );
        let expire = !events.is_empty();
        blockers.extend(events);
        (blockers, expire)
    }

    /// 供串行宿主轮询。返回 false 时尚未采用，由宿主在轮询之间暂停接纳新工作，
    /// 仍可交付旧回调、解除借用或取消。所有轮询应传入同一个截止时间。
    pub fn poll_drain(&mut self, plan: &Plan, deadline: Instant) -> Result<bool, Error> {
        self.check_plan(plan)?;
        let timeout = |mut blockers: Vec<String>| {
            blockers.insert(0, "排空超时".into());
            Err(Error::Blocked(blockers))
        };
        let (blockers, expire) = self.drain_blockers(plan);
        if Instant::now() >= deadline {
            return timeout(blockers);
        }
        if blockers.is_empty() {
            return match self.adopt_cancellable(plan, || Instant::now() >= deadline) {
                Err(Error::Cancelled) => Err(Error::Blocked(vec!["排空超时".into()])),
                result => result.map(|()| true),
            };
        }
        if expire || self.tasks.busy() || !self.bound.session.scheduler.blockers().is_empty() {
            self.advance()?;
            // 最后一段可能采用了工作自己的变更，也可能在外调中用完期限。
            // 返回等待前复查，不能再让宿主为过期计划交付下一项完成事件。
            self.check_plan(plan)?;
            if Instant::now() >= deadline {
                return timeout(self.drain_blockers(plan).0);
            }
        }
        Ok(false)
    }

    /// progress 投递已接纳的回调或处理取消。带截止时间的等待由宿主控制。
    pub fn drain_and_adopt(
        &mut self,
        plan: &Plan,
        deadline: Instant,
        mut progress: impl FnMut(&mut Self) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.check_plan(plan)?;
        self.accepting()?;
        self.draining = true;
        let result = (|| {
            while !self.poll_drain(plan, deadline)? {
                progress(self)?;
            }
            Ok(())
        })();
        self.draining = false;
        result
    }
}
