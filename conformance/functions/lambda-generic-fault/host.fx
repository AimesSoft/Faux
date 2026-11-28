module t : sim
phase p
resource out { n: i32 }
fn divide<const N: i32>(denom: i32) -> escaping fn() -> i32 {
    fn() { #division (N / denom) }
}
system s in p {
    world.out.n = 1
    let cb = divide::<10>(0)
    world.out.n = cb()
}
