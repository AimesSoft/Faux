module sample : sim; use std.game.*
phase p
struct OutState { a: [i32], b: [i32] }; var out: OutState = default
system tick in p {
    out.a = [1, 2]
    var copied = out.a.clone()
    copied.push(3)
    out.b = move copied
}
