module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
task change(x: inout i32) { yield; x = 9 }
fn begin() { start change(&out.n) }
