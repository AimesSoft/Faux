module t : sim
phase p
resource out { n: i32 }
fn damage() {
    defer { world.out.n += 80 }
    defer { world.out.n *= 4 }
    world.out.n += 1
}
system s in p { damage() }
