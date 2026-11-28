module t : sim
phase p
resource out { n: i32 }
fn damage() {
    world.out.n = 1
}
system s in p { damage() }
