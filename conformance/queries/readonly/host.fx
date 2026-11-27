module t : sim
phase p
resource out { n: i32 }
component H { n:i32 }
system s in p {
for (_,h) in query(H) { h.n = 9 }
}
