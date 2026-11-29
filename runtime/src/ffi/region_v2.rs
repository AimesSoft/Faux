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
pub extern "C" fn n3_v2_with_region(world: &mut Fast, plan: &mut RegionPlanV2, cursor: Option<&mut Cursor>,
    budget: &mut u64, fuel: &mut u64, fault: &mut MaybeUninit<RegionFaultV2>, entry: RegionEntryV2, data: *mut c_void) -> u32 {
    let mut detail = RegionFaultV2::default();
    let result = world.with_region_v2(plan, cursor, budget, fuel, &mut detail, entry, data).unwrap_or_else(status);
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
    if root.kind != 2 { return 1; }
    world.destroy_root(root.root()).map_or_else(status, |()| 0)
}
