module t : sim
phase p
resource out { n: i32 }
system s in p {
    world.out.n = 1
    let divide = fn(x: i32) -> i32 { 10 / x }
    world.out.n = divide(0)
}
