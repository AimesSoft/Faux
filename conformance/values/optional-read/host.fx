module t : sim; use std.game.*
phase p
struct OutState { n:i32,x:i32?,xs:Map<i32,i32> }; var out: OutState = default
system s in p {
out.n = out.xs[7]? ?? 4
out.x = 3
out.n += out.x!
}
