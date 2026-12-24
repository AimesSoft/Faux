module t : sim; use std.game.*
phase p
struct OutState { n: i8 }; var out: OutState = default
system s in p { let a: i8 = -128; out.n = abs(a) }
