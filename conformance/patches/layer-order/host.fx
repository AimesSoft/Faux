module t : sim
phase p
resource out { trace: i32 }
fn mark(x: i32) -> i32 { world.out.trace = world.out.trace * 10 + x; x }
fn f(x: i32) -> i32 { mark(4) }
fn g() -> i32 { #site f(mark(2)) }
system s in p { let x = g() }
