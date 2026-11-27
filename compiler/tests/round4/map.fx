module t : sim
phase p
resource out { xs: Map<i32,i32> }
system s in p { alias old = world.out.xs[3]; old = 9 }
