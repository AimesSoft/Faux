module t : sim
phase p
resource out { n: fix }
system s in p { world.out.n = floor(1.5) }
