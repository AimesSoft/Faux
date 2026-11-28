module t : sim
phase p
resource out { n: i32, xs: [i32] }
system s in p {
    world.out.n = 9
    world.out.xs = [1]
    world.out.xs[1] = 2
}
