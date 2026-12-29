//! 宿主句柄跟踪逻辑身份，实际访问由当前物理世界验证。旧见证在换版时只重绑一次。
use super::{Bound, Error, Instance, Migration};
use faux_exec::model::Projection;
use faux_vm::MixedLocation;
use serde_json::Value;
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    sync::Arc,
};

#[derive(Clone)]
pub struct Handle {
    owner: Arc<()>,
    binding: Rc<RefCell<Binding>>,
}

pub(super) struct Binding {
    entity: Option<u64>,
    name: String,
    path: Vec<Projection>,
    location: Option<MixedLocation>,
}

#[derive(Default)]
pub(super) struct Handles(Vec<Weak<RefCell<Binding>>>);

impl Handles {
    /// 仅在迁移和代次检查全部成功后调用。无效见证永不因同名字段或同下标重建而复活。
    pub(super) fn rebind(&mut self, before: &Bound, after: &Bound, migration: &Migration) {
        let old = before.session.scheduler.session();
        let next = after.session.scheduler.session();
        self.0.retain(|weak| {
            let Some(cell) = weak.upgrade() else {
                return false;
            };
            let mut binding = cell.borrow_mut();
            let Some(prior) = binding.location.take() else {
                return false;
            };
            if old.read_location(&prior).is_none() {
                return false;
            }
            if binding.entity.is_none() {
                let Some(target) = migration.retained_target(&binding.name) else {
                    return false;
                };
                binding.name = target.to_owned();
            }
            binding.location = next.location(binding.entity, &binding.name, &binding.path);
            binding.location.is_some()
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
        let location = self
            .bound
            .session
            .scheduler
            .session()
            .location(entity, name, path)
            .ok_or_else(|| Error::Failed(format!("无效的位置 {entity:?} → {name}.{path:?}")))?;
        let binding = Rc::new(RefCell::new(Binding {
            entity,
            name: name.into(),
            path: path.to_vec(),
            location: Some(location),
        }));
        self.handles.0.retain(|item| item.strong_count() != 0);
        self.handles.0.push(Rc::downgrade(&binding));
        Ok(Handle {
            owner: self.owner.clone(),
            binding,
        })
    }

    pub fn resolve(&self, handle: &Handle) -> Result<Value, Error> {
        if !Arc::ptr_eq(&self.owner, &handle.owner) {
            return Err(Error::Invalid);
        }
        let binding = handle.binding.borrow();
        let location = binding.location.as_ref().ok_or(Error::Stale)?;
        self.bound
            .session
            .scheduler
            .session()
            .read_location(location)
            .ok_or(Error::Stale)
    }
}
