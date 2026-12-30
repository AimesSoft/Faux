module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn g(x:i32) -> i32 { x }
fn f(x:i32) -> i32 { let y = #v g(x); y + g(3) }
system s in p {
out.n = f(2)
}
