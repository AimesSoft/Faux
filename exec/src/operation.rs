//! 宿主操作按身份结算一次。取消与正常完成竞争同一个续体，未决结果由应用对账。
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(1);

pub struct Operation<T> {
    id: u64,
    pending: Arc<Mutex<Option<T>>>,
}

impl<T> Clone for Operation<T> {
    fn clone(&self) -> Self {
        Self {
            id: self.id,
            pending: self.pending.clone(),
        }
    }
}

impl<T> Operation<T> {
    pub fn new(continuation: T) -> Result<Self, String> {
        let id = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |i| i.checked_add(1))
            .map_err(|_| "操作标识耗尽")?;
        Ok(Self {
            id,
            pending: Arc::new(Mutex::new(Some(continuation))),
        })
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn pending(&self) -> bool {
        self.pending.lock().unwrap().is_some()
    }

    pub fn complete(&self, id: u64) -> Option<T> {
        if id != self.id {
            return None;
        }
        self.pending.lock().unwrap().take()
    }

    /// 取消只阻止向程序投递完成事件，已经发出的外部操作可能仍会生效。
    pub fn cancel(&self, id: u64) -> Option<UnknownOutcome> {
        self.complete(id).map(|_| UnknownOutcome { id })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnknownOutcome {
    pub id: u64,
}
