use faux_runtime::{Declaration, Fast, Kind, Layout, Query, Root, Value};
use std::{hint::black_box, time::Instant};

const ROWS: usize = 256;
const PASSES: usize = 2048;

fn measure() -> [f64; 5] {
    let mut world = Fast::default();
    world.declare(Kind::Component(0), &Declaration {
        base: Layout::Record(vec![(0, Layout::Word), (1, Layout::Word)]),
        extensions: vec![],
    });
    let roots: [Root; ROWS] = std::array::from_fn(|row| {
        let entity = world.spawn();
        world.install(entity, 0, &Value::Record([
            (0, Value::Word(row as u64)), (1, Value::Word(1)),
        ].into())).unwrap()
    });
    let span = world.link_field_span(0, &[0]).unwrap();
    let query = Query { required: vec![0], ..Default::default() };
    let frozen = world.open(&query);
    let mut costs = [0; 5];
    let start = Instant::now();
    let mut sum = 0u64;
    for _ in 0..PASSES {
        for &root in black_box(&roots) {
            sum = sum.wrapping_add(world.row_words(root, &span).unwrap()[0]);
        }
    }
    black_box(sum);
    costs[0] = start.elapsed().as_nanos();

    let start = Instant::now();
    for pass in 0..PASSES {
        world.begin();
        for &root in black_box(&roots) {
            world.row_words_mut(root, &span).unwrap()[0] = black_box(pass as u64);
        }
        world.finish(false);
    }
    costs[1] = start.elapsed().as_nanos();

    let start = Instant::now();
    let mut sum = 0u64;
    for _ in 0..PASSES {
        let mut cursor = frozen.clone();
        while let Some(entity) = world.next_born(&mut cursor) {
            sum = sum.wrapping_add(entity);
        }
    }
    assert_eq!(black_box(sum), (1..=ROWS as u64).sum::<u64>() * PASSES as u64);
    costs[2] = start.elapsed().as_nanos();

    let mut entities = [0; ROWS];
    let mut structure = Fast::default();
    for _ in 0..PASSES {
        structure.begin();
        let start = Instant::now();
        for entity in &mut entities {
            *entity = structure.spawn();
        }
        black_box(&entities);
        costs[3] += start.elapsed().as_nanos();
        let start = Instant::now();
        for &entity in &entities {
            structure.destroy(entity).unwrap();
        }
        costs[4] += start.elapsed().as_nanos();
        structure.finish(false);
    }
    costs.map(|time| time as f64 / (PASSES * ROWS) as f64)
}

fn main() {
    black_box(measure());
    println!("读取 写入 查询 出生 销毁（ns/次）");
    for _ in 0..5 {
        let [read, write, query, spawn, destroy] = measure();
        println!("{read:.3} {write:.3} {query:.3} {spawn:.3} {destroy:.3}");
    }
}
