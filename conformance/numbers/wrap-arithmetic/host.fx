module t : sim; use std.game.*
phase p
struct OutState { n: Wrap<i8> }; var out: OutState = default
system s in p {
var x: Wrap<i8> = 120
x += 10
out.n = x
}
