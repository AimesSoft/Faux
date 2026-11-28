module t : sim
phase p
resource out { n: i32 }
fn g(x: i32) -> i32 { x }
fn f() -> i32 { let y = g(3); y }
system s in p { world.out.n = f() }
