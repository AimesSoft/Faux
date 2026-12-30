module t : sim; use std.game.*
phase p
struct OutState { n: u8 }; var out: OutState = default
system s in p {
var x: u8 = 255
x += 1
out.n = x
}
