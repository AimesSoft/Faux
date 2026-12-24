module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
task digit(x:i32) { out.n = out.n * 10 + x; yield; out.n = out.n * 10 + x + 2 }
system s in p {
if out.n == 0 { start digit(1); start digit(2) }
}
