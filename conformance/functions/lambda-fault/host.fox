module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
system s in p {
    out.n = 1
    let divide = fn(x: i32) -> i32 { 10 / x }
    out.n = divide(0)
}
