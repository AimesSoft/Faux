use super::*;
use faux_runtime::{Kind, RegionContextV2, RegionFaultV2, RegionFieldV2, RegionPlanV2, Root};
use std::rc::Rc;

const REGION_ENTER: u32 = 23;

#[repr(C)]
struct Run {
    context: *mut Context,
    frame: *mut u64,
    fields: *const RegionFieldV2,
    cursor: u64,
    status: u32,
}

unsafe extern "C" {
    safe fn faux_portable_region_enter(context: *const RegionContextV2, data: *mut c_void) -> u32;
    fn faux_portable_region_probe(context: &mut Context, frame: *mut u64, fields: *const RegionFieldV2) -> u32;
}

/// 一次会话内复用的资源字段计划，必须使用同一组世界绑定处理其余出口。
pub struct ResourceRegion<'image> {
    image: &'image Image,
    plan: RegionPlanV2,
    fields: Vec<RegionFieldV2>,
    identity: Rc<()>,
}

impl Image {
    /// 绑定普通资源的单层标量字段。其余位置仍按已链接的宿主出口执行。
    pub fn bind_resource_region(&self, world: &Fast, bindings: &Bindings) -> Option<ResourceRegion<'_>> {
        let mut plan = world.region_plan_v2();
        let fields: Vec<_> = self.region_fields.iter().map(|(name, field, component)| {
            let mut linked = || {
                let kind = if *component {
                    Kind::Component(*bindings.components.get(name)?)
                } else {
                    let Place { root: Root::Resource(resource), path } = bindings.resources.get(name)? else { return None };
                    if !path.is_empty() { return None }
                    Kind::Resource(*resource)
                };
                let field = match field { Some(field) => Some(*bindings.fields.get(field)?), None => None };
                world.link_region_field_v2(&mut plan, kind, field.as_slice()).ok()
                    .filter(|field| field.width == 1)
            };
            linked().unwrap_or(RegionFieldV2 { column: 0, root_column: 0, offset: 0, width: 0, kind: 0 })
        }).collect();
        (self.region_queries || fields.iter().any(|field| field.kind != 0))
            .then(|| ResourceRegion { image: self, plan, fields, identity: Rc::new(()) })
    }
}

impl Activation<'_> {
    /// 在同一借用中执行连续处理段；运行时在区域内备份干净页。
    pub fn run_words_in_region(&mut self, world: &mut Fast, region: &mut ResourceRegion<'_>,
        meter: &mut Meter, coordinates: Coordinates) -> Result<Exit<u64, HostPc>, HostError>
    {
        if !matches!(self.state, State::Ready) || !std::ptr::eq(self.image, region.image) { return Err(HostError::State) }
        if self.image.result_words.is_some() || self.image.return_layout() == Some(&Layout::Text) { return Err(HostError::ValueLayout) }
        match &self.region_identity {
            Some(identity) if !Rc::ptr_eq(identity, &region.identity) => return Err(HostError::State),
            Some(_) => (),
            None => self.region_identity = Some(region.identity.clone()),
        }
        loop {
            let mut context = self.context(meter);
            let frame = self.frame.as_mut_ptr();
            let fields = region.fields.as_ptr();
            let mut status = unsafe { faux_portable_region_probe(&mut context, frame, fields) };
            while status == REGION_ENTER {
                let cursor_key = context.result;
                let cursor = if cursor_key == 0 { None } else {
                    let QueryCursor::Single(cursor) = self.cursors.get_mut(&((cursor_key - 1) as usize)).unwrap() else { unreachable!() };
                    Some(cursor)
                };
                let (mut budget, mut fuel) = (context.budget, context.fuel);
                let mut run = Run { context: &mut context, frame, fields, cursor: cursor_key, status: 0 };
                let mut fault = RegionFaultV2::default();
                if world.with_region_v2(&mut region.plan, cursor, &mut budget, &mut fuel, &mut fault,
                    faux_portable_region_enter, (&mut run as *mut Run).cast()).is_err()
                {
                    *meter = Meter { budget: context.budget, fuel: context.fuel };
                    self.state = State::Finished;
                    return Err(HostError::State);
                }
                status = run.status;
            }
            if let Some(exit) = self.finish_enter(context, status, meter, coordinates, |_, pc| HostPc(pc)) {
                return Ok(exit);
            }
        }
    }
}
