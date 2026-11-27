module t : sim
phase p
resource out { n: i32 }
system s in p {
for i in 0..8 {
 guard i != 1 else { continue }
 if i == 4 { break }
 world.out.n += i
}
}
