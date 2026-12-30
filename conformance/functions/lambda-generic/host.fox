module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
struct CallbacksState { runs: [escaping fn() -> i32] }; var callbacks: CallbacksState = default
fn make<T>(value: T) -> escaping fn() -> T { fn() { value } }
fn nested<const N: i32>(value: i32) -> escaping fn() -> escaping fn() -> i32 {
    fn() { fn() { N + value } }
}
system s in p {
    if out.n == 0 {
        var value: i32 = 9
        callbacks.runs.push(make(value))
        value = 12
        let outer = nested::<7>(value)
        callbacks.runs.push(outer())
        let other = nested::<11>(value)
        callbacks.runs.push(other())
        out.n = 1
    } else {
        let first = callbacks.runs[0]
        let second = callbacks.runs[1]
        let third = callbacks.runs[2]
        out.n = first() * 10000 + second() * 100 + third()
    }
}
