module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn change() { out.n = 7 }
task worker() { change() }
system s in p {
if out.n == 0 { start worker() }
}
