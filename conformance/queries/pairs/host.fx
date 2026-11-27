module t : sim
phase p
resource out { n: i32 }
component H { n:i32 }
system s in p {
for i in 1..4 { let e = spawn(H { n:i }) }
for ((_,a),(_,b)) in pairs(query(H)) { world.out.n = world.out.n * 100 + a.n * 10 + b.n }
}
