module t : sim
phase p
resource out { n: u64 }
system s in p {
var x: u64 = 18446744073709551615
x += 1
world.out.n = x
}
