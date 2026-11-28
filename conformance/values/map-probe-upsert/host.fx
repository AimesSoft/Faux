module t : sim
phase p
resource out { n: i32, xs: Map<i32,i32> }
system s in p {
    let absent = world.out.xs[3]?
    world.out.xs[3] = 4
    world.out.xs[3] = 5
    world.out.n = (absent ?? 1) + (world.out.xs[3]? ?? 0)
}
