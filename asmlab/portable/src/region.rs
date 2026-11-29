use super::*;
use faux_runtime::{Kind, RegionArrayV2, RegionContextV2, RegionFaultV2, RegionFieldV2, RegionPlanV2, Root};
use std::rc::Rc;

const REGION_ENTER: u32 = 23;
const FLOAT_BITS: u32 = 21;

#[repr(C)]
struct Run {
    context: *mut Context,
    frame: *mut u64,
    fields: *const RegionFieldV2,
    arrays: *const RegionArrayV2,
    cursor: u64,
    status: u32,
}

unsafe extern "C" {
    safe fn faux_portable_region_enter(context: *const RegionContextV2, data: *mut c_void) -> u32;
    safe fn faux_portable_region_hosted(context: *const RegionContextV2, data: *mut c_void) -> u32;
    fn faux_portable_region_probe(context: &mut Context, frame: *mut u64, fields: *const RegionFieldV2, arrays: *const RegionArrayV2) -> u32;
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct ArrayShape {
    pub resource: String,
    pub field: String,
    pub fields: Vec<(String, faux_runtime::Scalar)>,
}

/// 一次会话内复用的资源字段计划，必须使用同一组世界绑定处理其余出口。
pub struct ResourceRegion<'image> {
    image: &'image Image,
    plan: RegionPlanV2,
    fields: Vec<RegionFieldV2>,
    arrays: Vec<RegionArrayV2>,
    identity: Rc<()>,
}

impl Image {
    /// 绑定普通资源的单层标量字段。其余位置仍按已链接的宿主出口执行。
    pub fn bind_resource_region(&self, world: &Fast, bindings: &Bindings) -> Option<ResourceRegion<'_>> {
        let mut plan = world.region_plan_v2();
        let fields: Vec<_> = self.region_fields.iter().map(|(name, field, component, width)| {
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
                    .filter(|linked| linked.width == *width)
            };
            linked().unwrap_or(RegionFieldV2 { column: 0, root_column: 0, offset: 0, width: 0, kind: 0 })
        }).collect();
        let arrays: Vec<_> = self.region_arrays.iter().map(|shape| {
            let mut link = || {
                let Place { root: Root::Resource(resource), path } = bindings.resources.get(&shape.resource)? else { return None; };
                if !path.is_empty() { return None; }
                let field = *bindings.fields.get(&shape.field)?;
                let element = Place { root: Root::Resource(*resource), path: vec![(Step::Field(field), (0, 0)), (Step::Index(0), (0, 0))] };
                let fields = shape.fields.iter().map(|(field, scalar)| Some((*bindings.fields.get(field)?, *scalar)))
                    .collect::<Option<Vec<_>>>()?;
                let layout = |typed| faux_runtime::Layout::Record(fields.iter().map(|&(field, scalar)|
                    (field, if typed { faux_runtime::Layout::Scalar(scalar) } else { faux_runtime::Layout::Word })).collect());
                if world.check_place_shape(&element, &layout(true).compile()).is_err()
                    && world.check_place_shape(&element, &layout(false).compile()).is_err() { return None; }
                let array = world.link_region_array_v2(&mut plan, *resource, &[field]).ok()?;
                if array.width != fields.len() || fields.iter().enumerate().any(|(offset, &(field, _))|
                    world.region_array_element_extent_v2(&plan, array, &[field]) != Ok((offset, 1))) { return None; }
                Some(array)
            };
            link().unwrap_or(RegionArrayV2 { index: 0, root_column: 0, column: 0, width: 0 })
        }).collect();
        (self.region_queries || fields.iter().any(|field| field.kind != 0) || arrays.iter().any(|array| array.width != 0))
            .then(|| ResourceRegion { image: self, plan, fields, arrays, identity: Rc::new(()) })
    }
}

impl Activation<'_> {
    /// 一次同步区域入口。只服务由库拥有的世界操作；其余出口交回调用方。
    /// `bindings` 必须与建立 `region` 时属于同一会话。
    pub fn run_words_in_hosted_region(&mut self, world: &mut Fast, region: &mut ResourceRegion<'_>,
        bindings: &Bindings, meter: &mut Meter, coordinates: Coordinates) -> Result<Exit<u64, HostPc>, HostError>
    {
        self.check_region(region)?;
        let mut context = self.context(meter);
        let mut run = Run { context: &mut context, frame: self.frame.as_mut_ptr(),
            fields: region.fields.as_ptr(), arrays: region.arrays.as_ptr(), cursor: 0, status: 0 };
        let mut cursor = None;
        let mut fault = RegionFaultV2::default();
        let mut stopped = None;
        let result = unsafe { world.with_region_v2_host(&mut region.plan, &mut cursor,
            &mut meter.budget, &mut meter.fuel, &mut fault, faux_portable_region_hosted,
            (&raw mut run).cast(), |world, active, _, _, _, operation, operands| {
                let run = &mut *operands.cast::<Run>();
                let context = &mut *run.context;
                if operation == REGION_ENTER {
                    self.restore_region_cursor(run.cursor, active);
                    run.cursor = context.result;
                    let QueryCursor::Single(next) = self.cursors.remove(&((run.cursor - 1) as usize)).unwrap() else { unreachable!() };
                    *active = Some(next);
                    return 0;
                }
                if operation == FLOAT_BITS {
                    self.pc = context.pc;
                    self.offset = context.offset;
                    self.depth = context.depth;
                    if let Err(kind) = self.float_bits() {
                        stopped = Some(Ok(Exit::Fault(self.fault(kind, coordinates))));
                        return 1;
                    }
                    context.pc = self.pc;
                    return 0;
                }
                let host = self.image.hosts[context.pc as usize].as_ref().unwrap();
                if matches!(host, Host::Builtin { .. } | Host::Float(_) | Host::Destroy(_)) { return 1; }
                if matches!(host, Host::OpenQuery { .. } | Host::AdvanceEntity { .. } | Host::AdvanceQuery { .. }) {
                    self.restore_region_cursor(run.cursor, active);
                    run.cursor = 0;
                }
                self.pc = context.pc;
                self.offset = context.offset;
                self.depth = context.depth;
                self.state = State::Host;
                match self.service_world(world, bindings, coordinates) {
                    Ok(Ok(())) => {
                        context.pc = self.pc;
                        run.frame = self.frame.as_mut_ptr();
                        0
                    }
                    Ok(Err(fault)) => { stopped = Some(Ok(Exit::Fault(fault))); 1 }
                    Err(error) => { stopped = Some(Err(error)); 1 }
                }
            }) };
        self.restore_region_cursor(run.cursor, &mut cursor);
        if let Some(exit) = stopped {
            self.state = State::Finished;
            return exit;
        }
        result.map_err(|_| HostError::State)?;
        Ok(self.finish_enter(context, run.status, meter, coordinates, |_, pc| HostPc(pc)).unwrap())
    }

    fn restore_region_cursor(&mut self, key: u64, active: &mut Option<faux_runtime::Cursor>) {
        if let Some(cursor) = active.take() {
            self.cursors.insert((key - 1) as usize, QueryCursor::Single(cursor));
        }
    }

    /// 在同一借用中执行连续处理段；运行时在区域内备份干净页。
    pub fn run_words_in_region(&mut self, world: &mut Fast, region: &mut ResourceRegion<'_>,
        meter: &mut Meter, coordinates: Coordinates) -> Result<Exit<u64, HostPc>, HostError>
    {
        self.check_region(region)?;
        loop {
            let mut context = self.context(meter);
            let frame = self.frame.as_mut_ptr();
            let fields = region.fields.as_ptr();
            let arrays = region.arrays.as_ptr();
            let mut status = unsafe { faux_portable_region_probe(&mut context, frame, fields, arrays) };
            while status == REGION_ENTER {
                let cursor_key = context.result;
                let cursor = if cursor_key == 0 { None } else {
                    let QueryCursor::Single(cursor) = self.cursors.get_mut(&((cursor_key - 1) as usize)).unwrap() else { unreachable!() };
                    Some(cursor)
                };
                let (mut budget, mut fuel) = (context.budget, context.fuel);
                let mut run = Run { context: &mut context, frame, fields, arrays, cursor: cursor_key, status: 0 };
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

    fn check_region(&mut self, region: &ResourceRegion<'_>) -> Result<(), HostError> {
        if !matches!(self.state, State::Ready) || !std::ptr::eq(self.image, region.image) { return Err(HostError::State) }
        if self.image.result_words.is_some() || self.image.return_layout() == Some(&Layout::Text) { return Err(HostError::ValueLayout) }
        match &self.region_identity {
            Some(identity) if !Rc::ptr_eq(identity, &region.identity) => return Err(HostError::State),
            Some(_) => (),
            None => self.region_identity = Some(region.identity.clone()),
        }
        Ok(())
    }
}
