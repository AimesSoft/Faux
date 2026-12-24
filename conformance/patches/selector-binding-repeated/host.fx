module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
system s in p { var value = 2; alias location = value; out.n = location }
