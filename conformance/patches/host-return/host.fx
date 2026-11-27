module t : sim
phase p
resource out { n: i32 }
fn f() -> i32 { let x = #site (if true { return 4 } else { 2 }); x + 10 }
system s in p { world.out.n = f() }
