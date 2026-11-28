module t : sim
phase p
resource out { n: i32, calls: i32 }
fn f(x: i32) -> i32 { world.out.calls += 1; x }
system s in p { world.out.n = f(1) + f(0) }
