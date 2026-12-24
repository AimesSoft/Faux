module t : sim; use std.game.*
phase p
struct OutState { n: fix }; var out: OutState = default
system s in p { out.n = 2147483648.0 }
