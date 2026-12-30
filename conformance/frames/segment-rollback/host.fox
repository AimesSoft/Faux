module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
struct Ping { n:i32 }; impl Event for Ping {}
task worker() { out.n = 1 / (out.n - 2) }
system s in p {
out.n = 2; emit(Ping { n:2 }); start worker()
}
