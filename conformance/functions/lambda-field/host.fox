module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
struct Handler { run: escaping fn(i32) -> i32 }
system s in p {
    let factor = 3
    let handler = Handler { run: fn(capture0: i32) { capture0 * factor } }
    out.n = handler.run(4)
}
