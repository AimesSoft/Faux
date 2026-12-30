module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
system s in p {
out.n = match false { true => 1, false => 2 }
}
