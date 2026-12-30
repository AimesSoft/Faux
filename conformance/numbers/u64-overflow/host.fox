module t : sim; use std.game.*
phase p
struct OutState { n: u64 }; var out: OutState = default
system s in p {
var x: u64 = 18446744073709551615
x += 1
out.n = x
}
