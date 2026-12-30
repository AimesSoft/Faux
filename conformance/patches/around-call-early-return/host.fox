module t : sim; use std.game.*
phase p
struct OutState { n: i32, calls: i32 }; var out: OutState = default
fn solid(k: i32) -> bool { out.calls += 1; k != 0 }
fn f() {
    var bx = 0
    for _ in 0..4 {
        if solid(bx) {
            out.n = out.n + 1
        }
        bx += 1
    }
}
system s in p { f() }
