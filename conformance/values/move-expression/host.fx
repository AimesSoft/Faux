module t : sim
phase p
resource out { n: i32 }
system s in p {
var x = 3
let y = move x
}
