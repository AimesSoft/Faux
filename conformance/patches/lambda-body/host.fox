module t : sim; use std.game.*
phase p
struct OutState { n: i32 }
fn damage() -> i32 {
    let cb = fn() { 3 }
    cb()
}
var out: OutState = default
system s in p { out.n = damage() }
