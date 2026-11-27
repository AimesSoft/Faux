module t : sim
phase p
resource out { n: i16 }
system s in p {
var x: i16 = 32767
x += 1
world.out.n = x
}
