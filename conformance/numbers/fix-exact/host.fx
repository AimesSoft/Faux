module t : sim
phase p
resource out { n: fix }
system s in p {
world.out.n = (1.5 + 0.75) * 2.0
}
