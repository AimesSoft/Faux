module t : sim
phase p
resource out { n: i32 }
fn f(i: i32) -> i32 { var r = 0; for k in 0..5 { let v = #site (if k == 1 { continue } else { if k == 3 { break } else { 1 } }); r += v }; if i == 0 { return r }; r + f(i - 1) }
system s in p { world.out.n = f(1) }
