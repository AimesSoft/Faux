module t : sim
phase p
resource out { n: i32 }
fn change() { world.out.n = 7 }
task worker() { change() }
system s in p {
if world.out.n == 0 { start worker() }
}
