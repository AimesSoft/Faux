module t : sim
phase p
resource out { n: i32 }
fn g(x:i32) -> i32 { x }
fn f(x:i32) -> i32 { let y = #v g(x); y + g(3) }
system s in p {
world.out.n = f(2)
}
