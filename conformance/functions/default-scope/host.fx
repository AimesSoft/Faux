module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn f(a: i32, b: i32 = a + 1) -> i32 { b }
system s in p { out.n = f(4) }
