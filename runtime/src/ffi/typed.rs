//! 固定布局的原生边界。所有句柄必须来自本接口，世界不并发访问。输入数组在调用内
//! 有效且不与输出重叠；长度零时允许空指针。失败返回位置故障且不写输出。
//! 链接时解析字段号序列；运行时位置由出生号、组件、安装号及字段计划组成。
//! 只把固定积的无标签格交给原生端。表项、变体和数组元素不能借用这条固定投影路径。
//! 读回调只读；写回调进入前已做屏障。回调不得重入世界、挂起或保存格地址。
//! 固定布局组件的格区和安装号列分别连续；结构改动和回滚可能撤掉整页。
//! 原生端应复用链接句柄，不应缓存格地址；页目录和撤销区不属于 C ABI。
//! 生成代码可把不透明世界指针跨整个区域传递，但不得按 Rust 布局解引用它。
//! 区域回调借用 n3.h 的版本化页描述符、脏位图与计量；首次字槽写入复制原页。
use super::*;
use std::ffi::c_void;

/// 独立链接的单页入口；两个计数均须独占且互不重叠。退出码原样传回。
#[unsafe(no_mangle)]
pub extern "C" fn n3_v1_with_region_page(world: &mut Fast, field: &FieldSpan, number: u64,
    budget: &mut u64, fuel: &mut u64, entry: RegionEntry, data: *mut c_void) -> u32 {
    world.with_region(&[(field, number)], budget, fuel, entry, data).unwrap_or_else(status)
}

/// C 调用方按入口槽序绑定多个字段，句柄持有布局，不持有行地址或世界借用。
pub struct RegionPlan(Vec<(FieldSpan, u64)>);
#[unsafe(no_mangle)]
pub extern "C" fn n3_v1_region_plan_new() -> Box<RegionPlan> { Box::new(RegionPlan(vec![])) }
#[unsafe(no_mangle)]
pub extern "C" fn n3_v1_region_plan_free(_plan: Box<RegionPlan>) {}
#[unsafe(no_mangle)]
pub extern "C" fn n3_v1_region_bind(plan: &mut RegionPlan, span: &FieldSpan, page: u64) {
    plan.0.push((span.clone(), page));
}
#[unsafe(no_mangle)]
pub extern "C" fn n3_v1_entity_slot(world: &Fast, born: u64, slot: &mut u32) -> u32 {
    match world.entity_slot(born) {
        Ok(key) => { *slot = key.slot; 0 }
        Err(fault) => status(fault),
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn n3_v1_with_region(world: &mut Fast, plan: &RegionPlan, budget: &mut u64,
    fuel: &mut u64, entry: RegionEntry, data: *mut c_void) -> u32 {
    let fields: Vec<_> = plan.0.iter().map(|(span, number)| (span, *number)).collect();
    world.with_region(&fields, budget, fuel, entry, data).unwrap_or_else(status)
}

/// 动态路径句柄在入口外创建，不能把句柄地址写入续体。源和目标不得别名。
/// 初始句柄无效；必须先绑定根。字段、变体、下标和整数键都保留完整的逻辑见证。
pub struct LogicalPlace(Option<Place>);
#[unsafe(no_mangle)]
pub extern "C" fn n3_v1_place_new() -> *mut LogicalPlace {
    Box::into_raw(Box::new(LogicalPlace(None)))
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_place_free(place: *mut LogicalPlace) {
    drop(unsafe { Box::from_raw(place) })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_bind_root(
    world: *const Fast,
    root: NativeRoot,
    out: *mut LogicalPlace,
) -> u32 {
    if root.kind > 2 {
        return 1;
    }
    let root = root.root();
    let world = unsafe { &*world };
    if let Err(err) = world.check_root(root) {
        return status(err);
    }
    let place = unsafe { &mut *out }
        .0
        .get_or_insert_with(|| Place { root, path: vec![] });
    place.root = root;
    place.path.clear();
    0
}
unsafe fn project(
    world: *const Fast,
    parent: *const LogicalPlace,
    step: Step,
    out: *mut LogicalPlace,
) -> u32 {
    let Some(parent) = &unsafe { &*parent }.0 else {
        return 1;
    };
    let output = &mut unsafe { &mut *out }.0;
    let world = unsafe { &*world };
    let result = match output {
        Some(existing) => world.project_into(parent, step, existing),
        None => world
            .project(parent, step)
            .map(|place| *output = Some(place)),
    };
    result.map_or_else(status, |()| 0)
}
macro_rules! projection {
    ($name:ident,$ty:ty,$step:expr) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(
            world: *const Fast,
            parent: *const LogicalPlace,
            key: $ty,
            out: *mut LogicalPlace,
        ) -> u32 {
            unsafe { project(world, parent, ($step)(key), out) }
        }
    };
}
projection!(n3_v1_project_field, u32, Step::Field);
projection!(n3_v1_project_case, u32, Step::Case);
projection!(n3_v1_project_index, i32, Step::Index);
projection!(n3_v1_project_key_i32, i32, |key: i32| Step::Key(key.into()));
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_place_load(
    world: *const Fast,
    place: *const LogicalPlace,
    out: *mut u64,
) -> u32 {
    let Some(place) = &unsafe { &*place }.0 else {
        return 1;
    };
    unsafe { output((&*world).load_place_word(place), out) }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_place_store(
    world: *mut Fast,
    place: *const LogicalPlace,
    word: u64,
) -> u32 {
    let Some(place) = &unsafe { &*place }.0 else {
        return 1;
    };
    unsafe { (&mut *world).store_place_word(place, word) }.map_or_else(status, |()| 0)
}

unsafe fn input<'a, T>(data: *const T, len: usize) -> &'a [T] {
    if len == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(data, len) }
    }
}
unsafe fn output<T>(result: Result<T>, out: *mut T) -> u32 {
    match result {
        Ok(value) => {
            unsafe { out.write(value) };
            0
        }
        Err(fault) => status(fault),
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_frame_schema(widths: *const u32, len: usize) -> *mut FrameSchema {
    FrameSchema::new(unsafe { input(widths, len) })
        .map_or(ptr::null_mut(), |schema| Box::into_raw(Box::new(schema)))
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_frame_schema_free(schema: *mut FrameSchema) {
    drop(unsafe { Box::from_raw(schema) })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_frame_open(world: *mut Fast, schema: *const FrameSchema) -> u64 {
    unsafe { (&mut *world).windows.open(&*schema) }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_frame_init(
    world: *mut Fast,
    id: u64,
    slot: u32,
    words: *const u64,
    len: usize,
    out: *mut FramePlace,
) -> u32 {
    unsafe { output((&mut *world).windows.init(id, slot, input(words, len)), out) }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_frame_load(
    world: *const Fast,
    place: FramePlace,
    out: *mut u64,
) -> u32 {
    unsafe { output((&*world).windows.read(place), out) }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_frame_store(world: *mut Fast, place: FramePlace, word: u64) -> u32 {
    unsafe { (&mut *world).windows.write(place, word) }.map_or_else(status, |()| 0)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_frame_close(world: *mut Fast, id: u64) -> u32 {
    unsafe { (&mut *world).windows.close(id) }.map_or_else(status, |()| 0)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_component(
    world: *const Fast,
    born: u64,
    id: Id,
    out: *mut NativeRoot,
) -> u32 {
    let root = unsafe { &*world }.component(born, id).map(|root| {
        let Root::Component(_, _, install) = root else {
            unreachable!()
        };
        NativeRoot {
            born,
            install,
            id,
            kind: 2,
        }
    });
    unsafe { output(root, out) }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_link_field(
    world: *const Fast,
    id: Id,
    path: *const Id,
    len: usize,
    out: *mut *mut FieldSpan,
) -> u32 {
    unsafe {
        output(
            (&*world)
                .link_field_span(id, input(path, len))
                .map(|span| Box::into_raw(Box::new(span))),
            out,
        )
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_field_free(span: *mut FieldSpan) {
    drop(unsafe { Box::from_raw(span) })
}
fn component(root: NativeRoot) -> Result<Root> {
    if root.kind != 2 {
        return Err(Fault::InvalidLocation);
    }
    Ok(Root::Component(root.born, root.id, root.install))
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_load_word(
    world: *const Fast,
    root: NativeRoot,
    span: *const FieldSpan,
    out: *mut u64,
) -> u32 {
    let value = component(root)
        .and_then(|root| unsafe { (&*world).row_words(root, &*span) })
        .and_then(|words| match words {
            [word] => Ok(*word),
            _ => Err(Fault::InvalidLocation),
        });
    unsafe { output(value, out) }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_store_word(
    world: *mut Fast,
    root: NativeRoot,
    span: *const FieldSpan,
    word: u64,
) -> u32 {
    if unsafe { &*span }.width() != 1 {
        return 1;
    }
    component(root)
        .and_then(|root| unsafe { (&mut *world).row_words_mut(root, &*span) })
        .map_or_else(status, |words| {
            words[0] = word;
            0
        })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_with_row_read(
    world: *const Fast,
    root: NativeRoot,
    span: *const FieldSpan,
    context: *mut c_void,
    callback: unsafe extern "C" fn(*mut c_void, *const u64, usize),
) -> u32 {
    component(root)
        .and_then(|root| unsafe { (&*world).row_words(root, &*span) })
        .map_or_else(status, |words| {
            unsafe { callback(context, words.as_ptr(), words.len()) };
            0
        })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_with_row_write(
    world: *mut Fast,
    root: NativeRoot,
    span: *const FieldSpan,
    context: *mut c_void,
    callback: unsafe extern "C" fn(*mut c_void, *mut u64, usize),
) -> u32 {
    component(root)
        .and_then(|root| unsafe { (&mut *world).row_words_mut(root, &*span) })
        .map_or_else(status, |words| {
            unsafe { callback(context, words.as_mut_ptr(), words.len()) };
            0
        })
}
