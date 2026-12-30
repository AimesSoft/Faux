module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn divide<const N: i32>(denom: i32) -> escaping fn() -> i32 {
    fn() { #division (N / denom) }
}
system s in p {
    out.n = 1
    let cb = divide::<10>(0)
    out.n = cb()
}
