module t : sim
phase p
resource out { n: i32 }
fn f() -> i32 { return 3 }
system s in p { world.out.n = f() }
