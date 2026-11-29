//! 同一组已有键，分开计量无事务写、已备份写及每帧首写。
use faux_runtime::{Declaration, Fast, Key, Kind, Layout, Step, Value};
use std::{hint::black_box, time::Instant};

const KEYS: usize = 128;
const PASSES: usize = 8192;

fn measure() -> [f64; 4] {
    let mut world = Fast::default();
    world.declare(Kind::Local(5), &Declaration {
        base: Layout::Map(Box::new(Layout::Word)), extensions: vec![],
    });
    let keys: [Key; KEYS] = std::array::from_fn(|slot| Key::Int(slot as i32 * 37));
    let initial = Value::Map(keys.iter().cloned().map(|key| (key, Value::Word(0))).collect());
    let map = world.local(1, 5, &initial);
    let entries = keys.map(|key| world.project(&map, Step::Key(key)).unwrap());
    let write_all = |world: &mut Fast, word| {
        for entry in black_box(&entries) { world.store_place_word(entry, black_box(word)).unwrap(); }
    };

    let start = Instant::now();
    for pass in 0..PASSES { write_all(&mut world, pass as u64); }
    let plain = start.elapsed().as_nanos();
    assert_eq!(world.load_place_word(&entries[0]), Ok((PASSES - 1) as u64));

    world.begin();
    write_all(&mut world, 0);
    let start = Instant::now();
    for pass in 0..PASSES { write_all(&mut world, pass as u64); }
    let dirty = start.elapsed().as_nanos();
    assert_eq!(world.load_place_word(&entries[KEYS - 1]), Ok((PASSES - 1) as u64));
    world.finish(true);

    let mut first = 0;
    let mut mixed = 0;
    for pass in 0..PASSES {
        world.begin();
        let start = Instant::now();
        world.store_place_word(black_box(&entries[pass % KEYS]), black_box(PASSES as u64)).unwrap();
        first += start.elapsed().as_nanos();
        world.finish(true);

        world.begin();
        let start = Instant::now();
        write_all(&mut world, PASSES as u64);
        mixed += start.elapsed().as_nanos();
        world.finish(true);
    }
    assert_eq!(world.load_place_word(&entries[0]), Ok((PASSES - 1) as u64));
    let per_key = |elapsed| elapsed as f64 / (KEYS * PASSES) as f64;
    [per_key(plain), per_key(dirty), first as f64 / PASSES as f64, per_key(mixed)]
}

fn main() {
    black_box(measure());
    println!("无事务 已备份 首写含计时开销 每帧整批（ns/键）");
    for _ in 0..7 {
        let [plain, dirty, first, mixed] = measure();
        println!("{plain:.3} {dirty:.3} {first:.3} {mixed:.3}");
    }
}
