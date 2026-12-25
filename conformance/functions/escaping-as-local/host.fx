module t : sim; use std.game.*; use std.list.*
phase p
struct OutState { a: i32, b: i32, c: [i32] }; var out: OutState = default
struct Handler { run: escaping fn(i32) -> i32 }
fn double(x: i32) -> i32 { x * 2 }
var handler: Handler = Handler { run: double }
fn apply(x: i32, f: fn(i32) -> i32) -> i32 { f(x) }
system s in p {
    let k = 3
    let f = fn(x: i32) { x + k }
    out.a = apply(1, f)
    out.b = apply(1, handler.run)
    out.c = [1, 2].map(f)
}
