module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn f() -> i32 { return 3 }
system s in p { out.n = f() }
