module t : sim; use std.game.*
phase p
struct OutState { n: u16 }; var out: OutState = default
system s in p {
var x: u16 = 65535
x += 1
out.n = x
}
