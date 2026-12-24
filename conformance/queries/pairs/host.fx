module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
struct H { n:i32 }; impl Component for H {}
system s in p {
for i in 1..4 { let e = spawn(H { n:i }) }
for ((_,a),(_,b)) in pairs(query1::<H>()) { out.n = out.n * 100 + a.n * 10 + b.n }
}
