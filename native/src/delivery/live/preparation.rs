//! 编译、选版不借用正在运行的实例。完成后在原线程联接本地调用窗口。
use super::{Error, Executable, Instance, Migration, Plan, Release};
use crate::delivery::{Baseline, Selected, Selection};
use faux_vm::{Code, PreparedCode};
use std::{rc::Rc, sync::Arc, thread};

/// 等待期间旧工作和新请求仍可执行。丢弃票据会放弃候选，不会在后台发布。
pub struct Preparation {
    owner: Arc<()>,
    generation: u64,
    base: String,
    base_project: Option<String>,
    baseline: Rc<Baseline>,
    migration: Migration,
    worker: thread::JoinHandle<Result<(Release, Selected<PreparedCode>, Vec<String>), String>>,
}

impl Preparation {
    pub fn is_finished(&self) -> bool {
        self.worker.is_finished()
    }

    pub fn finish(self) -> Result<Plan, Error> {
        let (release, selected, blockers) = self
            .worker
            .join()
            .map_err(|_| Error::Unavailable("后台编译线程异常退出".into()))?
            .map_err(Error::Unavailable)?;
        let selected = selected
            .map_code(PreparedCode::finish)
            .map_err(Error::Unavailable)?;
        let candidate = Executable::link(self.baseline, release, selected)
            .map_err(Error::Unavailable)?;
        Ok(Plan {
            owner: self.owner,
            generation: self.generation,
            base: self.base,
            base_project: self.base_project,
            migration: self.migration,
            candidate: Rc::new(candidate),
            observed: None,
            blockers,
        })
    }
}

impl Instance {
    pub fn prepare_project_async(
        &self,
        base: &Release,
        next: &Release,
        migration: Migration,
    ) -> Result<Preparation, Error> {
        self.current_release().check_project_target(base, next)?;
        self.prepare_release_async(next.clone(), migration)
    }

    /// 先按 prepare 的规则核对工程派生关系，再启动后台准备。
    pub fn prepare_async(&self, next: Release, migration: Migration) -> Result<Preparation, Error> {
        self.check_derivation(&next)?;
        self.prepare_release_async(next, migration)
    }

    /// 后台准备宿主选定的完整归档。只有既有闭包存储又在移动类型时
    /// 丢弃字段才携带存储快照。计划不保留快照，采用时按最新值重查阻塞者。
    pub fn prepare_release_async(
        &self,
        next: Release,
        migration: Migration,
    ) -> Result<Preparation, Error> {
        let migration = migration.bind_origins(self.current_release(), &next)?;
        let (mut blockers, state) = self.preparation_blockers(&migration);
        let current = self.executable();
        let old = current.loaded.clone();
        let before = self.current_release().clone();
        let check = migration.clone();
        let selection = Selection::new(&current.base, current.report().profile);
        let worker = thread::Builder::new()
            .name("faux-prepare".into())
            .spawn(move || {
                let loaded = next.load_program(selection.limits)?;
                if !state.resources.is_empty() || !state.entities.is_empty() {
                    blockers.extend(check.stored_blockers_for(
                        &old, Some(&loaded), &state.resources, &state.entities,
                    ));
                }
                blockers.extend(check.event_blockers(
                    &old,
                    &loaded,
                    Some((&before, &next)),
                    &state.events,
                ));
                drop(state);
                let selected = selection
                    .compute(&next, loaded)?
                    .map_code(Code::into_prepared)?;
                Ok((next, selected, blockers))
            })
            .map_err(|e| Error::Unavailable(e.to_string()))?;
        Ok(Preparation {
            owner: self.owner.clone(),
            generation: self.generation,
            // 后台持有用于检查的定义。原线程只保留联接所需的基础库和版本号。
            base: current.release().version().into(),
            base_project: current.release().project_revision().map(str::to_owned),
            baseline: current.base.clone(),
            migration,
            worker,
        })
    }
}
