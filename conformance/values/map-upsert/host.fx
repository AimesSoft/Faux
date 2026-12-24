module t : sim; use std.game.*
phase p
struct OutState { n:i32, xs:Map<i32,i32> }; var out: OutState = default
system s in p {
out.xs[3] = 2
alias x = out.xs[3]
x += 5
out.xs[3] = x + 1
out.n = out.xs[3]
}
