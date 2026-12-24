module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
system s in p {
out.n += 1
}
struct H { n:i32 }; impl Component for H {}
