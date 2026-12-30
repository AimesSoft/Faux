module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn f() { for _ in 0..5000001 { }
out.n = 1 }
system s in p { f() }
