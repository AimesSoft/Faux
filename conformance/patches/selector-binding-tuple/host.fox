module t : sim; use std.game.*
phase p
struct OutState { n: i32, side: i32 }; var out: OutState = default
fn init(seed: i32) -> (i32, (i32, i32)) {
    out.side = out.side * 10 + 2
    (seed, (5, 6))
}
system s in p {
    let (x, (_, z)) = init(4)
    let _ = 0
    out.n = x + z + out.side
}
