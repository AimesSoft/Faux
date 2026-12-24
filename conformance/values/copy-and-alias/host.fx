module t : sim; use std.game.*
phase p
struct OutState { n:i32, copy:i32 }; var out: OutState = default
system s in p {
out.n = 2
let snap = out.n
alias live = out.n
live = 7
out.copy = snap
}
