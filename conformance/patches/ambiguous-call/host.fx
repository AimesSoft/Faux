module t : sim
phase p
resource out { n: i32 }
fn g(x:i32) -> i32 { x }
system s in p {
world.out.n = g(1) + g(2)
}
