module t : sim
phase p
resource out { n: u8 }
system s in p {
var x: u8 = 255
x += 1
world.out.n = x
}
