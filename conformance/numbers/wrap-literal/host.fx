module t : sim
phase p
resource out { n: Wrap<i8> }
system s in p {
world.out.n = 200
}
