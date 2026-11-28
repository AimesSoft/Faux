module t : sim
phase p
resource out { n: i32, side: i32 }
fn init() -> i32 {
    world.out.side += 1
    4
}
system s in p {
    var value = init()
    alias at_value = value
    at_value += 2
    world.out.n = value
}
