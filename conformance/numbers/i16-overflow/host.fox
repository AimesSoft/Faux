module t : sim; use std.game.*
phase p
struct OutState { n: i16 }; var out: OutState = default
system s in p {
var x: i16 = 32767
x += 1
out.n = x
}
