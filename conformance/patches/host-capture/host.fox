module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn f(x:i32) -> i32 { let rate = x + 2; #v (x * 2) }
system s in p {
out.n = f(3)
}
