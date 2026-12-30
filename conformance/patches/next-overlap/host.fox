module t : sim; use std.game.*
phase p
struct OutState { n:i32, xs:[i32] }; var out: OutState = default
fn bump(a:inout i32,b:inout i32) { a += 1; b += 2 }
system s in p {
let snapshot = out.n
out.xs = [1,2]
bump(&out.xs[0],&out.xs[1])
}
