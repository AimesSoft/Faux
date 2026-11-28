module t : sim
phase p
resource out { n: i32 }
fn damage() -> i32 {
    let cb = fn() { 3 }
    cb()
}
system s in p { world.out.n = damage() }
