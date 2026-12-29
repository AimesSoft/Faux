//! 接单时选取版本，子工作和外部操作持有同一引用链。托管写入按每次同步进入分别提交。
use super::{Activity, Error, Hold, Instance, Lease, Plan, Revision};
use crate::Loaded;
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
pub struct Work<V = Revision>(Arc<Scope<V>>);

struct Scope<V> {
    owner: Arc<()>,
    generation: u64,
    revision: V,
    activity: Arc<Activity>,
    lease: Lease,
    parent: Option<Work<V>>,
    cancelled: AtomicBool,
    // 整个宿主工作及其子任务、回调共有。最后一份租约解除后才结束。
    group: Arc<()>,
}

impl AsRef<Loaded> for Revision {
    fn as_ref(&self) -> &Loaded {
        self.loaded()
    }
}

impl Loaded {
    /// 逻辑工作入口必须是独立声明。内部层、恢复位点和捕获环境不能由宿主传名字跳入。
    pub fn value_entry(&self, entry: &str, allow_task: bool) -> Option<&faux_exec::ir::Region> {
        let decl = self.linked.decls.get(entry)?;
        if !(decl.kind == Kind::Function || (allow_task && decl.kind == Kind::Task))
            || decl.private
            || !decl.api.captures.is_empty()
            || decl.id.derivation().is_some()
        {
            return None;
        }
        let region = self.program.regions.get(entry)?;
        if region.header.signature.has_local_handles(&self.local_handles) {
            return None;
        }
        region
            .header
            .signature
            .params
            .iter()
            .all(|(_, ty)| matches!(ty, faux_exec::abi::Ty::Value(_)))
            .then_some(region)
    }

    /// 从当前执行图检查同步入口，包含织入层和 next，异步排队不算同步调用。
    pub fn check_synchronous(&self, entry: &str) -> Result<(), String> {
        let path = faux_exec::live::suspension_path(&self.program, entry);
        if path.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "{} 可能挂起，请使用异步入口：{} → yield",
                entry,
                path.join(" → ")
            ))
        }
    }
}

impl<V: Clone + AsRef<Loaded>> Work<V> {
    /// 两种执行器均以实例私有的 owner 与发布代次标识工作，跨线程只传递不可变执行形。
    pub fn bind(
        owner: Arc<()>,
        generation: u64,
        revision: V,
        activity: Arc<Activity>,
        name: &str,
    ) -> Self {
        let lease = activity.hold(Hold::Task, format!("{name}@{generation}"));
        Work(Arc::new(Scope {
            owner,
            generation,
            revision,
            activity,
            lease,
            parent: None,
            group: Arc::new(()),
            cancelled: AtomicBool::new(false),
        }))
    }

    pub fn check(&self, owner: &Arc<()>, generation: u64) -> Result<(), Error> {
        if !Arc::ptr_eq(&self.0.owner, owner) {
            return Err(Error::Invalid);
        }
        if self.generation() != generation {
            return Err(Error::Stale);
        }
        if self.cancelled() {
            return Err(Error::Cancelled);
        }
        Ok(())
    }

    pub(super) fn group(&self) -> Arc<()> {
        self.0.group.clone()
    }

    pub fn revision(&self) -> &V {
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
        Ok(self.derive(kind, name, Some(self.clone())))
    }

    fn derive(&self, kind: Hold, name: &str, parent: Option<Self>) -> Self {
        let origin = format!("{} → {name}", self.0.lease.origin());
        Self(Arc::new(Scope {
            owner: self.0.owner.clone(),
            generation: self.generation(),
            revision: self.revision().clone(),
            activity: self.0.activity.clone(),
            lease: self.0.activity.hold(kind, origin),
            parent,
            group: self.0.group.clone(),
            cancelled: AtomicBool::new(false),
        }))
    }

    pub fn child(&self, name: &str) -> Result<Self, Error> {
        self.extend(Hold::Task, name)
    }

    /// 清理仍属原工作，保留代次、接纳组及来源。已触发的取消不能再跳过清理本身。
    pub(super) fn cleanup(&self, entry: &str) -> Self {
        self.derive(Hold::Task, &format!("取消清理 {entry}"), None)
    }

    /// 回调绑定在提交操作的工作上。结算胜者取走续体，之后可以在串行边界内重入。
    pub fn submit(&self, callback: &str) -> Result<Operation<Continuation<V>>, Error> {
        self.submit_with(callback, std::convert::identity)
    }

    /// 多执行器宿主可在同一操作号下包装不同类型的续体。
    pub fn submit_with<T>(
        &self,
        callback: &str,
        wrap: impl FnOnce(Continuation<V>) -> T,
    ) -> Result<Operation<T>, Error> {
        Operation::try_new(Error::Failed, |id| {
            self.bind_callback(callback, &format!("{callback} #{id}"))
                .map(wrap)
        })
    }

    /// 宿主协议也可把续体装进包含 I/O 结果的操作记录。
    pub fn continuation(&self, callback: &str) -> Result<Continuation<V>, Error> {
        self.bind_callback(callback, callback)
    }

    fn bind_callback(&self, callback: &str, origin: &str) -> Result<Continuation<V>, Error> {
        let loaded = self.revision().as_ref();
        loaded
            .value_entry(callback, false)
            .ok_or_else(|| Error::Failed(format!("未知回调或参数不能按值传入：{callback}")))?;
        loaded.check_synchronous(callback).map_err(Error::Failed)?;
        Ok(Continuation {
            work: self.extend(Hold::Callback, origin)?,
            callback: callback.to_owned(),
        })
    }
}

pub struct Continuation<V = Revision> {
    work: Work<V>,
    callback: String,
}

/// 续体持有旧工作。投递到对应实例时仍须校验实例身份与代次。
pub trait WorkHost<V> {
    fn resume_work(&mut self, work: Work<V>, entry: &str, values: &[Value])
    -> Result<Value, Error>;
}

impl<V> Continuation<V> {
    pub fn resume(self, instance: &mut impl WorkHost<V>, values: &[Value]) -> Result<Value, Error> {
        instance.resume_work(self.work, &self.callback, values)
    }
}

impl WorkHost<Revision> for Instance<'_> {
    fn resume_work(&mut self, work: Work, entry: &str, values: &[Value]) -> Result<Value, Error> {
        work.check(&self.owner, self.generation)?;
        self.execute(entry, values, Some(work))
    }
}

impl Instance<'_> {
    /// 逻辑入口在接纳新工作时按当前版本解析。
    pub fn begin(&mut self, name: &str) -> Result<Work, Error> {
        self.admit()?;
        Ok(Work::bind(
            self.owner.clone(),
            self.generation,
            self.revision.clone(),
            self.activity.clone(),
            name,
        ))
    }

    // 最后一份宿主工作可能在另一线程释放。接纳下一项工作前先结算它的请求。
    pub(super) fn admit(&mut self) -> Result<(), Error> {
        self.accepting()?;
        crate::program::finish_deferred(self);
        Ok(())
    }

    pub(super) fn accepting(&self) -> Result<(), Error> {
        if self.draining {
            return Err(Error::Blocked(vec!["实例正在排空旧工作".into()]));
        }
        Ok(())
    }

    pub fn resume(&mut self, work: &Work, entry: &str, args: &[Value]) -> Result<Value, Error> {
        self.resume_work(work.clone(), entry, args)
    }

    fn drain_blockers(&self, plan: &Plan<'_>) -> (Vec<String>, bool) {
        let mut blockers = self.blockers();
        let events = plan.migration.event_blockers(
            self.revision.loaded(),
            plan.next.loaded(),
            self.current_release().zip(plan.next.release.as_deref()),
            self.events(),
        );
        let expire = !events.is_empty();
        blockers.extend(events);
        (blockers, expire)
    }

    /// 供串行宿主轮询。返回 false 时尚未采用，由宿主在轮询之间暂停接纳新工作，
    /// 仍可交付旧回调、解除借用或取消。所有轮询应传入同一个截止时间。
    pub fn poll_drain(&mut self, plan: &Plan<'_>, deadline: Instant) -> Result<bool, Error> {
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
        if expire || self.tasks.busy() || !self.session.migration_blockers().is_empty() {
            self.drain_once()?;
            // 最后一段可能采用了工作自己的变更，也可能在外调中用完期限。
            // 返回等待前复查，不能再让宿主为过期计划交付下一项完成事件。
            self.check_plan(plan)?;
            if Instant::now() >= deadline {
                return timeout(self.drain_blockers(plan).0);
            }
        }
        Ok(false)
    }

    /// 宿主驱动排空。progress 负责投递到来的完成事件，不能在期限后无限等待。
    pub fn drain_and_adopt(
        &mut self,
        plan: &Plan<'_>,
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
