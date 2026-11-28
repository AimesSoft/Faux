module t : sim
phase p
resource out { n: i32 }
fn make<const N: i32>(bias: i32) -> escaping fn() -> i32 {
    fn() { bias + N + 3 }
}
task wait() {
    let cb = make::<7>(5)
    yield
    world.out.n = cb()
}
system s in p {
    if world.out.n == 0 {
        world.out.n = 1
        start wait()
    }
}
