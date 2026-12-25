module t : sim; use std.game.*
phase p
struct OutState { n: i32, m: i32 }; var out: OutState = default
fn add(a: i32) { out.n = out.n * 10 + a }
fn give(a: i32) -> i32 { a + 1 }
system one in p { add(3) }
system two in p { add(3) }
system three in p { add(1); out.m = give(3) + 0 * give(1) }
