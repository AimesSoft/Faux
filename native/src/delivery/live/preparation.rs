//! 编译、选版不借用正在运行的实例。完成后在原线程联接本地调用窗口。
use super::{Error, Executable, Instance, Migration, Plan, Release};
use crate::delivery::{Selected, Selection};
use std::{rc::Rc, sync::Arc, thread};

/// 等待期间旧工作和新请求仍可执行。丢弃票据会放弃候选，不会在后台发布。
pub struct Preparation {
    owner: Arc<()>,
    generation: u64,
    current: Rc<Executable>,
    migration: Migration,
    blockers: Vec<String>,
    worker: thread::JoinHandle<Result<(Release, Selected), String>>,
}

impl Preparation {
    pub fn is_finished(&self) -> bool {
        self.worker.is_finished()
    }

    pub fn finish(self) -> Result<Plan, Error> {
        let (release, selected) = self
            .worker
            .join()
            .map_err(|_| Error::Unavailable("后台编译线程异常退出".into()))?
            .map_err(Error::Unavailable)?;
        let candidate = Executable::link(
            self.current.base.clone(),
            release,
            Some(&self.current),
            selected,
        )
        .map_err(Error::Unavailable)?;
        Ok(Plan {
            owner: self.owner,
            generation: self.generation,
            base: self.current.release().version().into(),
            migration: self.migration,
            candidate: Rc::new(candidate),
            observed: None,
            blockers: self.blockers,
        })
    }
}

impl Instance {
    /// 固定提交者和基础版本。准备不保留状态快照，采用时按最新值迁移并重查阻塞者。
    pub fn prepare_async(&self, next: Release, migration: Migration) -> Result<Preparation, Error> {
        migration.validate_origins(self.current_release(), &next)?;
        let current = self.executable().clone();
        let selection = Selection::new(&current.base, current.report().profile, Some(&current));
        let worker = thread::Builder::new()
            .name("faux-prepare".into())
            .spawn(move || {
                let loaded = next.load_program(selection.limits)?;
                let selected = selection.compute(&next, loaded)?;
                Ok((next, selected))
            })
            .map_err(|e| Error::Unavailable(e.to_string()))?;
        let mut blockers = self.blockers();
        blockers.extend(migration.closure_blockers(self.loaded(), &self.snapshot().resources));
        Ok(Preparation {
            owner: self.owner.clone(),
            generation: self.generation,
            current,
            migration,
            blockers,
            worker,
        })
    }
}
