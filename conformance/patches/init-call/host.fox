module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn g(x: i32) -> i32 { x }
fn f() -> i32 { let y = g(3); y }
system s in p { out.n = f() }
