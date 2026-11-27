module t : sim
phase p
resource out { n: i32 }
task digit(x:i32) { world.out.n = world.out.n * 10 + x; yield; world.out.n = world.out.n * 10 + x + 2 }
system s in p {
if world.out.n == 0 { start digit(1); start digit(2) }
}
