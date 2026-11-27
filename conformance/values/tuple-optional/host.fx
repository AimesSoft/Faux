module t : sim
phase p
resource out { n: i32 }
fn f() -> (i32?, i32) { (7, 0) }
system s in p { let (v, _) = f()
if let x = v { world.out.n = x } }
