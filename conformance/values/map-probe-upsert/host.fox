module t : sim; use std.game.*
phase p
struct OutState { n: i32, xs: Map<i32,i32> }; var out: OutState = default
system s in p {
    let absent = out.xs[3]?
    out.xs[3] = 4
    out.xs[3] = 5
    out.n = (absent ?? 1) + (out.xs[3]? ?? 0)
}
