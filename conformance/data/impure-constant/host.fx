module t : sim
phase p
resource out { n: i32 }
fn inc() -> i32 { world.out.n += 1; world.out.n }
const K: i32 = inc()
