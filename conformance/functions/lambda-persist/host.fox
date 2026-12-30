module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
struct CallbacksState { runs: [escaping fn(i32) -> i32] }; var callbacks: CallbacksState = default
fn double(x: i32) -> i32 { x * 2 }
fn add_by(n: i32) -> escaping fn(i32) -> i32 { fn(x: i32) { n + x } }
system s in p {
    if out.n == 0 {
        let run: escaping fn(i32) -> i32 = double
        out.n = run(3)
        callbacks.runs.push(add_by(5))
    } else {
        let run = callbacks.runs[0]
        out.n += run(3)
    }
}
