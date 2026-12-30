module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
task child(x:i32) { out.n = out.n * 10 + x }
system s in p {
start child(1); out.n = 2; start child(3)
}
