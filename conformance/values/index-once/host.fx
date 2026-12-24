module t : sim; use std.game.*
phase p
struct OutState { n:i32,xs:[i32] }; var out: OutState = default
fn index() -> i32 { out.n += 1; 0 }
fn rhs() -> i32 { out.xs[0] = 9; 2 }
system s in p {
out.xs = [4,8]; out.xs[index()] += rhs()
}
