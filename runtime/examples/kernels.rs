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
                "map" => {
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
                    for index in 0..512 {
                        total += packed.map_word((index * 13 % 128) * 37 + 1000).unwrap()
                    }
                }
                "query" => {
                    world.begin();
                    let mut ids = [0; 64];
                    for (index, id) in ids.iter_mut().enumerate() {
                        *id = world.spawn();
                        world.install(*id, 0, &point(index as u64, seed)).unwrap();
                    }
                    for _ in 0..8 {
                        let mut cursor = world.open(&query);
                        while let Some(born) = world.next_born(&mut cursor) {
                            let root = world.component(born, 0).unwrap();
                            let mut packed = world.direct(root, None).unwrap();
                            let next = packed.word(0) + packed.word(1);
                            packed.set_word(0, next);
                            total += next
                        }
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
