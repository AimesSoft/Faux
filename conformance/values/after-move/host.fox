module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
unique struct Token { n:i32 }
fn take(x: own Token) { out.n = x.n }
system s in p {
var item = Token { n:4 }
take(move item)
out.n = item.n
}
