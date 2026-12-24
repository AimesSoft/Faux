module t : sim; use std.game.*
phase p
struct OutState { n: u32 }; var out: OutState = default
system s in p {
var x: u32 = 4294967295
x += 1
out.n = x
}
