module t : sim; use std.game.*
phase p
struct OutState { n: i32, calls: i32 }; var out: OutState = default
fn f(x: i32) -> i32 { out.calls += 1; x }
system s in p { out.n = f(1) + f(0) }
