module t : sim
phase p
resource out { n: i32 }
fn f() { for _ in 0..5000001 { }
world.out.n = 1 }
system s in p { f() }
