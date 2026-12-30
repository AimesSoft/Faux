module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn take(x:own i32?) {}
system s in p {
var x:i32 = 3
take(move x)
}
