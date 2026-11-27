module t : sim
phase p
resource out { n: Wrap<i8> }
system s in p {
var x: Wrap<i8> = 120
x += 10
world.out.n = x
}
