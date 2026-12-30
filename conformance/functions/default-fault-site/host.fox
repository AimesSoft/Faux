module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn score(denom: i32, value: i32 = #division (10 / denom)) -> i32 { value }
system s in p {
    out.n = score(0, 1)
    out.n = score(2)
    out.n = score(0)
}
