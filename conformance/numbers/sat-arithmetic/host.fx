module t : sim
phase p
resource out { n: Sat<i8> }
system s in p {
var x: Sat<i8> = 120
x += 10
world.out.n = x
}
