module t : sim
phase p
resource out { n: i32 }
fn amount() -> i32 { 2 }
system s in p {
    for _ in 0..1666667 { world.out.n = amount() }
}
