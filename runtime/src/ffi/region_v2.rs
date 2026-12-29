//! C 边界只接收调用方拥有的数组和由本模块签发的句柄。
use super::*;
use std::{ffi::c_void, mem::MaybeUninit};

#[unsafe(no_mangle)]
pub extern "C" fn n3_v2_region_plan_new(world: &Fast) -> Box<RegionPlanV2> {
    Box::new(world.region_plan_v2())
}

#[unsafe(no_mangle)]
pub extern "C" fn n3_v2_region_plan_free(_plan: Option<Box<RegionPlanV2>>) {}

#[unsafe(no_mangle)]
pub extern "C" fn n3_v2_region_link_component(world: &Fast, plan: &mut RegionPlanV2, component: Id,
    out: &mut MaybeUninit<usize>) -> u32 {
    match world.link_region_component_v2(plan, component) {
        Ok(column) => { out.write(column); 0 }
        Err(err) => status(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v2_region_link_field(world: &Fast, plan: &mut RegionPlanV2,
    kind: u32, id: Id, path: *const Id, len: usize, out: &mut MaybeUninit<RegionFieldV2>) -> u32 {
    let kind = match kind { 1 => Kind::Resource(id), 2 => Kind::Component(id), _ => return 1 };
    // 非空路径由调用方在整个调用中保持可读；空路径可传空指针。
    let path = if len == 0 { &[] } else { unsafe { slice::from_raw_parts(path, len) } };
    match world.link_region_field_v2(plan, kind, path) {
        Ok(field) => { out.write(field); 0 }
        Err(err) => status(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v2_region_link_sum(world: &Fast, plan: &mut RegionPlanV2,
    kind: u32, id: Id, path: *const Id, len: usize, out: &mut MaybeUninit<RegionSumV2>) -> u32 {
    let kind = match kind { 1 => Kind::Resource(id), 2 => Kind::Component(id), _ => return 1 };
    // 路径遵守与定长字段链接相同的借用约定。
    let path = if len == 0 { &[] } else { unsafe { slice::from_raw_parts(path, len) } };
    match world.link_region_sum_v2(plan, kind, path) {
        Ok(sum) => { out.write(sum); 0 }
        Err(err) => status(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v2_region_link_array(world: &Fast, plan: &mut RegionPlanV2,
    resource: Id, path: *const Id, len: usize, out: &mut MaybeUninit<RegionArrayV2>) -> u32 {
    // 非空路径由调用方在整个调用中保持可读；空路径可传空指针。
    let path = if len == 0 { &[] } else { unsafe { slice::from_raw_parts(path, len) } };
    match world.link_region_array_v2(plan, resource, path) {
        Ok(array) => { out.write(array); 0 }
        Err(err) => status(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v2_region_array_element_extent(world: &Fast, plan: &RegionPlanV2,
    array: RegionArrayV2, path: *const Id, len: usize, offset: &mut MaybeUninit<usize>, width: &mut MaybeUninit<usize>) -> u32 {
    // 路径遵守数组链接的借用协议；两个输出分别由调用方独占。
    let path = if len == 0 { &[] } else { unsafe { slice::from_raw_parts(path, len) } };
    match world.region_array_element_extent_v2(plan, array, path) {
        Ok((at, cells)) => { offset.write(at); width.write(cells); 0 }
        Err(err) => status(err),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn n3_v2_with_region(world: &mut Fast, plan: &mut RegionPlanV2, cursor: Option<&mut Cursor>,
    budget: &mut u64, fuel: &mut u64, fault: &mut MaybeUninit<RegionFaultV2>, entry: RegionEntryV2, data: *mut c_void) -> u32 {
    let mut detail = RegionFaultV2::default();
    let result = world.with_region_v2(plan, cursor, budget, fuel, &mut detail, entry, data).unwrap_or_else(status);
    if result == REGION_V2_FAULT { fault.write(detail); }
    result
}

#[repr(transparent)]
#[derive(Default)]
pub struct RegionCursorSlotV2(Option<Cursor>);

type RegionHostV2 = extern "C" fn(&mut Fast, &mut RegionCursorSlotV2, &mut u64, &mut u64, &mut RegionFaultV2, u32,
    *mut c_void, *mut c_void) -> u32;

#[unsafe(no_mangle)]
pub extern "C" fn n3_v2_region_cursor_new() -> Box<RegionCursorSlotV2> {
    Box::default()
}

#[unsafe(no_mangle)]
pub extern "C" fn n3_v2_region_cursor_free(_slot: Option<Box<RegionCursorSlotV2>>) {}

#[unsafe(no_mangle)]
pub extern "C" fn n3_v2_region_cursor_set(world: &mut Fast, slot: &mut RegionCursorSlotV2, query: Option<&Query>) {
    slot.0 = query.map(|query| world.open(query));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v2_with_region_host(world: &mut Fast, plan: &mut RegionPlanV2,
    slot: &mut RegionCursorSlotV2, budget: &mut u64, fuel: &mut u64, fault: &mut MaybeUninit<RegionFaultV2>,
    entry: RegionEntryV2, data: *mut c_void, host: RegionHostV2, host_data: *mut c_void) -> u32 {
    let mut detail = RegionFaultV2::default();
    // C 调用方遵守头文件的同步借用协议；游标槽透明包装同一个 Option，不搬游标。
    let result = unsafe {
        world.with_region_v2_host(plan, &mut slot.0, budget, fuel, &mut detail, entry, data,
            |world, cursor, budget, fuel, fault, op, operands| {
                host(world, &mut *ptr::from_mut(cursor).cast::<RegionCursorSlotV2>(), budget, fuel, fault, op, operands, host_data)
            })
    }.unwrap_or_else(status);
    if result == REGION_V2_FAULT { fault.write(detail); }
    result
}

#[unsafe(no_mangle)]
pub extern "C" fn n3_v2_install_plan(world: &Fast, component: Id) -> Option<Box<InstallPlan>> {
    world.link_install(component).ok().map(Box::new)
}

#[unsafe(no_mangle)]
pub extern "C" fn n3_v2_install_plan_free(_plan: Option<Box<InstallPlan>>) {}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v2_install_words(world: &mut Fast, plan: &InstallPlan, born: u64,
    words: *const u64, len: usize, out: &mut MaybeUninit<NativeRoot>) -> u32 {
    if len != plan.width() { return 1; }
    // 输入字槽是调用方帧内已求值的记录字；不能别名世界或输出。
    let words = if len == 0 { &[] } else { unsafe { slice::from_raw_parts(words, len) } };
    match world.install_words(born, plan, words) {
        Ok(Root::Component(born, id, install)) => { out.write(NativeRoot { born, install, id, kind: 2 }); 0 }
        Ok(_) => unreachable!(),
        Err(err) => status(err),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn n3_v2_spawn(world: &mut Fast) -> u64 { world.spawn() }

#[unsafe(no_mangle)]
pub extern "C" fn n3_v2_destroy(world: &mut Fast, born: u64) -> u32 {
    world.destroy(born).map_or_else(status, |()| 0)
}

#[unsafe(no_mangle)]
pub extern "C" fn n3_v2_destroy_root(world: &mut Fast, root: NativeRoot) -> u32 {
    let Some(root @ Root::Component(..)) = root.root() else { return 1 };
    world.destroy_root(root).map_or_else(status, |()| 0)
}
