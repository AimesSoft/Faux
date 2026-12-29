//! 接单时选取版本，子工作和外部操作持有同一引用链。托管写入按每次同步进入分别提交。
use super::{Activity, Error, Hold, Instance, Lease, Plan, Revision};
use faux::core::Kind;
use faux_exec::operation::Operation;
use serde_json::Value;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

#[derive(Clone)]
pub struct Work(Arc<Scope>);

struct Scope {
    owner: Arc<()>,
    generation: u64,
    revision: Revision,
    activity: Arc<Activity>,
    lease: Lease,
    parent: Option<Work>,
    cancelled: AtomicBool,
}

impl Work {
    pub fn revision(&self) -> &Revision {
        &self.0.revision
    }
    pub fn generation(&self) -> u64 {
        self.0.generation
    }

    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::Release);
    }

    pub fn cancelled(&self) -> bool {
        let mut current = Some(self);
        while let Some(work) = current {
            if work.0.cancelled.load(Ordering::Acquire) {
                return true;
            }
            current = work.0.parent.as_ref();
        }
        false
    }

    fn extend(&self, kind: Hold, name: &str) -> Result<Self, Error> {
        if self.cancelled() {
            return Err(Error::Cancelled);
        }
        let origin = format!("{} → {name}", self.0.lease.origin());
        Ok(Self(Arc::new(Scope {
            owner: self.0.owner.clone(),
            generation: self.generation(),
            revision: self.revision().clone(),
            activity: self.0.activity.clone(),
            lease: self.0.activity.hold(kind, origin),
            parent: Some(self.clone()),
            cancelled: AtomicBool::new(false),
        })))
    }

    pub fn child(&self, name: &str) -> Result<Self, Error> {
        self.extend(Hold::Task, name)
    }

    /// 回调绑定在提交操作的工作上。结算胜者取走续体，之后可以在串行边界内重入。
    pub fn submit(&self, callback: &str) -> Result<Operation<Continuation>, Error> {
        let loaded = self.revision().loaded();
        let sig = loaded
            .program
            .regions
            .get(callback)
            .filter(|_| {
                loaded
                    .linked
                    .decls
                    .get(callback)
                    .is_some_and(|d| d.kind == Kind::Function && d.api.captures.is_empty())
            })
            .map(|r| &r.header.signature)
            .ok_or_else(|| Error::Failed(format!("未知回调 {callback}")))?;
        if !sig
            .params
            .iter()
            .all(|(_, ty)| matches!(ty, faux_exec::abi::Ty::Value(_)))
        {
            return Err(Error::Failed(format!("回调 {callback} 需要按值传参")));
        }
        Operation::new(Continuation {
            work: self.extend(Hold::Callback, callback)?,
            callback: callback.to_owned(),
        })
        .map_err(Error::Failed)
    }
}

pub struct Continuation {
    work: Work,
    callback: String,
}

impl Continuation {
    pub fn resume(self, instance: &mut Instance<'_>, values: &[Value]) -> Result<Value, Error> {
        instance.resume(&self.work, &self.callback, values)
    }
}

impl Instance<'_> {
    /// 逻辑入口在接纳新工作时按当前版本解析。
    pub fn begin(&self, name: &str) -> Result<Work, Error> {
        self.accepting()?;
        Ok(Work(Arc::new(Scope {
            owner: self.owner.clone(),
            generation: self.generation,
            revision: self.revision.clone(),
            activity: self.activity.clone(),
            lease: self
                .activity
                .hold(Hold::Task, format!("{}@{}", name, self.generation)),
            parent: None,
            cancelled: AtomicBool::new(false),
        })))
    }

    pub(super) fn accepting(&self) -> Result<(), Error> {
        if self.draining {
            return Err(Error::Blocked(vec!["实例正在排空旧工作".into()]));
        }
        Ok(())
    }

    pub fn resume(&mut self, work: &Work, entry: &str, args: &[Value]) -> Result<Value, Error> {
        if !Arc::ptr_eq(&work.0.owner, &self.owner) {
            return Err(Error::Invalid);
        }
        if work.generation() != self.generation {
            return Err(Error::Stale);
        }
        if work.cancelled() {
            return Err(Error::Cancelled);
        }
        self.execute(entry, args, Some(work))
    }

    /// 宿主驱动排空。progress 负责投递到来的完成事件，不能在期限后无限等待。
    pub fn drain_and_adopt(
        &mut self,
        plan: &Plan<'_>,
        deadline: Instant,
        mut progress: impl FnMut(&mut Self) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.accepting()?;
        self.check_plan(plan)?;
        self.draining = true;
        let result = (|| {
            loop {
                let blockers = self.blockers();
                if Instant::now() >= deadline {
                    let mut reasons = vec!["排空超时".to_string()];
                    reasons.extend(blockers);
                    return Err(Error::Blocked(reasons));
                }
                if blockers.is_empty() {
                    return self.adopt(plan);
                }
                if !self.session.rebind_blockers().is_empty() {
                    self.drain_once()?;
                }
                progress(self)?;
            }
        })();
        self.draining = false;
        result
    }
}
