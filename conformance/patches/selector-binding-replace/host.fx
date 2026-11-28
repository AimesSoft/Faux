module t : sim
phase p
resource out { n: i32 }
system s in p { let value = 2; world.out.n = value }
