//! 拆分通用组件写：同一批行分别用逻辑根和已绑定根，比较页型、区域登记和事务状态。
//! 链接、绑定、区域首次进入都不计时；逐帧首次写计入备份及提交，不把差值当单次指令成本。
use faux_runtime::{Declaration, Fast, Kind, Layout, RegionContextV2, RegionFaultV2, Value};
use std::{ffi::c_void, hint::black_box, ptr, time::Instant};

const ROWS: usize = 256;
const PASSES: usize = 8192;

extern "C" fn empty_region(_: *const RegionContextV2, _: *mut c_void) -> u32 { 0 }

fn measure<R: Copy>(world: &mut Fast, roots: &[R; ROWS], write: impl Fn(&mut Fast, R, u64)) -> [f64; 3] {
    let writes = |world: &mut Fast, pass| {
        for &root in black_box(roots) {
            write(world, root, black_box(pass as u64));
        }
    };
    let elapsed = |start: Instant| start.elapsed().as_nanos() as f64 / (ROWS * PASSES) as f64;
    writes(world, 0);
    let start = Instant::now();
    for pass in 0..PASSES { writes(world, pass); }
    let plain = elapsed(start);

    world.begin();
    writes(world, 0);
    let start = Instant::now();
    for pass in 0..PASSES { writes(world, pass); }
    let dirty = elapsed(start);
    world.finish(false);

    let start = Instant::now();
    for pass in 0..PASSES { world.begin(); writes(world, pass); world.finish(false); }
    [plain, dirty, elapsed(start)]
}

fn sample(indirect: bool, registered: bool, bound_first: bool) {
    let tail = if indirect { Layout::Array(Box::new(Layout::Word)) } else { Layout::Word };
    let value = if indirect { Value::Array(Vec::new()) } else { Value::Word(0) };
    let mut world = Fast::default();
    let kind = Kind::Component(0);
    world.declare(kind, &Declaration {
        base: Layout::Record(vec![(0, Layout::Word), (1, tail)]), extensions: vec![],
    });
    let record = Value::Record([(0, Value::Word(0)), (1, value)].into());
    let column = world.link_component_column(0).unwrap();
    let pairs: [_; ROWS] = std::array::from_fn(|_| {
        let born = world.spawn();
        let root = world.install(born, 0, &record).unwrap();
        (root, world.bind_component(born, &column).unwrap())
    });
    let roots = pairs.map(|(root, _)| root);
    let bound = pairs.map(|(_, bound)| bound);
    let span = world.link_component_word(0, &[0]).unwrap();
    if registered {
        let mut plan = world.region_plan_v2();
        world.link_region_field_v2(&mut plan, kind, &[0]).unwrap();
        let (mut budget, mut fuel, mut fault) = (0, 0, RegionFaultV2::default());
        assert_eq!(world.with_region_v2(&mut plan, None, &mut budget, &mut fuel, &mut fault,
            empty_region, ptr::null_mut()), Ok(0));
    }
    let logical = |world: &mut Fast| measure(world, &roots, |world, root, word| {
        world.row_words_mut(root, &span).unwrap()[0] = word;
    });
    let linked = |world: &mut Fast| measure(world, &bound, |world, root, word| {
        world.bound_row_words_mut(root, &span).unwrap()[0] = word;
    });
    let (logical, linked) = if bound_first {
        let linked = linked(&mut world);
        (logical(&mut world), linked)
    } else {
        (logical(&mut world), linked(&mut world))
    };
    assert_eq!(world.row_words(roots[0], &span).unwrap(), &[(PASSES - 1) as u64]);
    for (root, [plain, dirty, first]) in [("逻辑根", logical), ("绑定根", linked)] {
        let page = if indirect { "间接页" } else { "定长页" };
        let region = if registered { "已登记" } else { "未登记" };
        println!("{page} {region} {root} {plain:.3} {dirty:.3} {first:.3}");
    }
}

fn main() {
    println!("页型 区域 根类型 无事务 已备份 逐帧首次写（ns/次）");
    let cases = [(false, false), (false, true), (true, false), (true, true)];
    for round in 0..8 {
        for index in 0..cases.len() {
            let (indirect, registered) = cases[if round % 2 == 0 { index } else { cases.len() - 1 - index }];
            sample(indirect, registered, round % 2 != 0);
        }
    }
}
