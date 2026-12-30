module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
struct H { n:i32 }; impl Component for H {}
struct Tag { n:i32 }; impl Component for Tag {}
system s in p {
let first = spawn(H { n:1 })
let second = spawn(H { n:2 })
for (id,h) in query1::<H>() {
 if id == first { second.remove::<H>(); second.add(H { n: 8 }) }
 out.n = out.n * 10 + h.n
}
}
