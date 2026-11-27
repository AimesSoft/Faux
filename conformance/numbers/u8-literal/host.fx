module t : sim
phase p
resource out { n: u8 }
system s in p {
world.out.n = 256
}
