module t : sim
phase p
resource out { n: i8 }
system s in p { let a: i8 = -128; world.out.n = abs(a) }
