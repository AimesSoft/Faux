module base : sim
phase p
const step: i32 = 2
resource out { n: i32, m: i32 }
fn leaf() -> i32 { step }
fn middle() -> i32 { leaf() + 1 }
system top in p { world.out.n += middle() }
system other in p { world.out.m += 5 }
