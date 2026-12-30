module t : sim; use std.game.*
phase p
struct OutState { n:i32 }; var out: OutState = default
fn bump(x:inout i32, old:ref i32, step:i32) { x += old + step }
system s in p {
out.n = 2
let snap = out.n
bump(&out.n, &snap, snap)
}
