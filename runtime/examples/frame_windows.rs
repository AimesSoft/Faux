//! 每帧建立并关闭一千个激活；两条路径初始化、读取相同的八个单格槽。
use faux_runtime::{Declaration, Fast, FrameSchema, Kind, Layout, Value};
use std::{hint::black_box, time::Instant};

fn main() {
    let windows = std::env::args().nth(1).as_deref() == Some("windows");
    let mut world = Fast::default();
    for slot in 0..8 {
        world.declare(
            Kind::Local(slot),
            &Declaration {
                base: Layout::Word,
                extensions: vec![],
            },
        );
    }
    let schema = FrameSchema::new(&[1; 8]).unwrap();
    let mut elapsed = 0;
    let mut sum = 0u64;
    for frame in 0..110 {
        let start = Instant::now();
        world.begin();
        for index in 0..1000 {
            let serial = frame * 1000 + index + 1;
            let activation = if windows {
                world.windows.open(&schema)
            } else {
                serial
            };
            for slot in 0..8 {
                let word = black_box(serial + u64::from(slot));
                sum += if windows {
                    let place = world.windows.init(activation, slot, &[word]).unwrap();
                    world.windows.read(black_box(place)).unwrap()
                } else {
                    let place = world.scoped_local(activation, serial, slot, &Value::Word(word));
                    let Value::Word(word) = world.read(black_box(&place)).unwrap() else {
                        unreachable!()
                    };
                    word
                };
            }
            if windows {
                world.windows.close(activation).unwrap()
            } else {
                world.leave(activation)
            }
        }
        world.finish(false);
        if frame >= 10 {
            elapsed += start.elapsed().as_nanos()
        }
    }
    assert_eq!(sum, 8 * 110000 * 110001 / 2 + 28 * 110000);
    println!("每激活 {:.3} ns", elapsed as f64 / 100000.0);
}
