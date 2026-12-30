module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
struct In { n:i32 }
system s in p {
for item in inputs::<In>() { out.n = 1 / item.n }
}
