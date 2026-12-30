module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn f() -> i32 { let x = #site (if true { return 4 } else { 2 }); x + 10 }
system s in p { out.n = f() }
