module t : sim; use std.game.*
phase p
struct OutState { n: i32, calls: i32, log: i32 }; var out: OutState = default
fn f(x: i32) -> i32 { out.calls += 1; x }
fn g(x: i32) -> i32 { if x > 100 { return 7 }; x + 1 }
fn h(x: i32) -> i32 { x }
system s in p { out.n = f(1) * 10000 + g(2) * 100 + h(3) }
