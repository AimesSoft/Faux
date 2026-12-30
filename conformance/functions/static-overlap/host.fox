module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn bump(a:inout i32,b:inout i32) { a += 2; b += 3 }
system s in p {
bump(&out.n,&out.n)
}
