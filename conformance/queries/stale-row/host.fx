module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
struct H { n:i32 }; impl Component for H {}
system s in p {
let e = spawn(H { n:1 })
for (id,h) in query1::<&H>() { id.remove::<H>(); id.add(H { n:2 }); h.n = 9 }
}
