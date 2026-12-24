module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn f() -> (i32?, i32) { (7, 0) }
system s in p { let (v, _) = f()
if let x = v { out.n = x } }
