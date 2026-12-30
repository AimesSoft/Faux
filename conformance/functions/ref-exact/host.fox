module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn read(x:ref i32?) {}
system s in p {
read(&out.n)
}
