//! 宿主持有的活引用与排空。最后一份租约释放后，引用记录即可删除。
use std::sync::{Arc, Mutex, Weak};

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
pub struct Activity(Mutex<Vec<Weak<Reference>>>);

impl Activity {
    pub fn hold(&self, kind: Hold, origin: impl Into<String>) -> Lease {
        let lease = Lease(Arc::new(Reference {
            kind,
            origin: origin.into(),
        }));
        let mut active = self.0.lock().unwrap();
        active.retain(|item| item.strong_count() != 0);
        active.push(Arc::downgrade(&lease.0));
        lease
    }

    pub fn blockers(&self) -> Vec<String> {
        let mut active = self.0.lock().unwrap();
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
}
