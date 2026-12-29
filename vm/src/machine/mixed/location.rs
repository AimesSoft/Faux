//! 宿主活动位置只保存当前会话的位置见证，读取时总是向当前物理世界复核。
use super::MixedSession;
use faux_exec::{abi::Layout, model::Projection};
use faux_runtime::{Place, Root, Step};
use serde_json::Value;
use std::rc::Rc;

pub struct MixedLocation {
    session: Rc<()>,
    place: Place,
    layout: String,
}

impl MixedSession<'_> {
    /// entity 为逻辑出生号，None 表示模块持久根。不可越过记录、分支和容器的实际布局。
    pub fn location(
        &self,
        entity: Option<u64>,
        name: &str,
        path: &[Projection],
    ) -> Option<MixedLocation> {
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
        Some(MixedLocation {
            session: self.identity.clone(),
            place,
            layout: layout.clone(),
        })
    }

    pub fn read_location(&self, location: &MixedLocation) -> Option<Value> {
        if !Rc::ptr_eq(&self.identity, &location.session) {
            return None;
        }
        let world = &self.driver.world;
        let value = world.native_read().read(&location.place).ok()?;
        Some(world.unpack_value(&value, &self.driver.code.cfg, &location.layout))
    }
}
