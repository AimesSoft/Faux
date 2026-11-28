module t : sim
phase p
resource out { n: i32 }
system s in p { var value = 2; alias location = value; world.out.n = location }
