module t : sim; use std.game.*
phase p
struct OutState { n: i8 }; var out: OutState = default
system s in p {
var x: i8 = 127
x += 1
out.n = x
}
