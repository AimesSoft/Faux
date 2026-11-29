module t : sim
phase p
resource out { n: i32 }
fn score(denom: i32, value: i32 = #division (10 / denom)) -> i32 { value }
system s in p {
    world.out.n = score(0, 1)
    world.out.n = score(2)
    world.out.n = score(0)
}
