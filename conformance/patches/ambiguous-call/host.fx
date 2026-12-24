module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn g(x:i32) -> i32 { x }
system s in p {
out.n = g(1) + g(2)
}
