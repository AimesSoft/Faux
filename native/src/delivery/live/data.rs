//! 只传递逻辑位置。宿主在线程间转交句柄，读取和换版仍在原实例的串行边界验证。
use super::{Bound, Closures, Error, Instance, Lease, Migration};
use faux_exec::model::Projection;
use faux_vm::MixedLocation;
use serde_json::Value;
use std::sync::{Arc, Mutex, Weak};

type Binding = Mutex<Option<MixedLocation>>;

#[derive(Clone)]
pub struct Handle {
    owner: Arc<()>,
    binding: Arc<Binding>,
}

#[derive(Default)]
pub(super) struct Handles(Vec<Weak<Binding>>);

impl Handles {
    /// 仅在迁移和代次检查全部成功后调用。无效见证永不因同名字段或同下标重建而复活。
    pub(super) fn rebind(&mut self, before: &Bound, after: &Bound, migration: &Migration) {
        let old = before.session.scheduler.session();
        let next = after.session.scheduler.session();
        self.0.retain(|weak| {
            let Some(cell) = weak.upgrade() else {
                return false;
            };
            let mut binding = cell.lock().unwrap();
            let Some(prior) = binding.take() else {
                return false;
            };
            if !old.valid_location(&prior) {
                return false;
            }
            let Some(target) = migration.retained_target(prior.name()) else {
                return false;
            };
            let Some(path) = migration.retained_path(
                before.executable.loaded(),
                after.executable.loaded(),
                prior.entity(),
                prior.name(),
                prior.path(),
            ) else {
                return false;
            };
            *binding = next.location(prior.entity(), target, &path);
            binding.is_some()
        });
    }
}

impl Instance {
    pub fn handle(&mut self, name: &str, path: &[Projection]) -> Result<Handle, Error> {
        self.track(None, name, path)
    }

    pub fn component_handle(
        &mut self,
        entity: u64,
        name: &str,
        path: &[Projection],
    ) -> Result<Handle, Error> {
        self.track(Some(entity), name, path)
    }

    fn track(
        &mut self,
        entity: Option<u64>,
        name: &str,
        path: &[Projection],
    ) -> Result<Handle, Error> {
        Closures::projected(self.loaded(), entity, name, path)?;
        let location = self
            .bound
            .session
            .scheduler
            .session()
            .location(entity, name, path)
            .ok_or_else(|| Error::Failed(format!("无效的位置 {entity:?} → {name}.{path:?}")))?;
        let binding = Arc::new(Mutex::new(Some(location)));
        self.handles.0.retain(|item| item.strong_count() != 0);
        self.handles.0.push(Arc::downgrade(&binding));
        Ok(Handle {
            owner: self.owner.clone(),
            binding,
        })
    }

    fn with_location<T>(
        &self,
        handle: &Handle,
        access: impl FnOnce(&MixedLocation) -> Option<T>,
    ) -> Result<T, Error> {
        if !Arc::ptr_eq(&self.owner, &handle.owner) {
            return Err(Error::Invalid);
        }
        let binding = handle.binding.lock().unwrap();
        binding.as_ref().and_then(access).ok_or(Error::Stale)
    }

    pub fn resolve(&self, handle: &Handle) -> Result<Value, Error> {
        self.with_location(handle, |location| {
            let value = self
                .bound
                .session
                .scheduler
                .session()
                .read_location(location)?;
            Some(self.closures.copy_at(
                self.loaded(),
                location.entity(),
                location.name(),
                location.path(),
                value,
            ))
        })?
    }

    /// 借用前复核身份。所有租约副本释放以前不允许换版或导出检查点。
    pub fn borrow_handle(
        &self,
        handle: &Handle,
        origin: impl Into<String>,
    ) -> Result<Lease, Error> {
        let origin = origin.into();
        self.with_location(handle, |location| {
            if !self
                .bound
                .session
                .scheduler
                .session()
                .valid_location(location)
            {
                return None;
            }
            Some(
                self.activity
                    .borrow(origin, location.entity(), location.name(), location.path()),
            )
        })
    }
}
