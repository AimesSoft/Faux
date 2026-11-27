module t : sim
phase p
resource out { n: i32 }
system s in p {
world.out.n += 1
}
component H { n:i32 }
