//! 宿主持有的活引用与排空。最后一份租约释放后，引用记录即可删除。
use super::{Closures, Error, Loaded};
use crate::program::Inbox;
use std::sync::{
    Arc, Mutex, MutexGuard, Weak,
    atomic::{AtomicBool, Ordering},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    Task,
    Callback,
    Borrow,
    Resource,
    Closure,
}

#[derive(Debug)]
struct Reference {
    kind: Hold,
    origin: String,
}

#[derive(Debug, Clone)]
#[must_use = "持有到工作、借用或回调结束"]
pub struct Lease(Arc<Reference>);

impl Lease {
    pub fn kind(&self) -> Hold {
        self.0.kind
    }
    pub fn origin(&self) -> &str {
        &self.0.origin
    }
}

#[derive(Debug, Default)]
pub struct Activity {
    references: Mutex<Vec<Weak<Reference>>>,
    draining: AtomicBool,
}

/// 锁住旧版引用集合，直到后端安装成功。提前返回时丢弃新表和新代次。
#[must_use]
pub struct Publication<'a> {
    guard: MutexGuard<'a, Vec<Weak<Reference>>>,
    generation: u64,
    closures: Closures,
}

impl Publication<'_> {
    pub fn finish(self, generation: &mut u64, closures: &mut Closures, mail: &mut Inbox) {
        *closures = self.closures;
        *generation = self.generation;
        drop(self.guard);
        mail.reset_observation();
    }
}

struct Pause(Arc<Activity>);

impl Drop for Pause {
    fn drop(&mut self) {
        self.0.draining.store(false, Ordering::Release);
    }
}

impl Activity {
    pub(super) fn accepting(&self) -> Result<(), Error> {
        if self.draining.load(Ordering::Acquire) {
            return Err(Error::Blocked(vec!["实例正在排空旧工作".into()]));
        }
        Ok(())
    }

    // 不持锁等待外调。宿主提前返回或展开栈时都要重新接纳工作。
    pub(super) fn pause(self: Arc<Self>) -> Result<impl Drop, Error> {
        if self.draining.swap(true, Ordering::AcqRel) {
            return Err(Error::Blocked(vec!["实例正在排空旧工作".into()]));
        }
        Ok(Pause(self))
    }

    pub fn hold(&self, kind: Hold, origin: impl Into<String>) -> Lease {
        let lease = Lease(Arc::new(Reference {
            kind,
            origin: origin.into(),
        }));
        let mut active = self.references.lock().unwrap();
        active.retain(|item| item.strong_count() != 0);
        active.push(Arc::downgrade(&lease.0));
        lease
    }

    pub fn blockers(&self) -> Vec<String> {
        Self::collect(&mut self.references.lock().unwrap())
    }

    /// 隔离迁移期间其他线程仍可能登记资源。发布前在同一把锁下复核引用，
    /// 持有到状态和代次都已切换，避免在最后一次检查与发布之间取得旧布局借用。
    pub fn publication(&self) -> Result<impl Drop + '_, Error> {
        self.lock_publication()
    }

    pub fn begin_publication(
        self: &Arc<Self>,
        generation: u64,
        next: &Loaded,
        cancelled: impl Fn() -> bool,
    ) -> Result<Publication<'_>, Error> {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let generation = generation
            .checked_add(1)
            .ok_or_else(|| Error::Failed("发布代次耗尽".into()))?;
        let closures = Closures::new(next, self.clone());
        Ok(Publication {
            guard: self.lock_publication()?,
            generation,
            closures,
        })
    }

    fn lock_publication(&self) -> Result<MutexGuard<'_, Vec<Weak<Reference>>>, Error> {
        let mut active = self.references.lock().unwrap();
        let blockers = Self::collect(&mut active);
        if blockers.is_empty() {
            Ok(active)
        } else {
            Err(super::Error::Blocked(blockers))
        }
    }

    fn collect(active: &mut Vec<Weak<Reference>>) -> Vec<String> {
        let mut paths = Vec::new();
        active.retain(|item| {
            if let Some(item) = item.upgrade() {
                paths.push(format!("{:?} → {}", item.kind, item.origin));
                true
            } else {
                false
            }
        });
        paths
    }

    /// 记录实际解析到的声明和投影。重命名后新借用显示当前声明。
    pub fn borrow<'a>(
        &self,
        origin: impl Into<String>,
        entity: Option<u64>,
        name: &str,
        path: impl IntoIterator<Item = &'a faux_exec::model::Projection>,
    ) -> Lease {
        let mut label = origin.into();
        label.push_str(" → ");
        Self::append_location(&mut label, entity, name, path);
        self.hold(Hold::Borrow, label)
    }

    pub(super) fn append_location<'a>(
        label: &mut String,
        entity: Option<u64>,
        name: &str,
        path: impl IntoIterator<Item = &'a faux_exec::model::Projection>,
    ) {
        use faux_exec::model::Projection;
        use std::fmt::Write;
        if let Some(id) = entity {
            write!(label, "{id}.").unwrap();
        }
        label.push_str(name);
        for step in path {
            match step {
                Projection::Field(field) | Projection::Case(field) => {
                    write!(label, ".{field}")
                }
                Projection::Index(index) => write!(label, "[{index}]"),
                Projection::Key(key) => write!(label, "[{key:?}]"),
            }
            .unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_registration_and_publication_share_one_critical_section() {
        let activity = Arc::new(Activity::default());
        assert!(activity.blockers().is_empty());
        let publisher = activity.publication().unwrap();
        let other = activity.clone();
        let (send, recv) = std::sync::mpsc::channel();
        let registering = std::thread::spawn(move || {
            assert!(other.references.try_lock().is_err());
            send.send(()).unwrap();
            other.hold(Hold::Resource, "reader")
        });
        recv.recv().unwrap();
        drop(publisher);
        let reader = registering.join().unwrap();
        assert!(
            matches!(activity.publication(), Err(crate::evolution::Error::Blocked(paths))
            if paths == ["Resource → reader"])
        );
        drop(reader);
        drop(activity.publication().unwrap());
    }
}
