module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
system s in p {
var x: i32 = 2147483647
x += 1
out.n = x
}
