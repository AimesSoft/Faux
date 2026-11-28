module t : sim
phase p
resource out { n: i32 }
struct Handler { run: escaping fn(i32) -> i32 }
system s in p {
    let factor = 3
    let handler = Handler { run: fn(capture0: i32) { capture0 * factor } }
    world.out.n = handler.run(4)
}
