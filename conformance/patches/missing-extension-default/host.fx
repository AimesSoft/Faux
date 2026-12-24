module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
struct Item { n:i32 }
system s in p {
out.n = 1
}
