module t : sim
phase p
resource out { n: i32 }
resource callbacks { runs: [escaping fn(i32) -> i32] }
fn double(x: i32) -> i32 { x * 2 }
fn add_by(n: i32) -> escaping fn(i32) -> i32 { fn(x: i32) { n + x } }
system s in p {
    if world.out.n == 0 {
        let run: escaping fn(i32) -> i32 = double
        world.out.n = run(3)
        world.callbacks.runs.push(add_by(5))
    } else {
        let run = world.callbacks.runs[0]
        world.out.n += run(3)
    }
}
