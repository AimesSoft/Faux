module t : sim
phase p
resource out { n: i32 }
event Ping { n:i32 }
task worker() { world.out.n = 1 / (world.out.n - 2) }
system s in p {
world.out.n = 2; emit Ping { n:2 }; start worker()
}
