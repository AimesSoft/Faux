module t : sim
phase p
resource out { n: Sat<i8> }
system s in p {
world.out.n = 200
}
