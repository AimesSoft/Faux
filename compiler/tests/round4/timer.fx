module t : sim
phase p
resource out { n: i32 }
action work() { for _ in 0..5000001 { }; world.out.n = 1 }
