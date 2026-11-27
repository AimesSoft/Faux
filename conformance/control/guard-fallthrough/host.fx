module t : sim
phase p
resource out { n: i32 }
system s in p {
guard true else { world.out.n = 1 }
}
