module t : sim
phase p
resource out { equal: bool }
system s in p { world.out.equal = f32(16777217) == f32(16777216) }
