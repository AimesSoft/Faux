module t : sim; use std.game.*
phase p
struct OutState { n: u8 }; var out: OutState = default
system s in p {
out.n = 256
}
