module t : sim
phase p
resource out { n: fix }
system s in p { world.out.n = 2147483648.0 }
