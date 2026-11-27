module t : sim
phase p
struct V { n: i32 }
resource out { n: i32 }
fn box() -> V { V { n: 4 } }
system s in p { world.out.n = box().n }
