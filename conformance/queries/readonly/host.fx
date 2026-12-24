module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
struct H { n:i32 }; impl Component for H {}
system s in p {
for (_,h) in query1::<H>() { h.n = 9 }
}
