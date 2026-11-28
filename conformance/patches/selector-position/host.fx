module t : sim
phase p
resource out { n: i32 }
fn damage() -> i32 {
    5
}
system s in p { world.out.n = damage() }
