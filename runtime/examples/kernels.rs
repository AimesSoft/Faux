use faux_runtime::*;
use std::{hint::black_box, time::Instant};
fn point(left: u64, right: u64) -> Value {
    Value::Record([(0, Value::Word(left)), (1, Value::Word(right))].into())
}
fn main() {
    let mut args = std::env::args().skip(1);
    let name = args.next().unwrap();
    let count: usize = args.next().unwrap().parse().unwrap();
    let motion = Layout::Record(vec![(0, Layout::Word), (1, Layout::Word)]);
    let shape = motion.compile();
    let array = Layout::Array(Box::new(Layout::Word)).compile();
    let map = Layout::Map(Box::new(Layout::Word)).compile();
    let query = Query {
        required: vec![0],
        ..Default::default()
    };
    let mut world = Fast::default();
    world.declare(
        Kind::Component(0),
        &Declaration {
            base: motion,
            extensions: vec![],
        },
    );
    if name == "steady" {
        for index in 0..64 {
            let born = world.spawn();
            world.install(born, 0, &point(index, 1)).unwrap();
        }
    }
    let mut hits = Packed::make(&map, &Value::Map(Default::default()), &mut 0);
    if matches!(name.as_str(), "hits" | "numbers") {
        let mut stamp = 0;
        for index in 0..128 {
            let key = index * 37 + 1000;
            hits.edit(
                &[],
                &Edit::Put(
                    if name == "hits" {
                        Key::Int(key)
                    } else {
                        Key::unsigned(key as u64)
                    },
                    Value::Word(index as u64),
                ),
                &mut stamp,
            )
            .unwrap();
        }
    }
    let mut batch = |count: usize| {
        let mut checksum = 0;
        for turn in 0..count {
            let seed = black_box(turn as u64 % 17 + 1);
            let mut total = 0;
            let mut clock = 0;
            match name.as_str() {
                "fields" => {
                    let mut packed = Packed::make(&shape, &point(seed, 1), &mut clock);
                    for index in 0..512 {
                        packed.set_word(0, (packed.word(0) + packed.word(1)) % 1009);
                        packed.set_word(1, (packed.word(0) + index) % 1009)
                    }
                    total = packed.word(0) + packed.word(1)
                }
                "array" => {
                    let mut packed = Packed::make(
                        &array,
                        &Value::Array((0..64).map(|index| Value::Word(index + seed)).collect()),
                        &mut clock,
                    );
                    for pass in 0..8 {
                        for index in 0..64 {
                            let cell = packed.array_word_mut(index).unwrap();
                            *cell = (*cell * 3 + pass) % 1009;
                            total += *cell
                        }
                    }
                }
                "hits" | "numbers" => {
                    for index in 0..512 {
                        let key = ((index * 13 + seed as i32) % 128) * 37 + 1000;
                        total += if name == "hits" {
                            hits.map_word(key)
                        } else {
                            hits.map_number(key as u64)
                        }
                        .unwrap();
                    }
                }
                "map" | "insert" => {
                    let mut packed =
                        Packed::make(&map, &Value::Map(Default::default()), &mut clock);
                    for index in 0..128 {
                        packed
                            .edit(
                                &[],
                                &Edit::Put(
                                    (index * 37 + 1000).into(),
                                    Value::Word(index as u64 + seed),
                                ),
                                &mut clock,
                            )
                            .unwrap();
                    }
                    if name == "insert" {
                        total = packed.map_word(1000).unwrap();
                        black_box(&packed);
                    } else {
                        for index in 0..512 {
                            total += packed.map_word((index * 13 % 128) * 37 + 1000).unwrap()
                        }
                    }
                }
                "steady" => {
                    world.begin();
                    world.update_column_word(&query, 0, None, 0, |_, row| {
                        let next = row.word(0) + row.word(1);
                        total += next;
                        next
                    });
                    world.finish(false);
                }
                "query" => {
                    world.begin();
                    let mut ids = [0; 64];
                    for (index, id) in ids.iter_mut().enumerate() {
                        *id = world.spawn();
                        world.install(*id, 0, &point(index as u64, seed)).unwrap();
                    }
                    for _ in 0..8 {
                        world.visit_column(&query, 0, None, |_, mut packed| {
                            let next = packed.word(0) + packed.word(1);
                            packed.set_word(0, next);
                            total += next
                        });
                    }
                    for id in ids {
                        world.destroy(id).unwrap()
                    }
                    world.finish(false)
                }
                _ => panic!("未知负载"),
            };
            checksum = (checksum + black_box(total)) % 1000003
        }
        checksum
    };
    black_box(batch(512));
    let now = Instant::now();
    let checksum = batch(count);
    let ns = now.elapsed().as_nanos();
    let (_, builds, places) = world.counts();
    println!("{ns} {checksum} {builds} {places}");
}
