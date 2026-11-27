module t : sim
phase p
resource out { n: i64 }
system s in p {
var x: i64 = 9223372036854775807
x += 1
world.out.n = x
}
