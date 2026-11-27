module t : sim
phase p
resource out { n: i32 }
fn f(x:i32) -> i32 { let rate = x + 2; #v (x * 2) }
system s in p {
world.out.n = f(3)
}
