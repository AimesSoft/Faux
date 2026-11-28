module t : sim
phase p
resource values { xs: [i32; 2] }
resource out { n: i32 }
fn first<T, const N: i32>(xs: ref [T; N]) -> T { xs[0] }
fn forward<T, const M: i32>(xs: ref [T; M]) -> T { first(&xs) }
system s in p {
    world.values.xs[0] = 7
    world.out.n = forward(&world.values.xs)
}
