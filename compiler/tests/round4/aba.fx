module t : sim
phase p
resource out { x: i32? }
system s in p { world.out.x = 1; alias old = world.out.x!; world.out.x = none; world.out.x = 2; old = 9 }
