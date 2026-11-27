module t : sim
phase p
resource out { n: i32 }
fn take(x:own i32?) {}
system s in p {
var x:i32 = 3
take(move x)
}
