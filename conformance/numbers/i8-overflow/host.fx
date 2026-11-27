module t : sim
phase p
resource out { n: i8 }
system s in p {
var x: i8 = 127
x += 1
world.out.n = x
}
