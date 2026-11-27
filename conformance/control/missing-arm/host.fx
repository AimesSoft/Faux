module t : sim
phase p
resource out { n: i32 }
system s in p {
world.out.n = match true { true => 1 }
}
