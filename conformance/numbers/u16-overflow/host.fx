module t : sim
phase p
resource out { n: u16 }
system s in p {
var x: u16 = 65535
x += 1
world.out.n = x
}
