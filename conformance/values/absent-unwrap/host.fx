module t : sim
phase p
resource out { n:i32,x:i32? }
system s in p {
world.out.n = world.out.x!
}
