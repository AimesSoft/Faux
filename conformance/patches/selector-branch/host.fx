module t : sim
phase p
resource out { n: i32 }
fn damage() -> i32 { if true { 3 } else { 0 } }
system s in p { world.out.n = damage() }
