module t : sim
phase p
resource out { n: i32 }
system s in p {
let x = &world.out.n
}
