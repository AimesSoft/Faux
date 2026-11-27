use faux_runtime::*;
use std::{hint::black_box, time::Instant};

fn main() {
    let mut cost = [0u128; 8];
    let query = Query {
        required: vec![0],
        ..Default::default()
    };
    for turn in 0..6000 {
        let mut mark = Instant::now();
        let mut lap = |slot: usize| {
            let now = Instant::now();
            if turn >= 1000 {
                cost[slot] += (now - mark).as_nanos();
            }
            mark = now;
        };
        let mut world = Fast::default();
        world.declare(
            Kind::Component(0),
            &Declaration {
                base: Layout::Word,
                extensions: vec![],
            },
        );
        for index in 0..256 {
            let born = world.spawn();
            world.install(born, 0, &Value::Word(index)).unwrap();
        }
        lap(0);
        let mut cursor = world.open(&query);
        lap(1);
        let mut ids = [0; 256];
        for id in &mut ids {
            *id = world.next_born(&mut cursor).unwrap();
        }
        lap(2);
        let roots = ids.map(|id| world.component(id, 0).unwrap());
        lap(3);
        let values = roots.map(|root| world.root_data(root, None).unwrap().word(0));
        black_box(&values);
        lap(4);
        world.begin();
        for (root, value) in roots.into_iter().zip(values) {
            world.direct(root, None).unwrap().set_word(0, value + 1);
        }
        world.finish(false);
        lap(5);
        for _ in 0..256 {
            black_box(world.open(&query));
        }
        lap(6);
        for id in ids {
            world.destroy(id).unwrap();
        }
        drop(world);
        lap(7);
    }
    println!("{:?}", cost.map(|ns| ns as f64 / 5000. / 256.));
    let mut world = Fast::default();
    world.declare(
        Kind::Component(0),
        &Declaration {
            base: Layout::Record(vec![(0, Layout::Word), (1, Layout::Word)]),
            extensions: vec![],
        },
    );
    for index in 0..256 {
        let born = world.spawn();
        world
            .install(
                born,
                0,
                &Value::Record([(0, Value::Word(index)), (1, Value::Word(1))].into()),
            )
            .unwrap();
    }
    let frozen = world.open(&query);
    world.spawn();
    world.open(&query);
    for phase in [
        "frame",
        "open",
        "current",
        "recheck",
        "locate",
        "read",
        "write",
        "transaction",
    ] {
        let mut sum = 0u64;
        let start = Instant::now();
        for _ in 0..30000 {
            match phase {
                "frame" => {
                    world.begin();
                    world.finish(false)
                }
                "open" => {
                    black_box(world.open(&query));
                }
                "current" | "recheck" => {
                    let mut cursor = if phase == "current" {
                        world.open(&query)
                    } else {
                        frozen.clone()
                    };
                    while let Some(born) = world.next_born(&mut cursor) {
                        sum += born;
                    }
                }
                "locate" => world.visit_column(&query, 0, None, |born, row| {
                    black_box(row);
                    sum += born;
                }),
                "read" => world.visit_column(&query, 0, None, |_, row| {
                    sum += row.word(0) + row.word(1);
                }),
                _ => {
                    if phase == "transaction" {
                        world.begin();
                    }
                    world.update_column_word(&query, 0, None, 0, |_, row| {
                        let next = row.word(0) + row.word(1);
                        sum += next;
                        next
                    });
                    if phase == "transaction" {
                        world.finish(false);
                    }
                }
            }
        }
        black_box(sum);
        println!(
            "{phase} {}",
            start.elapsed().as_nanos() as f64 / 30000. / 256.
        );
    }
}
