//! 参考实例和原生实例共用的排空协议。单次轮询不改变接纳状态。
//! 连续排空期间只允许已接纳的工作继续，宿主负责交付回调和控制等待时间。
use super::{Activity, Error};
use std::{sync::Arc, time::Instant};

pub trait Host<P>: crate::program::LiveProgram + Sized {
    fn activity(&self) -> &Arc<Activity>;

    // 最后一份宿主工作可能在另一线程释放。接纳新工作前先结算它的请求。
    fn admit(&mut self) -> Result<(), Error> {
        self.activity().accepting()?;
        crate::program::finish_deferred(self);
        Ok(())
    }

    fn validate(&self, plan: &P) -> Result<(), Error>;
    /// 第二项表示实例内部还有可推进的工作。若只有外部借用，等宿主释放即可。
    fn pending(&self, plan: &P) -> (Vec<String>, bool);
    fn step(&mut self) -> Result<(), Error>;
    fn install(&mut self, plan: &P, cancelled: impl Fn() -> bool) -> Result<(), Error>;
}

fn timeout(mut blockers: Vec<String>) -> Error {
    blockers.insert(0, "排空超时".into());
    Error::Blocked(blockers)
}

pub fn poll<P>(host: &mut impl Host<P>, plan: &P, deadline: Instant) -> Result<bool, Error> {
    host.validate(plan)?;
    let (blockers, runnable) = host.pending(plan);
    if Instant::now() >= deadline {
        return Err(timeout(blockers));
    }
    if blockers.is_empty() {
        return match host.install(plan, || Instant::now() >= deadline) {
            Err(Error::Cancelled) => Err(timeout(Vec::new())),
            result => result.map(|()| true),
        };
    }
    if runnable {
        host.step()?;
        // 恢复旧工作可能采用它自己的变更，或在外调中用完期限。
        // 先复查再允许宿主交付下一个完成事件。
        host.validate(plan)?;
        if Instant::now() >= deadline {
            return Err(timeout(host.pending(plan).0));
        }
    }
    Ok(false)
}

pub fn run<H: Host<P>, P>(
    host: &mut H,
    plan: &P,
    deadline: Instant,
    mut progress: impl FnMut(&mut H) -> Result<(), Error>,
) -> Result<(), Error> {
    host.validate(plan)?;
    let _pause = host.activity().clone().pause()?;
    while !poll(host, plan, deadline)? {
        progress(host)?;
    }
    Ok(())
}
