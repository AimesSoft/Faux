module t : sim
phase p
resource out { n: i32 }
component H { n:i32 }
component Tag { n:i32 }
system s in p {
let first = spawn(H { n:1 })
let second = spawn(H { n:2 })
for (id,h, tag) in query(H, Tag?) {
 if id == first { second.add(Tag { n:7 }) }
 world.out.n = world.out.n * 10 + h.n
 if let v = tag { world.out.n += v.n }
}
}
