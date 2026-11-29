//! 同一组定长记录按安装、列更新、销毁分别计时，事务始终打开。
use faux_runtime::{Declaration, Fast, Kind, Layout, Query, Root, Value};
use std::{hint::black_box, time::Instant};

const ROWS: usize = 256;
const PASSES: usize = 1024;

fn measure(linked: bool) -> [f64; 3] {
    let mut world = Fast::default();
    world.declare(Kind::Component(0), &Declaration {
        base: Layout::Record(vec![(0, Layout::Word), (1, Layout::Record(vec![(2, Layout::Word), (3, Layout::Word)]))]),
        extensions: vec![],
    });
    let plan = world.link_install(0).unwrap();
    let write = world.link_field_span(0, &[1, 2]).unwrap();
    let read = world.link_field_span(0, &[1, 3]).unwrap();
    let query = Query { required: vec![0], ..Default::default() };
    let value = Value::Record([(0, Value::Word(0)), (1, Value::Record([
        (2, Value::Word(1)), (3, Value::Word(2)),
    ].into()))].into());
    let words = [0, 1, 2];
    let mut costs = [0; 3];
    for _ in 0..PASSES {
        world.begin();
        let born: [u64; ROWS] = std::array::from_fn(|_| world.spawn());
        let start = Instant::now();
        let roots = if linked {
            born.map(|id| world.install_words(id, &plan, black_box(&words)).unwrap())
        } else {
            born.map(|id| world.install(id, 0, black_box(&value)).unwrap())
        };
        costs[0] += start.elapsed().as_nanos();
        world.open(&query);
        let start = Instant::now();
        assert!(world.visit_flat_update_pages(&query, &write, &read, |words, mut mask, stride, to, from| {
            while mask != 0 {
                let row = mask.trailing_zeros() as usize * stride;
                mask &= mask - 1;
                words[row + to] += words[row + from];
            }
            true
        }));
        costs[1] += start.elapsed().as_nanos();
        let start = Instant::now();
        if linked {
            for &root in black_box(&roots) { world.destroy_root(root).unwrap(); }
        } else {
            for &root in black_box(&roots) {
                let Root::Component(id, component, _) = root else { unreachable!() };
                assert_eq!(world.component(id, component), Ok(root));
                world.destroy(id).unwrap();
            }
        }
        costs[2] += start.elapsed().as_nanos();
        world.finish(true);
    }
    costs.map(|time| time as f64 / (ROWS * PASSES) as f64)
}

fn main() {
    black_box(measure(false));
    black_box(measure(true));
    println!("路径 安装 列更新 销毁（ns/行，不含出生、查询准备和回滚）");
    for turn in 0..10 {
        for linked in [turn % 2 != 0, turn % 2 == 0] {
            let label = if linked { "计划" } else { "常规" };
            let [install, update, destroy] = measure(linked);
            println!("{label} {install:.3} {update:.3} {destroy:.3}");
        }
    }
}
