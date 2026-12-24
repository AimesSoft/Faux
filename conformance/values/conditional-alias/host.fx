module t : sim; use std.game.*
phase p
struct OutState { xs:[i32] }; var out: OutState = default
system s in p {
alias x = out.xs[0]?
}
