module t : sim
phase p
resource out { n: i32 }
unique struct Token { n:i32 }
fn take(x: own Token) { world.out.n = x.n }
system s in p {
var item = Token { n:4 }
take(move item)
world.out.n = item.n
}
