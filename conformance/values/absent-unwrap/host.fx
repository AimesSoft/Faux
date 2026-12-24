module t : sim; use std.game.*
phase p
struct OutState { n:i32,x:i32? }; var out: OutState = default
system s in p {
out.n = out.x!
}
