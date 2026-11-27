module t : sim
phase p
resource out { n: i32 }
task change(x: inout i32) { yield; x = 9 }
fn begin() { start change(&world.out.n) }
