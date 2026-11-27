module t : sim
phase p
resource out { n: i32 }
fn f(x: i32?) -> i32 { x ?? 0 }
system s in p { world.out.n = f(7) }
