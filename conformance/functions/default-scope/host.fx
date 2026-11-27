module t : sim
phase p
resource out { n: i32 }
fn f(a: i32, b: i32 = a + 1) -> i32 { b }
system s in p { world.out.n = f(4) }
