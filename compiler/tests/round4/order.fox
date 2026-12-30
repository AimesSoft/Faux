module t : sim; use std.game.*
phase p
struct OutState { n: i32, trace: i32 }; var out: OutState = default
fn step(x: i32) -> i32 { out.trace = out.trace * 10 + x; x }
fn f(a: i32, b: i32 = 9) -> i32 { a * 10 + b }
system s in p { out.n = f(b: step(1), a: step(2)) }
