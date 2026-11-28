module t : sim
phase p
resource out { n: i32, side: i32 }
fn init(seed: i32) -> (i32, (i32, i32)) {
    world.out.side = world.out.side * 10 + 2
    (seed, (5, 6))
}
system s in p {
    let (x, (_, z)) = init(4)
    let _ = 0
    world.out.n = x + z + world.out.side
}
