use std::{hint::black_box, time::Instant};

type Handler = fn(&[u8], usize, u64) -> u64;
const TAIL: [Handler; 4] = [tail::<0>, tail::<1>, tail::<2>, tail::<3>];
const TABLE: [fn(u64) -> u64; 4] = [leaf::<0>, leaf::<1>, leaf::<2>, leaf::<3>];
#[inline(always)]
fn calc<const OP: u8>(value: u64) -> u64 {
    match OP {
        0 => value.wrapping_add(19),
        1 => value.rotate_left(5),
        2 => value.wrapping_mul(7),
        _ => value ^ 0x2ab,
    }
}
#[inline(never)]
fn leaf<const OP: u8>(value: u64) -> u64 {
    calc::<OP>(value)
}
#[inline(never)]
fn tail<const OP: u8>(ops: &[u8], pc: usize, value: u64) -> u64 {
    let next = calc::<OP>(value);
    match ops.get(pc) {
        Some(op) => TAIL[*op as usize](ops, pc + 1, next),
        None => next,
    }
}
fn main() {
    let mode = std::env::args().nth(1).unwrap();
    let mut state = 19u32;
    let mut ops = [0u8; 64];
    for op in &mut ops {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        *op = (state >> 30) as u8
    }
    let ops = black_box(ops);
    let mut value = black_box(37u64);
    let start = Instant::now();
    for _ in 0..100_000 {
        value = match mode.as_str() {
            "match" => ops.iter().fold(value, |acc, op| match op {
                0 => calc::<0>(acc),
                1 => calc::<1>(acc),
                2 => calc::<2>(acc),
                _ => calc::<3>(acc),
            }),
            "table" => ops.iter().fold(value, |acc, op| TABLE[*op as usize](acc)),
            "tail" => TAIL[ops[0] as usize](&ops, 1, value),
            _ => panic!("未知分派模式"),
        }
    }
    println!("{} {}", start.elapsed().as_nanos(), value)
}
