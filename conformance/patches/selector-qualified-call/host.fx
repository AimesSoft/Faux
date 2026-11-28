module t : sim
phase p
resource out { n: i32 }
fn max(a: i32, b: i32) -> i32 { if a > b { a } else { b } }
fn damage() -> i32 {
    if true {
        max(1, 2)
        t.max(1, 3)
    } else { 0 }
}
system s in p { world.out.n = damage() }
