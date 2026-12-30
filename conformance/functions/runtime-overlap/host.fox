module t : sim; use std.game.*
phase p
struct OutState { xs:[i32] }; var out: OutState = default
fn bump(a:inout i32,b:inout i32) { a += 2; b += 3 }
system s in p {
out.xs = [0,0]
let i = 0
bump(&out.xs[0], &out.xs[i])
}
