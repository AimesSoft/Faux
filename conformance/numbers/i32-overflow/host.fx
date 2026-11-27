module t : sim
phase p
resource out { n: i32 }
system s in p {
var x: i32 = 2147483647
x += 1
world.out.n = x
}
