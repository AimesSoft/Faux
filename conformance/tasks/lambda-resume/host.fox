module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn make<const N: i32>(bias: i32) -> escaping fn() -> i32 {
    fn() { bias + N + 3 }
}
task wait() {
    let cb = make::<7>(5)
    yield
    out.n = cb()
}
system s in p {
    if out.n == 0 {
        out.n = 1
        start wait()
    }
}
