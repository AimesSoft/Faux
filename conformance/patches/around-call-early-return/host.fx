module t : sim
phase p
resource out { n: i32, calls: i32 }
fn solid(k: i32) -> bool { world.out.calls += 1; k != 0 }
fn f() {
    var bx = 0
    for _ in 0..4 {
        if solid(bx) {
            world.out.n = world.out.n + 1
        }
        bx += 1
    }
}
system s in p { f() }
