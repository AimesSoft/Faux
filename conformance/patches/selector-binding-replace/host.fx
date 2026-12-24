module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
system s in p { let value = 2; out.n = value }
