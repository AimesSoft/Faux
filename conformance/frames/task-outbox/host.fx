module t : sim
phase p
resource out { n: i32 }
task child(x:i32) { world.out.n = world.out.n * 10 + x }
system s in p {
start child(1); world.out.n = 2; start child(3)
}
