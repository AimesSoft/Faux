module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn damage() -> i32 { if true { 3 } else { 0 } }
system s in p { out.n = damage() }
