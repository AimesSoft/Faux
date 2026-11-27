module t : sim
phase p
resource out { n: i32 }
component H { n:i32 }
system s in p {
let e = spawn(H { n:1 })
for (id,h) in query(&H) { id.remove(H); id.add(H { n:2 }); h.n = 9 }
}
