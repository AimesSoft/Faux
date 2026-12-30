//! 宿主可跨线程传递的逻辑位置。会话地址、运行时键和组件列只留在原线程。
use super::MixedSession;
use faux_exec::{abi::Layout, model::Projection};
use faux_runtime::{Place, Root, Step, Witness};
use serde_json::Value;
use std::sync::Arc;

pub struct MixedLocation {
    world: Arc<()>,
    entity: Option<u64>,
    name: String,
    path: Vec<Projection>,
    root: Root,
    witnesses: Vec<Witness>,
}

impl MixedLocation {
    pub fn entity(&self) -> Option<u64> {
        self.entity
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn path(&self) -> &[Projection] {
        &self.path
    }
}

impl MixedSession<'_> {
    /// entity 为逻辑出生号，None 表示模块持久根。不可越过记录、分支和容器的实际布局。
    pub fn location(
        &self,
        entity: Option<u64>,
        name: &str,
        path: &[Projection],
    ) -> Option<MixedLocation> {
        let (place, _) = self.project_location(entity, name, path)?;
        Some(MixedLocation {
            world: self.driver.world_id().clone(),
            entity,
            name: name.to_owned(),
            path: path.to_vec(),
            root: place.root,
            witnesses: place.path.into_iter().map(|(_, stamp)| stamp).collect(),
        })
    }

    fn project_location(
        &self,
        entity: Option<u64>,
        name: &str,
        path: &[Projection],
    ) -> Option<(Place, &str)> {
        let cfg = &self.driver.code.cfg;
        let world = &self.driver.world;
        let ids = world.runtime_ids();
        let (mut place, mut layout) = match entity {
            Some(id) => (
                world.entity_place(id, ids.components.resolve(name)?).ok()?,
                cfg.components.get(name)?,
            ),
            None => (
                world
                    .native_read()
                    .place(Root::Resource(ids.resources.resolve(name)?))
                    .ok()?,
                &cfg.resources.get(name)?.0,
            ),
        };
        for projection in path {
            let (step, child) = match (projection, cfg.layouts.get(layout)?) {
                (Projection::Field(field), Layout::Record(fields)) => {
                    (Step::Field(ids.fields.resolve(field)?), fields.get(field)?)
                }
                (Projection::Case(case), Layout::Sum(arms)) => {
                    (Step::Case(ids.variants.resolve(case)?), arms.get(case)?)
                }
                (Projection::Index(index), Layout::Array(item) | Layout::FixedArray(item, _)) => {
                    (Step::Index(*index), item)
                }
                (Projection::Key(key), Layout::Map(key_type, item)) => {
                    let value = cfg.keys().parse(key_type, key)?;
                    (
                        Step::Key(crate::key::store(cfg.keys(), ids, key_type, &value)),
                        item,
                    )
                }
                _ => return None,
            };
            place = world.native_read().project(&place, step).ok()?;
            layout = child;
        }
        Some((place, layout))
    }

    fn checked_location(&self, location: &MixedLocation) -> Option<(Place, &str)> {
        if !Arc::ptr_eq(self.driver.world_id(), &location.world) {
            return None;
        }
        let (place, layout) =
            self.project_location(location.entity, &location.name, &location.path)?;
        if place.root != location.root || place.path.iter().map(|(_, w)| w).ne(&location.witnesses)
        {
            return None;
        }
        Some((place, layout))
    }

    pub fn valid_location(&self, location: &MixedLocation) -> bool {
        self.checked_location(location).is_some()
    }

    pub fn read_location(&self, location: &MixedLocation) -> Option<Value> {
        let (place, layout) = self.checked_location(location)?;
        let world = &self.driver.world;
        let value = world.native_read().read(&place).ok()?;
        Some(world.unpack_value(&value, &self.driver.code.cfg, layout))
    }
}
