module t : sim; use std.game.*
phase p
struct OutState { n: i32, side: i32 }; var out: OutState = default
fn init() -> i32 {
    out.side += 1
    4
}
system s in p {
    var value = init()
    alias at_value = value
    at_value += 2
    out.n = value
}
