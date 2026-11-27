module t : sim
phase p
resource out { n: i32, trace: i32 }
fn step(x: i32) -> i32 { world.out.trace = world.out.trace * 10 + x; x }
fn f(a: i32, b: i32 = 9) -> i32 { a * 10 + b }
system s in p { world.out.n = f(b: step(1), a: step(2)) }
