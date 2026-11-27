module t : sim
phase p
resource out { n: i64 }
fn f() -> i64 { 10 }
system s in p { world.out.n = f() }
