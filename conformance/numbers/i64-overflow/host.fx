module t : sim; use std.game.*
phase p
struct OutState { n: i64 }; var out: OutState = default
system s in p {
var x: i64 = 9223372036854775807
x += 1
out.n = x
}
