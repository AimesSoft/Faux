//! 对照：同一组有效见证，拆分事务分支、逐帧备份及空提交的代价。
use faux_runtime::{Declaration, Fast, Kind, Layout, Value};
use std::{hint::black_box, time::Instant};

fn main() {
    const ROWS: usize = 256;
    const PASSES: usize = 8192;
    let mut world = Fast::default();
    world.declare(Kind::Component(0), &Declaration {
        base: Layout::Record(vec![(0, Layout::Word), (1, Layout::Word)]), extensions: vec![],
    });
    let value = Value::Record([(0, Value::Word(0)), (1, Value::Word(1))].into());
    let roots: Vec<_> = (0..ROWS).map(|_| {
        let born = world.spawn();
        world.install(born, 0, &value).unwrap()
    }).collect();
    let span = world.link_field_span(0, &[0]).unwrap();
    let writes = |world: &mut Fast, pass| {
        for &root in black_box(&roots) {
            world.row_words_mut(root, &span).unwrap()[0] = black_box(pass as u64);
        }
    };
    println!("无事务 已备份 逐帧首次写 空帧摊销（ns/次）");
    for _ in 0..5 {
        let elapsed = |start: Instant| start.elapsed().as_nanos() as f64 / (ROWS * PASSES) as f64;
        let start = Instant::now();
        for pass in 0..PASSES { writes(&mut world, pass); }
        let plain = elapsed(start);
        world.begin();
        writes(&mut world, 0);
        let start = Instant::now();
        for pass in 0..PASSES { writes(&mut world, pass); }
        let dirty = elapsed(start);
        world.finish(false);
        let start = Instant::now();
        for pass in 0..PASSES { world.begin(); writes(&mut world, pass); world.finish(false); }
        let first = elapsed(start);
        let start = Instant::now();
        for _ in 0..PASSES { world.begin(); world.finish(false); }
        println!("{plain:.3} {dirty:.3} {first:.3} {:.3}", elapsed(start));
    }
}
