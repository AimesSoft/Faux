use std::{collections::HashMap, hint::black_box, time::Instant};

fn mix(value: i32) -> i32 { (value * 17 + 3) % 1009 }
fn pair(value: i32) -> i32 { mix(mix(value)) }
fn math(mut state: i32) -> i32 {
    let mut raw = 0_i64;
    for _ in 0..512 { state = mix(state); raw += i64::from(state) << 30; }
    (raw >> 32) as i32 + state
}
fn calls(mut state: i32) -> i32 {
    for _ in 0..256 { state = pair(state); }
    state
}
struct Point { left: i32, right: i32 }
fn fields(seed: i32) -> i32 {
    let mut point = Point { left: seed, right: 1 };
    for index in 0..512 {
        point.left = (point.left + point.right) % 1009;
        point.right = (point.left + index) % 1009;
    }
    point.left + point.right
}
fn array(seed: i32) -> i32 {
    let mut cells = [0; 64];
    for (index, cell) in cells.iter_mut().enumerate() { *cell = index as i32 + seed; }
    let mut total = 0;
    for pass in 0..8 { for cell in &mut cells { *cell = (*cell * 3 + pass) % 1009; total += *cell; } }
    total
}
fn map(seed: i32) -> i32 {
    let mut entries = HashMap::new();
    for index in 0..128 { entries.insert(index * 37 + 1000, index + seed); }
    (0..512).map(|index| entries[&((index * 13 % 128) * 37 + 1000)]).sum()
}
fn query(seed: i32) -> i32 {
    let mut rows: Vec<_> = (0..64).map(|index| Point { left: index, right: seed }).collect();
    let mut total = 0;
    for _ in 0..8 { for row in &mut rows { row.left += row.right; total += row.left; } }
    total
}
enum Worker { Start(i32), Suspended(i32), Done }
impl Worker {
    fn resume(&mut self, total: &mut i32) {
        *self = match *self {
            Self::Start(value) => { *total += value; Self::Suspended(value * 3) }
            Self::Suspended(saved) => { *total += saved; Self::Done }
            Self::Done => unreachable!(),
        };
    }
}
fn tasks(seed: i32) -> i32 {
    let mut queue: Vec<_> = (0..64).map(|index| Worker::Start(index + seed)).collect();
    let mut total = 0;
    for _ in 0..2 { for worker in &mut queue { worker.resume(&mut total); } }
    total
}
fn wrap<F: Fn(i32) -> i32>(next: F) -> impl Fn(i32) -> i32 { move |value| next(value) }
fn patch(mut state: i32, hot: impl Fn(i32) -> i32) -> i32 {
    for _ in 0..512 { state = hot(state); }
    state
}
fn main() {
    let mut args = std::env::args().skip(1);
    let kernel: fn(i32) -> i32 = match args.next().unwrap().as_str() {
        "math" => math, "calls" => calls, "fields" => fields, "array" => array,
        "map" => map, "query" => query, "tasks" => tasks, "patch0" => |seed| patch(seed, mix),
        "patch1" => |seed| patch(seed, wrap(mix)), "patch3" => |seed| patch(seed, wrap(wrap(wrap(mix)))),
        _ => panic!("未知负载"),
    };
    let count: i32 = args.next().unwrap().parse().unwrap();
    let start = Instant::now();
    let mut total = 0;
    for turn in 0..count { total = (total + kernel(black_box(turn % 17 + 1))) % 1000003; }
    println!("{} {}", start.elapsed().as_nanos(), total);
}
