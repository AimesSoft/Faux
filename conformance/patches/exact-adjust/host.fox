module t : sim; use std.game.*
phase p
struct OutState { n: i64 }; var out: OutState = default
fn f() -> i64 { 10 }
system s in p { out.n = f() }
