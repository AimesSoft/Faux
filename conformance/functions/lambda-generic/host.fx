module t : sim
phase p
resource out { n: i32 }
resource callbacks { runs: [escaping fn() -> i32] }
fn make<T>(value: T) -> escaping fn() -> T { fn() { value } }
fn nested<const N: i32>(value: i32) -> escaping fn() -> escaping fn() -> i32 {
    fn() { fn() { N + value } }
}
system s in p {
    if world.out.n == 0 {
        var value: i32 = 9
        world.callbacks.runs.push(make(value))
        value = 12
        let outer = nested::<7>(value)
        world.callbacks.runs.push(outer())
        let other = nested::<11>(value)
        world.callbacks.runs.push(other())
        world.out.n = 1
    } else {
        let first = world.callbacks.runs[0]
        let second = world.callbacks.runs[1]
        let third = world.callbacks.runs[2]
        world.out.n = first() * 10000 + second() * 100 + third()
    }
}
