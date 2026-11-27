module t : sim
phase p
resource out { n: u32 }
system s in p {
var x: u32 = 4294967295
x += 1
world.out.n = x
}
