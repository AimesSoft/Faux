module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default

fn run(cb: fn(ref i32) -> i32, arg: ref i32) -> i32 { cb(&arg) }
system s in p {
    let n = 10
    var bias = 3
    let cb: escaping fn(ref i32) -> i32 = fn(x: ref i32) { return x + bias }
    bias = 7
    out.n = cb(&n) + run(fn(x: ref i32) { x + bias }, &n)
}
